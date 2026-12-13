//! A confirmed open authorizes saves only to the same file on the same connection.
use super::*;
use crate::sftp::Files;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};
use std::sync::Weak;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Revision {
    size: u64,
    hash: [u8; 32],
}

#[derive(Clone)]
pub struct OpenedFile {
    local: String,
    remote: String,
    connection: Weak<Files>,
    queue: Arc<Queue>,
    synced: Revision,
}

/// A private, anonymous copy keeps later editor writes out of a queued upload.
pub struct EditSnapshot {
    original: OpenedFile,
    input: fs::File,
    revision: Revision,
}

fn read_local(path: &str, mut output: impl Write) -> Result<Revision> {
    let entry = fs::symlink_metadata(path)?;
    if !entry.is_file() {
        return Err(FilesError::SourceType(path.into()));
    }
    let mut input = fs::File::open(path)?;
    let opened = input.metadata()?;
    if !opened.is_file() || !fs::symlink_metadata(path)?.is_file() {
        return Err(FilesError::SourceType(path.into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (entry.dev(), entry.ino()) != (opened.dev(), opened.ino()) {
            return Err(FilesError::SizeChanged);
        }
    }
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut size = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > entry.len() {
            return Err(FilesError::SizeChanged);
        }
        output.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
    }
    if size != entry.len() {
        return Err(FilesError::SizeChanged);
    }
    Ok(Revision {
        size,
        hash: hash.finalize().into(),
    })
}

impl Transfer {
    // Runs on the transfer's blocking thread, before the editor can be launched.
    pub(in crate::sftp) fn record_open(
        &self,
        files: &Arc<Files>,
        request: &CopyRequest,
        queue: &Arc<Queue>,
    ) -> Result<()> {
        let remote = &request.sources[0];
        let name = remote.rsplit('/').next().unwrap();
        let local = local_child(&request.destination, name)?;
        let synced = read_local(&local, io::sink())?;
        self.state.lock().unwrap().opened = Some(OpenedFile {
            local,
            remote: remote.clone(),
            connection: Arc::downgrade(files),
            queue: queue.clone(),
            synced,
        });
        Ok(())
    }
}

impl OpenedFile {
    pub fn connected(&self) -> bool {
        self.connection
            .upgrade()
            .is_some_and(|files| !files.disconnected())
    }

    pub fn unchanged(&self) -> bool {
        read_local(&self.local, io::sink()).is_ok_and(|current| current == self.synced)
    }

    pub fn snapshot(&self) -> Result<Option<EditSnapshot>> {
        let mut input = tempfile::tempfile()?;
        let revision = read_local(&self.local, &mut input)?;
        if revision == self.synced {
            return Ok(None);
        }
        input.rewind()?;
        Ok(Some(EditSnapshot {
            original: self.clone(),
            input,
            revision,
        }))
    }
}

impl Revision {
    pub(super) fn of(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u64,
            hash: Sha256::digest(bytes).into(),
        }
    }

    // Check after streaming the replacement. Timestamps on SFTP v3 have only
    // second precision, so even an equal-size server edit needs a byte check.
    pub(super) async fn check_destination(
        &self,
        remote: &SftpSession,
        path: &str,
        temp: &str,
        transfer: &Transfer,
    ) -> Result<()> {
        let attrs = remote.symlink_metadata(path).await?;
        if !attrs.file_type().is_file() || attrs.size != Some(self.size) {
            return Err(FilesError::EditConflict);
        }
        let mut input = remote.open(path).await?;
        let mut hash = Sha256::new();
        let mut buf = vec![0; 64 * 1024];
        let mut size = 0;
        loop {
            transfer.check()?;
            let n = input.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > self.size {
                return Err(FilesError::EditConflict);
            }
            hash.update(&buf[..n]);
        }
        input.close().await?;
        if size != self.size || <[u8; 32]>::from(hash.finalize()) != self.hash {
            return Err(FilesError::EditConflict);
        }
        if let Some(mode) = attrs.permissions.map(|mode| mode & 0o777)
            && mode != 0o600
        {
            let mut permissions = FileAttributes::empty();
            permissions.permissions = Some(mode);
            remote.set_metadata(temp, permissions).await?;
        }
        let latest = remote.symlink_metadata(path).await?;
        if latest.permissions != attrs.permissions
            || latest.size != attrs.size
            || latest.mtime != attrs.mtime
        {
            return Err(FilesError::EditConflict);
        }
        Ok(())
    }
}

impl EditSnapshot {
    /// Join the normal transfer queue without reconnecting or prompting for
    /// overwrite. Only a successful publication advances the synced revision.
    pub fn start(self) -> (CopyRequest, Arc<Transfer>) {
        let Self {
            mut original,
            input,
            revision,
        } = self;
        let request = CopyRequest {
            upload: true,
            sources: vec![original.local.clone()],
            destination: parent_of(&original.remote).to_owned(),
            name: None,
        };
        let turn = original.queue.join();
        let transfer = Arc::new(Transfer::default());
        let name = original.remote.rsplit('/').next().unwrap().to_owned();
        let size = Some(revision.size);
        transfer.state.lock().unwrap().progress = Progress {
            item: name.clone(),
            files: vec![ItemProgress {
                name: name.clone(),
                size,
                bytes: 0,
            }],
            size,
            queued: matches!(turn, Turn::Wait(_)),
            ..Default::default()
        };
        let worker = transfer.clone();
        tokio::spawn(async move {
            let result = async {
                let _slot = worker.wait_turn(turn).await?;
                worker.check()?;
                let files = original
                    .connection
                    .upgrade()
                    .filter(|f| !f.disconnected())
                    .ok_or(crate::Error::Network)?;
                worker
                    .write_remote(
                        &files.remote,
                        &original.remote,
                        tokio::fs::File::from_std(input),
                        size,
                        true,
                        Some(&original.synced),
                    )
                    .await?;
                original.synced = revision;
                let mut state = worker.state.lock().unwrap();
                state.progress.completed = 1;
                state.progress.copied.push(name);
                state.opened = Some(original);
                Ok(())
            }
            .await;
            worker.finish(&result);
        });
        (request, transfer)
    }
}
