//! Metadata-only reference scans and revision-checked, same-directory replacements.
use crate::common::*;
use platform::{Directory, identity};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};

const LIMIT: usize = 256 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

fn visible(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
        && !part
            .trim_end_matches([' ', '.'])
            .eq_ignore_ascii_case(".git")
        && !part.starts_with(".dgl-edit-")
        && !part.contains(['\\', ':'])
        && !part.contains(char::is_control)
}

fn safe_item(root: &Path, name: &str) -> Result<PathBuf> {
    require(
        root.is_absolute()
            && dunce::canonicalize(root)? == root
            && !linked(&root.symlink_metadata()?)
            && !root.iter().any(|p| p.eq_ignore_ascii_case(".git")),
        "path",
    )?;
    let mut item = root.to_owned();
    if name != "." {
        for part in name.split('/') {
            require(visible(part), "path")?;
            item.push(part);
            require(!linked(&item.symlink_metadata()?), "path")?;
        }
    }
    let managed = dunce::canonicalize(&*ROOT).unwrap_or_else(|_| ROOT.clone());
    require(
        dunce::canonicalize(&item)? == item && !item.starts_with(managed),
        "path",
    )?;
    Ok(item)
}

#[derive(PartialEq, Eq, Debug)]
struct Identity {
    file: (u64, u64),
    modified: i128,
    changed: i128,
    mode: u32,
    length: u64,
}

