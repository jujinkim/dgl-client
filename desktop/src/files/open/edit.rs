use super::*;
use sftp::{EditSnapshot, OpenedFile};
use tokio::sync::oneshot::{self, error::TryRecvError};

const SETTLE: Duration = Duration::from_millis(400);

pub(in crate::files) struct Edit {
    request: OpenRequest,
    dir: tempfile::TempDir,
    path: PathBuf,
    synced: OpenedFile,
    state: State,
}

enum State {
    Watching(oneshot::Receiver<Result<EditSnapshot, String>>),
    Saving(Arc<Transfer>),
}

// Watch the published path, not an open handle. Editors frequently save by
// renaming another file onto it. Do no hashing or copying on the GPUI thread.
#[derive(PartialEq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

async fn stamp(path: &Path) -> Option<Stamp> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(Stamp {
        size: meta.len(),
        modified: meta.modified().ok()?,
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
    })
}

fn watch(runtime: &DesktopRuntime, path: PathBuf, file: OpenedFile) -> State {
    let (mut tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let mut checked = None;
        let result = loop {
            tokio::select! {
                _ = tx.closed() => return,
                _ = tokio::time::sleep(SETTLE) => {}
            }
            let before = stamp(&path).await;
            if before.is_some() && before == checked {
                continue;
            }
            tokio::time::sleep(SETTLE).await;
            if before != stamp(&path).await {
                continue;
            }
            if before.is_none() {
                break Err(t("files.local_missing").to_owned());
            }
            let current = file.clone();
            let snapshot = tokio::task::spawn_blocking(move || current.snapshot()).await;
            if before != stamp(&path).await {
                continue;
            }
            match snapshot {
                Ok(Ok(Some(snapshot))) => break Ok(snapshot),
                Ok(Ok(None)) => checked = before,
                Ok(Err(error)) => break Err(error.to_string()),
                Err(error) => break Err(error.to_string()),
            }
        };
        let _ = tx.send(result);
    });
    State::Watching(rx)
}

impl Job {
    pub(in crate::files) fn begin_edit(&mut self, runtime: &DesktopRuntime) -> Option<Edit> {
        if self.request.upload {
            return None;
        }
        let request = self.open.clone()?;
        let synced = self.transfer.opened_file()?;
        // No actions are exposed until publication. Transfer sole ownership
        // before rendering the row, so callbacks cannot extend its lifetime.
        let dir = Arc::into_inner(self.temporary.take()?)?;
        let path = published_path(dir.path(), &self.progress, 0)?;
        Some(Edit {
            request,
            dir,
            state: watch(runtime, path.clone(), synced.clone()),
            path,
            synced,
        })
    }
}

impl Edit {
    pub(super) fn source(&self) -> &str {
        &self.request.source
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(in crate::files) fn download(&self) -> Download {
        Download::quick_open(self.path.clone())
    }

    fn poll(&mut self, runtime: &DesktopRuntime) -> Result<Option<Job>, String> {
        if !self.synced.connected() {
            return Err(t("files.edit_disconnected").to_owned());
        }
        match &mut self.state {
            State::Watching(rx) => {
                let snapshot = match rx.try_recv() {
                    Ok(snapshot) => snapshot?,
                    Err(TryRecvError::Empty) => return Ok(None),
                    Err(TryRecvError::Closed) => return Err(t("files.local_missing").to_owned()),
                };
                let _guard = runtime.enter();
                let (request, transfer) = snapshot.start();
                self.state = State::Saving(transfer.clone());
                Ok(Some(Job {
                    request,
                    transfer,
                    progress: Progress::default(),
                    temporary: None,
                    open: Some(self.request.clone()),
                    #[cfg(target_os = "macos")]
                    promise: None,
                }))
            }
            State::Saving(transfer) => {
                let progress = transfer.progress();
                if progress.done {
                    if let Some(error) = progress.error {
                        return Err(error);
                    }
                    self.synced = transfer.opened_file().unwrap();
                    // Compare against the uploaded snapshot again. A later save
                    // might have arrived while this one was queued or streaming.
                    self.state = watch(runtime, self.path.clone(), self.synced.clone());
                }
                Ok(None)
            }
        }
    }

    // A final content check also catches saves made just before close, before
    // the first poll, or between the last upload and its UI acknowledgement.
    fn close(&mut self, snackbar: &mut SnackbarState) {
        if let State::Saving(transfer) = &self.state {
            transfer.cancel();
            if let Some(saved) = transfer.opened_file() {
                self.synced = saved;
            }
        }
        if !self.synced.unchanged() && self.path.try_exists().unwrap_or(true) {
            self.dir.disable_cleanup(true);
            snackbar.caution(
                tr!("files.edit_kept", self.path.display()),
                SnackbarDuration::Long,
            );
        }
    }
}

impl FileBrowser {
    fn close_edits(&mut self, snackbar: &mut SnackbarState) {
        for edit in &mut self.edits {
            edit.close(snackbar);
        }
    }

    pub(in crate::files) fn poll_edits(
        &mut self,
        runtime: &DesktopRuntime,
        snackbar: &mut SnackbarState,
    ) -> bool {
        let mut changed = false;
        self.edits.retain_mut(|edit| match edit.poll(runtime) {
            Ok(None) => true,
            Ok(Some(job)) => {
                // Keep one successful save row per document, even for editors
                // that save continuously.
                self.jobs.retain(|old| {
                    !(old.auto_upload()
                        && old.finished()
                        && old.request.sources == job.request.sources)
                });
                self.jobs.push(job);
                changed = true;
                true
            }
            Err(error) => {
                self.error = Some(tr!("files.edit_stopped", edit.source(), error));
                self.jobs_open = true;
                edit.close(snackbar);
                changed = true;
                false
            }
        });
        changed
    }
}

impl Desktop {
    pub(crate) fn close_file_browser(&mut self, id: FileId) {
        if let Some(mut tab) = self.files.remove(&id) {
            tab.close_edits(&mut self.snackbar);
        }
    }

    pub(crate) fn close_file_browsers(&mut self) {
        for (_, mut tab) in self.files.drain() {
            tab.close_edits(&mut self.snackbar);
        }
        self.downloads.temporary.clear();
    }
}
