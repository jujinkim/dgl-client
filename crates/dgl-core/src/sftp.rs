//! Each browser owns an authenticated SSH connection, independent of terminal lifetime.
use crate::{
    command,
    model::{Credential, HostProfile},
    ssh,
};
use russh_sftp::{client::SftpSession, protocol::FileAttributes};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod preview;
pub use preview::{PreviewData, PreviewFile};
mod transfer;
pub use transfer::*;
#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("{0}")]
    Connection(#[from] crate::Error),
    #[error("{0}")]
    Remote(#[from] russh_sftp::client::error::Error),
    #[error("{0}")]
    Local(#[from] std::io::Error),
    #[error("Invalid file name: {0}")]
    Name(String),
    #[error("Unsupported file type: {0}")]
    Type(String),
    #[error("Only regular files can be transferred. Unsupported source: {0}")]
    SourceType(String),
    #[error("{}", crate::i18n::t("files.source_changed"))]
    SizeChanged,
    #[error("{}", crate::i18n::t("files.edit_conflict"))]
    EditConflict,
    #[error("{}", crate::i18n::t("editor.unsupported"))]
    UnsupportedText,
    #[error("{}", crate::i18n::t("preview.limit"))]
    PreviewLimit,
    #[error("{0}")]
    PromiseBatch(String),
    #[error("Cancelled")]
    Cancelled,
    #[error("Already exists: {0}")]
    Exists(String),
}
pub type Result<T> = std::result::Result<T, FilesError>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub regular: bool,
    pub size: Option<u64>,
    /// Last modification as Unix seconds, when the server or provider reports it.
    #[serde(default)]
    pub modified: Option<u64>,
}
impl Entry {
    fn remote(name: String, attrs: &FileAttributes) -> Self {
        let kind = attrs.file_type();
        Self {
            name,
            directory: kind.is_dir(),
            regular: kind.is_file(),
            size: attrs.size,
            modified: attrs.mtime.map(u64::from),
        }
    }
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    pub fallback: Option<String>,
}

pub struct Files {
    ssh: ssh::Ssh,
    remote: SftpSession,
}

pub fn child_path(parent: &str, name: &str) -> Result<String> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\0']) {
        return Err(FilesError::Name(name.into()));
    }
    Ok(format!("{}/{name}", parent.trim_end_matches('/')))
}

impl Files {
    pub async fn connect(
        host: &HostProfile,
        credential: &Credential,
        trusted: Option<String>,
        observed: Arc<Mutex<Option<String>>>,
    ) -> Result<Self> {
        let ssh = ssh::connect(host, credential, trusted, observed).await?;
        let remote = tokio::time::timeout(Duration::from_secs(15), async {
            let channel = ssh
                .handle
                .channel_open_session()
                .await
                .map_err(|_| crate::Error::Network)?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(|_| crate::Error::Network)?;
            Ok::<_, FilesError>(SftpSession::new(channel.into_stream()).await?)
        })
        .await
        .map_err(|_| crate::Error::Network)??;
        Ok(Self { ssh, remote })
    }

    pub async fn list(&self, path: &str) -> Result<Listing> {
        list(&self.remote, path).await
    }

    pub async fn initial(&mut self, session: Option<&str>, pane: Option<&str>) -> Result<Listing> {
        let Some(session) = session else {
            return self.list(".").await;
        };
        let path = self.pane_directory(session, pane).await;
        initial_listing(&self.remote, path).await
    }

