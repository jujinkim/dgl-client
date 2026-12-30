use super::*;
use crate::workspace::{FileId, TabId};
use dgl_core::sftp::{self, Browser, CopyRequest, Listing, LocalPaths, Progress, Transfer};

mod columns;
mod drag;
mod editor;
pub(crate) use editor::EditorClose;
mod open;
#[cfg(debug_assertions)]
mod sample;
use columns::{BrowseAttempt, Folders, ParentColumn};
#[cfg(target_os = "linux")]
pub(crate) use drag::LinuxDrag;
#[cfg(windows)]
pub(crate) use drag::WindowsDrag;
pub(super) use open::{Downloads, OpenRequest};

/// A remote change that asks for a name first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FileChange {
    NewFolder,
    Rename,
}

pub(super) struct FileBrowser {
    /// The workspace tab of this browser. It holds no terminal.
    pub(super) tab: TabId,
    host: HostProfile,
    session: Option<String>,
    pane: Option<String>,
    /// The session's name when the browser was opened from one.
    name: Option<String>,
    pub(super) browser: Arc<Browser>,
    pub(super) focus: FocusHandle,
    folders: Folders,
    error: Option<String>,
    jobs: Vec<Job>,
    edits: Vec<open::Edit>,
    editor: Option<editor::Editor>,
    jobs_open: bool,
    jobs_scroll: ScrollHandle,
    /// The locale key of a running remote change; buttons that change files wait for it.
    busy: Option<&'static str>,
    outgoing: drag::Outgoing,
    pressed: Option<(String, String, Point<Pixels>)>,
    dragged: bool,
    #[cfg(any(target_os = "linux", windows))]
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
}
struct Job {
    request: CopyRequest,
    transfer: Arc<Transfer>,
    progress: Progress,
    /// Staging directory for a drag or a quick open awaiting publication.
    /// A file manager may copy a drag elsewhere without reporting the final path.
    temporary: Option<Arc<tempfile::TempDir>>,
    /// Confirmed quick open, or a subsequent save of that same document.
    open: Option<OpenRequest>,
    #[cfg(target_os = "macos")]
    promise: Option<Arc<sftp::DownloadBatch>>,
}
/// Use only the final name reported by a successful local publication. A file
/// manager may have assigned a different name from the remote source.
fn published_path(folder: &std::path::Path, progress: &Progress, index: usize) -> Option<PathBuf> {
    let name = progress.copied.get(index)?;
    (folder.is_absolute()
        && progress.finished(index)
        && std::path::Path::new(name).file_name()?.to_str()? == name)
        .then(|| folder.join(name))
}
impl Job {
    /// Native file-URL drags need a local copy immediately. Keep that directory
    /// with the job even after the next drag replaces the file manager's source.
    fn start(
        browser: &Arc<Browser>,
        request: CopyRequest,
        stage: Option<Arc<tempfile::TempDir>>,
    ) -> Self {
        let transfer = if stage.is_some() {
            browser.start_now(Arc::new(LocalPaths), request.clone())
        } else {
            browser.start(Arc::new(LocalPaths), request.clone())
        };
        Self {
            request,
            transfer,
            progress: Progress::default(),
            temporary: stage,
            open: None,
            #[cfg(target_os = "macos")]
            promise: None,
        }
    }
    #[cfg(target_os = "macos")]
    fn start_promise(
        browser: &Arc<Browser>,
        request: CopyRequest,
        batch: Arc<sftp::DownloadBatch>,
    ) -> Self {
        let transfer =
            browser.start_file_promise(Arc::new(LocalPaths), request.clone(), batch.clone());
        Self {
            request,
            transfer,
            progress: Progress::default(),
            temporary: None,
            open: None,
            promise: Some(batch),
        }
    }
    /// Completed without an error; failed and cancelled jobs stay for a retry.
    fn finished(&self) -> bool {
        self.progress.done && self.progress.error.is_none()
    }
    fn auto_upload(&self) -> bool {
        self.request.upload && self.open.is_some()
    }
    /// Temporary folders are not permanent save locations.
    fn location(&self) -> Option<String> {
        (self.temporary.is_none() && (self.open.is_none() || self.request.upload)).then(|| {
            if self.request.upload {
                tr!("files.uploaded_to", self.request.destination)
            } else {
                tr!("files.saved_to", self.request.destination)
            }
        })
    }
}
/// One-based place of a waiting job; jobs join the queue in the order they were started.
fn queue_position(jobs: &[Job], index: usize) -> usize {
    jobs[..=index].iter().filter(|j| j.progress.queued).count()
}
/// A percent label, or the streamed byte count while the size is unknown.
fn percent_label(percent: Option<u8>, bytes: u64) -> String {
    percent.map_or_else(|| format!("{bytes} B"), |p| format!("{p}%"))
}
impl Drop for Job {
    fn drop(&mut self) {
        self.transfer.cancel();
    }
}
impl FileBrowser {
    /// The host and, when it was opened from one, the session this browser belongs to.
    pub(super) fn source(&self) -> (&HostProfile, Option<&str>) {
        (&self.host, self.session.as_deref())
    }
    pub(super) fn rename_host(&mut self, alias: &str) {
        self.host.alias = alias.into();
    }
    /// The open folder's own name, for the tab; empty until the first listing arrives.
    pub(super) fn folder_name(&self) -> &str {
        let path = self.path();
        path.trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(path)
    }
    pub(super) fn path(&self) -> &str {
        &self.folders.listing.path
    }
    pub(super) fn title(&self) -> String {
        ["SFTP", &self.host.alias]
            .into_iter()
            .chain(self.name.as_deref().or(self.session.as_deref()))
            .collect::<Vec<_>>()
            .join(" · ")
    }
    fn drop_destination(&self) -> Option<&str> {
        let path = self.folders.listing.path.as_str();
        (!path.is_empty() && self.folders.attempt.is_none() && self.busy.is_none()).then_some(path)
    }
    fn upload_paths(&mut self, paths: &[PathBuf], runtime: &DesktopRuntime) -> bool {
        if self.drop_destination().is_none() || paths.is_empty() {
            return false;
        }
        let sources: Option<Vec<_>> = paths
            .iter()
            .map(|p| p.to_str().map(str::to_owned))
            .collect();
        if let Some(sources) = sources {
            self.error = None;
            self.start(
                CopyRequest {
                    upload: true,
                    sources,
                    destination: self.folders.listing.path.clone(),
                    name: None,
                },
                runtime,
            );
            true
        } else {
            self.error = Some(t("files.invalid_path").into());
            false
        }
    }
    /// Drops completed jobs from the transfer list.
    fn clear_finished(&mut self) {
        self.jobs.retain(|job| !job.finished());
    }
    fn start(&mut self, request: CopyRequest, runtime: &DesktopRuntime) -> usize {
        self.start_job(request, runtime, None)
    }
    fn start_job(
        &mut self,
        request: CopyRequest,
        runtime: &DesktopRuntime,
        stage: Option<Arc<tempfile::TempDir>>,
    ) -> usize {
        let _guard = runtime.enter();
        self.jobs.push(Job::start(&self.browser, request, stage));
        self.jobs_open = true;
        self.jobs.len() - 1
    }
}
impl Desktop {
    pub(super) fn file_open_button(
        &self,
        host: HostProfile,
        session: Option<String>,
        pane: Option<String>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.sidebar_menu_button(
            format!("open-files-{}-{:?}", host.id, session),
            "sFTP",
            cx,
            move |s, _, cx| {
                s.open_files(
                    host.clone(),
                    session.clone(),
                    pane.clone(),
                    name.clone(),
                    cx,
                );
            },
        )
    }
    /// Opens the SFTP tab of a session or host, or returns to the one already open.
    pub(super) fn open_files(
        &mut self,
        host: HostProfile,
        session: Option<String>,
        pane: Option<String>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let open = self
            .files
            .values()
            .find(|b| b.source().0.id == host.id && b.session == session)
            .map(|b| b.tab);
        if let Some(tab) = open {
            self.activate_tab(tab);
        } else if let Some(credentials) = self.credentials(&host, cx) {
            // It opens beside the terminal it belongs to, which stays as it was.
            let beside = session
                .as_deref()
                .and_then(|session| self.session_tab(&host.id, session));
            let id = self.create_file_browser(beside, host, session, pane, name, credentials, cx);
            self.browse_files(id, None, cx);
        } else {
            return;
        }
        self.reveal_selected_tab();
        self.focus_active_tab(cx);
        cx.notify();
    }
    /// Opens the SFTP tab of a terminal tab's session, starting at its current pane.
    pub(super) fn open_tab_files(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab) else {
            return;
        };
        let state = tab.connection.state();
        let pane = state.pane.clone().filter(|_| state.session == tab.session);
        self.open_files(
            tab.host.clone(),
            tab.session.clone(),
            pane,
            tab.session_name.clone(),
            cx,
        );
    }
    pub(super) fn tab_files(&self, tab: TabId) -> Option<FileId> {
        self.files
            .iter()
            .find(|(_, b)| b.tab == tab)
            .map(|(&id, _)| id)
    }
    /// The browser of the active tab.
    pub(super) fn active_files(&self) -> Option<FileId> {
        self.tab_files(self.workspace.selected()?)
    }
    /// Visible tabs with a terminal; only these take the tmux window size.
    pub(super) fn terminal_tabs(&self) -> Vec<TabId> {
        let mut tabs = self.workspace.visible_tabs();
        tabs.retain(|&tab| self.tab_files(tab).is_none());
        tabs
    }
    /// Transfers still running or waiting in a browser.
    pub(super) fn running_transfers(&self, id: FileId) -> usize {
        self.files
            .get(&id)
            .map_or(0, |b| b.jobs.iter().filter(|j| !j.progress.done).count())
    }
    /// Closes a tab, asking first when that would stop transfers or drop an unsaved edit.
    pub(super) fn request_close(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if !self.allow_editor_close(EditorClose::Browser(tab), cx) {
            return;
        }
        let running = self
            .tab_files(tab)
            .map_or(0, |id| self.running_transfers(id));
        if running == 0 {
            self.finish_close(tab, cx);
        } else if self.dialog.is_none() {
            self.dialog = Some(Dialog::Delete {
                title: t("files.close_running_title").into(),
                operation: DeleteOp::CloseFiles { tab, running },
            });
        }
        cx.notify();
    }
    pub(super) fn finish_close(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.close_tab(tab);
        self.keep_active_focus(cx);
        cx.notify();
    }
    /// A browser in a new tab, beside the terminal tab `beside` when that is open.
    fn create_file_browser(
        &mut self,
        beside: Option<TabId>,
        host: HostProfile,
        session: Option<String>,
        pane: Option<String>,
        name: Option<String>,
        credentials: (Credential, Option<String>),
        cx: &mut Context<Self>,
    ) -> FileId {
        let (credential, trusted) = credentials;
        let id = self.next_file_id;
        self.next_file_id += 1;
        let tab = self.workspace.add_tab_after(beside);
        let browser = Arc::new(Browser::new(
            host.clone(),
            credential,
            trusted,
            session.clone(),
            pane.clone(),
        ));
        self.files.insert(
            id,
            FileBrowser {
                tab,
                host,
                session,
                pane,
                name,
                browser,
                focus: cx.focus_handle(),
                folders: Folders::default(),
                error: None,
                jobs: vec![],
                edits: vec![],
                editor: None,
                jobs_open: false,
                jobs_scroll: ScrollHandle::default(),
                busy: None,
                outgoing: Default::default(),
                pressed: None,
                dragged: false,
                #[cfg(any(target_os = "linux", windows))]
                bounds: Default::default(),
            },
        );
        id
    }
    pub(super) fn refresh_files(&mut self, id: FileId, cx: &mut Context<Self>) {
        if let Some(tab) = self.files.get(&id) {
            self.browse_files(id, tab.folders.refresh_path(), cx);
        }
    }
    fn browse_files(&mut self, id: FileId, path: Option<String>, cx: &mut Context<Self>) {
        let Some(tab) = self.files.get_mut(&id) else {
            return;
        };
        tab.error = None;
        let serial = tab.folders.next_request();
        let task = self.fetch_folder(id, path.clone(), serial, false, cx);
        let folders = &mut self.files.get_mut(&id).unwrap().folders;
        folders.attempt = Some(BrowseAttempt::loading(serial, path, task));
        folders.scroll_to_open();
        cx.notify();
    }
    fn fetch_folder(
        &self,
        id: FileId,
        path: Option<String>,
        serial: u64,
        parent: bool,
        cx: &mut Context<Self>,
    ) -> tokio::task::AbortHandle {
        let browser = self.files[&id].browser.clone();
        let target = path.clone();
        let task = self
            .runtime
            .spawn(async move { browser.browse(target.as_deref()).await });
        let abort = task.abort_handle();
        cx.spawn(async move |view, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                if parent {
                    tab.folders.finish_parent(path.unwrap(), serial, result);
                } else if tab.folders.finish(serial, result) {
                    s.load_parents(id, cx);
                }
                cx.notify();
            });
        })
        .detach();
        abort
    }
    fn load_parents(&mut self, id: FileId, cx: &mut Context<Self>) {
        let folders = &mut self.files.get_mut(&id).unwrap().folders;
        let requests = folders.missing_parents();
        for (path, serial) in requests {
            let task = self.fetch_folder(id, Some(path.clone()), serial, true, cx);
            self.files.get_mut(&id).unwrap().folders.parents.insert(
                path.clone(),
                ParentColumn::Pending(BrowseAttempt::loading(serial, Some(path), task)),
            );
        }
    }
    fn trust_files(&mut self, id: FileId, cx: &mut Context<Self>) {
        let tab = &self.files[&id];
        let Some(fingerprint) = tab
            .browser
            .observed()
            .filter(|_| tab.folders.host_key_unknown())
        else {
            return;
        };
        let host = tab.host.clone();
        let endpoint = host.endpoint();
        if !self.local.trust.contains_key(&endpoint) {
            if let Err(e) = storage::write(
                &storage::trust_ref(&endpoint),
                &Credential {
                    password: fingerprint.clone(),
                    private_key: String::new(),
                    passphrase: String::new(),
                },
            ) {
                self.files.get_mut(&id).unwrap().error = Some(storage::describe(&e).into());
                return;
            }
            self.local.trust.insert(endpoint, fingerprint);
            if !self.save() {
                return;
            }
        }
        let Some((cred, trust)) = self.credentials(&host, cx) else {
            return;
        };
        let tab = self.files.get_mut(&id).unwrap();
        tab.browser = Arc::new(Browser::new(
            host,
            cred,
            trust,
            tab.session.clone(),
            tab.pane.clone(),
        ));
        self.refresh_files(id, cx);
    }
    pub(super) fn tick_files(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        #[cfg(target_os = "linux")]
        {
            changed |= self.linux_file_drag.pending();
        }
        #[cfg(windows)]
        {
            changed |= self.windows_file_drag.pending();
        }
        let mut refresh = Vec::new();
        let mut open = Vec::new();
        for (&id, tab) in &mut self.files {
            if tab.outgoing.poll(&mut tab.jobs) {
                tab.jobs_open = true;
                changed = true;
            }
            for job in &mut tab.jobs {
                let progress = job.transfer.progress();
                if progress != job.progress {
                    if progress.done
                        && progress.error.is_none()
                        && job.request.upload
                        && tab.folders.attempt.is_none()
                        && job.request.destination == tab.folders.listing.path
                    {
                        refresh.push((id, tab.folders.listing.path.clone()));
                    }
                    tab.jobs_open |=
                        progress.conflict.is_some() && progress.conflict != job.progress.conflict;
                    let finished = progress.done && !job.progress.done;
                    job.progress = progress;
                    #[cfg(not(target_os = "macos"))]
                    if finished && job.finished() && tab.outgoing.released(&job.transfer) {
                        tab.error = Some(t("files.drag_ready").into());
                    }
                    if finished
                        && job.finished()
                        && let Some(edit) = job.begin_edit(&self.runtime)
                    {
                        open.push(edit.download());
                        tab.edits.push(edit);
                    }
                    changed = true;
                }
            }
            changed |= tab.poll_edits(&self.runtime, &mut self.snackbar);
        }
        for (id, path) in refresh {
            self.browse_files(id, Some(path), cx);
        }
        for file in open {
            self.open_download(&file, false, cx);
        }
        changed
    }
    fn file_picker(&mut self, id: FileId, upload: bool, cx: &mut Context<Self>) {
        let tab = &self.files[&id];
        let destination = tab.folders.listing.path.clone();
        let sources = tab.folders.selection();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: upload,
            directories: !upload,
            multiple: upload,
            prompt: None,
        });
        cx.spawn(async move |view, cx| {
            let result = picker
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                match result {
                    Ok(Some(paths)) => {
                        let paths: Option<Vec<_>> = paths
                            .iter()
                            .map(|p| p.to_str().map(str::to_owned))
                            .collect();
                        if let Some(paths) = paths
                            && !paths.is_empty()
                        {
                            let request = if upload {
                                CopyRequest {
                                    upload,
                                    sources: paths,
                                    destination,
                                    name: None,
                                }
                            } else {
                                CopyRequest {
                                    upload,
                                    sources,
                                    destination: paths[0].clone(),
                                    name: None,
                                }
                            };
                            tab.error = None;
                            tab.start(request, &s.runtime);
                        } else {
                            tab.error = Some(t("files.invalid_path").into());
                        }
                    }
                    Err(e) => tab.error = Some(e),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// The shown browser holding the keyboard focus.
    pub(super) fn focused_files(&self, window: &Window, cx: &App) -> Option<FileId> {
        self.workspace
            .visible_tabs()
            .into_iter()
            .filter_map(|tab| self.tab_files(tab))
            .find(|id| {
                let focus = &self.files[id].focus;
                focus.is_focused(window) || focus.contains_focused(window, cx)
            })
    }

    pub(super) fn file_panel(
        &self,
        id: FileId,
        width: f32,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tab = &self.files[&id];
        if let Some(editor) = &tab.editor {
            return self.editor_panel(id, editor, cx);
        }
        let p = self.palette;
        let actions = div()
            .flex()
            .flex_wrap()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(self.file_picker_button(id, true, cx))
            .child(self.file_picker_button(id, false, cx))
            .child(self.file_change_button(id, FileChange::NewFolder, cx))
            .child(self.file_change_button(id, FileChange::Rename, cx))
            .child(self.file_delete_button(id, cx));
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(actions)
            .child(
                self.button(
                    format!("files-refresh-{id}"),
                    UiIcon::Refresh,
                    cx,
                    move |s, _, cx| s.refresh_files(id, cx),
                )
                .flex_none(),
            );
        let mut panel = div()
            .id(("files", id))
            .debug_selector(|| "file-panel".into())
            .track_focus(&tab.focus)
            .relative()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(rgb(p.panel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, w, cx| {
                    if s.dialog.is_none()
                        && let Some(tab) = s.files.get_mut(&id)
                    {
                        tab.dragged = false;
                        w.focus(&tab.focus);
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if s.dialog.is_some() {
                    return;
                }
                let key = e.keystroke.key.as_str();
                if key == "delete" || (key == "backspace" && e.keystroke.modifiers.platform) {
                    s.request_file_delete(id);
                } else if key == "f2" {
                    s.request_file_name(id, FileChange::Rename, cx);
                } else if !s.file_arrows(id, &e.keystroke, cx) {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(self.file_breadcrumbs(id, cx))
            .child(tools)
            .when_some(tab.busy, |d, key| d.child(div().text_xs().child(t(key))))
            .when_some(tab.error.clone(), |d, e| d.child(div().text_xs().child(e)));
        #[cfg(any(target_os = "linux", windows))]
        {
            let bounds = tab.bounds.clone();
            panel = panel.child(
                canvas(move |rect, _, _| bounds.set(rect), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            );
        }
        if tab.folders.host_key_unknown()
            && let Some(key) = tab.browser.observed()
        {
            panel = panel
                .child(tr!(
                    "workspace.first_connection_prompt",
                    tab.host.endpoint(),
                    key
                ))
                .child(self.button(
                    format!("trust-files-{id}"),
                    t("workspace.trust_after_verify"),
                    cx,
                    move |s, _, cx| s.trust_files(id, cx),
                ));
        }
        panel = panel.child(self.file_panel_folders(id, width, focused, cx));
        if !tab.jobs.is_empty() {
            let toggle = self
                .button(
                    "file-transfers",
                    tr!("files.transfers", tab.jobs.len()),
                    cx,
                    move |s, _, _| {
                        let tab = s.files.get_mut(&id).unwrap();
                        tab.jobs_open = !tab.jobs_open;
                    },
                )
                .flex_1()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    if tab.jobs_open {
                        UiIcon::ChevronDown
                    } else {
                        UiIcon::ChevronRight
                    }
                    .render(p.fg),
                );
            let name = format!("files-clear-finished-{id}");
            let clear = if tab.jobs.iter().any(Job::finished) {
                self.button(name, t("files.clear_finished"), cx, move |s, _, cx| {
                    s.files.get_mut(&id).unwrap().clear_finished();
                    cx.notify();
                })
            } else {
                self.disabled_file_button(name, t("files.clear_finished"))
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(toggle)
                    .child(clear.flex_none()),
            );
            if tab.jobs_open {
                panel = panel.child(self.file_jobs(id, cx));
            }
        }
        panel
            .capture_any_mouse_up(cx.listener(move |s, e: &MouseUpEvent, _, _| {
                if e.button == MouseButton::Left
                    && let Some(tab) = s.files.get_mut(&id)
                {
                    #[cfg(not(target_os = "macos"))]
                    tab.outgoing.release();
                    tab.pressed = None;
                }
            }))
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, w, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                if s.dialog.is_some() || e.pressed_button != Some(MouseButton::Left) {
                    tab.pressed = None;
                    #[cfg(not(target_os = "macos"))]
                    tab.outgoing.release();
                } else if tab
                    .pressed
                    .as_ref()
                    .is_some_and(|(_, _, p)| (e.position - *p).magnitude() > 3.0)
                    && let Some((path, name, _)) = tab.pressed.take()
                {
                    tab.dragged = true;
                    s.drag_files(id, &path, &name, w, cx);
                }
            }))
            .on_drop(cx.listener(move |s, files: &ExternalPaths, _, cx| {
                #[cfg(target_os = "linux")]
                if s.linux_file_drag.handles_drops() {
                    return;
                }
                if s.dialog.is_none()
                    && let Some(tab) = s.files.get_mut(&id)
                {
                    tab.upload_paths(files.paths(), &s.runtime);
                }
                cx.notify();
            }))
    }

    fn file_picker_button(
        &self,
        id: FileId,
        upload: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let folders = &self.files[&id].folders;
        let (label, key, enabled) = if upload {
            (
                t("files.upload"),
                "files-upload",
                !folders.listing.path.is_empty(),
            )
        } else {
            (
                t("files.download"),
                "files-download",
                folders.downloadable(),
            )
        };
        let name = format!("{key}-{id}");
        if enabled {
            self.button(name, label, cx, move |s, _, cx| {
                s.file_picker(id, upload, cx)
            })
        } else {
            self.disabled_file_button(name, label)
        }
    }

    fn disabled_file_button(&self, name: String, label: &str) -> Stateful<Div> {
        div()
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name.clone())
            .px_2()
            .py_1()
            .border_1()
            .rounded_sm()
            .border_color(rgb(self.palette.line))
            .text_color(rgb(self.palette.muted))
            .child(label.to_owned())
    }

    fn file_delete_button(&self, id: FileId, cx: &mut Context<Self>) -> Stateful<Div> {
        let tab = &self.files[&id];
        let name = format!("files-delete-{id}");
        if tab.busy.is_some() || tab.folders.selected_entries().is_empty() {
            self.disabled_file_button(name, t("common.delete"))
        } else {
            self.button(name, t("common.delete"), cx, move |s, _, _| {
                s.request_file_delete(id)
            })
        }
    }

    /// Asks before removing the selection; folders are removed with their contents.
    fn request_file_delete(&mut self, id: FileId) {
        let Some(tab) = self.files.get(&id) else {
            return;
        };
        let entries = tab.folders.selected_entries();
        if tab.busy.is_some() || entries.is_empty() || self.dialog.is_some() {
            return;
        }
        let labels = entries
            .iter()
            .map(|e| {
                if e.directory {
                    format!("{}/", e.name)
                } else {
                    e.name.clone()
                }
            })
            .collect();
        let folders = entries.iter().any(|e| e.directory);
        let paths = tab.folders.selection();
        self.dialog = Some(Dialog::Delete {
            title: tr!("files.delete_confirm", paths.len()),
            operation: DeleteOp::Files {
                id,
                paths,
                labels,
                folders,
            },
        });
    }

    pub(super) fn delete_files(&mut self, id: FileId, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(tab) = self.files.get_mut(&id) else {
            return;
        };
        if tab.busy.is_some() || paths.is_empty() {
            return;
        }
        tab.busy = Some("files.deleting");
        tab.error = None;
        let browser = tab.browser.clone();
        let removed = paths.clone();
        let task = self
            .runtime
            .spawn(async move { browser.remove(&paths).await });
        cx.spawn(async move |view, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                tab.busy = None;
                // Entries removed before a failure stay removed, so always reload.
                match tab.folders.after_remove(&removed) {
                    Some(folder) => s.browse_files(id, Some(folder), cx),
                    None => s.refresh_files(id, cx),
                }
                if let Err(e) = result {
                    s.files.get_mut(&id).unwrap().error = Some(e);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_change_button(
        &self,
        id: FileId,
        change: FileChange,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (key, label) = match change {
            FileChange::NewFolder => ("files-new-folder", t("files.new_folder")),
            FileChange::Rename => ("files-rename", t("common.rename_ellipsis")),
        };
        let name = format!("{key}-{id}");
        if self.file_change_target(id, change).is_some() {
            self.button(name, label, cx, move |s, _, cx| {
                s.request_file_name(id, change, cx)
            })
        } else {
            self.disabled_file_button(name, label)
        }
    }

    /// The open folder for a new folder, or the single selected entry to rename.
    fn file_change_target(&self, id: FileId, change: FileChange) -> Option<String> {
        let tab = self.files.get(&id)?;
        if tab.busy.is_some() {
            return None;
        }
        let folders = &tab.folders;
        match change {
            FileChange::NewFolder => Some(folders.listing.path.clone()).filter(|p| !p.is_empty()),
            FileChange::Rename => match folders.selection().as_slice() {
                [path] => Some(path.clone()),
                _ => None,
            },
        }
    }

    /// Asks for a name; a rename starts from the current one.
    pub(super) fn request_file_name(
        &mut self,
        id: FileId,
        change: FileChange,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let Some(target) = self.file_change_target(id, change) else {
            return;
        };
        let (title, current) = match change {
            FileChange::NewFolder => (t("files.new_folder_title"), ""),
            FileChange::Rename => (
                t("files.rename_title"),
                target.rsplit('/').next().unwrap_or_default(),
            ),
        };
        let input = cx.new(|cx| TextInput::selected(current, t("common.name"), cx));
        self.dialog = Some(Dialog::FileName {
            title: title.into(),
            id,
            change,
            target,
            input,
        });
        cx.notify();
    }

    pub(super) fn accept_file_name(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::FileName {
            id,
            change,
            target,
            input,
            ..
        }) = self.dialog.clone()
        else {
            return;
        };
        if input.read(cx).is_composing() {
            return;
        }
        let name = input.read(cx).content.to_string();
        let Some(tab) = self.files.get_mut(&id) else {
            self.dialog = None;
            return;
        };
        if tab.busy.is_some() {
            return;
        }
        self.dialog = None;
        tab.busy = Some("files.working");
        tab.error = None;
        let browser = tab.browser.clone();
        let task = self.runtime.spawn({
            let target = target.clone();
            async move {
                match change {
                    FileChange::NewFolder => browser.create_folder(&target, &name).await,
                    FileChange::Rename => browser.rename(&target, &name).await,
                }
            }
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |s, cx| {
                let Some(tab) = s.files.get_mut(&id) else {
                    return;
                };
                tab.busy = None;
                match result {
                    Ok(Ok(path)) => {
                        let moved = match change {
                            FileChange::NewFolder => {
                                tab.folders.reveal(&path);
                                None
                            }
                            FileChange::Rename => tab.folders.after_rename(&target, &path),
                        };
                        match moved {
                            Some(folder) => s.browse_files(id, Some(folder), cx),
                            None => s.refresh_files(id, cx),
                        }
                    }
                    Ok(Err(sftp::FilesError::Exists(path))) => {
                        tab.error = Some(tr!("files.exists", path));
                    }
                    Ok(Err(e)) => tab.error = Some(e.to_string()),
                    Err(e) => tab.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_jobs(&self, id: FileId, cx: &mut Context<Self>) -> Div {
        let tab = &self.files[&id];
        let mut jobs = div()
            .id(SharedString::from(format!("file-jobs-{id}")))
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&tab.jobs_scroll);
        for (index, job) in tab.jobs.iter().enumerate().rev() {
            let p = &job.progress;
            let label = if let Some(err) = &p.error {
                if p.item.is_empty() {
                    err.clone()
                } else {
                    format!("{} · {err}", p.item)
                }
            } else if p.done {
                tr!("files.completed", p.completed)
            } else if p.queued {
                tr!("files.queued", queue_position(&tab.jobs, index))
            } else {
                format!("{} · {}", p.item, percent_label(p.percent(), p.bytes))
            };
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .when(job.auto_upload(), |d| d.child(t("files.auto_upload")))
                .child(label);
            let pal = self.palette;
            let mut details = div()
                .debug_selector(move || format!("file-job-items-{index}"))
                .flex()
                .flex_col()
                .text_xs()
                .text_color(rgb(pal.muted));
            for (item_index, item) in p.files.iter().enumerate() {
                let finished = p.finished(item_index);
                let percent = item.percent(finished);
                let progress = div()
                    .flex()
                    .flex_1()
                    .flex_basis(px(220.))
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .w(px(72.))
                            .h(px(4.))
                            .rounded_sm()
                            .bg(rgb(pal.line))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_sm()
                                    .bg(rgb(pal.accent))
                                    .w(relative(f32::from(percent.unwrap_or(0)) / 100.)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(44.))
                            .text_right()
                            .child(percent_label(percent, item.bytes)),
                    );
                details = details.child(
                    div()
                        .debug_selector(move || format!("file-job-{index}-item-{item_index}"))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x_2()
                        .child(progress)
                        .when_some(job.download(item_index), |row, file| {
                            row.child(self.download_actions(
                                format!("{id}-{index}-{item_index}"),
                                file,
                                cx,
                            ))
                        }),
                );
            }
            details = details.when_some(job.location(), |d, location| d.child(location));
            if let Some(conflict) = p.conflict.clone() {
                let transfer = job.transfer.clone();
                line = line.child(self.button(
                    format!("overwrite-{id}-{index}"),
                    tr!("files.overwrite", conflict),
                    cx,
                    move |_, _, _| transfer.overwrite(&conflict),
                ));
            }
            if !p.done {
                let transfer = job.transfer.clone();
                line = line.child(self.button(
                    format!("cancel-{id}-{index}"),
                    t("common.cancel"),
                    cx,
                    move |_, _, _| transfer.cancel(),
                ));
            }
            // An ordinary retry could write a new file at a removed path or
            // reconnect without the original revision. Offer the local copy.
            if p.error.is_some() && job.auto_upload() {
                details = details.child(self.download_actions(
                    format!("edit-{id}-{index}"),
                    open::Download::quick_open(PathBuf::from(&job.request.sources[0])),
                    cx,
                ));
            } else if p.error.is_some() {
                let transfer = job.transfer.clone();
                line = line.child(self.button(
                    format!("retry-{id}-{index}"),
                    t("files.retry"),
                    cx,
                    move |s, _, _| {
                        let Some(tab) = s.files.get_mut(&id) else {
                            return;
                        };
                        let Some(job) = tab
                            .jobs
                            .iter()
                            .find(|job| Arc::ptr_eq(&job.transfer, &transfer))
                        else {
                            return;
                        };
                        if let Some(open) = job.open.clone() {
                            s.retry_file_open(open);
                            return;
                        }
                        let request = job.request.clone();
                        #[cfg(target_os = "macos")]
                        if let Some(previous) = &job.promise {
                            let batch = Arc::new(previous.retry());
                            let _guard = s.runtime.enter();
                            tab.jobs
                                .push(Job::start_promise(&tab.browser, request, batch));
                            tab.jobs_open = true;
                            return;
                        }
                        let stage = job.temporary.clone();
                        let _next = tab.start_job(request, &s.runtime, stage);
                        #[cfg(not(target_os = "macos"))]
                        tab.outgoing
                            .retry(&transfer, tab.jobs[_next].transfer.clone());
                    },
                ));
            }
            jobs = jobs.child(div().py_0p5().flex().flex_col().child(line).child(details));
        }
        div()
            .max_h(relative(0.35))
            .flex()
            .child(jobs)
            .child(self.scrollbar(
                "file-jobs-scrollbar".into(),
                &tab.jobs_scroll,
                Axis::Vertical,
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Credential, Desktop, FileId, HostProfile, Listing, ParentColumn};
    use crate::ui_tests::{redraw, setup};
    use crate::workspace;
    use dgl_core::sftp::Entry;
    use gpui::{Context, Focusable, Modifiers, TestAppContext, VisualTestContext, point, px, size};

    fn fixture_host() -> HostProfile {
        HostProfile {
            id: "remote".into(),
            alias: "remote".into(),
            hostname: "127.0.0.1".into(),
            port: 1,
            username: "fixture".into(),
            auth: Default::default(),
            credential_ref: "fixture".into(),
            favorite: false,
            last_connected: 0,
            last_session: None,
            last_pane: None,
        }
    }

    pub(super) fn listing(path: &str, entries: &[(&str, bool, bool)]) -> Listing {
        Listing {
            path: path.into(),
            entries: entries
                .iter()
                .map(|&(name, directory, regular)| Entry {
                    name: name.into(),
                    directory,
                    regular,
                    size: None,
                    modified: None,
                })
                .collect(),
            fallback: None,
        }
    }

    pub(super) fn click(ui: &mut VisualTestContext, selector: &'static str) {
        let point = ui
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        ui.simulate_click(point, Modifiers::default());
        redraw(ui);
    }

    /// The tab of a new browser beside a terminal tab of the fixture host.
    pub(super) fn files_tab(
        s: &mut Desktop,
        cx: &mut Context<Desktop>,
    ) -> (workspace::TabId, FileId) {
        let host = fixture_host();
        if !s.local.hosts.iter().any(|h| h.id == host.id) {
            s.local.hosts.push(host.clone());
            s.reconcile_hosts();
        }
        let terminal = s.create_tab(host.clone(), Credential::default(), None, cx);
        let id = s.create_file_browser(
            Some(terminal),
            host,
            None,
            None,
            None,
            (Credential::default(), None),
            cx,
        );
        (s.files[&id].tab, id)
    }

    #[gpui::test]
    fn windows_shutdown_cancels_sftp_before_the_view_is_released(cx: &mut TestAppContext) {
        use std::{
            rc::Rc,
            sync::{Arc, mpsc},
            time::Duration,
        };

        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .max_blocking_threads(1)
                .enable_all()
                .build()
                .unwrap(),
        );
        let (view, ui) = crate::ui_tests::setup_with_runtime(cx, runtime.clone());
        // Keep the transfer queued until app quit. It must observe cancellation
        // on its first poll, before it can try to open an SFTP connection.
        let (release, wait) = mpsc::channel();
        runtime.spawn_blocking(move || wait.recv_timeout(Duration::from_secs(5)));
        let shutdown = Rc::new(crate::windows_shutdown::Shutdown::default());
        let (transfer, connection) = view.update(ui, |s, cx| {
            shutdown.clone().install(cx);
            let (_, id) = files_tab(s, cx);
            let tab = s.files.get_mut(&id).unwrap();
            tab.start(
                super::CopyRequest {
                    upload: false,
                    sources: vec!["/example".into()],
                    destination: "/".into(),
                    name: None,
                },
                &s.runtime,
            );
            (tab.jobs[0].transfer.clone(), s.tabs[0].connection.clone())
        });
        cx.quit();
        assert!(view.read_with(cx, |s, _| s.files.is_empty()));
        assert_eq!(
            connection.action(crate::Action::Refresh),
            Err(dgl_core::Error::Closed)
        );
        release.send(()).unwrap();
        runtime.block_on(runtime.spawn_blocking(|| ())).unwrap();
        assert_eq!(transfer.progress().error.as_deref(), Some("Cancelled"));
    }

    #[gpui::test]
    fn sftp_opens_in_a_tab_of_its_own_beside_its_terminal(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        // Both sidebars and two groups wide enough to show every folder column.
        ui.simulate_resize(size(px(1800.), px(800.)));
        let (first, third, id, tab, last) = view.update(ui, |s, cx| {
            let host = fixture_host();
            s.local.hosts.push(host.clone());
            s.reconcile_hosts();
            let first = s.create_tab(host.clone(), Credential::default(), None, cx);
            let other = s.create_tab(host.clone(), Credential::default(), None, cx);
            assert!(
                s.workspace
                    .split_tab(other, 1, workspace::DockEdge::Right, 1100., 800.)
            );
            let third = s.create_tab(host.clone(), Credential::default(), None, cx);
            for (tab, session) in [(first, "$1"), (other, "$2"), (third, "$3")] {
                let tab = s.tabs.iter_mut().find(|t| t.id == tab).unwrap();
                tab.session = Some(session.into());
            }
            let mut open = |beside, session: &str| {
                s.create_file_browser(
                    Some(beside),
                    host.clone(),
                    Some(session.into()),
                    None,
                    None,
                    (Credential::default(), None),
                    cx,
                )
            };
            let ids = (open(first, "$1"), open(third, "$3"));
            // Each opened right after its terminal tab, in that tab's group.
            let (tab, last) = (s.files[&ids.0].tab, s.files[&ids.1].tab);
            assert_eq!(s.workspace.groups[&1].tabs, vec![first, tab]);
            assert_eq!(s.workspace.groups[&2].tabs, vec![other, third, last]);
            let folders = &mut s.files.get_mut(&ids.0).unwrap().folders;
            folders.listing = listing("/home/work", &[("document", false, true)]);
            for (path, name) in [("/", "home"), ("/home", "work")] {
                folders.parents.insert(
                    path.into(),
                    ParentColumn::Ready(listing(path, &[(name, true, false)])),
                );
            }
            s.workspace.select(2, third);
            s.workspace.select(1, first);
            (first, third, ids.0, tab, last)
        });
        redraw(ui);
        assert!(ui.debug_bounds("file-panel").is_none());
        let toolbar: &'static str = Box::leak(format!("tmux-toolbar-{first}").into_boxed_str());
        let open: &'static str = Box::leak(format!("tab-files-{first}").into_boxed_str());
        // The button sits at the right end of the terminal header.
        let (header, button) = (
            ui.debug_bounds(toolbar).unwrap(),
            ui.debug_bounds(open).unwrap(),
        );
        assert!(header.right() - button.right() <= px(10.));
        click(ui, open);

        view.read_with(ui, |s, _| {
            assert_eq!(s.workspace.selected(), Some(tab), "its own tab is in front");
            assert_eq!(s.files.len(), 2, "the open browser is used again");
        });
        // The browser fills the first group; the other group keeps its terminal, and only
        // that one may take the tmux window size.
        let group = view.read_with(ui, |s, _| s.pointer.group_bounds[&1]);
        let panel = ui.debug_bounds("file-panel").unwrap();
        assert!(group.contains(&panel.origin) && panel.right() <= group.right());
        let refresh = ui.debug_bounds("files-refresh-1").unwrap();
        let delete = ui.debug_bounds("files-delete-1").unwrap();
        assert!(refresh.left() > delete.right());
        assert!(
            panel.right() - refresh.right() <= px(10.),
            "{panel:?} {refresh:?}"
        );
        assert!(ui.debug_bounds("terminal-area-2").is_some());
        // Parent columns stay narrow and the open folder takes the remaining width.
        assert!(ui.debug_bounds("file-column-3").is_none());
        let parent = ui.debug_bounds("file-column-0").unwrap();
        let open_column = ui.debug_bounds("file-column-2").unwrap();
        assert!(
            open_column.size.width > parent.size.width * 1.5,
            "{parent:?} {open_column:?}"
        );
        view.read_with(ui, |s, _| {
            assert_eq!(s.workspace.visible_tabs(), vec![tab, third]);
            assert_eq!(s.terminal_tabs(), vec![third]);
        });

        click(ui, "file-row-/home/work/document");
        let tab_third: &'static str = Box::leak(format!("tab-{third}").into_boxed_str());
        click(ui, tab_third);
        let terminal = view.read_with(ui, |s, _| s.active_tab().unwrap().terminal.clone());
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert_eq!(
            terminal.read_with(ui, |t, cx| t.captured_inputs(cx).clone()),
            vec![vec![0x1b]]
        );

        // Arrow keys move through the browser's columns. No key swaps it for a terminal.
        click(ui, "file-row-/home/work/document");
        ui.simulate_keystrokes("left escape");
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert_eq!(s.files[&id].folders.cursor_path, "/home");
            assert_eq!(s.workspace.selected(), Some(tab));
        });

        // The terminal is one click away and its button returns to the same browser.
        let tab_first: &'static str = Box::leak(format!("tab-{first}").into_boxed_str());
        click(ui, tab_first);
        let first_terminal = view.read_with(ui, |s, _| {
            assert_eq!(s.terminal_tabs(), vec![first, third]);
            s.active_tab().unwrap().terminal.clone()
        });
        assert!(ui.update(|w, cx| first_terminal.focus_handle(cx).is_focused(w)));
        let area = ui.debug_bounds("terminal-area-1").unwrap();
        assert!(group.contains(&area.origin));
        assert_eq!(
            terminal.read_with(ui, |t, cx| t.captured_inputs(cx).len()),
            1
        );
        click(ui, open);
        ui.update(|w, cx| {
            let s = view.read(cx);
            assert_eq!(s.files.len(), 2);
            assert_eq!(s.workspace.selected(), Some(tab));
            assert_eq!(s.files[&id].folders.cursor_path, "/home");
            assert_eq!(s.focused_files(w, cx), Some(id));
        });

        // Another session has another tab, and closing one leaves the rest alone.
        let open_third: &'static str = Box::leak(format!("tab-files-{third}").into_boxed_str());
        click(ui, open_third);
        view.read_with(ui, |s, _| {
            assert_eq!(s.workspace.selected(), Some(last));
        });
        let close: &'static str = Box::leak(format!("close-{tab}").into_boxed_str());
        click(ui, close);
        view.read_with(ui, |s, _| {
            assert!(!s.files.contains_key(&id) && s.files.len() == 1);
            assert!(s.dialog.is_none());
            assert_eq!(s.workspace.groups[&1].tabs, vec![first]);
            assert_eq!(s.tabs.len(), 3, "only SFTP closed");
        });
    }

    #[gpui::test]
    fn sftp_outlives_its_terminal_tab_and_names_itself(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        let (tab, id) = view.update(ui, files_tab);
        redraw(ui);
        view.update(ui, |s, cx| {
            let terminal = s.tabs[0].id;
            assert!(s.active_tab().is_none() && s.active_files() == Some(id));
            // Both belong to one host, whichever of the two is in front.
            assert_eq!(s.active_source().unwrap().0.id, s.tabs[0].host.id);
            s.request_close(terminal, cx);
            assert!(s.tabs.is_empty() && s.files.contains_key(&id));
            assert_eq!(s.workspace.selected(), Some(tab));
        });
        redraw(ui);
        assert!(ui.debug_bounds("file-panel").is_some());
        assert!(ui.debug_bounds(format!("tab-item-{tab}").leak()).is_some());
        view.read_with(ui, |s, _| {
            assert!(s.window_title.contains("SFTP"), "{}", s.window_title)
        });
    }

    #[gpui::test]
    fn closing_asks_first_while_transfers_run_and_ends_them_with_the_tab(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        let job = |done| super::Job {
            request: super::CopyRequest {
                upload: true,
                sources: vec![],
                destination: "/".into(),
                name: None,
            },
            transfer: Default::default(),
            progress: super::Progress {
                done,
                ..Default::default()
            },
            temporary: None,
            open: None,
            #[cfg(target_os = "macos")]
            promise: None,
        };
        view.update(ui, |s, cx| {
            let (tab, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().jobs = vec![job(true), job(false), job(false)];
            assert_eq!(s.running_transfers(id), 2);
            // Its terminal tab can go without ending them.
            s.request_close(s.tabs[0].id, cx);
            assert!(s.dialog.is_none() && s.tabs.is_empty());
            assert_eq!(s.running_transfers(id), 2);

            s.request_close(tab, cx);
            let Some(super::Dialog::Delete {
                operation:
                    super::DeleteOp::CloseFiles {
                        tab: target,
                        running,
                    },
                ..
            }) = &s.dialog
            else {
                panic!("expected a confirmation while transfers run");
            };
            assert_eq!((*target, *running), (tab, 2));
            assert!(s.files.contains_key(&id));
            s.confirm(cx);
            assert!(s.dialog.is_none());
            assert!(s.files.is_empty());
            assert_eq!(s.workspace.selected(), None);

            // Finished transfers alone close without asking.
            let (tab, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().jobs = vec![job(true)];
            s.request_close(tab, cx);
            assert!(s.dialog.is_none());
            assert!(s.files.is_empty() && s.tabs.len() == 1);
        });
    }

    #[gpui::test]
    fn the_close_button_and_a_middle_click_ask_the_same_while_transfers_run(
        cx: &mut TestAppContext,
    ) {
        use crate::tab_menu::tests::press;
        use gpui::MouseButton;
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1200.), px(700.)));
        let (tab, id) = view.update(ui, |s, cx| {
            let (tab, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().jobs = vec![super::Job {
                request: super::CopyRequest {
                    upload: true,
                    sources: vec![],
                    destination: "/".into(),
                    name: None,
                },
                transfer: Default::default(),
                progress: Default::default(),
                temporary: None,
                open: None,
                #[cfg(target_os = "macos")]
                promise: None,
            }];
            // The terminal is in front, so the SFTP tab is closed from the background.
            let terminal = s.tabs[0].id;
            s.workspace.select(1, terminal);
            cx.notify();
            (tab, id)
        });
        redraw(ui);
        for (target, button) in [
            (format!("close-{tab}"), MouseButton::Left),
            (format!("tab-{tab}"), MouseButton::Middle),
        ] {
            press(ui, target.leak(), button);
            view.read_with(ui, |s, _| {
                assert!(matches!(
                    &s.dialog,
                    Some(super::Dialog::Delete {
                        operation: super::DeleteOp::CloseFiles { tab: asked, running: 1 },
                        ..
                    }) if *asked == tab
                ));
                assert!(s.files.contains_key(&id));
            });
            click(ui, "cancel-dialog");
            assert!(view.read_with(ui, |s, _| s.dialog.is_none() && s.files.contains_key(&id)));
        }
    }

    #[gpui::test]
    fn file_rows_select_to_their_end_and_only_the_latest_folder_response_applies(
        cx: &mut TestAppContext,
    ) {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1200.), px(700.)));
        let id = view.update(ui, |s, cx| {
            let (_, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().folders.listing = listing(
                "/work",
                &[
                    ("first", true, false),
                    ("next", true, false),
                    ("a", false, true),
                    ("link", false, false),
                    ("b", false, true),
                    ("c", false, true),
                ],
            );
            id
        });
        redraw(ui);
        let row_end = |ui: &mut VisualTestContext, selector, modifiers| {
            let bounds = ui.debug_bounds(selector).unwrap();
            ui.simulate_click(point(bounds.right() - px(3.), bounds.center().y), modifiers);
            redraw(ui);
        };
        row_end(ui, "file-row-/work/a", Modifiers::default());
        row_end(
            ui,
            "file-row-/work/c",
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        let selection = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, _| s.files[&id].folders.selection())
        };
        assert_eq!(selection(ui), ["/work/a", "/work/b", "/work/c"]);
        row_end(
            ui,
            "file-row-/work/b",
            Modifiers {
                control: true,
                ..Default::default()
            },
        );
        assert_eq!(selection(ui), ["/work/a", "/work/c"]);
        row_end(
            ui,
            "file-row-/work/b",
            Modifiers {
                platform: true,
                ..Default::default()
            },
        );
        assert_eq!(selection(ui), ["/work/a", "/work/b", "/work/c"]);
        row_end(ui, "file-row-/work/link", Modifiers::default());
        assert_eq!(selection(ui), ["/work/a", "/work/b", "/work/c"]);

        let pending = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, _| {
                let attempt = s.files[&id].folders.attempt.as_ref().unwrap();
                (attempt.serial, attempt.path.clone().unwrap())
            })
        };
        row_end(ui, "file-row-/work/first", Modifiers::default());
        let (first, path) = pending(ui);
        assert_eq!(path, "/work/first");
        row_end(ui, "file-row-/work/next", Modifiers::default());
        let (next, path) = pending(ui);
        assert_eq!(path, "/work/next");
        view.update(ui, |s, cx| {
            let folders = &mut s.files.get_mut(&id).unwrap().folders;
            assert!(folders.finish(next, Ok(listing("/work/next", &[("readme", false, true)]))));
            assert!(!folders.finish(first, Ok(listing("/work/first", &[]))));
            cx.notify();
        });
        redraw(ui);
        assert!(ui.debug_bounds("file-row-/work/next/readme").is_some());
        assert!(selection(ui).is_empty());

        row_end(ui, "file-row-/work/first", Modifiers::default());
        let (failed, _) = pending(ui);
        view.update(ui, |s, cx| {
            let folders = &mut s.files.get_mut(&id).unwrap().folders;
            assert!(!folders.finish(failed, Err("Denied".into())));
            assert_eq!(folders.listing.path, "/work/next");
            assert_eq!(folders.refresh_path().as_deref(), Some("/work/first"));
            cx.notify();
        });
        redraw(ui);
        assert!(ui.debug_bounds("file-row-/work/next/readme").is_some());
        assert!(ui.debug_bounds("file-column-status-2").is_some());
    }

    #[gpui::test]
    fn columns_scroll_sideways_to_the_open_folder(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(700.), px(700.)));
        let id = view.update(ui, |s, cx| {
            let (_, id) = files_tab(s, cx);
            let folders = &mut s.files.get_mut(&id).unwrap().folders;
            folders.listing = listing("/a/b/c", &[("d", true, false)]);
            for (path, child) in [("/a/b", "c"), ("/a", "b"), ("/", "a")] {
                folders.parents.insert(
                    path.into(),
                    ParentColumn::Ready(listing(path, &[(child, true, false)])),
                );
            }
            id
        });
        redraw(ui);
        // As when the first listing arrives in a panel that is already shown.
        view.update(ui, |s, cx| {
            s.files[&id].folders.scroll_to_open();
            cx.notify();
        });
        redraw(ui);
        let visible = |ui: &mut VisualTestContext, selector: &'static str| {
            let strip = ui.debug_bounds("file-columns").unwrap();
            let column = ui.debug_bounds(selector).unwrap();
            column.left() >= strip.left() - px(1.) && column.right() <= strip.right() + px(1.)
        };
        // Three parents and the open folder do not fit, so the first parent is out of view.
        assert!(visible(ui, "file-column-3"));
        assert!(!visible(ui, "file-column-0"));

        let row = ui.debug_bounds("file-row-/a/b/c/d").unwrap().center();
        ui.simulate_click(row, Modifiers::default());
        redraw(ui);
        let serial = view.read_with(ui, |s, _| {
            let folders = &s.files[&id].folders;
            assert_eq!(folders.columns(), ["/a", "/a/b", "/a/b/c", "/a/b/c/d"]);
            folders.attempt.as_ref().unwrap().serial
        });
        view.update(ui, |s, cx| {
            let folders = &mut s.files.get_mut(&id).unwrap().folders;
            assert!(folders.finish(serial, Ok(listing("/a/b/c/d", &[("x", false, true)]))));
            cx.notify();
        });
        redraw(ui);
        redraw(ui);
        // Opening a folder scrolls its column fully into view and the first parent out.
        assert!(ui.debug_bounds("file-row-/a/b/c/d/x").is_some());
        assert!(visible(ui, "file-column-3"));
        assert!(!visible(ui, "file-column-0"));
        let open = ui.debug_bounds("file-column-3").unwrap();
        assert!(open.size.width >= px(330.), "{open:?}");

        // Sideways wheel movement brings the parents back.
        let strip = ui.debug_bounds("file-columns").unwrap();
        ui.simulate_event(gpui::ScrollWheelEvent {
            position: strip.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(2000.), px(0.))),
            ..Default::default()
        });
        redraw(ui);
        assert!(visible(ui, "file-column-0"));
    }

    #[gpui::test]
    fn parents_show_the_branch_and_their_headers_and_scrollbars_respond(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1200.), px(700.)));
        let names: Vec<String> = (0..100).map(|n| format!("d{n:02}")).collect();
        let many: Vec<_> = names.iter().map(|n| (n.as_str(), true, false)).collect();
        let browse =
            |ui: &mut VisualTestContext, id: FileId, path: &str, result: super::Listing| {
                view.update(ui, |s, cx| {
                    s.browse_files(id, Some(path.into()), cx);
                    let folders = &mut s.files.get_mut(&id).unwrap().folders;
                    let serial = folders.attempt.as_ref().unwrap().serial;
                    assert!(folders.finish(serial, Ok(result)));
                    cx.notify();
                });
                redraw(ui);
            };
        let id = view.update(ui, |s, cx| files_tab(s, cx).1);
        browse(ui, id, "/d90", listing("/d90", &many));
        assert!(ui.debug_bounds("file-scrollbar-0").is_none());
        assert!(ui.debug_bounds("file-scrollbar-1").is_some());

        // A parent that arrives after its child starts at the folder that was opened.
        view.update(ui, |s, cx| {
            let task = s.runtime.spawn(async {}).abort_handle();
            let folders = &mut s.files.get_mut(&id).unwrap().folders;
            let serial = folders.next_request();
            folders.parents.insert(
                "/".into(),
                ParentColumn::Pending(super::BrowseAttempt::loading(
                    serial,
                    Some("/".into()),
                    task,
                )),
            );
            folders.finish_parent("/".into(), serial, Ok(listing("/", &many)));
            cx.notify();
        });
        redraw(ui);
        let shown = |ui: &mut VisualTestContext, row: &'static str, track: &'static str| {
            let (row, track) = (
                ui.debug_bounds(row).unwrap(),
                ui.debug_bounds(track).unwrap(),
            );
            row.top() >= track.top() - px(1.) && row.bottom() <= track.bottom() + px(1.)
        };
        assert!(shown(ui, "file-row-//d90", "file-scrollbar-0"));
        assert!(!shown(ui, "file-row-//d00", "file-scrollbar-0"));

        // Dragging the thumb scrolls its own list only, until the button is released.
        let offset = |ui: &mut VisualTestContext, path: &str| {
            view.read_with(ui, |s, _| s.files[&id].folders.scroll_offset(path).y)
        };
        let (root, open) = (offset(ui, "/"), offset(ui, "/d90"));
        assert_eq!(open, px(0.));
        let track = ui.debug_bounds("file-scrollbar-1").unwrap();
        assert_eq!(track.size.width, px(6.));
        let grab = point(track.center().x, track.top() + px(5.));
        ui.simulate_mouse_down(grab, gpui::MouseButton::Left, Modifiers::default());
        redraw(ui);
        assert_eq!(offset(ui, "/d90"), px(0.));
        // The pointer may leave the track sideways while it holds the thumb.
        let to = point(track.left() - px(200.), track.center().y);
        ui.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(ui);
        let moved = offset(ui, "/d90");
        assert!(moved < px(-100.), "{moved:?}");
        ui.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_move(grab, None, Modifiers::default());
        redraw(ui);
        assert_eq!((offset(ui, "/"), offset(ui, "/d90")), (root, moved));

        // A list scrolled away from its folder returns to it when that folder opens.
        browse(ui, id, "/d90/d02", listing("/d90/d02", &[]));
        assert!(shown(ui, "file-row-//d90", "file-scrollbar-0"));
        assert!(shown(ui, "file-row-/d90/d02", "file-scrollbar-1"));
        // Both the strip and an empty folder keep their tracks without any overflow.
        assert!(ui.debug_bounds("file-scrollbar-2").is_some());
        assert!(ui.debug_bounds("file-columns-scrollbar").is_some());

        click(ui, "file-column-header-2");
        view.read_with(ui, |s, _| assert!(s.files[&id].folders.attempt.is_none()));
        click(ui, "file-column-header-0");
        view.read_with(ui, |s, _| {
            let attempt = s.files[&id].folders.attempt.as_ref().unwrap();
            assert_eq!(attempt.path.as_deref(), Some("/"));
        });
        click(ui, "file-crumb-1");
        view.read_with(ui, |s, _| {
            let attempt = s.files[&id].folders.attempt.as_ref().unwrap();
            assert_eq!(attempt.path.as_deref(), Some("/d90"));
        });
    }

    #[gpui::test]
    fn new_folders_and_renames_ask_for_a_name_and_wait_for_the_server(cx: &mut TestAppContext) {
        // Requests only progress while the test drives this runtime.
        let runtime = std::sync::Arc::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        );
        let (view, ui) = crate::ui_tests::setup_with_runtime(cx, runtime.clone());
        ui.simulate_resize(size(px(1200.), px(700.)));
        let id = view.update(ui, |s, cx| {
            let (_, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().folders.listing = listing(
                "/work",
                &[
                    ("docs", true, false),
                    ("a.txt", false, true),
                    ("b.txt", false, true),
                ],
            );
            id
        });
        redraw(ui);
        let new_folder: &'static str = Box::leak(format!("files-new-folder-{id}").into_boxed_str());
        let rename: &'static str = Box::leak(format!("files-rename-{id}").into_boxed_str());
        let dialog = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, cx| match &s.dialog {
                Some(super::Dialog::FileName {
                    change,
                    target,
                    input,
                    ..
                }) => Some((*change, target.clone(), input.read(cx).content.to_string())),
                _ => None,
            })
        };

        // Renaming needs exactly one selected entry and starts from its name.
        click(ui, rename);
        assert_eq!(dialog(ui), None);
        click(ui, "file-row-/work/a.txt");
        let command = Modifiers {
            platform: true,
            ..Default::default()
        };
        let b = ui.debug_bounds("file-row-/work/b.txt").unwrap().center();
        ui.simulate_click(b, command);
        redraw(ui);
        click(ui, rename);
        assert_eq!(dialog(ui), None);
        ui.simulate_click(b, command);
        redraw(ui);
        click(ui, rename);
        assert_eq!(
            dialog(ui),
            Some((
                super::FileChange::Rename,
                "/work/a.txt".into(),
                "a.txt".into()
            ))
        );
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert_eq!(dialog(ui), None);

        click(ui, new_folder);
        assert_eq!(
            dialog(ui),
            Some((super::FileChange::NewFolder, "/work".into(), String::new()))
        );
        ui.simulate_input("reports");
        ui.simulate_keystrokes("enter");
        redraw(ui);
        // A request in flight keeps the buttons disabled.
        view.read_with(ui, |s, _| {
            assert!(s.dialog.is_none());
            let tab = &s.files[&id];
            assert_eq!(
                (tab.busy, tab.error.as_deref()),
                (Some("files.working"), None)
            );
        });
        click(ui, new_folder);
        assert_eq!(dialog(ui), None);
        view.update(ui, |s, cx| {
            s.request_file_name(id, super::FileChange::NewFolder, cx)
        });
        assert_eq!(dialog(ui), None);

        // The fixture host refuses the connection, which Windows reports only after
        // a few seconds; the request then fails and the buttons are free again.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while view.read_with(ui, |s, _| s.files[&id].busy.is_some()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the refused request did not finish"
            );
            runtime
                .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(10)).await });
            redraw(ui);
        }
        view.read_with(ui, |s, _| {
            assert_eq!(s.files[&id].error.as_deref(), Some("Network"));
            assert!(
                s.file_change_target(id, super::FileChange::NewFolder)
                    .is_some()
            );
        });
        click(ui, new_folder);
        assert_eq!(
            dialog(ui),
            Some((super::FileChange::NewFolder, "/work".into(), String::new()))
        );
    }

    #[::core::prelude::v1::test]
    fn transfer_rows_show_percents_and_hide_staging_folders() {
        let job = |upload, staged: bool| super::Job {
            request: super::CopyRequest {
                upload,
                sources: vec![],
                destination: "/dest/folder".into(),
                name: None,
            },
            transfer: Default::default(),
            progress: Default::default(),
            temporary: staged.then(|| std::sync::Arc::new(tempfile::tempdir().unwrap())),
            open: None,
            #[cfg(target_os = "macos")]
            promise: None,
        };
        assert!(
            job(false, false)
                .location()
                .unwrap()
                .ends_with("/dest/folder")
        );
        assert_ne!(job(true, false).location(), job(false, false).location());
        assert_eq!(job(false, true).location(), None);
        assert_eq!(super::percent_label(Some(42), 7), "42%");
        let mut finished = job(false, false);
        finished.progress.done = true;
        let mut failed = job(false, false);
        failed.progress.done = true;
        failed.progress.error = Some("Cancelled".into());
        assert!(finished.finished() && !failed.finished() && !job(false, false).finished());
        let mut jobs = vec![job(false, false), job(false, false), job(false, false)];
        jobs[0].progress.queued = true;
        jobs[2].progress.queued = true;
        assert_eq!(
            (
                super::queue_position(&jobs, 0),
                super::queue_position(&jobs, 2)
            ),
            (1, 2)
        );
        assert_eq!(super::percent_label(None, 7), "7 B");
    }

    #[gpui::test]
    fn clearing_keeps_running_failed_and_cancelled_jobs(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        view.update(ui, |s, cx| {
            let (_, id) = files_tab(s, cx);
            let tab = s.files.get_mut(&id).unwrap();
            for (done, error) in [
                (true, None),
                (false, None),
                (true, Some("Denied")),
                (true, Some("Cancelled")),
                (true, None),
            ] {
                tab.jobs.push(super::Job {
                    request: super::CopyRequest {
                        upload: true,
                        sources: vec![],
                        destination: "/".into(),
                        name: None,
                    },
                    transfer: Default::default(),
                    progress: super::Progress {
                        done,
                        error: error.map(Into::into),
                        ..Default::default()
                    },
                    temporary: None,
                    open: None,
                    #[cfg(target_os = "macos")]
                    promise: None,
                });
            }
            tab.clear_finished();
            let left: Vec<_> = tab
                .jobs
                .iter()
                .map(|j| (j.progress.done, j.progress.error.as_deref()))
                .collect();
            assert_eq!(
                left,
                [
                    (false, None),
                    (true, Some("Denied")),
                    (true, Some("Cancelled"))
                ]
            );
        });
    }

    #[gpui::test]
    fn folders_select_with_modifiers_and_deletion_asks_first(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1200.), px(700.)));
        let id = view.update(ui, |s, cx| {
            let (_, id) = files_tab(s, cx);
            s.files.get_mut(&id).unwrap().folders.listing = listing(
                "/work",
                &[
                    ("first", true, false),
                    ("second", true, false),
                    ("a", false, true),
                    ("link", false, false),
                ],
            );
            id
        });
        redraw(ui);
        let command = Modifiers {
            platform: true,
            ..Default::default()
        };
        let click_with = |ui: &mut VisualTestContext, selector, modifiers| {
            let bounds = ui.debug_bounds(selector).unwrap();
            ui.simulate_click(bounds.center(), modifiers);
            redraw(ui);
        };
        let state = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, _| {
                let folders = &s.files[&id].folders;
                (
                    folders.selection(),
                    folders.downloadable(),
                    folders.attempt.is_some(),
                )
            })
        };
        click_with(ui, "file-row-/work/a", Modifiers::default());
        assert_eq!(state(ui), (vec!["/work/a".to_string()], true, false));
        click_with(ui, "file-row-/work/first", command);
        assert_eq!(
            state(ui),
            (vec!["/work/a".into(), "/work/first".into()], false, false)
        );
        click_with(
            ui,
            "file-row-/work/second",
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        assert_eq!(
            state(ui).0,
            ["/work/first", "/work/second"],
            "a shift range from the anchor folder skips nothing selectable"
        );
        click_with(ui, "file-row-/work/link", command);
        assert_eq!(state(ui).0, ["/work/first", "/work/second"]);

        click_with(ui, "files-delete-1", Modifiers::default());
        view.update(ui, |s, _| {
            let Some(super::Dialog::Delete {
                title,
                operation:
                    super::DeleteOp::Files {
                        id: target,
                        paths,
                        labels,
                        folders,
                    },
            }) = &s.dialog
            else {
                panic!("expected a file deletion confirmation");
            };
            assert_eq!(*target, id);
            assert_eq!(paths, &["/work/first", "/work/second"]);
            assert_eq!(labels, &["first/", "second/"]);
            assert!(*folders);
            assert!(title.contains('2'));
            s.dialog = None;
        });
        redraw(ui);

        click_with(ui, "file-row-/work/a", Modifiers::default());
        ui.simulate_keystrokes("delete");
        view.update(ui, |s, _| {
            let Some(super::Dialog::Delete {
                operation: super::DeleteOp::Files { paths, folders, .. },
                ..
            }) = &s.dialog
            else {
                panic!("expected the delete key to ask first");
            };
            assert_eq!(paths, &["/work/a"]);
            assert!(!*folders);
            s.dialog = None;
        });
        redraw(ui);

        click_with(ui, "file-row-/work/first", Modifiers::default());
        view.read_with(ui, |s, _| {
            let attempt = s.files[&id].folders.attempt.as_ref().unwrap();
            assert_eq!(attempt.path.as_deref(), Some("/work/first"));
        });
    }
}
