use super::*;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod linux;
#[cfg(any(windows, test))]
#[path = "receiver.rs"]
mod receiver;
#[cfg(windows)]
#[path = "windows.rs"]
mod windows;

struct Stage {
    sources: Vec<String>,
    dir: Arc<tempfile::TempDir>,
    transfer: Arc<Transfer>,
    start_when_ready: bool,
}
impl Stage {
    fn paths(&self, p: &Progress) -> Option<Vec<PathBuf>> {
        if !p.done
            || p.error.is_some()
            || p.copied.is_empty()
            || p.copied.len() != self.sources.len()
        {
            return None;
        }
        (0..p.copied.len())
            .map(|i| published_path(self.dir.path(), p, i))
            .collect()
    }
}
#[derive(Default)]
pub(in crate::files) struct Outgoing {
    stage: Option<Stage>,
    // Some file managers continue reading after acknowledging the native drop.
    delivered: Option<Arc<tempfile::TempDir>>,
}
impl Outgoing {
    #[cfg(not(target_os = "macos"))]
    pub(in crate::files) fn poll(&mut self, _: &mut Vec<Job>) -> bool {
        false
    }
    #[cfg(not(target_os = "macos"))]
    pub(in crate::files) fn begin(
        &mut self,
        sources: Vec<String>,
        browser: Arc<Browser>,
        runtime: Arc<tokio::runtime::Runtime>,
        jobs: &mut Vec<Job>,
        _window: &mut Window,
    ) -> Result<(), String> {
        if let Some(stage) = &mut self.stage {
            let progress = stage.transfer.progress();
            if !progress.done {
                stage.start_when_ready = stage.sources == sources;
                return if stage.start_when_ready {
                    Ok(())
                } else {
                    Err(t("files.drag_busy").into())
                };
            }
            if stage.sources == sources && progress.error.is_none() {
                stage.start_when_ready = true;
                return Ok(());
            }
        }
        let dir = Arc::new(open::temporary_directory("dgl-file-drag-")?);
        let _runtime = runtime.enter();
        let request = CopyRequest {
            sources: sources.clone(),
            destination: dir.path().to_str().ok_or(t("files.invalid_path"))?.into(),
            upload: false,
            name: None,
        };
        // The file manager waits while the user holds the pointer, so drags skip the queue.
        let transfer = browser.start_now(Arc::new(LocalPaths), request.clone());
        jobs.push(Job {
            request,
            transfer: transfer.clone(),
            progress: Default::default(),
            staged: true,
            open: None,
        });
        self.stage = Some(Stage {
            sources,
            dir,
            transfer,
            start_when_ready: true,
        });
        Ok(())
    }
    pub(in crate::files) fn release(&mut self) {
        if let Some(stage) = &mut self.stage {
            stage.start_when_ready = false;
        }
    }
    pub(in crate::files) fn released(&self, transfer: &Arc<Transfer>) -> bool {
        self.stage
            .as_ref()
            .is_some_and(|stage| Arc::ptr_eq(&stage.transfer, transfer) && !stage.start_when_ready)
    }
    pub(in crate::files) fn retry(&mut self, previous: &Arc<Transfer>, next: Arc<Transfer>) {
        if let Some(stage) = &mut self.stage
            && Arc::ptr_eq(&stage.transfer, previous)
        {
            stage.transfer = next;
            stage.start_when_ready = false;
        }
    }
    #[cfg(any(windows, test))]
    fn owns(&self, dir: &Arc<tempfile::TempDir>) -> bool {
        self.stage
            .as_ref()
            .is_some_and(|stage| Arc::ptr_eq(&stage.dir, dir))
    }
    fn complete(&mut self, result: Result<bool, String>, error: &mut Option<String>) {
        *error = match result {
            Ok(true) => {
                self.delivered = self.stage.take().map(|stage| stage.dir);
                None
            }
            Ok(false) => Some(t("files.drag_ready").into()),
            Err(e) => Some(e),
        };
    }
    fn ready(&mut self) -> Option<(Vec<PathBuf>, Arc<tempfile::TempDir>)> {
        let stage = self.stage.as_mut()?;
        if !stage.start_when_ready {
            return None;
        }
        let p = stage.transfer.progress();
        if !p.done {
            return None;
        }
        stage.start_when_ready = false;
        Some((stage.paths(&p)?, stage.dir.clone()))
    }
}

