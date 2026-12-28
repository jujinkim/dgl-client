//! Shared wire types. Errors crossing the pipe are fixed codes only.
pub(crate) use crate::store::{DbExt, write};
pub(crate) use rusqlite::{Connection as Db, params};
pub(crate) use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub(crate) use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;
pub(crate) use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem(pub &'static str);
pub type Result<T> = std::result::Result<T, Problem>;

impl From<rusqlite::Error> for Problem {
    fn from(err: rusqlite::Error) -> Self {
        use rusqlite::{Error, ErrorCode};
        match err {
            Error::QueryReturnedNoRows => Self("stale"),
            Error::SqliteFailure(ref e, _) if e.code == ErrorCode::ConstraintViolation => {
                Self("duplicate")
            }
            Error::SqliteFailure(ref e, _)
                if matches!(e.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) =>
            {
                Self("busy")
            }
            _ => Self("storage"),
        }
    }
}
impl From<std::io::Error> for Problem {
    fn from(_: std::io::Error) -> Self {
        Self("path")
    }
}
impl From<serde_json::Error> for Problem {
    fn from(_: serde_json::Error) -> Self {
        Self("invalid")
    }
}

pub fn require(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(Problem(code)) }
}

#[cfg(test)]
static TEST_HOME: LazyLock<tempfile::TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());
#[cfg(test)]
pub static HOME: LazyLock<PathBuf> =
    LazyLock::new(|| dunce::canonicalize(TEST_HOME.path()).unwrap());
#[cfg(not(test))]
pub static HOME: LazyLock<PathBuf> = LazyLock::new(|| std::env::home_dir().expect("home"));
pub static ROOT: LazyLock<PathBuf> = LazyLock::new(|| HOME.join(".local/share/dgl-vibe/v1"));

pub fn uid() -> String {
    format!("{:032x}", rand::random::<u128>())
}
pub fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
pub fn digest(data: impl AsRef<[u8]>) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn label(value: &Value, max: usize) -> Result<&str> {
    let text = value.as_str().ok_or(Problem("invalid"))?.trim();
    require(
        !text.is_empty() && !text.contains('\0') && text.chars().count() <= max,
        "invalid",
    )?;
    Ok(text)
}
pub fn prefix(text: &str, limit: usize) -> &str {
    text.char_indices()
        .nth(limit)
        .map_or(text, |(i, _)| &text[..i])
}
pub fn suffix(text: &str, limit: usize) -> &str {
    text.char_indices()
        .rev()
        .nth(limit)
        .map_or(text, |(i, c)| &text[i + c.len_utf8()..])
}
pub fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or(Problem("path"))
}
pub fn linked(info: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return true;
        }
    }
    info.is_symlink()
}
pub fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(|_| Problem("storage"))?;
    let info = path.symlink_metadata().map_err(|_| Problem("storage"))?;
    require(info.is_dir() && !linked(&info), "storage")
}

// DB rows and request envelopes use the same names as the v1 wire protocol.
// Use required() for untrusted mandatory fields, s() for optional strings.
pub trait Fields {
    fn s(&self, field: &str) -> &str;
    fn required(&self, field: &str) -> Result<&str>;
    fn i(&self, field: &str) -> i64;
    fn f(&self, field: &str) -> f64;
    fn flag(&self, field: &str) -> bool;
    fn decode(&self, field: &str) -> Result<Value>;
    fn list(&self) -> &[Value];
    fn only(&self, names: &[&str]) -> bool;
    fn exact(&self, names: &[&str]) -> bool;
    fn merge(&mut self, other: Value);
}
impl Fields for Value {
    fn s(&self, field: &str) -> &str {
        self[field].as_str().unwrap_or_default()
    }
    fn required(&self, field: &str) -> Result<&str> {
        self[field].as_str().ok_or(Problem("invalid"))
    }
    fn i(&self, field: &str) -> i64 {
        self[field].as_i64().unwrap_or_default()
    }
    fn f(&self, field: &str) -> f64 {
        self[field].as_f64().unwrap_or_default()
    }
    fn flag(&self, field: &str) -> bool {
        self[field] == true
    }
    fn decode(&self, field: &str) -> Result<Value> {
        match self[field].as_str() {
            None | Some("") => Ok(Value::Null),
            Some(s) => Ok(serde_json::from_str(s)?),
        }
    }
    fn list(&self) -> &[Value] {
        self.as_array().map_or(&[], Vec::as_slice)
    }
    fn only(&self, names: &[&str]) -> bool {
        self.as_object()
            .is_some_and(|m| m.keys().all(|k| names.contains(&k.as_str())))
    }
    fn exact(&self, names: &[&str]) -> bool {
        self.only(names) && self.as_object().is_some_and(|o| o.len() == names.len())
    }
    fn merge(&mut self, other: Value) {
        if let (Some(dest), Value::Object(map)) = (self.as_object_mut(), other) {
            dest.extend(map)
        }
    }
}
