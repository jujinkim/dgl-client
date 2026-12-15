//! Confirmed double-clicks belong to their SFTP browser. Drag copies opened
//! from the transfer list remain independent of the editing session.
use super::*;
use std::path::Path;
mod edit;
pub(super) use edit::Edit;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Downloads {
    temporary: Vec<Arc<tempfile::TempDir>>,
    #[cfg(test)]
    opened: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenRequest {
    pub(super) id: FileId,
    host: String,
    pub(crate) source: String,
    pub(super) size: u64,
    modified: Option<u64>,
}
impl OpenRequest {
    pub(crate) fn can_edit(&self) -> bool {
        self.size <= sftp::TEXT_LIMIT
    }

    pub(crate) fn title(&self) -> String {
        tr!(
            "files.open_prompt",
            self.host,
            columns::byte_size(self.size)
        )
    }
}

#[derive(Clone)]
pub(super) struct Download {
    path: PathBuf,
    temporary: Option<Arc<tempfile::TempDir>>,
    quick_open: bool,
}

impl Job {
    pub(super) fn download(&self, index: usize) -> Option<Download> {
        let folder = Path::new(&self.request.destination);
        if self.request.upload
            || (self.open.is_some() && !self.finished())
            || self
                .temporary
                .as_ref()
                .is_some_and(|dir| dir.path() != folder)
        {
            return None;
        }
        Some(Download {
            path: published_path(folder, &self.progress, index)?,
            temporary: self.temporary.clone(),
            quick_open: self.open.is_some(),
        })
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
    pub(crate) fn preview_browser(
        &self,
        request: &OpenRequest,
    ) -> Option<(FileId, Arc<Browser>, String)> {
        if !self.still_current(request) {
            return None;
        }
        let tab = self.files.get(&request.id)?;
        Some((request.id, tab.browser.clone(), request.host.clone()))
    }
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

    pub(super) fn still_current(&self, request: &OpenRequest) -> bool {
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
        if let Some(edit) = tab.edits.iter().find(|edit| edit.source() == open.source) {
            let file = edit.download();
            self.open_download(&file, false, cx);
            return;
        }
        if tab.jobs.iter().any(|job| {
            !job.progress.done && job.open.as_ref().is_some_and(|r| r.source == open.source)
        }) {
            tab.jobs_open = true;
            return;
        }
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
        tab.jobs.push(Job {
            request,
            transfer,
            progress: Progress::default(),
            temporary: Some(Arc::new(dir)),
            open: Some(open),
            #[cfg(target_os = "macos")]
            promise: None,
        });
        tab.jobs_open = true;
        tab.error = None;
    }

    pub(super) fn download_actions(
        &self,
        id: String,
        file: Download,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut actions = div().flex().flex_wrap().max_w_full().items_center().gap_1();
        if file.quick_open
            && self
                .files
                .values()
                .any(|tab| tab.edits.iter().any(|edit| edit.path() == file.path))
        {
            actions = actions.child(t("files.auto_upload"));
        } else if file.quick_open || file.temporary.is_some() {
            actions = actions.child(t("files.temporary_copy"));
        }
        for (folder, prefix, label) in [
            (true, "open-download-folder", "files.open_folder"),
            (false, "open-download", "files.open_now"),
        ] {
            let file = file.clone();
            let tooltip = file.target(folder).display().to_string();
            actions = actions.child(
                self.button_base(format!("{prefix}-{id}"), cx, move |s, _, cx| {
                    s.open_download(&file, folder, cx)
                })
                .rounded_sm()
                .text_color(rgb(self.palette.accent))
                .child(t(label))
                .native_tooltip(tooltip),
            );
        }
        actions
    }

    pub(super) fn open_download(&mut self, file: &Download, folder: bool, cx: &mut Context<Self>) {
        let path = file.target(folder);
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
        if let Some(dir) = &file.temporary
            && !self.downloads.temporary.iter().any(|d| Arc::ptr_eq(d, dir))
        {
            self.downloads.temporary.push(dir.clone());
        }
        #[cfg(test)]
        self.downloads.opened.push(path.to_owned());
        #[cfg(not(test))]
        cx.open_with_system(path);
    }
}

impl Download {
    pub(super) fn quick_open(path: PathBuf) -> Self {
        Self {
            path,
            temporary: None,
            quick_open: true,
        }
    }
    fn target(&self, folder: bool) -> &Path {
        if folder {
            self.path.parent().expect("published files have a parent")
        } else {
            &self.path
        }
    }
}