#[cfg(not(target_os = "macos"))]
impl Desktop {
    pub(crate) fn drive_file_drag(&mut self, w: &mut Window, _cx: &mut Context<Self>) {
        // Browsers shown in place of their tab's terminal; only these take part in drags.
        let shown: Vec<_> = self
            .workspace
            .visible_tabs()
            .into_iter()
            .filter_map(|tab| self.shown_files(tab))
            .collect();
        #[cfg(windows)]
        {
            let regions = shown
                .iter()
                .filter_map(|id| {
                    let tab = self.files.get(id)?;
                    self.dialog.is_none().then_some(())?;
                    Some(receiver::Region {
                        id: *id,
                        folder: tab.drop_destination()?.to_owned(),
                        bounds: tab.bounds.clone(),
                    })
                })
                .collect();
            if let Err(error) = self.windows_file_drag.update(w, regions) {
                self.snackbar.show_snackbar(error);
            }
            for (id, folder, paths) in self.windows_file_drag.take_drops() {
                if self.dialog.is_none()
                    && shown.contains(&id)
                    && let Some(tab) = self.files.get_mut(&id)
                    && tab.drop_destination() == Some(folder.as_str())
                {
                    tab.upload_paths(&paths, &self.runtime);
                }
            }
        }
        #[cfg(target_os = "linux")]
        for event in self.linux_file_drag.events(w, !shown.is_empty()) {
            match event {
                linux::DragEvent::Drop(x, y, paths, completion) => {
                    let dialog = self.dialog.is_some();
                    let tab = self
                        .files
                        .iter_mut()
                        .filter(|(id, _)| shown.contains(id))
                        .map(|(_, tab)| tab)
                        .find(|tab| !dialog && tab.bounds.get().contains(&point(px(x), px(y))));
                    let accepted = tab.is_some_and(|tab| tab.upload_paths(&paths, &self.runtime));
                    if let Some(id) = completion {
                        self.linux_file_drag.complete(id, accepted);
                    }
                }
                linux::DragEvent::Error(message) => self.snackbar.show_snackbar(message),
            }
        }
        for (&id, tab) in &mut self.files {
            if !shown.contains(&id) || self.dialog.is_some() {
                tab.outgoing.release();
                continue;
            }
            if let Some((paths, dir)) = tab.outgoing.ready() {
                #[cfg(target_os = "linux")]
                tab.outgoing
                    .complete(self.linux_file_drag.start(w, paths, dir), &mut tab.error);
                #[cfg(windows)]
                self.windows_file_drag.start(id, paths, dir, _cx);
            }
        }
    }
}
#[cfg(target_os = "linux")]
pub(crate) use linux::LinuxDrag;
#[cfg(windows)]
pub(crate) use windows::WindowsDrag;

#[cfg(test)]
mod tests {
    use super::{Arc, Outgoing, Progress, Stage, Transfer};

    #[test]
    fn drag_requires_all_publications_and_cancel_keeps_the_stage_for_a_second_gesture() {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let transfer = Arc::new(Transfer::default());
        let stage = Stage {
            sources: vec!["/work/a".into(), "/work/b".into()],
            dir: dir.clone(),
            transfer: transfer.clone(),
            start_when_ready: true,
        };
        let mut p = Progress {
            done: true,
            completed: 1,
            copied: vec!["a".into()],
            ..Default::default()
        };
        assert!(stage.paths(&p).is_none());
        p.completed = 2;
        p.copied.push("b".into());
        assert_eq!(
            stage.paths(&p).unwrap(),
            [dir.path().join("a"), dir.path().join("b")]
        );
        p.error = Some("Cancelled".into());
        assert!(stage.paths(&p).is_none());

        let mut drag = Outgoing {
            stage: Some(stage),
            ..Default::default()
        };
        assert!(drag.ready().is_none());
        drag.release();
        assert!(drag.released(&transfer));
        transfer.finish(&Ok(()));
        assert!(drag.ready().is_none());
        let retry = Arc::new(Transfer::default());
        drag.retry(&transfer, retry.clone());
        assert!(drag.released(&retry) && !drag.released(&transfer));
        let mut error = None;
        drag.complete(Ok(false), &mut error);
        assert!(drag.owns(&dir) && error.is_some());
        drag.complete(Ok(true), &mut error);
        assert!(!drag.owns(&dir) && error.is_none());
        assert!(Arc::ptr_eq(drag.delivered.as_ref().unwrap(), &dir));
    }
}
