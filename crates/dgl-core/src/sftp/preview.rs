//! Read-only terminal references. No URL handler, shell expansion, or local
//! fallback for SSH paths. Only the pane id ever enters a tmux command.
use super::*;
use tokio::io::AsyncReadExt;

const IMAGE_LIMIT: u64 = 12 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFile {
    path: String,
    pub line: Option<u32>,
    pub image: bool,
}

pub struct PreviewData {
    pub path: String,
    pub bytes: Vec<u8>,
}

fn unsafe_path(s: &str) -> bool {
    s.is_empty() || s.len() > 4096 || s.chars().any(|c| c.is_control() ||
        matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
}

fn unescape(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            out.push((high * 16 + low) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

pub(super) fn drive(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..]
    )
}

/// psmux pane IDs restart at zero on each server. Address the server
/// explicitly, as Transport::execute_tmux does.
pub(super) fn psmux_target(pane: &str, session: Option<&str>) -> crate::Result<String> {
    command::target(pane, '%')?;
    let (server, native) = crate::local::psmux::native(pane)?;
    let id = format!("${server}");
    if session.is_some_and(|session| session != id) {
        return Err(crate::Error::StaleGeneration);
    }
    Ok(format!("{id}:{native}"))
}

impl PreviewFile {
    /// Recognize a complete visible path or an OSC 8 file URI, including
    /// compiler positions and the line anchors used in Markdown citations.
    pub fn parse(raw: &str) -> Option<Self> {
        if unsafe_path(raw) {
            return None;
        }
        let raw = raw
            .trim()
            .trim_end_matches(['.', ',', ';', '!', '。', '，']);
        let raw = if raw.ends_with(')') && raw.contains("](") {
            raw.split_once("](")?.1.strip_suffix(')')?
        } else {
            raw
        };
        let raw = raw.trim_matches(['\'', '"', '\u{60}', '<', '>', '「', '」']);
        let mut line = None;
        let mut path = raw;
        if let Some((base, anchor)) = path.rsplit_once("#L") {
            let start = anchor.split(['-', 'C']).next()?;
            line = Some(start.parse().ok()?);
            path = base;
        } else {
            for _ in 0..2 {
                if let Some((base, suffix)) = path.rsplit_once(':')
                    && let Ok(n) = suffix.parse::<u32>()
                {
                    path = base;
                    line = Some(n);
                }
            }
        }
        let path = if let Some(uri) = path.strip_prefix("file:") {
            let uri = uri
                .strip_prefix("//localhost/")
                .map(|p| format!("/{p}"))
                .unwrap_or_else(|| uri.strip_prefix("//").unwrap_or(uri).to_owned());
            if !uri.starts_with('/') || uri.contains(['?', '#']) {
                return None;
            }
            let path = unescape(&uri)?;
            if path.strip_prefix('/').is_some_and(drive) {
                path[1..].to_owned()
            } else {
                path
            }
        } else {
            path.to_owned()
        };
        let tail = if drive(&path) { &path[2..] } else { &path };
        if unsafe_path(&path)
            || tail.contains([':', '?', '*', '|', '<', '>'])
            || path.starts_with('\\')
            || path.starts_with("/\\")
            || tail.contains("//")
            || tail
                .split(['/', '\\'])
                .any(|s| s.trim_end_matches(' ') == "..")
            || path.starts_with('~') && !path.starts_with("~/")
        {
            return None;
        }
        let name = path.rsplit(['/', '\\']).next()?;
        let ext = name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        let image = match ext.as_deref() {
            Some("png" | "jpg" | "jpeg" | "webp" | "gif") => true,
            Some(
                "md" | "mdx" | "markdown" | "txt" | "log" | "rst" | "csv" | "tsv" | "json"
                | "jsonl" | "toml" | "yaml" | "yml" | "ini" | "xml" | "html" | "css" | "svg"
                | "diff" | "patch" | "sql" | "sh" | "bash" | "zsh" | "ps1" | "rs" | "kt" | "kts"
                | "java" | "py" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "go" | "rb"
                | "swift" | "c" | "h" | "cpp" | "hpp" | "cs" | "php" | "vue" | "svelte" | "dart"
                | "gradle" | "zig" | "lua" | "scala" | "r" | "ex" | "exs" | "tf" | "proto"
                | "properties" | "conf" | "lock",
            ) => false,
            _ if matches!(
                name,
                "Dockerfile" | "Makefile" | "README" | "LICENSE" | "CHANGELOG"
            ) =>
            {
                false
            }
            _ => return None,
        };
        Some(Self {
            path,
            line: line.filter(|&n| n > 0),
            image,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    fn size(&self, len: Option<u64>) -> Result<u64> {
        len.filter(|&n| n <= if self.image { IMAGE_LIMIT } else { TEXT_LIMIT })
            .ok_or(FilesError::PreviewLimit)
    }

    fn check(&self, path: String, bytes: Vec<u8>, size: u64) -> Result<PreviewData> {
        if bytes.len() as u64 != size {
            return Err(FilesError::SizeChanged);
        }
        if !self.image {
            let s = std::str::from_utf8(&bytes).map_err(|_| FilesError::UnsupportedText)?;
            if s.chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                return Err(FilesError::UnsupportedText);
            }
        }
        Ok(PreviewData { path, bytes })
    }

    /// Only for a desktop Local tab. Resolve relative names against the selected
    /// pane, never the GUI process's working directory.
    pub async fn local(
        &self,
        config: crate::local::LocalConfig,
        pane: &str,
    ) -> Result<PreviewData> {
        use std::path::PathBuf;
        let invalid = || FilesError::Name(self.path.clone());
        let path = if let Some(suffix) = self.path.strip_prefix("~/") {
            std::env::home_dir().ok_or_else(invalid)?.join(suffix)
        } else if PathBuf::from(&self.path).is_absolute() {
            PathBuf::from(&self.path)
        } else {
            command::target(pane, '%')?;
            let mux = config.detect().await?;
            let target = match mux.config.multiplexer {
                crate::local::Multiplexer::Tmux => pane.to_owned(),
                crate::local::Multiplexer::Psmux => psmux_target(pane, None)?,
            };
            let (status, bytes) = mux
                .execute_args(&[
                    "display-message".into(),
                    "-p".into(),
                    "-t".into(),
                    target,
                    "#{pane_current_path}".into(),
                ])
                .await?;
            let cwd = std::str::from_utf8(&bytes)
                .map_err(|_| invalid())?
                .trim_end_matches(['\r', '\n']);
            if status != 0 || unsafe_path(cwd) {
                return Err(invalid());
            }
            PathBuf::from(cwd).join(&self.path)
        };
        if !path.is_absolute() {
            return Err(invalid());
        }
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        if !metadata.is_file() {
            return Err(FilesError::SourceType(self.path.clone()));
        }
        let size = self.size(Some(metadata.len()))?;
        let mut bytes = Vec::with_capacity(size as usize);
        tokio::fs::File::open(&path)
            .await?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .await?;
        self.check(path.to_string_lossy().into_owned(), bytes, size)
    }
}

impl Browser {
    pub async fn preview(&self, reference: &PreviewFile) -> Result<PreviewData> {
        tokio::time::timeout(Duration::from_secs(30), self.read_preview(reference))
            .await
            .map_err(|_| crate::Error::Network)?
    }

    async fn read_preview(&self, reference: &PreviewFile) -> Result<PreviewData> {
        let raw = reference.path();
        let invalid = || FilesError::Name(raw.to_owned());
        let mut files = self.connect().await?;
        let path = if drive(raw) {
            // Confirm the host OS before mapping a drive to the SFTP root.
            files.ssh.discover().await?;
            if !files.ssh.windows_host {
                return Err(invalid());
            }
            format!("/{}", raw.replace('\\', "/"))
        } else if raw.starts_with('/') {
            raw.to_owned()
        } else {
            let (base, suffix) = if let Some(suffix) = raw.strip_prefix("~/") {
                let home = files
                    .remote
                    .canonicalize(".")
                    .await?
                    .into_string()
                    .map_err(|_| invalid())?;
                (home, suffix)
            } else {
                let session = self.session.as_deref().ok_or_else(invalid)?;
                let pane = self.pane.as_deref().ok_or_else(invalid)?;
                (files.pane_directory(session, Some(pane)).await?, raw)
            };
            if !base.starts_with('/') || unsafe_path(&base) {
                return Err(invalid());
            }
            let suffix = if base.strip_prefix('/').is_some_and(drive) {
                suffix.replace('\\', "/")
            } else {
                suffix.to_owned()
            };
            format!(
                "{}/{}",
                base.trim_end_matches('/'),
                suffix.trim_start_matches("./")
            )
        };
        if unsafe_path(&path) || path.contains('\\') || path.contains("//") {
            return Err(invalid());
        }
        let entry = transfer::remote_source(&files.remote, &path).await?;
        let size = reference.size(entry.size)?;
        let mut file = files.remote.open(&path).await?;
        let mut bytes = Vec::with_capacity(size as usize);
        (&mut file).take(size + 1).read_to_end(&mut bytes).await?;
        file.close().await?;
        reference.check(path, bytes, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_windows_pane_target() {
        let pane = crate::local::psmux::scoped("%2", 7).unwrap();
        assert_eq!(psmux_target(&pane, Some("$7")).unwrap(), "$7:%2");
        assert_eq!(psmux_target(&pane, None).unwrap(), "$7:%2");
        assert!(psmux_target(&pane, Some("$8")).is_err());
        assert!(psmux_target("%1;bad", None).is_err());
    }
    #[test]
    fn references() {
        for (raw, path, line) in [
            ("file:///tmp/%ED%95%9C%20a.png", "/tmp/한 a.png", None),
            ("![result](./docs/screen.png)", "./docs/screen.png", None),
            ("src/main.rs:42:3,", "src/main.rs", Some(42)),
            ("~/docs/a.md#L7-L12", "~/docs/a.md", Some(7)),
            ("file:///C:/work/a.ts#L23C5", "C:/work/a.ts", Some(23)),
            (r"C:\Users\a\test.jpg", r"C:\Users\a\test.jpg", None),
            ("'a b.webp'", "a b.webp", None),
        ] {
            let f = PreviewFile::parse(raw).unwrap_or_else(|| panic!("{raw}"));
            assert_eq!((f.path(), f.line), (path, line));
        }
        for raw in [
            "file://server/evil.png",
            "//server/a.md",
            "file:../etc/file.txt",
            "javascript:evil.js",
            "file:///a%00.png",
            "file:///%2e%2e/a.png",
            "file:///a%FF.md",
            "file:///a%0A.png",
            "a/../b.txt",
            "https://example.com/s.png",
            "data:text/html,x.md",
            "./test.exe",
            "a\nb.md",
            r"\\server\a.png",
            "a\u{202e}b.png",
            "./a.rs:bad",
            "../../a.png",
        ] {
            assert!(PreviewFile::parse(raw).is_none(), "{raw}");
        }
    }
    #[tokio::test]
    async fn local_is_bounded_and_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let f = PreviewFile::parse(path.to_str().unwrap()).unwrap();
        std::fs::write(&path, "한글").unwrap();
        assert_eq!(
            f.local(Default::default(), "%1").await.unwrap().bytes,
            "한글".as_bytes()
        );
        std::fs::write(&path, [0]).unwrap();
        assert!(f.local(Default::default(), "%1").await.is_err());
        std::fs::write(&path, vec![b'x'; TEXT_LIMIT as usize + 1]).unwrap();
        assert!(f.local(Default::default(), "%1").await.is_err());
        assert!(f.size(None).is_err());
        assert!(
            PreviewFile::parse("a.png")
                .unwrap()
                .size(Some(IMAGE_LIMIT + 1))
                .is_err()
        );
        #[cfg(unix)]
        {
            let link = dir.path().join("link.md");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(
                PreviewFile::parse(link.to_str().unwrap())
                    .unwrap()
                    .local(Default::default(), "%1")
                    .await
                    .is_err()
            );
        }
    }
}