    async fn pane_directory(&mut self, session: &str, pane: Option<&str>) -> crate::Result<String> {
        let target = command::target(session, '$')?;
        let lookup = if let Some(pane) = pane {
            command::target(pane, '%')?;
            // Restrict the pane lookup to this session, including linked windows.
            format!(
                "list-panes -s -t {target} -f '#{{==:#{{pane_id}},{pane}}}' -F '#{{pane_current_path}}'"
            )
        } else {
            format!("display-message -p -t {target} '#{{pane_current_path}}'")
        };
        if !self.ssh.discover().await? {
            return Err(crate::Error::MissingSession);
        }
        if self.ssh.windows_host {
            let id = match pane {
                Some(pane) => preview::psmux_target(pane, Some(session))?,
                None => session.to_owned(),
            };
            let args = [
                "display-message".into(),
                "-p".into(),
                "-t".into(),
                id,
                "#{pane_current_path}".into(),
            ];
            let wire = ssh::windows_process(
                self.ssh
                    .tmux
                    .as_deref()
                    .ok_or(crate::Error::MissingSession)?,
                &args,
                None,
            )?;
            let (code, bytes) = self.ssh.execute(&wire).await?;
            let cwd = std::str::from_utf8(&bytes)
                .map_err(|_| crate::Error::Protocol)?
                .trim_end_matches(['\r', '\n']);
            if code != 0 || !preview::drive(cwd) || cwd.chars().any(char::is_control) {
                return Err(crate::Error::MissingSession);
            }
            return Ok(format!("/{}", cwd.replace('\\', "/")));
        }
        let tmux = command::quote(
            self.ssh
                .tmux
                .as_deref()
                .ok_or(crate::Error::MissingSession)?,
        )?;
        let (code, path) = self.ssh.execute(&format!("{tmux} {lookup}")).await?;
        let path = path.strip_suffix(b"\n").unwrap_or(&path);
        let path = std::str::from_utf8(path).map_err(|_| crate::Error::Protocol)?;
        if code != 0 || !path.starts_with('/') {
            return Err(crate::Error::MissingSession);
        }
        Ok(path.to_owned())
    }

    pub async fn copy(
        &self,
        local: &dyn LocalTree,
        request: &CopyRequest,
        job: &Transfer,
    ) -> Result<()> {
        job.copy(self, local, request).await
    }
    pub fn disconnected(&self) -> bool {
        self.ssh.handle.is_closed()
    }
}

/// Removes a file, link or folder. Folders are emptied depth-first without
/// following symbolic links, then removed from the deepest level upward.
async fn remove_tree(remote: &SftpSession, path: &str) -> Result<()> {
    if !remote.symlink_metadata(path).await?.file_type().is_dir() {
        return Ok(remote.remove_file(path).await?);
    }
    let mut pending = vec![path.to_owned()];
    let mut folders = Vec::new();
    while let Some(folder) = pending.pop() {
        for item in remote.read_dir(folder.as_str()).await? {
            let name = item
                .file_name()
                .into_string()
                .map_err(|p| FilesError::Name(p.to_string()))?;
            let child = child_path(&folder, &name)?;
            if item.file_type().is_dir() {
                pending.push(child);
            } else {
                remote.remove_file(child).await?;
            }
        }
        folders.push(folder);
    }
    // Every folder is listed after its parent, so the reverse order is child first.
    for folder in folders.iter().rev() {
        remote.remove_dir(folder.as_str()).await?;
    }
    Ok(())
}