// The v1 editor uses the UTF-8 representation of a Python stat tuple followed
// by NUL and the original bytes. Reuse that token for already open drafts and
// cached save receipts, independent of Rust's Debug output or build profile.
fn revision(path: &str, info: &Identity, data: &[u8]) -> String {
    use std::fmt::Write as _;
    use std::sync::LazyLock;
    static ESCAPE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[\p{C}\p{Z}]").unwrap());

    let quote = if path.contains('\'') && !path.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut key = format!("({quote}");
    for c in path.chars() {
        match c {
            '\\' => key.push_str("\\\\"),
            '\t' => key.push_str("\\t"),
            '\r' => key.push_str("\\r"),
            '\n' => key.push_str("\\n"),
            c if c == quote => {
                key.push('\\');
                key.push(c);
            }
            ' '..='~' => key.push(c),
            c if ESCAPE.is_match(c.encode_utf8(&mut [0; 4])) => {
                let n = u32::from(c);
                match n {
                    0..=255 => write!(key, "\\x{n:02x}"),
                    256..=65535 => write!(key, "\\u{n:04x}"),
                    _ => write!(key, "\\U{n:08x}"),
                }
                .unwrap()
            }
            _ => key.push(c),
        }
    }
    let (dev, inode) = info.file;
    let (modified, changed, mode) = platform::stat_fields(path, info);
    write!(
        key,
        "{quote}, {dev}, {inode}, {modified}, {changed}, {mode})\0"
    )
    .unwrap();
    let mut bytes = key.into_bytes();
    bytes.extend_from_slice(data);
    digest(bytes)
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::MetadataExt;

    impl From<rustix::io::Errno> for Problem {
        fn from(_: rustix::io::Errno) -> Self {
            Problem("path")
        }
    }
    pub fn stat_fields(_: &str, info: &Identity) -> (i128, i128, u32) {
        (info.modified, info.changed, info.mode)
    }

    pub struct Directory(OwnedFd);
    pub fn identity(file: &File) -> Result<Identity> {
        let m = file.metadata()?;
        require(m.is_file() && m.nlink() == 1, "path")?;
        Ok(Identity {
            file: (m.dev(), m.ino()),
            length: m.len(),
            mode: m.mode(),
            modified: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
            changed: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
        })
    }
    impl Directory {
        pub fn pin(root: &Path, path: &Path) -> Result<Self> {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut fd = fs::open(root, flags, Mode::empty())?;
            for part in path.strip_prefix(root).map_err(|_| Problem("path"))?.iter() {
                fd = fs::openat(&fd, part, flags, Mode::empty())?;
            }
            Ok(Self(fd))
        }
        pub fn verify(&self, path: &Path) -> Result<()> {
            let fd = fs::fstat(&self.0)?;
            let live = fs::lstat(path)?;
            require(
                (fd.st_dev, fd.st_ino) == (live.st_dev, live.st_ino),
                "changed",
            )
        }
        pub fn scan(&self, mut add: impl FnMut(&str, bool) -> bool) -> Result<()> {
            for item in fs::Dir::read_from(&self.0)? {
                let item = item?;
                let Ok(name) = item.file_name().to_str() else {
                    continue;
                };
                if !visible(name) {
                    continue;
                }
                let Ok(info) = fs::statat(&self.0, item.file_name(), AtFlags::SYMLINK_NOFOLLOW)
                else {
                    continue;
                };
                let dir = match FileType::from_raw_mode(info.st_mode) {
                    FileType::Directory => true,
                    FileType::RegularFile if info.st_nlink == 1 => false,
                    _ => continue,
                };
                if !add(name, dir) {
                    break;
                }
            }
            Ok(())
        }
        pub fn at(&self, name: &str) -> Result<(u64, u64)> {
            let info = fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
            require(
                FileType::from_raw_mode(info.st_mode) == FileType::RegularFile
                    && info.st_nlink == 1,
                "path",
            )?;
            Ok((info.st_dev as u64, info.st_ino as u64))
        }
        pub fn open(&self, name: &str, write: bool) -> Result<File> {
            let flags = if write {
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY
            } else {
                OFlags::RDONLY | OFlags::NONBLOCK
            };
            Ok(File::from(fs::openat(
                &self.0,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )?))
        }
        pub fn writable(&self, name: &str) -> bool {
            [".", name]
                .iter()
                .all(|p| fs::accessat(&self.0, *p, fs::Access::WRITE_OK, AtFlags::empty()).is_ok())
        }
        pub fn remove(&self, name: &str) {
            let _ = fs::unlinkat(&self.0, name, AtFlags::empty());
        }
        pub fn replace(&self, temp: &str, name: &str) -> Result<()> {
            Ok(fs::renameat(&self.0, temp, &self.0, name)?)
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };

    pub fn stat_fields(path: &str, info: &Identity) -> (i128, i128, u32) {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
        // FILETIME counts 100 ns ticks since 1601. The v1 Windows st_ctime
        // field records creation time, and st_mode uses POSIX file bits.
        let nanos = |ticks| (ticks - 116_444_736_000_000_000_i128) * 100;
        let mut mode = if info.mode & FILE_ATTRIBUTE_READONLY != 0 {
            0o100444
        } else {
            0o100666
        };
        if let Some(ext) = Path::new(path).extension()
            && ["exe", "bat", "cmd", "com"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        {
            mode |= 0o111;
        }
        (nanos(info.modified), nanos(info.changed), mode)
    }

    pub struct Directory(PathBuf);
    pub fn identity(file: &File) -> Result<Identity> {
        let m = file.metadata()?;
        require(m.is_file() && !linked(&m), "path")?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the file owns the handle for the call and info is valid output storage.
        require(
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
                && info.nNumberOfLinks == 1,
            "path",
        )?;
        Ok(Identity {
            file: (
                info.dwVolumeSerialNumber as u64,
                (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
            ),
            modified: (info.ftLastWriteTime.dwHighDateTime as i128) << 32
                | info.ftLastWriteTime.dwLowDateTime as i128,
            changed: (info.ftCreationTime.dwHighDateTime as i128) << 32
                | info.ftCreationTime.dwLowDateTime as i128,
            mode: info.dwFileAttributes,
            length: m.len(),
        })
    }
    impl Directory {
        pub fn pin(_: &Path, path: &Path) -> Result<Self> {
            let dir = Self(path.to_owned());
            dir.verify(path)?;
            Ok(dir)
        }
        pub fn verify(&self, path: &Path) -> Result<()> {
            require(
                dunce::canonicalize(path)? == self.0 && !linked(&path.symlink_metadata()?),
                "changed",
            )
        }
        pub fn scan(&self, mut add: impl FnMut(&str, bool) -> bool) -> Result<()> {
            for entry in self.0.read_dir()? {
                let entry = entry?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !visible(&name) {
                    continue;
                }
                let Ok(info) = entry.path().symlink_metadata() else {
                    continue;
                };
                if linked(&info) || (!info.is_dir() && self.at(&name).is_err()) {
                    continue;
                }
                if !add(&name, info.is_dir()) {
                    break;
                }
            }
            Ok(())
        }
        pub fn at(&self, name: &str) -> Result<(u64, u64)> {
            let file = OpenOptions::new()
                .access_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.0.join(name))?;
            Ok(identity(&file)?.file)
        }
        pub fn open(&self, name: &str, write: bool) -> Result<File> {
            Ok(OpenOptions::new()
                .read(!write)
                .write(write)
                .create_new(write)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.0.join(name))?)
        }
        pub fn writable(&self, name: &str) -> bool {
            self.0
                .join(name)
                .metadata()
                .is_ok_and(|m| !m.permissions().readonly())
        }
        pub fn remove(&self, name: &str) {
            let _ = std::fs::remove_file(self.0.join(name));
        }
        pub fn replace(&self, temp: &str, name: &str) -> Result<()> {
            Ok(std::fs::rename(self.0.join(temp), self.0.join(name))?)
        }
    }
}

struct Document<'a> {
    dir: Directory,
    path: PathBuf,
    name: &'a str,
    leaf: &'a str,
}
impl<'a> Document<'a> {
    fn new(root: &Path, name: &'a str) -> Result<Self> {
        let path = safe_item(root, name)?;
        require(path.is_file(), "path")?;
        let dir = Directory::pin(root, path.parent().ok_or(Problem("path"))?)?;
        Ok(Self {
            dir,
            path,
            name,
            leaf: name.rsplit('/').next().ok_or(Problem("path"))?,
        })
    }

