//! In-app edits stay in memory. An explicit save may reconnect the original
//! browser, but it must still match the bytes last read or written.
use super::{edit::Revision, *};
use crate::sftp::{Browser, removable};

pub const TEXT_LIMIT: u64 = 256 * 1024;

#[derive(Clone)]
pub struct TextDocument {
    browser: Arc<Browser>,
    path: String,
    revision: Revision,
    text: String,
    format: Format,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    bom: bool,
    newline: &'static str,
}

fn decode(bytes: &[u8]) -> Result<(String, Format)> {
    let raw = std::str::from_utf8(bytes).map_err(|_| FilesError::UnsupportedText)?;
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if bytes.len() as u64 > TEXT_LIMIT
        || text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(FilesError::UnsupportedText);
    }
    let newline = if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') {
        "\r"
    } else {
        "\n"
    };
    let normalized = text.replace(newline, "\n");
    // Never silently convert mixed line endings.
    if normalized.replace('\n', newline) != text || normalized.contains('\r') {
        return Err(FilesError::UnsupportedText);
    }
    Ok((
        normalized,
        Format {
            bom: raw.len() != text.len(),
            newline,
        },
    ))
}

impl Format {
    fn encode(self, text: &str) -> Result<Vec<u8>> {
        if text.len() as u64 > TEXT_LIMIT {
            return Err(FilesError::UnsupportedText);
        }
        let mut raw = if self.bom {
            String::from("\u{feff}")
        } else {
            String::new()
        };
        raw.push_str(&text.replace('\n', self.newline));
        if decode(raw.as_bytes())?.0 != text {
            return Err(FilesError::UnsupportedText);
        }
        Ok(raw.into_bytes())
    }
}

/// The Vibe pipe transports normalized text. Apply the same byte limit, control
/// character, BOM and line-ending rules before sending a save to either runner.
pub(crate) fn validate_vibe_text(text: &str, bom: bool, ending: &str) -> Result<()> {
    let newline = match ending {
        "CRLF" => "\r\n",
        "CR" => "\r",
        "LF" => "\n",
        _ => return Err(FilesError::UnsupportedText),
    };
    Format { bom, newline }.encode(text).map(|_| ())
}

impl Browser {
    pub async fn open_text(self: &Arc<Self>, path: &str, size: u64) -> Result<TextDocument> {
        removable(path)?;
        if size > TEXT_LIMIT {
            return Err(FilesError::UnsupportedText);
        }
        // Like directory operations, bounded reads and saves must not wait
        // behind transfers needing a decision in the hidden file panel.
        let bytes = self
            .with_connection(async |files| {
                if remote_source(&files.remote, path).await?.size != Some(size) {
                    return Err(FilesError::SizeChanged);
                }
                let mut file = files.remote.open(path).await?;
                let mut bytes = Vec::with_capacity(size as usize);
                (&mut file).take(size + 1).read_to_end(&mut bytes).await?;
                file.close().await?;
                if bytes.len() as u64 != size {
                    return Err(FilesError::SizeChanged);
                }
                Ok(bytes)
            })
            .await?;
        let (text, format) = decode(&bytes)?;
        Ok(TextDocument {
            browser: self.clone(),
            path: path.into(),
            revision: Revision::of(&bytes),
            text,
            format,
        })
    }
}

impl TextDocument {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Only replace the caller's revision after publication succeeds.
    pub async fn save(&self, text: String) -> Result<Self> {
        let bytes = self.format.encode(&text)?;
        let worker = Transfer::default();
        self.browser
            .with_connection(async |files| {
                worker
                    .write_remote(
                        &files.remote,
                        &self.path,
                        bytes.as_slice(),
                        Some(bytes.len() as u64),
                        true,
                        Some(&self.revision),
                    )
                    .await
            })
            .await?;
        Ok(Self {
            revision: Revision::of(&bytes),
            text,
            ..self.clone()
        })
    }
}

#[test]
fn preserves_bom_terminators_and_final_newline_and_refuses_binary() {
    for raw in [
        "",
        "한글\n",
        "\u{feff}first\r\nsecond",
        "a\rb\r",
        "한글\t🌐",
    ] {
        let (text, format) = decode(raw.as_bytes()).unwrap();
        assert_eq!(format.encode(&text).unwrap(), raw.as_bytes());
    }
    for bytes in [b"a\x00".as_slice(), b"\xff", b"a\r\nb\n", b"\n\r", b"\x1b"] {
        assert!(decode(bytes).is_err());
    }
    assert!(decode(&vec![b'a'; TEXT_LIMIT as usize + 1]).is_err());
}
