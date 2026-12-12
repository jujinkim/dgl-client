//! Double-clicking a remote file is a one-time, confirmed local download.
//! Completed copies belong to the desktop so closing a tab or clearing the
//! transfer list cannot remove a document while another application reads it.
use super::*;
use std::path::Path;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Downloads {
    temporary: Vec<tempfile::TempDir>,
    #[cfg(test)]
    opened: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenRequest {
    id: FileId,
    host: String,
    pub(crate) source: String,
    size: u64,
    modified: Option<u64>,
}
impl OpenRequest {
    pub(crate) fn title(&self) -> String {
        tr!(
            "files.open_prompt",
            self.host,
            columns::byte_size(self.size)
        )
    }
}

impl Job {
    pub(super) fn download_path(&self, index: usize) -> Option<PathBuf> {
        if self.request.upload || self.staged {
            return None;
        }
        published_path(Path::new(&self.request.destination), &self.progress, index)
    }
}

pub(super) fn temporary_directory(prefix: &str) -> Result<tempfile::TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().map_err(|e| e.to_string())
}

impl Desktop {
    fn open_request(&self, id: FileId, folder: &str, name: &str) -> Result<OpenRequest, String> {
        let invalid = || t("files.invalid_path").to_owned();
        let tab = self.files.get(&id).ok_or_else(invalid)?;
        if self.shown_files(tab.tab) != Some(id)
            || !self.workspace.visible_tabs().contains(&tab.tab)
            || tab.drop_destination().is_none()
            || !tab.folders.columns().contains(&folder)
        {
            return Err(invalid());
        }
        let entry = tab
            .folders
            .listing_at(folder)
            .and_then(|listing| {
                listing
                    .entries
                    .iter()
                    .find(|e| e.name == name && e.regular && !e.directory)
            })
            .ok_or_else(invalid)?;
        let limit = self.local.preferences.desktop_sftp_open_limit_mb;
        let size = entry
            .size
            .filter(|&size| limit > 0 && size <= u64::from(limit) * 1024 * 1024)
            .ok_or_else(|| tr!("files.open_limit", limit))?;
        Ok(OpenRequest {
            id,
            host: tab.host.alias.clone(),
            source: sftp::child_path(folder, name).map_err(|_| invalid())?,
            size,
            modified: entry.modified,
        })
    }

    pub(super) fn request_file_open(&mut self, id: FileId, folder: &str, name: &str) {
        if self.dialog.is_some() || self.local.preferences.desktop_sftp_open_limit_mb == 0 {
            return;
        }
        match self.open_request(id, folder, name) {
            Ok(request) => self.dialog = Some(Dialog::OpenFile(request)),
            Err(message) => self.snackbar.show_snackbar(message),
        }
    }

    fn still_current(&self, request: &OpenRequest) -> bool {
        let Some((folder, name)) = request.source.rsplit_once('/') else {
            return false;
        };
        let folder = if folder.is_empty() { "/" } else { folder };
        self.open_request(request.id, folder, name).as_ref() == Ok(request)
    }

    pub(super) fn retry_file_open(&mut self, request: OpenRequest) {
        if self.dialog.is_none() && self.still_current(&request) {
            self.dialog = Some(Dialog::OpenFile(request));
        } else {
            self.snackbar.show_snackbar(t("files.source_changed"));
        }
    }

    pub(crate) fn accept_file_open(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::OpenFile(open)) = self.dialog.as_ref() else {
            return;
        };
        let open = open.clone();
        self.dialog = None;
        cx.notify();
        if !self.still_current(&open) {
            self.snackbar.show_snackbar(t("files.source_changed"));
            return;
        }
        let Some(tab) = self.files.get_mut(&open.id) else {
            return;
        };
        let dir = match temporary_directory("dgl-open-") {
            Ok(dir) => dir,
            Err(error) => {
                tab.error = Some(error);
                return;
            }
        };
        let Some(destination) = dir.path().to_str() else {
            tab.error = Some(t("files.invalid_path").into());
            return;
        };
        let request = CopyRequest {
            upload: false,
            sources: vec![open.source.clone()],
            destination: destination.into(),
            name: None,
        };
        let _guard = self.runtime.enter();
        let transfer = tab.browser.start_open(request.clone(), open.size);
        self.downloads.temporary.push(dir);
        tab.jobs.push(Job {
            request,
            transfer,
            progress: Progress::default(),
            staged: false,
            open: Some(open),
            #[cfg(target_os = "macos")]
            promise: None,
        });
        tab.jobs_open = true;
        tab.error = None;
    }

    pub(super) fn open_download(&mut self, path: &Path, folder: bool, cx: &mut Context<Self>) {
        if !path.is_absolute()
            || !path.symlink_metadata().is_ok_and(|meta| {
                if folder {
                    meta.is_dir()
                } else {
                    meta.is_file()
                }
            })
        {
            self.snackbar.show_snackbar(t("files.local_missing"));
            cx.notify();
            return;
        }
        #[cfg(test)]
        self.downloads.opened.push(path.to_owned());
        #[cfg(not(test))]
        cx.open_with_system(path);
    }
}
