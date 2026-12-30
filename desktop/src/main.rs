#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod accent_ui;
mod agent_status_ui;
mod agent_ui;
mod app_info;
mod appearance;
mod cadence;
mod chrome;
mod cloud_sync;
mod composer;
mod file_picker;
mod files;
mod hierarchy;
mod host_dialog;
mod host_order;
mod host_tree;
mod i18n;
mod key_file;
mod launch_settings;
mod launcher;
mod launcher_accessibility;
#[cfg(any(target_os = "linux", test))]
mod linux_titlebar;
mod local_host;
mod modal;
mod native_tooltips;
mod notification_panel;
mod notifications;
mod pane_toolbar;
mod platform;
mod power;
mod preview;
mod rail_order;
mod resume;
#[cfg(debug_assertions)]
mod sample;
mod scrollbar;
mod selection_menu;
mod session_presets;
mod session_tabs;
mod settings;
mod settings_ui;
mod shell;
mod size_claim;
mod snackbar;
mod storage;
mod tab_menu;
mod terminal;
mod text_input;
mod theme;
mod ui_glyph;
mod ui_icons;
#[cfg(test)]
mod ui_tests;
mod vibe;
mod window_size;
#[cfg(target_os = "windows")]
mod windows_ime;
#[cfg(any(windows, test))]
mod windows_shutdown;
mod workspace;
mod workspace_ui;
use dgl_core::{
    command::Operation,
    connection::{Action, Connection, Phase},
    model::{AuthKind, Credential, HostProfile, LocalState},
    ssh,
};
use dgl_core::{i18n::t, tr};
use gpui::{prelude::*, *};
use native_tooltips::NativeTooltip;
use snackbar::{Recovery, Severity, SnackbarDuration, SnackbarRequest, SnackbarState};
use std::collections::{HashMap, HashSet};
use std::{cell::RefCell, rc::Rc};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use terminal::WindowTerminal as Terminal;
use text_input::TextInput;
use ui_glyph::ButtonLabel;
use ui_icons::UiIcon;
use workspace::{Axis, GroupId, Layout, TabId, Workspace};
actions!(dgl, [Quit]);
struct Tab {
    id: TabId,
    refresh: Option<u64>,
    host: HostProfile,
    connection: Arc<Connection>,
    terminal: Entity<Terminal>,
    last_sequence: u64,
    network_issue: bool,
    session_check: session_tabs::SessionCheck,
    session: Option<String>,
    /// The tmux session name shown on the tab's first line.
    session_name: Option<String>,
    /// The active window name and pane title shown beside the host badge.
    session_title: Option<String>,
    pending_target: Option<session_tabs::PendingTarget>,
    selecting: Option<(u64, session_tabs::PendingTarget)>,
    check_request: Option<u64>,
    created_session: Option<session_tabs::CreatedSession>,
    preset: Option<session_presets::Pending>,
}
#[derive(Clone)]
enum PromptOp {
    Session,
    Window(String),
    RenameSession(String),
    RenameWindow(String),
    RenamePane(String),
}
impl PromptOp {
    /// The name a rename replaces; empty for a new session or window, or a target gone.
    fn current_name(&self, remote: &dgl_core::model::RemoteState) -> String {
        match self {
            PromptOp::Session | PromptOp::Window(_) => None,
            PromptOp::RenameSession(id) => remote
                .sessions
                .iter()
                .find(|s| &s.id == id)
                .map(|s| &s.name),
            PromptOp::RenameWindow(id) => {
                remote.windows.iter().find(|w| &w.id == id).map(|w| &w.name)
            }
            PromptOp::RenamePane(id) => remote.panes.iter().find(|p| &p.id == id).map(|p| &p.title),
        }
        .cloned()
        .unwrap_or_default()
    }
}
#[derive(Clone)]
enum DeleteOp {
    DiscardEditor(files::EditorClose),
    Host(HostProfile),
    Remote(Arc<Connection>, Operation),
    Trust(String),
    /// Remote SFTP entries of one file tab; folders are removed with their contents.
    Files {
        id: workspace::FileId,
        paths: Vec<String>,
        labels: Vec<String>,
        folders: bool,
    },
    /// Closes an SFTP tab while its transfers still run.
    CloseFiles {
        tab: TabId,
        running: usize,
    },
}
#[derive(Clone)]
enum Dialog {
    Host {
        original: Option<HostProfile>,
        fields: Vec<Entity<TextInput>>,
        private_key: host_dialog::PrivateKey,
        key_auth: bool,
        favorite: bool,
        feedback: host_dialog::Feedback,
    },
    Prompt {
        title: String,
        connection: Arc<Connection>,
        operation: PromptOp,
        input: Entity<TextInput>,
    },
    Delete {
        title: String,
        operation: DeleteOp,
    },
    OpenFile(files::OpenRequest),
    Preview(preview::Preview),
    TerminalSelection(Rc<selection_menu::Menu>),
    TabMenu(tab_menu::Menu),
    /// A name for a new remote folder in `target`, or for the entry at `target`.
    FileName {
        title: String,
        id: workspace::FileId,
        change: files::FileChange,
        target: String,
        input: Entity<TextInput>,
    },
    /// Settings on `SettingsState::category`.
    Settings,
    LaunchEditor(launch_settings::Editor),
    Preset(session_presets::Editor),
    /// The terminal category's font list.
    TerminalFont,
    Agents(Arc<Connection>, String, Option<String>),
    AgentHooks(Arc<Connection>, String),
    Notifications,
    GeneralNotifications,
    /// The agent status popover of the active connection.
    AgentStatus,
    Compose(TabId),
}
// On Windows only main owns the runtime, so no UI destructor can wait for its
// blocking pool. Other platforms keep their existing window-scoped lifetime.
#[cfg(windows)]
type DesktopRuntime = tokio::runtime::Handle;
#[cfg(not(windows))]
type DesktopRuntime = Arc<tokio::runtime::Runtime>;

struct Desktop {
    vibe: vibe::Panel,
    runtime: DesktopRuntime,
    path: PathBuf,
    local: LocalState,
    tabs: Vec<Tab>,
    files: HashMap<workspace::FileId, files::FileBrowser>,
    downloads: files::Downloads,
    next_file_id: workspace::FileId,
    #[cfg(target_os = "linux")]
    linux_file_drag: files::LinuxDrag,
    #[cfg(windows)]
    windows_file_drag: files::WindowsDrag,
    workspace: Workspace,
    host_order: host_order::HostOrder,
    rail_order: rail_order::RailOrder,
    recent_local: local_host::Recent,
    recent_save: session_tabs::RecentSave,
    last_host_tab: HashMap<String, Vec<TabId>>,
    palette: theme::Palette,
    appearance: Option<appearance::Appearance>,
    accent_input: Entity<TextInput>,
    accent_error: bool,
    modal: modal::Modal,
    expanded: HashSet<String>,
    /// Tab-less session listings of expanded hosts, by host ID.
    probes: HashMap<String, host_tree::Probe>,
    menu: Option<String>,
    launcher: launcher::LaunchMenu,
    launch_access: launcher_accessibility::LauncherAccessibility,
    shortcut_target: Option<(GroupId, Option<TabId>)>,
    settings: settings::SettingsState,
    window_title: String,
    pointer: workspace_ui::PointerState,
    dialog: Option<Dialog>,
    composers: HashMap<TabId, composer::Composer>,
    composer_history: composer::History,
    snackbar: SnackbarState,
    focus: FocusHandle,
    agents: agent_ui::AgentState,
    resume: resume::ResumeDetector,
    size_focus: size_claim::FocusClaims,
    cloud_sync: cloud_sync::CloudSync,
    window_size: window_size::Tracker,
    chrome: chrome::Chrome,
}
fn button_box(button: Stateful<Div>) -> Stateful<Div> {
    button.px_2().py_1().flex_shrink_0().border_1()
}