    fn read(&self) -> Result<(Value, Identity)> {
        let expected = self.dir.at(self.leaf)?;
        let file = self.dir.open(self.leaf, false)?;
        let info = identity(&file)?;
        require(expected == info.file, "changed")?;
        require(info.length <= LIMIT as u64, "large")?;
        let mut data = Vec::new();
        (&file).take(LIMIT as u64 + 1).read_to_end(&mut data)?;
        self.dir.verify(self.path.parent().unwrap())?;
        require(
            data.len() as u64 == info.length
                && identity(&file)? == info
                && self.dir.at(self.leaf)? == info.file,
            "changed",
        )?;
        let raw = std::str::from_utf8(data.strip_prefix(BOM).unwrap_or(&data))
            .map_err(|_| Problem("unsupported"))?;
        require(
            !raw.chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
            "unsupported",
        )?;
        let (ending, newline) = if raw.contains("\r\n") {
            ("\r\n", "CRLF")
        } else if raw.contains('\r') {
            ("\r", "CR")
        } else {
            ("\n", "LF")
        };
        let text = raw.replace(ending, "\n");
        require(
            !text.contains('\r') && text.replace('\n', ending) == raw,
            "unsupported",
        )?;
        let revision = revision(path_text(&self.path)?, &info, &data);
        Ok((
            json!({"file":self.name,"text":text,"newline":newline,"bom":data.starts_with(BOM),
            "revision":revision,"editable":self.dir.writable(self.leaf)}),
            info,
        ))
    }

