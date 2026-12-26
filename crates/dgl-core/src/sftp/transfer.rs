use super::{Entry, FilesError, Result, child_path, parent_of};
use russh_sftp::{
    client::{SftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs, io,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{oneshot, watch},
};

mod edit;
mod text;
pub use edit::{EditSnapshot, OpenedFile};
pub(crate) use text::validate_vibe_text;
pub use text::{TEXT_LIMIT, TextDocument};

/// IDs are opaque. Android supplies document URIs, the desktop supplies absolute paths.
pub trait LocalTree: Send + Sync {
    fn entry(&self, id: &str) -> io::Result<Entry>;
    fn find(&self, parent: &str, name: &str) -> io::Result<Option<String>>;
    fn create_file(&self, parent: &str, name: &str) -> io::Result<String>;
    fn open(&self, id: &str, write: bool) -> io::Result<fs::File>;
    fn publish(
        &self,
        temp: &str,
        parent: &str,
        name: &str,
        existing: Option<&str>,
    ) -> io::Result<()>;
    fn discard(&self, temp: &str) -> io::Result<()>;
}

pub struct LocalPaths;
fn path_id(path: &Path) -> io::Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Invalid UTF-8 path"))
}
fn local_child(parent: &str, name: &str) -> io::Result<String> {
    if Path::new(name).file_name().and_then(|s| s.to_str()) != Some(name) {
        return Err(io::Error::other("Invalid local file name"));
    }
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if name.contains([':', '<', '>', '"', '|', '?', '*'])
            || name.ends_with([' ', '.'])
            || matches!(
                stem.as_str(),
                "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            )
            || (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.chars().count() == 4
                && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c))
        {
            return Err(io::Error::other("Invalid Windows file name"));
        }
    }
    path_id(&Path::new(parent).join(name))
}
impl LocalTree for LocalPaths {
    fn entry(&self, id: &str) -> io::Result<Entry> {
        let m = fs::symlink_metadata(id)?;
        let name = Path::new(id)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        Ok(Entry {
            name: name.to_owned(),
            directory: m.is_dir(),
            regular: m.is_file(),
            size: Some(m.len()),
            modified: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
        })
    }
    fn find(&self, parent: &str, name: &str) -> io::Result<Option<String>> {
        let id = local_child(parent, name)?;
        match fs::symlink_metadata(&id) {
            Ok(_) => Ok(Some(id)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn create_file(&self, parent: &str, name: &str) -> io::Result<String> {
        let id = local_child(parent, name)?;
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.write(true).create_new(true).open(&id)?;
        Ok(id)
    }
    fn open(&self, id: &str, write: bool) -> io::Result<fs::File> {
        fs::OpenOptions::new().read(!write).write(write).open(id)
    }
    fn publish(
        &self,
        temp: &str,
        parent: &str,
        name: &str,
        existing: Option<&str>,
    ) -> io::Result<()> {
        let dest = local_child(parent, name)?;
        let temp = tempfile::TempPath::try_from_path(temp)?;
        if existing.is_some() {
            temp.persist(dest)
        } else {
            temp.persist_noclobber(dest)
        }
        .map_err(|e| e.error)
    }
    fn discard(&self, temp: &str) -> io::Result<()> {
        fs::remove_file(temp)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyRequest {
    pub upload: bool,
    pub sources: Vec<String>,
    pub destination: String,
    /// A file promise receiver may assign a new name to a single dropped item.
    pub name: Option<String>,
}
/// First-in, first-out transfer slots. A request joins the line when it is
/// started, not when its worker thread first runs, so the order matches the user's.
pub(super) struct Queue {
    limit: usize,
    state: Mutex<QueueState>,
}
#[derive(Default)]
struct QueueState {
    active: usize,
    waiting: VecDeque<oneshot::Sender<Slot>>,
}
/// A held transfer slot; dropping it hands the slot to the next waiting request.
pub(super) struct Slot(Option<Arc<Queue>>);
impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(queue) = self.0.take() {
            queue.release();
        }
    }
}
pub(super) enum Turn {
    Now(Slot),
    Wait(oneshot::Receiver<Slot>),
}
impl Queue {
    pub(super) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            state: Default::default(),
        })
    }
    pub(super) fn join(self: &Arc<Self>) -> Turn {
        let mut state = self.state.lock().unwrap();
        if state.active < self.limit {
            state.active += 1;
            Turn::Now(Slot(Some(self.clone())))
        } else {
            let (handoff, turn) = oneshot::channel();
            state.waiting.push_back(handoff);
            Turn::Wait(turn)
        }
    }
    fn release(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        while let Some(next) = state.waiting.pop_front() {
            match next.send(Slot(Some(self.clone()))) {
                Ok(()) => return,
                // The request left the line; disarm the returned slot and try the next.
                Err(mut slot) => slot.0 = None,
            }
        }
        state.active -= 1;
    }
}