impl Desktop {
    fn new(
        runtime: DesktopRuntime,
        path: PathBuf,
        initial_state: dgl_core::Result<LocalState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (local, error) = match initial_state {
            Ok(s) => (s, None),
            Err(e) => (
                LocalState::default(),
                Some(tr!("app.settings_read_failed", e)),
            ),
        };
        cx.spawn(async move |view, cx| {
            let mut pace = cadence::Cadence::default();
            let mut power = power::PowerSaving::default();
            let mut interval = cadence::ACTIVE;
            loop {
                let woken = cadence::sleep(interval).await;
                let Ok((active, foreground, mode)) = view.update(cx, |this, cx| {
                    let (active, foreground) = this.tick(cx);
                    let mode =
                        power::Mode::from_preference(&this.local.preferences.desktop_power_saving);
                    (active, foreground, mode)
                }) else {
                    break;
                };
                let now = std::time::Instant::now();
                if woken || active {
                    pace.mark(now);
                }
                interval = pace.interval(now, foreground, power.get(mode, now));
            }
        })
        .detach();
        notifications::initialize();
        if local.preferences.agent_notifications.os {
            notifications::authorize();
        }
        #[cfg(debug_assertions)]
        let notification_probe_at = (std::env::var("DGL_NOTIFICATION_PROBE").as_deref() == Ok("1"))
            .then(|| {
                notifications::authorize();
                dgl_core::agent::now_ms() + 20_000
            });
        let workspace = Workspace::new(Layout::load(&path.with_file_name("workspace-layout.json")));
        let recent_local = local_host::Recent::load(&path.with_file_name("local-session.json"));
        let host_order =
            host_order::HostOrder::load(&path.with_file_name("host-order.json"), &local.hosts);
        let rail_order = rail_order::RailOrder::load(&path.with_file_name(rail_order::FILE));
        let mut cloud_sync = cloud_sync::CloudSync::load(&path.with_file_name("cloud-sync.json"));
        if error.is_some() {
            cloud_sync.block_invalid_local();
        }
        let accent_value = local
            .preferences
            .accent
            .custom_color
            .as_deref()
            .unwrap_or("#2468C9");
        let accent_input = cx.new(|cx| TextInput::new(accent_value, "#RRGGBB", false, cx));
        cx.observe(&accent_input, |s, _, cx| {
            s.accent_error = false;
            cx.notify();
        })
        .detach();
        cx.set_global(terminal::fonts::TerminalFace::resolve(
            &local.preferences.terminal_font_family,
            cx.text_system(),
        ));
        let window_size = window_size::Tracker::new(path.with_file_name("window.json"));
        #[cfg(not(windows))]
        {
            cx.on_app_quit(|s, cx| {
                s.close_file_browsers();
                s.flush_recent();
                s.flush_drafts(cx);
                async {}
            })
            .detach();
            // The window can also close before the app quits. Drop can't read the inputs.
            cx.on_release(|s, cx| s.flush_drafts(cx)).detach();
        }
        let mut snackbar = SnackbarState::default();
        if let Some(error) = error {
            snackbar.show_snackbar_with_duration(error, SnackbarDuration::Long);
        }
        Self {
            runtime,
            vibe: vibe::Panel::with_layout(&path),
            path,
            composer_history: composer::History::new(local.preferences.composer_history_limit),
            local,
            tabs: vec![],
            files: HashMap::new(),
            downloads: Default::default(),
            next_file_id: 1,
            #[cfg(target_os = "linux")]
            linux_file_drag: Default::default(),
            #[cfg(windows)]
            windows_file_drag: Default::default(),
            workspace,
            host_order,
            rail_order,
            recent_local,
            recent_save: Default::default(),
            last_host_tab: HashMap::new(),
            palette: theme::Palette::new(true),
            appearance: None,
            accent_input,
            accent_error: false,
            modal: modal::Modal::default(),
            expanded: HashSet::new(),
            probes: HashMap::new(),
            menu: None,
            launcher: launcher::LaunchMenu::default(),
            launch_access: Default::default(),
            shortcut_target: None,
            settings: settings::SettingsState::default(),
            window_title: String::new(),
            pointer: Default::default(),
            dialog: None,
            composers: HashMap::new(),
            snackbar,
            focus: cx.focus_handle(),
            agents: agent_ui::AgentState {
                #[cfg(debug_assertions)]
                probe_at: notification_probe_at,
                ..Default::default()
            },
            resume: Default::default(),
            size_focus: Default::default(),
            cloud_sync,
            window_size,
            chrome: Default::default(),
        }
    }
    /// Opt-in tmux buffer copying runs only while a DGL window is active, so a remote
    /// program cannot replace the clipboard while the user works elsewhere.
    fn sync_paste_buffers(&self, foreground: bool, cx: &mut Context<Self>) {
        let enabled = foreground && self.local.preferences.desktop_tmux_buffer_clipboard;
        // Every control client of a server sees each buffer change. One ready tab per
        // server reads it, so a late duplicate cannot replace a newer clipboard.
        let mut servers = Vec::new();
        for tab in &self.tabs {
            let state = tab.connection.state();
            let server = size_claim::TmuxServer::new(&tab.host, state.fingerprint.as_deref());
            let owner = enabled && state.phase == Phase::Ready && !servers.contains(&server);
            if owner {
                servers.push(server);
            }
            tab.connection.set_paste_buffer_sync_enabled(owner);
            // OSC 52 may already have written the same copy.
            if let Some(text) = tab.connection.take_clipboard_text()
                && cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref()
                    != Some(text.as_str())
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }
    fn sync_title_updates(&self, foreground: bool) {
        for tab in &self.tabs {
            tab.connection.set_title_updates_enabled(
                self.workspace.title_updates_enabled(tab.id, foreground),
            );
        }
    }
    /// The screen focused last owns the tmux window size: each of `tabs` (visible
    /// ones) claims its window, the focused one last. A reconnect with ignore-size
    /// still needs a claim once it is attached.
    fn send_focus_claims(&mut self, tabs: &[TabId], cx: &mut Context<Self>) {
        let order = size_claim::claim_order(tabs, self.workspace.selected(), |id| {
            let tab = self.tabs.iter().find(|t| t.id == id)?;
            let state = tab.connection.state();
            size_claim::ServerWindow::new(
                &tab.host,
                state.fingerprint.as_deref(),
                state.window.as_deref(),
            )
        });
        for id in order {
            let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
                continue;
            };
            let state = tab.connection.state();
            // The first attach already takes the window. A second forced claim
            // would insert a full listing ahead of the first resize or key.
            if state.generation.connection == 1
                && (state.pane.is_none()
                    || (state.phase == Phase::Restoring
                        && (state.retry.connecting || tab.selecting.is_some())))
            {
                continue;
            }
            if let Err(e) = tab.terminal.update(cx, |t, _| t.claim_size())
                && size_claim::defers_focus_claim(&e)
            {
                let ready = tab.connection.state().phase == Phase::Ready;
                self.size_focus.defer(id, ready, std::time::Instant::now());
            }
        }
    }
    /// Returns (activity that keeps the frame rate, whether a window is active).
    fn tick(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        self.poll_vibe(cx);
        self.tick_drafts(std::time::Instant::now(), cx);
        let foreground = cx.windows().into_iter().any(|h| {
            cx.update_window(h, |_, w, _| w.is_window_active())
                .unwrap_or(false)
        });
        if foreground && self.showing_vibe() {
            self.vibe.tick_progress(cx);
        }
        self.sync_title_updates(foreground);
        self.sync_paste_buffers(foreground, cx);
        let resumed = self.resume.update(foreground, SystemTime::now());
        // Waking from sleep while active is a focus event: the user is back here.
        if self
            .size_focus
            .update(foreground, self.workspace.selected(), resumed)
        {
            let visible = self.terminal_tabs();
            self.send_focus_claims(&visible, cx);
        }
        if resumed {
            let mut checked = HashSet::new();
            for tab in &mut self.tabs {
                let state = tab.connection.state();
                if !checked.insert(state.handle) {
                    continue;
                }
                let local = tab.host.id == local_host::ID;
                if state.retry_exhausted() || (!local && self.resume.check_transport) {
                    if let Ok(id) = tab.connection.action(Action::CheckConnection) {
                        tab.check_request = Some(id);
                        tab.terminal.update(cx, |t, cx| t.discard_held_input(cx));
                    }
                } else if local
                    && matches!(state.phase, Phase::Selecting | Phase::MissingSession)
                    && tab.refresh.is_none()
                {
                    // Attached local clients already receive mux events and focus
                    // claims. Only a session browser needs a fresh listing.
                    tab.refresh = tab.connection.action(Action::Refresh).ok();
                }
            }
            if self.resume.check_transport {
                for probe in self.probes.values_mut() {
                    probe.resume();
                }
            }
        }
        #[cfg(debug_assertions)]
        if self
            .agents
            .probe_at
            .is_some_and(|at| dgl_core::agent::now_ms() >= at)
        {
            self.agents.probe_at = None;
            let notice = dgl_core::agent::Notice {
                endpoint: "native-probe".into(),
                read: false,
                chat: None,
                event: dgl_core::agent::AgentEvent {
                    id: "native-probe".into(),
                    seq: 1,
                    server: "probe".into(),
                    run: "probe".into(),
                    actor: "parent".into(),
                    session: "$0".into(),
                    window: "@0".into(),
                    pane: "%0".into(),
                    agent: dgl_core::agent::Agent::Codex,
                    kind: dgl_core::agent::Kind::Response,
                    event: "Stop (native notification probe)".into(),
                    at: dgl_core::agent::now_ms(),
                },
            };
            self.agents.inbox.recent.push_front(notice.clone());
            eprintln!(
                "DGL_NOTIFICATION_PROBE_REQUESTED={}",
                notifications::show(&notice, notifications::title(&notice, None))
            );
            cx.notify();
        }
        self.tick_shortcut_drag(cx);
        self.tick_agents(cx);
        if matches!(self.dialog, Some(Dialog::AgentStatus))
            && !self.hud_state().is_some_and(|state| {
                state
                    .agents
                    .foreground_status(
                        state.session.as_deref(),
                        state.pane.as_deref(),
                        dgl_core::agent::now_ms(),
                    )
                    .is_some()
            })
        {
            self.dismiss_dialog(cx);
        }
        self.tick_cloud_sync(cx);
        let mut changed = self.tick_files(cx);
        let mut created = Vec::new();
        let mut project_terminals = vec![];
        let mut listings = Vec::new();
        // Drags autoscroll and snackbar gauges animate from this loop.
        let mut active = resumed || cx.has_active_drag() || self.snackbar.is_timed();
        let scroll_assist = dgl_core::scroll::ScrollAssist::from_preference(
            &self.local.preferences.terminal_scroll_assist,
        );
        for tab in &mut self.tabs {
            active |= tab.terminal.update(cx, |t, cx| {
                t.scroll_assist = scroll_assist;
                t.tick(cx)
            });
            let state = tab.connection.state();
            if state.network_notice() {
                if !tab.network_issue {
                    self.snackbar.show(
                        SnackbarRequest::new(
                            format!(
                                "{} · {}",
                                tab.host.alias,
                                if tab.host.id == local_host::ID {
                                    t("connection.local_control_lost")
                                } else {
                                    t("connection.network_connection_lost")
                                }
                            ),
                            SnackbarDuration::Short,
                        ),
                        Some((tab.id, Recovery::Network)),
                    );
                    tab.network_issue = true;
                    changed = true;
                }
            } else if Recovery::Network.finished(&state) {
                tab.network_issue = false;
            }
            if let Some(pending) = tab.preset.as_mut()
                && let Err(error) = pending.submit_if_ready(&tab.connection, &state)
            {
                if error != dgl_core::Error::StaleGeneration {
                    self.snackbar.show_snackbar(pending.error(error));
                }
                tab.preset = None;
                changed = true;
            }
            if let Err(e) = tab.submit_target(&state) {
                self.snackbar
                    .show_snackbar(tr!("app.target_select_failed", e));
            }
            let updated = state.sequence != tab.last_sequence;
            if updated {
                tab.update_session(&state);
                if state.session_list_revision > 0 && state.browses_sessions() {
                    listings.push((tab.host.clone(), state.clone()));
                }
                tab.last_sequence = state.sequence;
                changed = true;
            }
            // Agent polls also advance the sequence. Only the most recently selected
            // tab of each host owns its resume target, including on a local tab switch.
            if updated
                && state.phase == Phase::Ready
                && self
                    .last_host_tab
                    .get(&tab.host.id)
                    .and_then(|ids| ids.last())
                    == Some(&tab.id)
            {
                if tab.host.id == local_host::ID {
                    if self.recent_local.session != state.session
                        || self.recent_local.pane != state.pane
                    {
                        self.recent_local = local_host::Recent {
                            session: state.session.clone(),
                            pane: state.pane.clone(),
                        };
                        self.recent_save.local = true;
                        self.recent_save.defer();
                    }
                } else if let Some(host) = self
                    .local
                    .hosts
                    .iter_mut()
                    .find(|h| session_tabs::same_host(h, &tab.host))
                {
                    if host.last_session != state.session || host.last_pane != state.pane {
                        host.last_session = state.session.clone();
                        host.last_pane = state.pane.clone();
                        self.recent_save.hosts = true;
                        self.recent_save.defer();
                    }
                    host.last_connected = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as i64;
                }
            }
            for result in tab.connection.completions() {
                if tab.check_request == Some(result.request_id) {
                    tab.check_request = None;
                    // The connection state already reports a lost transport.
                    if result.error == Some(dgl_core::Error::Network) {
                        continue;
                    }
                }
                if let Some((_, target)) = tab.selecting.take_if(|(id, _)| *id == result.request_id)
                {
                    let current = tab.connection.state();
                    if result.error.is_some() {
                        tab.release_selection(&current);
                    } else if let Err(e) = tab.finish_target(target, &current) {
                        self.snackbar
                            .show_snackbar(tr!("connection.request_failed", e));
                    }
                    if let Err(e) = tab.submit_target(&current) {
                        self.snackbar
                            .show_snackbar(tr!("app.target_select_failed", e));
                    }
                    changed = true;
                }
                if let Some((scope, generation)) = self
                    .vibe
                    .creating
                    .remove(&(state.handle, result.request_id))
                {
                    if generation == state.generation.connection
                        && let Some(session) = result.value
                    {
                        project_terminals.push((
                            tab.connection.clone(),
                            generation,
                            session,
                            scope,
                        ));
                    } else {
                        self.snackbar.show_snackbar(t("vibe.stale"));
                    }
                    changed = true;
                    continue;
                }
                if session_presets::directory_result(&mut self.dialog, &state, &result, cx) {
                    changed = true;
                    continue;
                }
                if let Some(pending) = tab.preset.take_if(|p| p.request == Some(result.request_id))
                {
                    let generation = tab.connection.state().generation.connection;
                    if generation == pending.generation {
                        if let Some(session) = result.value {
                            created.push((tab.connection.clone(), generation, session));
                        } else if let Some(error) = result.error {
                            self.snackbar.show_snackbar(pending.error(error));
                        }
                    }
                    changed = true;
                    continue;
                }
                if composer::complete(
                    &mut self.composers,
                    &mut self.composer_history,
                    &mut self.dialog,
                    tab,
                    self.workspace.selected() == Some(tab.id),
                    &result,
                    cx,
                ) {
                    changed = true;
                    continue;
                }
                if tab.refresh == Some(result.request_id) {
                    tab.refresh = None;
                    changed = true;
                }
                // A session created from this tab opens like a click on its row.
                if let Some(c) = tab
                    .created_session
                    .take_if(|c| c.request == result.request_id)
                    && result.error.is_none()
                {
                    let state = tab.connection.state();
                    if let Some(session) = c.resolve(&state.remote.sessions) {
                        created.push((
                            tab.connection.clone(),
                            state.generation.connection,
                            session,
                        ));
                    }
                }
                let input = match tab.terminal.update(cx, |t, cx| {
                    t.complete(result.request_id, result.error.as_ref(), cx)
                }) {
                    // Size claims are best effort and never reported.
                    terminal::InputCompletion::Quiet => continue,
                    terminal::InputCompletion::DeferFocus => {
                        self.size_focus.defer(
                            tab.id,
                            state.phase == Phase::Ready,
                            std::time::Instant::now(),
                        );
                        continue;
                    }
                    terminal::InputCompletion::Input => true,
                    terminal::InputCompletion::Other => false,
                };
                if let Some(e) = result.error
                    && (input
                        || !matches!(
                            e,
                            dgl_core::Error::Cancelled | dgl_core::Error::StaleGeneration
                        ))
                {
                    if input {
                        tab.terminal.update(cx, |t, _| t.reject_input(e));
                    } else {
                        self.snackbar.show_snackbar_with_duration(
                            tr!("connection.request_failed", e),
                            SnackbarDuration::Normal,
                        );
                    }
                    changed = true;
                }
            }
        }
        for (connection, generation, session, scope) in project_terminals {
            if let Some(id) =
                self.select_session_tab(&connection, generation, &session, None, None, cx)
            {
                self.vibe.attached(scope, id);
                changed = true;
            }
        }
        for (connection, generation, session) in created {
            if self
                .select_session_tab(&connection, generation, &session, None, None, cx)
                .is_some()
            {
                self.focus_active_tab(cx);
                changed = true;
            }
        }
        let (probes_changed, probe_created) = self.tick_probes(&mut listings, cx);
        changed |= probes_changed;
        for (host, state, session) in probe_created {
            if self
                .route_session(host, &session, None, None, &state, cx)
                .is_some()
            {
                self.focus_active_tab(cx);
                changed = true;
            }
        }
        changed |= self.reconcile_session_tabs(&listings, cx);
        // Deferred focus claims of tabs still visible, once their connection is back.
        let visible = self.terminal_tabs();
        let due = self
            .size_focus
            .due(&visible, std::time::Instant::now(), |id| {
                let tab = self.tabs.iter().find(|t| t.id == id)?;
                Some(tab.connection.state().phase == Phase::Ready)
            });
        if !due.is_empty() {
            self.send_focus_claims(&due, cx);
            active = true;
        }
        for tab in &self.tabs {
            if let Some(error) = tab.terminal.update(cx, |t, _| t.notice.take()) {
                let blocked = !tab.connection.state().accepts_input();
                self.snackbar
                    .show(error, blocked.then_some((tab.id, Recovery::Input)));
                changed = true;
            }
        }
        if let Some((tab_id, recovery)) = self.snackbar.current.as_ref().and_then(|n| n.pending)
            && self
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .is_none_or(|tab| recovery.finished(&tab.connection.state()))
        {
            self.snackbar.resolve(std::time::Instant::now());
        }
        if let Some(at) = self.agents.next_age_update
            && dgl_core::agent::now_ms() >= at
        {
            self.agents.next_age_update = None;
            changed = true;
        }
        let now = std::time::Instant::now();
        if self.recent_save.due.is_some_and(|at| now >= at) {
            changed |= !self.flush_recent();
        }
        changed |= self.snackbar.tick(now);
        if changed {
            cx.notify();
        }
        (active || changed, foreground)
    }
    fn save(&mut self) -> bool {
        self.reconcile_hosts();
        match self.local.save(&self.path) {
            Ok(()) => {
                self.recent_save.hosts = false;
                true
            }
            Err(e) => {
                self.snackbar.show_snackbar_with_duration(
                    tr!("app.settings_save_failed", e),
                    SnackbarDuration::Long,
                );
                false
            }
        }
    }
    fn open(&mut self, host: HostProfile, cx: &mut Context<Self>) {
        if let Some(id) = self.host_tab(&host.id) {
            self.activate_tab(id);
            return;
        }
        self.start_tab(host, cx);
    }
    fn start_tab(&mut self, host: HostProfile, cx: &mut Context<Self>) -> Option<TabId> {
        if host.last_session.is_none()
            && let Some(id) = self.take_probe_tab(&host, None, cx)
        {
            cx.notify();
            return Some(id);
        }
        let id = self
            .credentials(&host, cx)
            .map(|(credential, trusted)| self.create_tab(host, credential, trusted, cx));
        cx.notify();
        id
    }
    /// The host's stored credential and trusted key; a missing or unreadable one is
    /// reported to the user instead.
    fn credentials(
        &mut self,
        host: &HostProfile,
        cx: &mut Context<Self>,
    ) -> Option<(Credential, Option<String>)> {
        if local_host::Target::of(host) == local_host::Target::Local {
            return Some((Credential::default(), None));
        }
        let saved = storage::read_optional(&host.credential_ref);
        if matches!(saved, Ok(None)) {
            self.edit(Some(host.clone()), cx);
            self.snackbar
                .caution(t("host.credentials_hint"), SnackbarDuration::Long);
            cx.notify();
            return None;
        }
        let endpoint = host.endpoint();
        let result = (|| -> Result<_, storage::TrustError> {
            let credential = saved?.ok_or(dgl_core::Error::Storage)?;
            let trusted = match self.local.trust.get(&endpoint) {
                Some(expected) => Some(storage::verified_trust(
                    expected,
                    storage::read_optional(&storage::trust_ref(&endpoint)),
                )?),
                None => None,
            };
            Ok((credential, trusted))
        })();
        result
            .inspect_err(|e| {
                let message = match e {
                    storage::TrustError::Mismatch => {
                        t("connection.trust_record_mismatch").to_string()
                    }
                    storage::TrustError::Storage(e) => {
                        tr!(
                            "app.secure_storage_open_failed_detail",
                            storage::describe(&e)
                        )
                    }
                };
                self.snackbar
                    .show_snackbar_with_duration(message, SnackbarDuration::Long);
            })
            .ok()
    }
    fn active_tab(&self) -> Option<&Tab> {
        let id = self.workspace.selected()?;
        self.tabs.iter().find(|t| t.id == id)
    }
    /// The terminal the workspace is about: the active tab's, or on an SFTP tab the one of
    /// its session or host.
    fn context_tab(&self) -> Option<&Tab> {
        self.active_tab().or_else(|| {
            let files = self.active_files()?;
            let (host, session) = self.files[&files].source();
            let id = session
                .and_then(|session| self.session_tab(&host.id, session))
                .or_else(|| self.host_tab(&host.id))?;
            self.tabs.iter().find(|t| t.id == id)
        })
    }
    /// The host and session of the active tab, a terminal or an SFTP browser.
    fn active_source(&self) -> Option<(&HostProfile, Option<&str>)> {
        self.active_tab()
            .map(|tab| (&tab.host, tab.session.as_deref()))
            .or_else(|| Some(self.files[&self.active_files()?].source()))
    }
    fn on_active_host(&self, host: &str) -> bool {
        self.active_source().is_some_and(|(h, _)| h.id == host)
    }
    /// Closes a terminal or an SFTP tab; transfers in an SFTP tab stop.
    fn close_tab(&mut self, id: TabId) {
        if let Some(files) = self.tab_files(id) {
            self.close_file_browser(files);
        } else if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
            self.composers.remove(&id);
            if matches!(self.dialog, Some(Dialog::Compose(tab)) if tab == id) {
                self.dialog = None;
            }
            let tab = self.tabs.remove(index);
            if let Some(history) = self.last_host_tab.get_mut(&tab.host.id) {
                history.retain(|t| *t != id);
            }
            self.release(tab.connection);
        } else {
            return;
        }
        self.workspace.close(id);
        if let Some(selected) = self.workspace.selected() {
            self.activate_tab(selected);
        }
    }
    fn release(&self, connection: Arc<Connection>) {
        connection.close();
        self.runtime.spawn(async move {
            connection.join().await;
        });
    }
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.workspace.selected() {
            self.reconnect_tab(id, cx);
        }
    }
    fn reconnect_tab(&mut self, id: TabId, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) {
            let mut host = self
                .local
                .hosts
                .iter()
                .find(|h| h.id == tab.host.id)
                .cloned()
                .unwrap_or_else(|| tab.host.clone());
            let state = tab.connection.state();
            host.last_session = tab.session.clone();
            host.last_pane = if state.session == tab.session {
                state.pane.clone().or(host.last_pane)
            } else {
                None
            };
            if let Some((credential, trusted)) = self.credentials(&host, cx) {
                self.replace_connection(id, host, credential, trusted, cx);
            }
            cx.notify();
        }
    }
    fn save_layout(&mut self) {
        if let Err(e) = self
            .workspace
            .layout
            .save(&self.path.with_file_name("workspace-layout.json"))
        {
            self.snackbar.show_snackbar_with_duration(
                tr!("app.layout_save_failed", e),
                SnackbarDuration::Long,
            );
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(files) = self.active_files() {
            self.refresh_files(files, cx);
        } else if let Some(id) = self.workspace.selected()
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && tab.refresh.is_none()
        {
            match tab.connection.action(Action::Refresh) {
                Ok(request) => tab.refresh = Some(request),
                Err(e) => self.snackbar.show_snackbar(tr!("app.fetch_failed", e)),
            }
        }
    }
    fn prompt(&mut self, title: &str, operation: PromptOp, cx: &mut Context<Self>) {
        if let Some(connection) = self.context_tab().map(|t| t.connection.clone()) {
            self.prompt_on(connection, title, operation, cx);
        }
    }
    /// A name prompt for an operation on `connection`, a tab's or a host probe's.
    fn prompt_on(
        &mut self,
        connection: Arc<Connection>,
        title: &str,
        operation: PromptOp,
        cx: &mut Context<Self>,
    ) {
        // A rename starts from the current name.
        let current = operation.current_name(&connection.state().remote);
        self.dialog = Some(Dialog::Prompt {
            title: title.into(),
            connection,
            operation,
            input: cx.new(|cx| TextInput::selected(&current, t("common.name"), cx)),
        });
    }
    fn submit(&mut self, connection: &Arc<Connection>, action: Action) {
        if let Err(e) = connection.action(action) {
            self.snackbar
                .show_snackbar(tr!("connection.request_failed", e));
        }
    }
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Delete { operation, .. }) = self.dialog.clone() {
            let result = match operation {
                DeleteOp::DiscardEditor(target) => return self.discard_editor(target, cx),
                DeleteOp::Host(host) => storage::delete(&host.credential_ref).map(|_| {
                    self.local.hosts.retain(|h| h.id != host.id);
                    self.local.session_presets.remove(&host.id);
                    self.save();
                }),
                DeleteOp::Trust(endpoint) => {
                    storage::delete(&storage::trust_ref(&endpoint)).map(|_| {
                        self.local.trust.remove(&endpoint);
                        self.save();
                    })
                }
                DeleteOp::Remote(connection, operation) => {
                    connection.action(Action::Manage { operation }).map(|_| ())
                }
                DeleteOp::Files { id, paths, .. } => {
                    self.delete_files(id, paths, cx);
                    Ok(())
                }
                DeleteOp::CloseFiles { tab, .. } => {
                    self.dialog = None;
                    self.finish_close(tab, cx);
                    Ok(())
                }
            };
            if let Err(e) = result {
                self.snackbar
                    .show_snackbar(tr!("app.delete_failed", storage::describe(&e)))
            } else {
                self.dialog = None;
            }
        }
    }
    fn button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<ButtonLabel>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let button = self.button_base(id, cx, action);
        self.labelled(button, label)
    }
    /// An icon-only button whose tooltip differs from the icon's default description.
    fn icon_button(
        &self,
        id: impl Into<SharedString>,
        icon: UiIcon,
        tooltip: impl Into<String>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let button = self.button_base(id, cx, action);
        self.icon_labelled(button, icon, tooltip)
    }
    /// An element takes one tooltip only, so callers must not add a second one.
    fn icon_labelled(
        &self,
        button: Stateful<Div>,
        icon: UiIcon,
        tooltip: impl Into<String>,
    ) -> Stateful<Div> {
        button
            .flex()
            .items_center()
            .justify_center()
            .native_tooltip(tooltip)
            .child(
                div()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(icon.render(self.palette.fg)),
            )
    }
    fn labelled(&self, button: Stateful<Div>, label: impl Into<ButtonLabel>) -> Stateful<Div> {
        match label.into() {
            ButtonLabel::Text(text) => self.outlined(button).child(text),
            ButtonLabel::Icon(icon) => self.icon_labelled(button, icon, icon.description()),
            ButtonLabel::IconText(icon, text) => self
                .outlined(button)
                .flex()
                .items_center()
                .gap_1()
                .child(icon.render(
                    if matches!(
                        icon,
                        UiIcon::RadioSelected | UiIcon::CheckboxChecked | UiIcon::Star
                    ) {
                        self.palette.accent
                    } else {
                        self.palette.fg
                    },
                ))
                .child(text),
        }
    }
    /// The accent bar of the current tab's explorer row, laid over a `relative` row so its
    /// content does not move.
    fn current_mark(&self, selector: String) -> Div {
        div()
            .debug_selector(move || selector.clone())
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(3.))
            .bg(rgb(self.palette.accent))
    }
    /// Text buttons keep a visible outline so they read as buttons; icon-only ones stay bare.
    fn outlined(&self, button: Stateful<Div>) -> Stateful<Div> {
        button
            .rounded_sm()
            .border_color(rgb(self.palette.control_border))
    }
    /// The box of `button_base` for a control that only shows its state.
    fn still_button(&self, id: impl Into<SharedString>) -> Stateful<Div> {
        button_box(div().id(ElementId::Name(id.into()))).border_color(gpui::transparent_black())
    }
    fn button_base(
        &self,
        id: impl Into<SharedString>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.styled_button(id, cx, action, false)
    }
    fn styled_button(
        &self,
        id: impl Into<SharedString>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        bottom: bool,
    ) -> Stateful<Div> {
        let id = id.into();
        let palette = self.palette;
        let focus = self.modal.building.then(|| self.modal.button(&id, cx));
        // The settings navigation sits outside the tracked detail scroll and reveals
        // its items in its own scroll.
        let nav = id.starts_with("settings-nav-");
        let reveal = focus.clone().filter(|_| {
            !matches!(
                id.as_ref(),
                "cancel-dialog" | "save-host" | "close-notifications" | "close-agent-status"
            )
        });
        let button = div()
            .when_some(reveal, |d, focus| {
                if nav {
                    d.on_children_prepainted(self.settings.reveal_nav_on_focus(focus))
                } else {
                    d.on_children_prepainted(self.modal.reveal_on_focus(focus))
                }
            })
            .id(ElementId::Name(id.clone()));
        button_box(button)
            .debug_selector(|| id.to_string())
            .cursor_pointer()
            .hover(move |s| {
                let s = s.bg(rgb(palette.selection)).text_color(rgb(palette.fg));
                if bottom {
                    s.border_color(rgb(palette.selection))
                } else {
                    s
                }
            })
            .when_some(focus, |d, focus| d.track_focus(&focus))
            .when(bottom, |d| d.focusable())
            .focus(move |s| {
                s.bg(rgb(palette.selection))
                    .text_color(rgb(palette.fg))
                    .border_color(rgb(if bottom {
                        palette.selection
                    } else {
                        palette.accent
                    }))
            })
            .border_color(if bottom {
                rgb(palette.bg).into()
            } else {
                gpui::transparent_black()
            })
            .when(bottom, |d| d.bg(rgb(palette.bg)))
            .on_click(cx.listener(move |v, _, w, cx| {
                action(v, w, cx);
                cx.stop_propagation();
                cx.notify();
            }))
    }
    fn input_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.styled_button(id, cx, action, true).child(label.into())
    }
    fn accept_name(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Prompt {
            connection,
            operation,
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
        let created = matches!(operation, PromptOp::Session).then(|| name.clone());
        let operation = match operation {
            PromptOp::Session => Operation::NewSession { name },
            PromptOp::Window(target) => Operation::NewWindow { target, name },
            PromptOp::RenameSession(target) => Operation::RenameSession { target, name },
            PromptOp::RenameWindow(target) => Operation::RenameWindow { target, name },
            PromptOp::RenamePane(target) => Operation::RenamePane { target, name },
        };
        match connection.action(Action::Manage { operation }) {
            Ok(request) => {
                self.dialog = None;
                if let Some(name) = created {
                    let pending = session_tabs::CreatedSession::new(request, name, &connection);
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| Arc::ptr_eq(&t.connection, &connection))
                    {
                        tab.created_session = Some(pending);
                    } else if let Some(probe) = self.probes.values_mut().find(|p| {
                        p.connection
                            .as_ref()
                            .is_some_and(|c| Arc::ptr_eq(c, &connection))
                    }) {
                        probe.used = std::time::Instant::now();
                        probe.created = Some(pending);
                    }
                }
            }
            Err(e) => self
                .snackbar
                .caution(tr!("app.check_name", e), SnackbarDuration::Normal),
        }
    }

    fn theme(&mut self, value: &str, cx: &mut Context<Self>) {
        self.local.preferences.theme = value.into();
        self.save();
        cx.notify();
    }
    fn language(&mut self, value: &str, cx: &mut Context<Self>) {
        self.local.preferences.language = value.into();
        dgl_core::i18n::configure(value, &i18n::system_locale());
        self.save();
        cx.notify();
    }
}
#[cfg(not(windows))]
impl Drop for Desktop {
    fn drop(&mut self) {
        self.flush_recent();
        self.close_file_browsers();
        for tab in &self.tabs {
            tab.connection.close();
        }
        self.runtime.block_on(async {
            for tab in &self.tabs {
                tab.connection.join().await;
            }
        });
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(not(target_os = "macos"))]
        self.drive_file_drag(window, cx);
        let dark = match self.local.preferences.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        let dark = self.appearance.as_ref().map_or(dark, |a| a.dark);
        let palette = theme::Palette::with_accent(
            dark,
            &self.local.preferences.accent,
            self.appearance.as_ref().and_then(|a| a.accent),
        );
        self.chrome.stale = self.palette != palette;
        self.palette = palette;
        self.sync_title_updates(window.is_window_active());
        self.sync_launcher(window, cx);
        if let Some(Dialog::TerminalSelection(menu)) = &self.dialog
            && (!window.is_window_active() || !menu.current(self))
        {
            self.dismiss_dialog(cx);
        }
        if let Some(Dialog::TabMenu(menu)) = &mut self.dialog
            && let left = menu.window_left(window)
            && let menu = *menu
            && (left || !menu.current(self, window))
        {
            self.dismiss_dialog(cx);
        }
        let bg = self.palette.bg;
        if self.dialog.is_none() {
            self.modal.restore(window);
            if window.focused(cx).is_none() {
                window.focus(&self.focus);
            }
        }
        let shortcut_target = Some((self.workspace.active, self.workspace.selected()));
        let showing_vibe = self.showing_vibe();
        let clear_modifiers = showing_vibe
            || self.shortcut_target != shortcut_target
            || self.dialog.is_some()
            || self.launcher.opened.is_some()
            || !window.is_window_active();
        self.shortcut_target = shortcut_target;
        for tab in &self.tabs {
            let terminal = self.vibe.terminal_visible(tab.id);
            tab.terminal.update(cx, |t, cx| {
                t.enabled = self.dialog.is_none() && (!showing_vibe || terminal);
                if clear_modifiers {
                    t.clear_modifiers(cx);
                }
            });
        }
        if matches!(self.dialog, Some(Dialog::GeneralNotifications)) {
            self.snackbar.mark_read();
        }
        self.agents.next_age_update = None;
        self.launch_access.begin_frame();
        let mut root = self.render_workspace(window, cx);
        // Vibe resolves the selected tab and applies incoming chat names during layout.
        let title = self.app_window_title();
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }
        if let Some(dialog) = self.dialog.clone() {
            let (kind, inputs) = match &dialog {
                Dialog::Host {
                    fields, key_auth, ..
                } => ("host", host_dialog::focus_inputs(fields, *key_auth)),
                Dialog::Prompt { input, .. } | Dialog::FileName { input, .. } => {
                    ("prompt", vec![input.clone()])
                }
                Dialog::Delete { .. } => ("delete", vec![]),
                Dialog::OpenFile(_) => ("open-file", vec![]),
                Dialog::Preview(_) => ("preview", vec![]),
                Dialog::TerminalSelection(_) => ("terminal-selection", vec![]),
                Dialog::TabMenu(_) => ("tab-menu", vec![]),
                Dialog::Settings => (self.settings.category.kind(), vec![]),
                Dialog::LaunchEditor(edit) => ("launch-editor", edit.inputs()),
                Dialog::Preset(edit) => (
                    "preset-editor",
                    vec![edit.name.clone(), edit.directory.clone()],
                ),
                Dialog::TerminalFont => ("terminal-font", vec![]),
                Dialog::Agents(..) => ("agents", vec![]),
                Dialog::AgentHooks(..) if self.agents.hud.choices.is_some() => {
                    ("agent-review", vec![])
                }
                Dialog::AgentHooks(..) => ("agent-hooks", vec![]),
                Dialog::Notifications => ("notifications", vec![]),
                Dialog::GeneralNotifications => ("general-notifications", vec![]),
                Dialog::AgentStatus => ("agent-status", vec![]),
                Dialog::Compose(id) => self.composers[id].modal(),
            };
            for input in &inputs {
                input.update(cx, |i, _| i.palette = self.palette);
            }
            self.modal.begin(
                kind,
                inputs.iter().map(|i| i.focus_handle(cx)).collect(),
                window,
                cx,
            );
            if matches!(dialog, Dialog::Notifications | Dialog::GeneralNotifications) {
                root = root.child(self.render_notification_panel(window, cx));
            } else if matches!(dialog, Dialog::AgentStatus) {
                root = root.child(self.render_agent_status_panel(window, cx));
            } else if let Dialog::TerminalSelection(menu) = dialog {
                root = root.child(self.render_selection_menu(menu, window, cx));
            } else if let Dialog::TabMenu(menu) = dialog {
                root = root.child(self.render_tab_menu(menu, window, cx));
            } else {
                let viewport = window.viewport_size();
                let settings_page = matches!(dialog, Dialog::Settings | Dialog::TerminalFont);
                let max_h = if settings_page && showing_vibe {
                    (f32::from(viewport.height) * 0.8 - 92.).clamp(100., 620.)
                } else {
                    (f32::from(viewport.height) - 180.).clamp(100., 620.)
                };
                let mut body = div()
                    .id("dialog-body")
                    .debug_selector(|| "dialog-body".into())
                    .track_scroll(&self.modal.scroll)
                    .overflow_y_scroll()
                    .max_h(px(max_h))
                    .flex()
                    .flex_col()
                    .gap_3();
                // Built before the body so it stays first in the focus ring. Settings
                // save as they change, so their button closes them.
                let mut footer = div().flex().gap_2().justify_end().child(self.button(
                    "cancel-dialog",
                    match &dialog {
                        Dialog::Settings | Dialog::Preview(_) => t("common.close"),
                        Dialog::AgentHooks(..) if self.agents.hud.choices.is_some() => {
                            t("common.back")
                        }
                        Dialog::AgentHooks(..) => t("common.close"),
                        Dialog::TerminalFont => t("common.back"),
                        Dialog::Compose(id) => self.composers[id].dismiss_label(),
                        Dialog::LaunchEditor(_) => t("common.cancel"),
                        _ => t("common.cancel_close"),
                    },
                    cx,
                    |s, _, cx| s.dismiss_dialog(cx),
                ));
                let shell = settings_page.then(|| {
                    let narrow = f32::from(viewport.width) < settings_ui::NARROW_BELOW;
                    self.settings_shell(matches!(dialog, Dialog::TerminalFont), max_h, narrow, cx)
                });
                match dialog {
                    dialog @ Dialog::Host { .. } => {
                        body = body.child(self.render_host_dialog(dialog, cx));
                        footer = footer.child(self.button(
                            "save-host",
                            t("common.save"),
                            cx,
                            |s, _, cx| s.save_host(cx),
                        ));
                    }
                    Dialog::Prompt {
                        title,
                        connection,
                        operation,
                        input,
                    } => {
                        body = body
                            .child(div().text_xl().child(title))
                            .child(input.clone());
                        let _ = (connection, operation);
                        footer = footer.child(self.button(
                            "accept-name",
                            t("common.ok"),
                            cx,
                            |s, _, cx| s.accept_name(cx),
                        ));
                    }
                    Dialog::Preset(edit) => {
                        body = body
                            .child(div().text_xl().child(t(if edit.original.is_some() {
                                "presets.edit"
                            } else {
                                "presets.register"
                            })))
                            .child(t("common.name"))
                            .child(edit.name)
                            .child(t("presets.folder"))
                            .child(edit.directory);
                        if let Some(error) = edit.error {
                            body =
                                body.child(div().text_color(rgb(self.palette.danger)).child(error));
                        }
                        footer = footer.child(self.button(
                            "save-preset",
                            t("common.save"),
                            cx,
                            |s, _, cx| s.save_preset(cx),
                        ));
                    }
                    Dialog::Preview(preview) => {
                        (body, footer) = self.preview_dialog(preview, body, footer, window, cx);
                    }
                    Dialog::OpenFile(request) => {
                        if dgl_core::sftp::PreviewFile::parse(&request.source)
                            .is_some_and(|f| f.path() == request.source)
                        {
                            footer = footer.flex_wrap().child(self.button(
                                "preview-file",
                                t("preview.open"),
                                cx,
                                |s, _, cx| s.preview_file(cx),
                            ));
                        }
                        let internal = request.can_edit();
                        body = body
                            .child(div().text_xl().child(request.title()))
                            .child(request.source)
                            .when(internal, |d| {
                                d.child(div().text_sm().child(t("editor.open_note")))
                            })
                            .child(div().text_sm().child(t("files.open_note")));
                        footer = footer.child(self.button(
                            "accept-file-open",
                            t("editor.external"),
                            cx,
                            |s, _, cx| s.accept_file_open(cx),
                        ));
                        if internal {
                            footer = footer.flex_wrap().child(
                                self.button("edit-file", t("editor.open"), cx, |s, _, cx| {
                                    s.accept_text_editor(cx)
                                })
                                .bg(rgb(self.palette.selection)),
                            );
                        }
                    }
                    Dialog::FileName { title, input, .. } => {
                        body = body
                            .child(div().text_xl().child(title))
                            .child(input.clone());
                        footer = footer.child(self.button(
                            "accept-file-name",
                            t("common.ok"),
                            cx,
                            |s, _, cx| s.accept_file_name(cx),
                        ));
                    }

                    Dialog::Delete { title, operation } => {
                        let confirm_label = match operation {
                            DeleteOp::DiscardEditor(_) => t("editor.discard"),
                            DeleteOp::CloseFiles { .. } => t("common.close"),
                            _ => t("common.delete"),
                        };
                        body = body.child(div().text_xl().child(title));
                        body = match operation {
                            DeleteOp::DiscardEditor(_) => body.child(t("editor.discard_note")),
                            DeleteOp::Host(_) => body.child(t("app.delete_host_note")),
                            DeleteOp::Remote(..) => body.child(t("app.delete_remote_note")),
                            DeleteOp::Trust(_) => body.child(t("settings.trust_removed_note")),
                            DeleteOp::Files {
                                labels, folders, ..
                            } => {
                                const PREVIEW: usize = 5;
                                let mut list = div()
                                    .flex()
                                    .flex_col()
                                    .text_sm()
                                    .debug_selector(|| "delete-files-preview".into());
                                for label in labels.iter().take(PREVIEW) {
                                    list = list.child(div().truncate().child(label.clone()));
                                }
                                if labels.len() > PREVIEW {
                                    list = list.child("…");
                                }
                                body.child(list)
                                    .when(folders, |d| {
                                        d.child(
                                            div()
                                                .text_color(rgb(self.palette.danger))
                                                .child(t("files.delete_folder_warning")),
                                        )
                                    })
                                    .child(t("files.delete_note"))
                            }
                            DeleteOp::CloseFiles { running, .. } => {
                                body.child(tr!("files.close_running_message", running))
                            }
                        };
                        footer = footer.child(self.button(
                            "confirm-delete",
                            confirm_label,
                            cx,
                            |s, _, cx| s.confirm(cx),
                        ));
                    }
                    Dialog::Agents(connection, alias, pane) => {
                        body =
                            body.child(self.agent_details(connection, alias, pane.as_deref(), cx));
                    }
                    Dialog::AgentHooks(connection, alias) => {
                        body = body.child(self.agent_hook_settings(connection.clone(), alias, cx));
                        if let Some(choices) = &self.agents.hud.choices {
                            footer =
                                footer.child(self.confirm_agent_hooks(connection, choices, cx));
                        }
                    }
                    Dialog::Notifications
                    | Dialog::GeneralNotifications
                    | Dialog::AgentStatus
                    | Dialog::TabMenu(_)
                    | Dialog::TerminalSelection(_) => unreachable!(),
                    Dialog::Compose(id) => {
                        (body, footer) = self.composer_dialog(id, body, footer, window, cx);
                    }
                    Dialog::Settings | Dialog::TerminalFont => {}
                    Dialog::LaunchEditor(edit) => {
                        body = body.child(self.launch_editor(&edit, cx));
                        footer = footer.child(
                            self.button("save-launch-editor", t("common.save"), cx, |s, _, cx| {
                                s.save_launch_editor(cx)
                            })
                            .when(!edit.valid(cx), |d| d.opacity(0.35).cursor_default()),
                        );
                    }
                }
                root = root.child(
                    div()
                        .id("modal-overlay")
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x00000099))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .child(
                            div()
                                .debug_selector(|| "dialog-panel".into())
                                .w(px(if settings_page {
                                    settings_ui::PANEL_WIDTH
                                } else if matches!(self.dialog, Some(Dialog::Compose(_))) {
                                    composer::PANEL_WIDTH
                                } else if matches!(self.dialog, Some(Dialog::Preview(_))) {
                                    900.
                                } else {
                                    520.
                                }))
                                .max_w_full()
                                .p_4()
                                .border_1()
                                .border_color(rgb(self.palette.line))
                                .bg(rgb(bg))
                                .flex()
                                .flex_col()
                                .gap_4()
                                .map(|d| match shell {
                                    Some(shell) => d.child(shell),
                                    None => d.child(body),
                                })
                                .child(footer),
                        ),
                );
            }
        }
        if let Some(snackbar) = self.snackbar.current.as_ref()
            && !matches!(
                self.dialog,
                Some(
                    Dialog::GeneralNotifications
                        | Dialog::Notifications
                        | Dialog::TabMenu(_)
                        | Dialog::TerminalSelection(_)
                )
            )
        {
            let id = snackbar.id;
            let remaining = snackbar.gauge_fraction(std::time::Instant::now());
            let bar = div()
                .id("snackbar")
                .pb(px(3.))
                .debug_selector(|| "snackbar".into())
                .max_w(px(
                    (f32::from(window.viewport_size().width) - 16.).clamp(0., 480.)
                ))
                .rounded_md()
                .overflow_hidden()
                .occlude()
                .bg(rgb(self.palette.panel))
                .text_color(rgb(self.palette.fg))
                .border_1()
                .border_color(rgb(self.issue_color(snackbar.request.severity)))
                .opacity(
                    if snackbar.resolved || remaining.is_some_and(|fraction| fraction <= 0.5) {
                        0.65
                    } else {
                        1.
                    },
                )
                .text_sm()
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(UiIcon::Error.render(self.issue_color(snackbar.request.severity)))
                        .child(
                            div()
                                .min_w_0()
                                .line_clamp(2)
                                .child(snackbar.request.message.clone()),
                        )
                        .child(
                            self.icon_button(
                                "dismiss-error",
                                UiIcon::Close,
                                t("common.close"),
                                cx,
                                move |s, _, _| s.snackbar.dismiss(id),
                            )
                            .p_0(),
                        ),
                )
                .when_some(remaining, |bar, fraction| {
                    bar.child(
                        div()
                            .id("snackbar-gauge-track")
                            .debug_selector(|| "snackbar-gauge-track".into())
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(3.))
                            .bg(rgba(0xffffff33))
                            .child(
                                div()
                                    .id("snackbar-gauge")
                                    .debug_selector(|| "snackbar-gauge".into())
                                    .h_full()
                                    .w(relative(fraction))
                                    .bg(rgb(self.issue_color(snackbar.request.severity))),
                            ),
                    )
                });
            root = root.child(notification_panel::AtNotificationButton {
                child: bar.into_any_element(),
                anchor: self.agents.general_anchor.clone(),
            });
        }
        if self.dialog.is_some() {
            if self.settings.restore && matches!(self.dialog, Some(Dialog::Settings)) {
                self.settings.restore = false;
                self.modal.scroll.set_offset(self.settings.main_offset());
                self.modal.restore_button(&self.settings.entry, window);
            }
            self.modal.finish(window);
        }
        let root = self.launch_access.finish(
            root,
            self.launcher.opened.is_some(),
            self.dialog.is_none(),
            match self.dialog {
                None => showing_vibe,
                Some(Dialog::TabMenu(_)) => true,
                Some(_) => false,
            },
        );
        #[cfg(target_os = "linux")]
        let root = linux_titlebar::frame(
            root,
            &self.window_title,
            self.palette,
            self.local.preferences.linux_window_decorations,
            window.window_decorations(),
            window,
            cx,
        );
        native_tooltips::root(root)
    }
}
fn main() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    #[cfg(windows)]
    let ui_runtime = runtime.handle().clone();
    #[cfg(not(windows))]
    let ui_runtime = Arc::new(runtime);
    #[cfg(debug_assertions)]
    if let Ok(screen) = std::env::var("DGL_VIBE_SAMPLE") {
        let folder = tempfile::tempdir().unwrap();
        let mut state = LocalState::default();
        state.preferences.theme = std::env::var("DGL_VIBE_THEME").unwrap_or_else(|_| "dark".into());
        dgl_core::i18n::configure(
            &std::env::var("DGL_VIBE_LANG").unwrap_or_else(|_| "en".into()),
            "en",
        );
        let width = std::env::var("DGL_VIBE_WIDTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1240.);
        let height = std::env::var("DGL_VIBE_HEIGHT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(800.);
        Application::new()
            .with_assets(launcher::Assets)
            .run(move |cx| {
                text_input::bind_keys(cx);
                let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: None,
                        ..Default::default()
                    },
                    move |_, cx| {
                        cx.new(|cx| {
                            let mut desktop = Desktop::new(
                                ui_runtime,
                                folder.path().join("settings.json"),
                                Ok(state),
                                cx,
                            );
                            if matches!(screen.as_str(), "manual" | "sftp" | "split") {
                                desktop.preview_manual(&screen, folder.path(), cx);
                                // The sample's terminals read this folder until the app ends.
                                cx.on_app_quit(move |_, _| {
                                    let _ = folder.path();
                                    async {}
                                })
                                .detach();
                            } else {
                                desktop.preview_vibe(&screen, cx);
                            }
                            desktop
                        })
                    },
                )
                .unwrap();
                cx.activate(true);
            });
        return;
    }
    let path = platform::data_dir()
        .expect("application data directory unavailable")
        .join("settings.json");
    #[cfg(windows)]
    let shutdown = windows_shutdown::Shutdown::new(&path);
    #[cfg(windows)]
    let ui_shutdown = shutdown.clone();
    let initial_state = LocalState::read(&path);
    let preferences = initial_state.as_ref().ok().map(|s| &s.preferences);
    let language = preferences.map_or("system", |p| p.language.as_str());
    dgl_core::i18n::configure(language, &i18n::system_locale());
    #[cfg(target_os = "linux")]
    let decorations = preferences
        .map(|p| p.linux_window_decorations)
        .unwrap_or_default();
    Application::new()
        .with_assets(launcher::Assets)
        .run(move |cx: &mut App| {
            text_input::bind_keys(cx);
            cx.bind_keys([KeyBinding::new(platform::QUIT_KEY, Quit, None)]);
            let saved = window_size::WindowSize::load(&path.with_file_name("window.json"));
            let display = cx.primary_display().map(|d| d.bounds().size);
            let bounds = Bounds::centered(None, window_size::WindowSize::fit(saved, display), cx);
            cx.open_window(
                WindowOptions {
                    show: cfg!(target_os = "linux"),
                    app_id: Some("kim.jujin.dglc".into()),
                    #[cfg(target_os = "linux")]
                    window_decorations: Some(linux_titlebar::requested_decorations(
                        decorations,
                        cx.compositor_name(),
                    )),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(app_info::base_title().into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    windows_ime::install(window).expect("Windows IME handler unavailable");
                    cx.new(|cx| {
                        let mut desktop = Desktop::new(ui_runtime, path, initial_state, cx);
                        #[cfg(windows)]
                        ui_shutdown.install(cx);
                        desktop.launch_access =
                            launcher_accessibility::LauncherAccessibility::install(window, cx);
                        #[cfg(not(target_os = "linux"))]
                        window.activate_window();
                        desktop.init_appearance(window, cx);
                        desktop.watch_window_size(window, cx);
                        let view = cx.weak_entity();
                        window.on_window_should_close(cx, move |_, cx| {
                            view.update(cx, |s, cx| {
                                s.allow_editor_close(files::EditorClose::Quit, cx)
                            })
                            .unwrap_or(true)
                        });
                        let view = cx.weak_entity();
                        App::on_action(cx, move |_: &Quit, cx| {
                            if view
                                .update(cx, |s, cx| {
                                    s.allow_editor_close(files::EditorClose::Quit, cx)
                                })
                                .unwrap_or(true)
                            {
                                cx.quit();
                            }
                        });
                        desktop
                    })
                },
            )
            .unwrap();
            cx.activate(true);
        });
    #[cfg(windows)]
    shutdown.finish(runtime);
}