    fn replace(&self, revision: &str, text: &str) -> Result<String> {
        require(
            !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
            "unsupported",
        )?;
        let (original, _info) = self.read()?;
        require(original["revision"] == revision, "changed")?;
        require(original.flag("editable"), "path")?;
        let ending = match original.s("newline") {
            "CRLF" => "\r\n",
            "CR" => "\r",
            _ => "\n",
        };
        let mut data = Vec::new();
        if original.flag("bom") {
            data.extend_from_slice(BOM)
        } else {
            require(!text.starts_with('\u{feff}'), "unsupported")?
        }
        data.extend_from_slice(text.replace('\n', ending).as_bytes());
        require(data.len() <= LIMIT, "unsupported")?;
        let temp = format!(".dgl-edit-{}", uid());
        let mut staged = self.dir.open(&temp, true)?;
        let written = identity(&staged)?.file;
        let result = (|| {
            staged.write_all(&data)?;
            #[cfg(unix)]
            rustix::fs::fchmod(
                &staged,
                rustix::fs::Mode::from_raw_mode((_info.mode & 0o777) as _),
            )?;
            staged.sync_all()?;
            drop(staged);
            require(
                self.dir.at(&temp)? == written && self.read()?.0["revision"] == revision,
                "changed",
            )?;
            self.dir.verify(self.path.parent().unwrap())?;
            self.dir.replace(&temp, self.leaf)?;
            let (latest, after) = self.read()?;
            require(
                written == after.file
                    && latest["text"] == text
                    && latest["bom"] == original["bom"]
                    && (!text.contains('\n') || latest["newline"] == original["newline"]),
                "changed",
            )?;
            Ok(latest.s("revision").to_owned())
        })();
        if result.is_err() && self.dir.at(&temp) == Ok(written) {
            self.dir.remove(&temp);
        }
        result
    }
}

pub fn document(root: &Path, name: &str) -> Result<Value> {
    Ok(Document::new(root, name)?.read()?.0)
}
pub fn save(root: &Path, name: &str, revision: &str, text: &str) -> Result<String> {
    Document::new(root, name)?.replace(revision, text)
}

fn children(root: &Path, folder: &str, mut visit: impl FnMut(String, bool) -> bool) -> Result<()> {
    let path = safe_item(root, folder)?;
    let managed = dunce::canonicalize(&*ROOT).unwrap_or_else(|_| ROOT.clone());
    Directory::pin(root, &path)?.scan(|part, dir| {
        let name = if folder == "." {
            part.to_owned()
        } else {
            format!("{folder}/{part}")
        };
        name.len() > 4096 || root.join(&name) == managed || visit(name, dir)
    })
}

pub fn parent(name: &str) -> &str {
    name.rsplit_once('/').map_or(".", |(p, _)| p)
}

pub fn browse(root: &Path, name: &str) -> Result<Value> {
    if !safe_item(root, name)?.is_dir() {
        return Ok(json!({"document":document(root,name)?}));
    }
    let mut items = Vec::new();
    children(root, name, |path, dir| {
        items.push((!dir, path.to_lowercase(), path));
        true
    })?;
    items.sort_unstable();
    let entries: Vec<_> = items
        .into_iter()
        .take(500)
        .map(|(file, _, name)| json!({"name":name,"directory":!file}))
        .collect();
    Ok(json!({"folder":name,"parent":parent(name),"entries":entries}))
}