/// One file of a transfer; `bytes` counts what was streamed for it so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ItemProgress {
    pub name: String,
    pub size: Option<u64>,
    pub bytes: u64,
}
impl ItemProgress {
    /// Whole percent of the item, or None when the size is unknown.
    pub fn percent(&self, finished: bool) -> Option<u8> {
        if finished {
            return Some(100);
        }
        percent(self.bytes, self.size)
    }
}
/// Whole percent of `bytes` out of `size`, capped at 99 until the caller knows it finished.
pub fn percent(bytes: u64, size: Option<u64>) -> Option<u8> {
    let size = size?;
    if size == 0 {
        return Some(0);
    }
    Some((u128::from(bytes.min(size)) * 100 / u128::from(size)).min(99) as u8)
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub item: String,
    pub bytes: u64,
    pub size: Option<u64>,
    pub completed: u64,
    /// Final names of the items written so far, in transfer order.
    pub copied: Vec<String>,
    /// Every item of the request in transfer order, known once the request is
    /// validated. Items before `completed` are finished and the next one is active.
    pub files: Vec<ItemProgress>,
    pub conflict: Option<String>,
    /// Waiting in the browser's queue for a free transfer slot.
    pub queued: bool,
    pub done: bool,
    pub error: Option<String>,
}
impl Progress {
    /// Whole percent of the request, or None when a source size is unknown.
    pub fn percent(&self) -> Option<u8> {
        if self.done && self.error.is_none() {
            return Some(100);
        }
        percent(self.bytes, self.size)
    }
    /// Whether the item at `index` of `files` was written completely.
    pub fn finished(&self, index: usize) -> bool {
        (index as u64) < self.completed
    }
}
#[derive(Default)]
struct State {
    progress: Progress,
    overwrite: Option<oneshot::Sender<()>>,
    opened: Option<OpenedFile>,
}
pub struct Transfer {
    state: Mutex<State>,
    cancel: watch::Sender<bool>,
    approved_size: Option<u64>,
}
impl Default for Transfer {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            cancel: watch::channel(false).0,
            approved_size: None,
        }
    }
}
impl Transfer {
    /// The exact revision published by a successful quick open or save.
    pub fn opened_file(&self) -> Option<OpenedFile> {
        self.state.lock().unwrap().opened.clone()
    }
    pub(super) fn for_open(size: u64) -> Self {
        Self {
            approved_size: Some(size),
            ..Self::default()
        }
    }
    pub fn progress(&self) -> Progress {
        self.state.lock().unwrap().progress.clone()
    }
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }
    pub fn overwrite(&self, expected: &str) {
        let mut state = self.state.lock().unwrap();
        if state.progress.conflict.as_deref() == Some(expected)
            && let Some(answer) = state.overwrite.take()
        {
            state.progress.conflict = None;
            let _ = answer.send(());
        }
    }
    pub fn finish(&self, result: &Result<()>) {
        let mut state = self.state.lock().unwrap();
        state.progress.done = true;
        state.progress.queued = false;
        state.progress.error = result.as_ref().err().map(ToString::to_string);
        state.progress.conflict = None;
        state.overwrite = None;
    }
    async fn confirm(&self, path: &str, files: &super::Files) -> Result<()> {
        let (answer, rx) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            state.progress.conflict = Some(path.to_owned());
            state.overwrite = Some(answer);
        }
        let mut cancel = self.cancel.subscribe();
        tokio::select! {
            biased;
            _ = cancel.wait_for(|b| *b) => return Err(FilesError::Cancelled),
            _ = async {
                while !files.disconnected() { tokio::time::sleep(std::time::Duration::from_millis(250)).await; }
            } => return Err(crate::Error::Network.into()),
            _ = rx => {}
        }
        self.state.lock().unwrap().progress.conflict = None;
        Ok(())
    }
    pub(super) fn set_queued(&self, queued: bool) {
        self.state.lock().unwrap().progress.queued = queued;
    }
    /// Waits for the slot handed over by the queue; cancelling leaves the line at
    /// once, and a slot delivered at that moment is released with the channel.
    pub(super) async fn wait_turn(&self, turn: Turn) -> Result<Slot> {
        let slot = match turn {
            Turn::Now(slot) => slot,
            Turn::Wait(handoff) => {
                let mut cancel = self.cancel.subscribe();
                tokio::select! {
                    biased;
                    _ = cancel.wait_for(|b| *b) => return Err(FilesError::Cancelled),
                    slot = handoff => slot.map_err(|_| FilesError::Cancelled)?,
                }
            }
        };
        self.set_queued(false);
        Ok(slot)
    }
    pub(super) fn check(&self) -> Result<()> {
        if *self.cancel.borrow() {
            Err(FilesError::Cancelled)
        } else {
            Ok(())
        }
    }
    async fn stream(
        &self,
        mut reader: impl AsyncRead + Unpin,
        mut writer: impl AsyncWrite + Unpin,
        size: Option<u64>,
    ) -> Result<()> {
        let mut buf = vec![0; 64 * 1024];
        let mut cancel = self.cancel.subscribe();
        tokio::select! {
            biased;
            _ = cancel.wait_for(|b| *b) => Err(FilesError::Cancelled),
            result = async {
                let mut copied = 0;
                loop {
                    let n = reader.read(&mut buf).await?;
                    if n == 0 { break }
                    if size.is_some_and(|limit| copied + n as u64 > limit) {
                        return Err(FilesError::SizeChanged);
                    }
                    writer.write_all(&buf[..n]).await?;
                    copied += n as u64;
                    let progress = &mut self.state.lock().unwrap().progress;
                    progress.bytes += n as u64;
                    if let Some(item) = usize::try_from(progress.completed)
                        .ok()
                        .and_then(|i| progress.files.get_mut(i))
                    {
                        item.bytes += n as u64;
                    }
                }
                if size.is_some_and(|size| size != copied) {
                    return Err(FilesError::SizeChanged);
                }
                writer.flush().await?;
                Ok(())
            } => result,
        }
    }
    /// Validate the entire request before creating any destination entries.
    async fn snapshot(
        &self,
        remote: &SftpSession,
        local: &dyn LocalTree,
        req: &CopyRequest,
    ) -> Result<Vec<SourceItem>> {
        if self.approved_size.is_some()
            && (req.upload || req.sources.len() != 1 || req.name.is_some())
        {
            return Err(FilesError::SizeChanged);
        }
        let mut items = Vec::with_capacity(req.sources.len());
        let mut total = Some(0_u64);
        for id in &req.sources {
            self.check()?;
            let entry = if req.upload {
                regular_source(id, local.entry(id)?)?
            } else {
                remote_source(remote, id).await?
            };
            if self.approved_size.is_some() && entry.size != self.approved_size {
                return Err(FilesError::SizeChanged);
            }
            let name = req.name.clone().unwrap_or(entry.name);
            child_path("", &name)?;
            total = total.zip(entry.size).and_then(|(a, b)| a.checked_add(b));
            items.push(SourceItem {
                id: id.clone(),
                name,
                size: entry.size,
            });
        }
        let progress = &mut self.state.lock().unwrap().progress;
        progress.size = total;
        progress.files = items
            .iter()
            .map(|item| ItemProgress {
                name: item.name.clone(),
                size: item.size,
                bytes: 0,
            })
            .collect();
        Ok(items)
    }
    pub(super) async fn copy(
        &self,
        files: &super::Files,
        local: &dyn LocalTree,
        req: &CopyRequest,
    ) -> Result<()> {
        let items = self.snapshot(&files.remote, local, req).await?;
        for item in items {
            self.check()?;
            self.state.lock().unwrap().progress.item = item.name.clone();
            if req.upload {
                self.upload(files, local, &req.destination, &item).await?;
            } else {
                self.download(files, local, &req.destination, &item).await?;
            }
            let progress = &mut self.state.lock().unwrap().progress;
            progress.completed += 1;
            progress.copied.push(item.name);
        }
        Ok(())
    }
    async fn upload(
        &self,
        files: &super::Files,
        local: &dyn LocalTree,
        parent: &str,
        item: &SourceItem,
    ) -> Result<()> {
        let remote = &files.remote;
        let path = child_path(parent, &item.name)?;
        let existing = match remote.symlink_metadata(&path).await {
            Ok(attrs) => Some(attrs.file_type()),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(kind) = existing {
            if !kind.is_file() {
                return Err(FilesError::Type(path));
            }
            self.confirm(&path, files).await?;
        }
        self.check()?;
        regular_source(&item.id, local.entry(&item.id)?)?;
        let input = tokio::fs::File::from_std(local.open(&item.id, false)?);
        self.write_remote(remote, &path, input, item.size, existing.is_some(), None)
            .await
    }
    async fn write_remote(
        &self,
        remote: &SftpSession,
        path: &str,
        input: impl AsyncRead + Unpin,
        size: Option<u64>,
        overwrite: bool,
        edit: Option<&edit::Revision>,
    ) -> Result<()> {
        let parent = parent_of(path);
        let temp = child_path(parent, &temp_name())?;
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o600);
        let mut file = remote
            .open_with_flags_and_attributes(
                &temp,
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
                attrs,
            )
            .await?;
        let result: Result<()> = async {
            self.stream(input, &mut file, size).await?;
            file.close().await?;
            self.check()?;
            if let Some(edit) = edit {
                edit.check_destination(remote, path, &temp, self).await?;
                self.check()?;
            }
            publish_remote(remote, &temp, parent, path, overwrite).await
        }
        .await;
        if result.is_err() {
            let _ = remote.remove_file(&temp).await;
        }
        result
    }
    async fn download(
        &self,
        files: &super::Files,
        local: &dyn LocalTree,
        parent: &str,
        item: &SourceItem,
    ) -> Result<()> {
        let existing = local.find(parent, &item.name)?;
        if let Some(id) = &existing {
            if !local.entry(id)?.regular {
                return Err(FilesError::Type(id.clone()));
            }
            self.confirm(&item.id, files).await?;
        }
        self.check()?;
        let entry = remote_source(&files.remote, &item.id).await?;
        if self.approved_size.is_some() && entry.size != self.approved_size {
            return Err(FilesError::SizeChanged);
        }
        let mut file = files.remote.open(&item.id).await?;
        let temp = local.create_file(parent, &temp_name())?;
        let result: Result<()> = async {
            let writer = tokio::fs::File::from_std(local.open(&temp, true)?);
            self.stream(&mut file, writer, item.size).await?;
            file.close().await?;
            self.check()?;
            local.publish(&temp, parent, &item.name, existing.as_deref())?;
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = local.discard(&temp);
        }
        result
    }
}