/// Fails when anything, a dangling link included, already has this path.
async fn vacant(remote: &SftpSession, path: &str) -> Result<()> {
    match remote.symlink_metadata(path).await {
        Ok(_) => Err(FilesError::Exists(path.into())),
        Err(russh_sftp::client::error::Error::Status(status))
            if status.status_code == russh_sftp::protocol::StatusCode::NoSuchFile =>
        {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn parent_of(path: &str) -> &str {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((parent, _)) => parent,
    }
}

/// Only absolute paths below the root can be removed.
fn removable(path: &str) -> Result<()> {
    let trimmed = path.trim_end_matches('/');
    if !path.starts_with('/')
        || trimmed.is_empty()
        || trimmed
            .split('/')
            .skip(1)
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(FilesError::Name(path.into()));
    }
    Ok(())
}

async fn initial_listing(remote: &SftpSession, path: crate::Result<String>) -> Result<Listing> {
    let failed = match path {
        Ok(path) => match list(remote, &path).await {
            Ok(listing) => return Ok(listing),
            Err(e) => format!("{path} ({e})"),
        },
        Err(e) => e.to_string(),
    };
    let mut listing = list(remote, ".").await?;
    listing.fallback = Some(failed);
    Ok(listing)
}

async fn list(remote: &SftpSession, path: &str) -> Result<Listing> {
    let path = remote
        .canonicalize(path)
        .await?
        .into_string()
        .map_err(|p| FilesError::Name(p.to_string()))?;
    if !path.starts_with('/') {
        return Err(FilesError::Name(path));
    }
    let mut entries = Vec::new();
    for item in remote.read_dir(&path).await? {
        let name = item
            .file_name()
            .into_string()
            .map_err(|p| FilesError::Name(p.to_string()))?;
        child_path(&path, &name)?;
        entries.push(Entry::remote(name, &item.metadata()));
    }
    entries.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
    Ok(Listing {
        path,
        entries,
        fallback: None,
    })
}

/// Connection parameters are captured when the user opens the file tab. An explicit
/// browse or retry can reconnect, but a failed transfer never replays itself.
pub struct Browser {
    host: HostProfile,
    credential: Credential,
    trusted: Option<String>,
    observed: Arc<Mutex<Option<String>>>,
    session: Option<String>,
    pane: Option<String>,
    connection: tokio::sync::Mutex<Option<Arc<Files>>>,
    /// Transfer slots; queued requests take them in the order they were started.
    queue: Arc<Queue>,
}

/// Requests of one browser that may stream at the same time; the rest wait in the queue.
pub const ACTIVE_TRANSFERS: usize = 2;

/// Native file promises assign a destination to each item separately. All items
/// from one drag must pass the same preflight before any promise can write.
pub struct DownloadBatch {
    sources: Vec<String>,
    preflight: tokio::sync::OnceCell<std::result::Result<(), String>>,
}
impl DownloadBatch {
    pub fn new(sources: Vec<String>) -> Self {
        Self {
            sources,
            preflight: Default::default(),
        }
    }

    pub fn retry(&self) -> Self {
        Self::new(self.sources.clone())
    }
}

enum Start {
    Queued,
    Open(u64),
    Immediate,
    Promise(Arc<DownloadBatch>),
}

impl Browser {
    pub fn new(
        host: HostProfile,
        credential: Credential,
        trusted: Option<String>,
        session: Option<String>,
        pane: Option<String>,
    ) -> Self {
        Self {
            host,
            credential,
            trusted,
            observed: Default::default(),
            session,
            pane,
            connection: Default::default(),
            queue: Queue::new(ACTIVE_TRANSFERS),
        }
    }
    pub fn observed(&self) -> Option<String> {
        self.observed.lock().unwrap().clone()
    }
    async fn connect(&self) -> Result<Files> {
        Files::connect(
            &self.host,
            &self.credential,
            self.trusted.clone(),
            self.observed.clone(),
        )
        .await
    }
    async fn connection(&self) -> Result<Arc<Files>> {
        let mut slot = self.connection.lock().await;
        if slot.as_ref().is_none_or(|files| files.disconnected()) {
            *slot = Some(Arc::new(self.connect().await?));
        }
        Ok(slot.as_ref().unwrap().clone())
    }
    async fn forget_connection(&self, files: &Arc<Files>) {
        let mut slot = self.connection.lock().await;
        if slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, files))
        {
            *slot = None;
        }
    }
    pub async fn browse(&self, path: Option<&str>) -> Result<Listing> {
        if let Some(path) = path {
            let files = self.connection().await?;
            let result = files.list(path).await;
            if matches!(&result, Err(FilesError::Remote(error))
                if !matches!(error, russh_sftp::client::error::Error::Status(_)))
            {
                self.forget_connection(&files).await;
            }
            return result;
        }
        let mut slot = self.connection.lock().await;
        let mut files = self.connect().await?;
        let listing = files
            .initial(self.session.as_deref(), self.pane.as_deref())
            .await?;
        *slot = Some(Arc::new(files));
        Ok(listing)
    }
    /// Removes remote entries in order and stops at the first failure. Entries
    /// removed before the failure stay removed; the caller refreshes the listing.
    pub async fn remove(&self, paths: &[String]) -> Result<()> {
        for path in paths {
            removable(path)?;
        }
        self.with_connection(async |files| {
            for path in paths {
                remove_tree(&files.remote, path).await?;
            }
            Ok(())
        })
        .await
    }
    /// Creates the folder `name` inside `parent` and returns its path.
    pub async fn create_folder(&self, parent: &str, name: &str) -> Result<String> {
        if parent != "/" {
            removable(parent)?;
        }
        let path = child_path(parent, name)?;
        self.with_connection(async |files| {
            vacant(&files.remote, &path).await?;
            Ok(files.remote.create_dir(path.as_str()).await?)
        })
        .await?;
        Ok(path)
    }
    /// Renames an entry within its folder and returns the new path. An existing
    /// entry with the new name is never replaced.
    pub async fn rename(&self, path: &str, name: &str) -> Result<String> {
        removable(path)?;
        let target = child_path(parent_of(path), name)?;
        if target != path {
            self.with_connection(async |files| {
                vacant(&files.remote, &target).await?;
                Ok(files.remote.rename(path, target.as_str()).await?)
            })
            .await?;
        }
        Ok(target)
    }
    /// Runs one remote operation; a broken connection is dropped so the next one reconnects.
    async fn with_connection<T>(&self, op: impl AsyncFnOnce(&Files) -> Result<T>) -> Result<T> {
        let files = self.connection().await?;
        let result = op(&files).await;
        if matches!(&result, Err(FilesError::Remote(e))
            if !matches!(e, russh_sftp::client::error::Error::Status(_)))
        {
            self.forget_connection(&files).await;
        }
        result
    }
    /// Queues a request; it starts once one of the [`ACTIVE_TRANSFERS`] slots is free.
    pub fn start(
        self: &Arc<Self>,
        local: Arc<dyn LocalTree>,
        request: CopyRequest,
    ) -> Arc<Transfer> {
        self.start_job(local, request, Start::Queued)
    }
    /// Queue a single local download for opening. The listing may be stale by
    /// the time the user confirms it or the transfer reaches the front of the queue.
    pub fn start_open(self: &Arc<Self>, request: CopyRequest, approved_size: u64) -> Arc<Transfer> {
        self.start_job(Arc::new(LocalPaths), request, Start::Open(approved_size))
    }
    /// Starts a request at once, outside the queue. Drags use this because the
    /// file manager waits for the files while the user holds the pointer.
    pub fn start_now(
        self: &Arc<Self>,
        local: Arc<dyn LocalTree>,
        request: CopyRequest,
    ) -> Arc<Transfer> {
        self.start_job(local, request, Start::Immediate)
    }
    /// A Finder file promise; it starts at once like [`Browser::start_now`].
    pub fn start_file_promise(
        self: &Arc<Self>,
        local: Arc<dyn LocalTree>,
        request: CopyRequest,
        batch: Arc<DownloadBatch>,
    ) -> Arc<Transfer> {
        self.start_job(local, request, Start::Promise(batch))
    }
    fn start_job(
        self: &Arc<Self>,
        local: Arc<dyn LocalTree>,
        request: CopyRequest,
        start: Start,
    ) -> Arc<Transfer> {
        let job = Arc::new(match start {
            Start::Open(size) => Transfer::for_open(size),
            _ => Transfer::default(),
        });
        // The line is joined here, in call order, and the first poll already shows the wait.
        let turn = matches!(start, Start::Queued | Start::Open(_)).then(|| self.queue.join());
        job.set_queued(matches!(turn, Some(Turn::Wait(_))));
        let worker = job.clone();
        let browser = self.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let result = runtime.block_on(async {
                worker.check()?;
                let _slot = match turn {
                    Some(turn) => Some(worker.wait_turn(turn).await?),
                    None => None,
                };
                let files = browser.connection().await?;
                if let Start::Promise(ref batch) = start {
                    let validated = batch
                        .preflight
                        .get_or_init(|| async {
                            for source in &batch.sources {
                                remote_source(&files.remote, source)
                                    .await
                                    .map_err(|e| e.to_string())?;
                            }
                            Ok(())
                        })
                        .await;
                    if let Err(error) = validated {
                        return Err(FilesError::PromiseBatch(error.clone()));
                    }
                }
                let result = files.copy(local.as_ref(), &request, &worker).await;
                if result.is_ok() && matches!(start, Start::Open(_)) {
                    worker.record_open(&files, &request, &browser.queue)?;
                }
                if matches!(&result, Err(FilesError::Connection(_)))
                    || matches!(&result, Err(FilesError::Remote(e))
                        if !matches!(e, russh_sftp::client::error::Error::Status(_)))
                {
                    browser.forget_connection(&files).await;
                }
                result
            });
            worker.finish(&result);
        });
        job
    }
}