pub fn references(root: &Path) -> Result<Value> {
    safe_item(root, ".")?;
    let mut folders = VecDeque::from([".".to_owned()]);
    let mut paths = Vec::new();
    let (mut visited, mut bytes, mut truncated) = (0, 0, false);
    while let Some(folder) = folders.pop_front() {
        let scan = children(root, &folder, |name, dir| {
            visited += 1;
            if visited > 20000 {
                return false;
            }
            if dir {
                folders.push_back(name)
            } else {
                bytes += name.len();
                if bytes > 1024 * 1024 {
                    return false;
                }
                paths.push(name);
            }
            true
        });
        truncated |= scan.is_err();
        if visited > 20000 || bytes > 1024 * 1024 {
            truncated = true;
            break;
        }
    }
    paths.sort_unstable();
    Ok(json!({"paths":paths,"truncated":truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn save_preserves_original_encoding_and_rejects_changed_revision() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let file = root.join("한 글");
        for (newline, sep) in [("LF", "\n"), ("CRLF", "\r\n"), ("CR", "\r")] {
            for bom in ["", "\u{feff}"] {
                fs::write(&file, format!("{bom}original{sep}")).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
                }
                let doc = document(&root, "한 글").unwrap();
                assert_eq!(doc["text"], "original\n");
                assert_eq!(doc["newline"], newline);
                let saved = save(&root, "한 글", doc.s("revision"), "안녕\n").unwrap();
                assert_ne!(saved, doc["revision"]);
                assert_eq!(
                    fs::read_to_string(&file).unwrap(),
                    format!("{bom}안녕{sep}")
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o750);
                }
                fs::write(&file, "external").unwrap();
                assert_eq!(
                    save(&root, "한 글", &saved, "late"),
                    Err(Problem("changed"))
                );
                assert_eq!(fs::read_to_string(&file).unwrap(), "external");
            }
        }
        assert_eq!(root.read_dir().unwrap().count(), 1);
    }
    #[test]
    fn unsafe_files_and_metadata_are_not_authorized() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let file = root.join("safe");
        for raw in [
            &b"a\0"[..],
            &b"\xff"[..],
            &b"a\r\nb\n"[..],
            &vec![0; LIMIT + 1][..],
        ] {
            fs::write(&file, raw).unwrap();
            assert!(document(&root, "safe").is_err());
        }
        fs::write(&file, "safe").unwrap();
        let rev = document(&root, "safe").unwrap();
        for text in [
            "bad\r\n",
            "a\u{80}",
            "\u{feff}BOM",
            &"한".repeat(LIMIT / 3 + 1),
        ] {
            assert_eq!(
                save(&root, "safe", rev.s("revision"), text),
                Err(Problem("unsupported"))
            );
        }
        for name in [
            "",
            "../safe",
            "./safe",
            "/safe",
            "bad:name",
            "bad\\name",
            ".Git /config",
            ".dgl-edit-hidden",
            "a//b",
        ] {
            assert!(browse(&root, name).is_err(), "{name}");
        }
        fs::hard_link(&file, root.join("alias")).unwrap();
        assert!(document(&root, "safe").is_err());
        fs::create_dir(root.join(".GiT")).unwrap();
        fs::create_dir(root.join(".dgl-edit-temp")).unwrap();
        fs::create_dir(root.join("한 글")).unwrap();
        fs::write(root.join("한 글/日本 語.rs"), "unsent").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&file, root.join("link")).unwrap();
            std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        }
        assert_eq!(
            references(&root).unwrap(),
            json!({"paths":["한 글/日本 語.rs"],"truncated":false})
        );
        assert_eq!(
            browse(&root, ".").unwrap()["entries"],
            json!([{"name":"한 글","directory":true}])
        );
        private_dir(&ROOT).unwrap();
        assert!(references(&ROOT).is_err());
        assert_eq!(
            browse(&HOME, ".local/share/dgl-vibe").unwrap()["entries"],
            json!([])
        );
    }
    #[cfg(unix)]
    #[test]
    fn replacement_of_an_open_directory_cannot_redirect_a_save_or_scan() {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let folder = root.join("folder");
        let outside = root.join("outside");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(folder.join("file"), "old").unwrap();
        fs::write(outside.join("file"), "other").unwrap();
        let doc = Document::new(&root, "folder/file").unwrap();
        let revision = doc.read().unwrap().0;
        fs::rename(&folder, root.join("renamed")).unwrap();
        std::os::unix::fs::symlink(&outside, &folder).unwrap();
        assert!(doc.replace(revision.s("revision"), "new").is_err());
        assert!(children(&root, "folder", |_, _| panic!("followed link")).is_err());
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"other");
    }
}