struct SourceItem {
    id: String,
    name: String,
    size: Option<u64>,
}

#[tokio::test]
async fn stream_stops_before_writing_past_the_source_size() {
    let transfer = Transfer::for_open(3);
    let mut output = Vec::new();
    for data in [b"too long".as_slice(), b"xx"] {
        let result = transfer.stream(data, &mut output, Some(3)).await;
        assert!(matches!(result, Err(FilesError::SizeChanged)));
        assert!(output.len() <= 3);
        output.clear();
    }
}

fn regular_source(id: &str, entry: Entry) -> Result<Entry> {
    if !entry.regular || entry.directory {
        return Err(FilesError::SourceType(id.into()));
    }
    Ok(entry)
}

pub(super) async fn remote_source(remote: &SftpSession, id: &str) -> Result<Entry> {
    let attrs = remote.symlink_metadata(id).await?;
    regular_source(
        id,
        Entry::remote(id.rsplit('/').next().unwrap_or("").into(), &attrs),
    )
}

async fn publish_remote(
    remote: &SftpSession,
    temp: &str,
    parent: &str,
    path: &str,
    overwrite: bool,
) -> Result<()> {
    if !overwrite {
        return Ok(remote.rename(temp, path).await?);
    }
    if remote.posix_rename(temp, path).await? {
        return Ok(());
    }
    // Baseline SFTP v3 has no atomic replacement. Retain the old file until the
    // replacement has been acknowledged and report its backup path on a lost reply.
    let backup = child_path(parent, &temp_name())?;
    remote.rename(path, &backup).await?;
    if let Err(e) = remote.rename(temp, path).await {
        remote
            .rename(&backup, path)
            .await
            .map_err(|restore| io::Error::other(format!("{e}; restore {backup}: {restore}")))?;
        return Err(e.into());
    }
    Ok(remote.remove_file(&backup).await?)
}
fn temp_name() -> String {
    format!(".dgl-{:032x}.part", rand::random::<u128>())
}
