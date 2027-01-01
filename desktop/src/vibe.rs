//! Project workspace. Only the selected host has a live detail subscription.
//! Inputs and document buffers are keyed by host/project/chat, never by tab index.
use super::*;
use crate::shell::{
    COMPACT_TOOLBAR_HEIGHT, CONTROL_HEIGHT, EDGE, GUTTER, INSET, RAIL, STATUS_HEIGHT,
    TOOLBAR_HEIGHT, column, fit, mode_target, row, separator, title, toolbar,
};
use dgl_core::vibe::{profile_label as profile, *};
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod activity;
mod agents;
mod archive;
mod code;
mod docks;
use docks::{Docks, Explorer, Inspector, Raised};
mod drafts;
pub(crate) mod fast;
mod folders;
mod import;
mod logs;
mod markdown;
mod models;
mod navigation;
mod permissions;
mod progress;
mod prompt;
mod provider;
mod questions;
mod references;
#[cfg(debug_assertions)]
mod sample;
mod sessions;
mod setup;
mod tabs;
mod tasks;
mod team;
#[cfg(test)]
mod tests;
mod usage;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Screen {
    #[default]
    Home,
    Chat,
    Files,
    Tasks,
    Changes,
}
use Screen::*;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Setup {
    EditDraft,
    Settings,
    Projects,
    Switcher,
    ProjectMenu,
    ArchivedChats,
    AutoArchive,
    ChatMenu,
    Requests,
    Models,
    ImportSettings,
    Team,
    Fast,
}
use Setup::*;
#[derive(Clone, Default)]
struct Place {
    host: String,
    project: String,
    conversation: String,
    screen: Screen,
}
#[derive(Clone)]
struct Prompt {
    hooks: Option<crate::agent_status_ui::HookChoices>,
    host: String,
    version: u64,
    connection: Option<(u64, u64)>,
    target: Option<prompt::Target>,
    status: prompt::Status,
    auto_restore: bool,
    folder_request: Option<String>,
    sessions: Option<sessions::Import>,
    /// What the cost notice of Fast mode was opened for.
    fast: Option<fast::Target>,
    label: String,
    hint: String,
    context: String,
    command: Value,
    input: Entity<TextInput>,
}
struct PendingDraft {
    id: String,
    key: String,
    text: Option<String>,
    initial: Option<Value>,
    plan: bool,
    used_plan: bool,
    options_edited: bool,
    input: Option<(EntityId, u64)>,
    generation: Option<u64>,
}
struct PageSelection {
    latest: bool,
    // A rejected selection has no receipt. Keep the page pinned until the
    // user selects again, even if another overview arrives in the meantime.
    receipt: Option<String>,
}
#[derive(Default)]
pub(super) struct Panel {
    pub(crate) tabs: tabs::Tabs,
    here: Place,
    back: Vec<Place>,
    forward: Vec<Place>,
    hosts: BTreeMap<String, VibeHostOverview>,
    connections: HashMap<String, Arc<Connection>>,
    requested: Option<(String, Value)>,
    selecting: Option<PageSelection>,
    tick: u64,
    home_tick: u64,
    progress_due: Option<u64>,
    drafts: HashMap<String, Entity<TextInput>>,
    expanded_draft: Option<String>,
    draft_drag: Option<activity::DraftDrag>,
    reference: Option<references::Search>,
    initial: HashMap<String, Value>,
    /// Chats whose next request stops after its plan.
    plans: HashSet<String>,
    /// Unsent selections are scoped to a single live question, across chat and details.
    choices: HashMap<(String, String, u64), Vec<usize>>,
    sent: HashMap<String, PendingDraft>,
    prompt: Option<Prompt>,
    hidden_prompts: Vec<Prompt>,
    prompt_activation: Option<gpui::Subscription>,
    confirmation: modal::Modal,
    setup: Option<Setup>,
    /// The unsaved choice of the first setup, where YOLO starts on.
    intro_off: bool,
    category: Option<usize>,
    restore_control: Option<SharedString>,
    import: Option<import::Review>,
    docks: Docks,
    expanded_agent: Option<dgl_core::agent::Agent>,
    setup_modal: modal::Modal,
    project_host: Option<String>,
    /// The project whose menu, archived chats or archive interval is open.
    menu: Option<archive::Target>,
    archive_changes: HashMap<String, archive::Change>,
    keeper: drafts::Keeper,
    navigation: navigation::Navigation,
    query: Option<Entity<TextInput>>,
    search: bool,
    sort: bool,
    filter: usize,
    /// Where each chat's task list was left.
    task_scrolls: std::cell::RefCell<HashMap<String, ScrollHandle>>,
    graph_open: Option<bool>,
    timing_open: Option<String>,
    assignment: Option<VibeApproval>,
    picker: String,
    /// The search and the agent shown in the model picker. Both start over each time it opens.
    model_query: Option<Entity<TextInput>>,
    model_agent: String,
    tool: usize,
    tray_focus: Option<FocusHandle>,
    logs: HashMap<String, logs::LogState>,
    docs: BTreeMap<(String, String), code::Buffer>,
    files: HashMap<String, String>,
    trees: HashMap<String, VibeDetail>,
    changes: HashMap<String, VibeDetail>,
    diff: HashMap<String, VibeDetail>,
    comments: HashMap<String, Vec<VibeReviewComment>>,
    split: bool,
    start: Option<(usize, usize, String)>,
    hide_left: bool,
    hide_right: bool,
    sizes: [f32; 3],
    drag: Option<usize>,
    raised: Option<Raised>,
    pub(super) creating: HashMap<(u64, u64), (String, u64)>,
    terminals: HashMap<String, Vec<TabId>>,
    /// The terminal shown for each project.
    terminal: HashMap<String, TabId>,
    reveal_terminal: bool,
    chats: HashMap<String, activity::ChatList>,
    auto: HashMap<String, u64>,
    #[cfg(debug_assertions)]
    sample: bool,
    /// The last request the sample provider received.
    #[cfg(debug_assertions)]
    sample_request: Value,
}
// The tray has a tab strip, a toolbar and at least one complete home log row.
const MIN_TRAY_HEIGHT: f32 = TOOLBAR_HEIGHT * 2. + 44.;

fn group(p: theme::Palette) -> Div {
    column()
        .flex_shrink_0()
        .bg(rgb(p.panel))
        .gap_2()
        .rounded_sm()
        .p(px(GUTTER))
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn on_off(checked: bool) -> &'static str {
    t(if checked { "vibe.on" } else { "vibe.off" })
}
/// The state a checkbox spells out beside its name.
fn checked_state(p: theme::Palette, checked: bool) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_size(px(12.))
        .text_color(rgb(if checked { p.accent } else { p.muted }))
        .child(on_off(checked))
}
fn cli_status(agent: &VibeAgent) -> &str {
    if agent.active && matches!(agent.agent.as_str(), "Codex" | "Agy") {
        t("vibe.turn_ready")
    } else if agent.active {
        t("vibe.ready")
    } else if agent.can_install && !agent.installed && agent.error.as_deref() == Some("") {
        t("vibe.hook_removed")
    } else {
        agent.error.as_deref().unwrap_or_default()
    }
}
const FIELD_HEIGHT: f32 = 29.;
fn field(hint: &str, cx: &mut Context<Desktop>) -> Entity<TextInput> {
    let value = cx.new(|cx| {
        let mut input = TextInput::new("", hint, false, cx).with_tab_stop();
        input.compact_height = Some(FIELD_HEIGHT);
        input
    });
    cx.observe(&value, |_, _, cx| cx.notify()).detach();
    value
}
fn list(id: impl Into<ElementId>) -> Stateful<Div> {
    column().id(id).flex_1().overflow_y_scroll()
}
const COMPACT_HEIGHT: f32 = 420.;
fn status_style(p: theme::Palette, state: &str) -> (&'static str, &'static str, u32) {
    match state {
        "running" | "working" | "creating" => ("●", t("vibe.running"), p.accent),
        "failed" => ("×", t("vibe.failed"), p.danger),
        "waiting" => ("◆", t("vibe.waiting"), p.caution),
        "waiting_change" => ("◆", t("vibe.summary_waiting"), p.caution),
        "review" => ("±", t("vibe.review"), p.caution),
        "done" => ("✓", t("vibe.done"), p.fg),
        "stopped" => ("■", t("vibe.stopped"), p.muted),
        "declined" => ("–", t("vibe.declined"), p.muted),
        "stopping" => ("■", t("vibe.stopping"), p.muted),
        "proposed" => ("◇", t("vibe.proposed"), p.caution),
        "queued" => ("○", t("vibe.queued"), p.muted),
        "applied" => ("✓", t("vibe.applied"), p.fg),
        "clean" => ("✓", t("vibe.clean"), p.fg),
        _ => ("○", "", p.muted),
    }
}
const MARK: f32 = 10.;
const MARK_SLOT: f32 = 16.;
fn status_mark_color(p: theme::Palette, state: &str) -> u32 {
    match state {
        "done" => p.muted,
        _ => status_style(p, state).2,
    }
}
/// The state of a chat as a shape. Every one is centered in the same slot, and a request
/// that runs has the outline of one that is done. The row's spoken name adds the words.
fn status_mark(p: theme::Palette, state: &str, id: String) -> Div {
    let color = rgb(status_mark_color(p, state));
    let shape = div()
        .debug_selector(move || id)
        .flex_shrink_0()
        .size(px(MARK))
        .flex()
        .items_center()
        .justify_center();
    const LINE: f32 = 1.5;
    let shape = match state {
        // GPUI paints the border inside the same 10px box as the fill.
        "running" | "working" | "creating" => shape.rounded_full().bg(color),
        "done" => shape.rounded_full().border_2().border_color(color),
        "stopped" => shape.child(div().size(px(MARK - LINE)).bg(color)),
        "stopping" => shape.border_2().border_color(color),
        "waiting" | "queued" | "failed" => {
            let cross = state == "failed";
            let queued = state == "queued";
            shape.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let at = |x, y| bounds.origin + point(px(x), px(y));
                        let path = if cross {
                            let mut path = PathBuilder::stroke(px(2.));
                            for (a, b) in [(LINE, MARK - LINE), (MARK - LINE, LINE)] {
                                path.move_to(at(LINE, a));
                                path.line_to(at(MARK - LINE, b));
                            }
                            path
                        } else {
                            let (mut path, inset) = if queued {
                                (PathBuilder::stroke(px(LINE)), LINE)
                            } else {
                                (PathBuilder::fill(), 0.)
                            };
                            let mid = MARK / 2.;
                            path.move_to(at(mid, inset));
                            path.line_to(at(MARK - inset, mid));
                            path.line_to(at(mid, MARK - inset));
                            path.line_to(at(inset, mid));
                            path.close();
                            path
                        };
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    },
                )
                .size_full(),
            )
        }
        // Nothing has been asked yet.
        _ => shape.size(px(4.)).rounded_full().bg(color),
    };
    div()
        .flex_shrink_0()
        .w(px(MARK_SLOT))
        .flex()
        .items_center()
        .justify_center()
        .child(shape)
}
fn badge(p: theme::Palette, state: &str) -> Div {
    let (icon, label, color) = status_style(p, state);
    div()
        .text_size(px(12.))
        .truncate()
        .text_color(rgb(color))
        .child(format!("{icon} {label}"))
}
impl Panel {
    fn state(&self) -> &VibeHostOverview {
        self.host_state(&self.here.host)
    }
    fn host_state(&self, host: &str) -> &VibeHostOverview {
        static EMPTY: std::sync::OnceLock<VibeHostOverview> = std::sync::OnceLock::new();
        self.hosts
            .get(host)
            .unwrap_or_else(|| EMPTY.get_or_init(Default::default))
    }
    fn scope(&self) -> String {
        self.here.scope()
    }
    fn key(&self) -> String {
        self.here.key()
    }
    fn initial_options(&self) -> Option<&Value> {
        if self.here.conversation.is_empty()
            && self.state().conversation.is_empty()
            && self.here.project == self.state().project
        {
            self.initial.get(&self.key())
        } else {
            None
        }
    }
    fn draft_revision(&self, key: &str, cx: &App) -> Option<(EntityId, u64)> {
        self.drafts
            .get(key)
            .map(|input| (input.entity_id(), input.read(cx).edit_revision()))
    }

    fn generation(&self, host: &str) -> Option<u64> {
        self.connections
            .get(host)
            .map(|conn| conn.state().generation.connection)
    }

    fn remember_send(&mut self, id: String, text: Option<String>, used_plan: bool, cx: &App) {
        let key = self.key();
        let pending = PendingDraft {
            id,
            text,
            initial: self.initial.get(&key).cloned(),
            plan: self.plans.contains(&key),
            used_plan,
            options_edited: false,
            input: self.draft_revision(&key, cx),
            generation: self.generation(&self.here.host),
            key,
        };
        self.sent.insert(self.here.host.clone(), pending);
    }

    fn mark_options_edited(&mut self, key: &str) {
        self.keeper.options_edited(key);
        if let Some(sent) = self
            .sent
            .get_mut(&self.here.host)
            .filter(|sent| sent.key == key)
        {
            sent.options_edited = true;
        }
    }

    fn confirm_send(
        &mut self,
        host: &str,
        state: &VibeHostOverview,
        sent: PendingDraft,
        cx: &mut Context<Desktop>,
    ) {
        let key = &sent.key;
        // A new chat acquires its ID in the reply. An existing one must keep its ID.
        let scope = format!("{host}:{}:", state.project);
        if !state.connected
            || !state.installed
            || !state.error.is_empty()
            || sent.id.is_empty()
            || state.ack != sent.id
            || sent.generation != self.generation(host)
            || state.project.is_empty()
            || state.conversation.is_empty()
            || !key
                .strip_prefix(&scope)
                .is_some_and(|chat| chat.is_empty() || chat == state.conversation)
        {
            return;
        }
        self.tabs.sent(key, &state.conversation);
        // Resolve the tab even when the user has started another draft. Only clear
        // a complete, unchanged composer, including options and the identity of the edit.
        if sent.options_edited
            || self.initial.get(key) != sent.initial.as_ref()
            || self.plans.contains(key) != sent.plan
            || self.draft_revision(key, cx) != sent.input
        {
            return;
        }
        if let Some(input) = self.drafts.get(key) {
            let field = input.read(cx);
            if field.is_composing()
                || field.content.as_ref() != sent.text.as_deref().unwrap_or_default()
            {
                return;
            }
            if sent.text.is_some() {
                input.update(cx, |i, cx| i.set_content("", cx));
            }
        } else if sent.text.is_some() {
            return;
        }
        self.initial.remove(key);
        if sent.used_plan {
            self.plans.remove(key);
        }
        self.keeper.hurry();
    }

    fn composer_profile(&self) -> &Value {
        self.initial_options()
            .and_then(|v| v.get("profile"))
            .unwrap_or_else(|| self.state().profile())
    }
    fn can_send(&self) -> bool {
        let state = self.state();
        // During a request the main agent gets it as soon as it can. One that is stopping takes nothing in.
        state.connected
            && state.status != "stopping"
            && !state.busy
            && !self.archived()
            && !self.switching_page()
    }
    /// Whether the open chat is archived. It can be read, but nothing runs until it is resumed.
    fn archived(&self) -> bool {
        self.state().chat().is_some_and(|c| c.archived != 0)
    }
    pub(super) fn attached(&mut self, scope: String, id: TabId) {
        self.terminals.retain(|_, tabs| {
            tabs.retain(|&tab| tab != id);
            !tabs.is_empty()
        });
        self.terminals.entry(scope.clone()).or_default().push(id);
        self.terminal.insert(scope, id);
    }
    /// The chosen terminal of this project, whichever of its chats has focus.
    fn terminal(&self) -> Option<TabId> {
        let scope = self.scope();
        let tabs = self.terminals.get(&scope)?;
        self.terminal
            .get(&scope)
            .filter(|id| tabs.contains(id))
            .or(tabs.last())
            .copied()
    }
    fn task_scroll(&self) -> ScrollHandle {
        let mut scrolls = self.task_scrolls.borrow_mut();
        scrolls.entry(self.key()).or_default().clone()
    }
    pub(super) fn terminal_visible(&self, id: TabId) -> bool {
        self.tool == 1
            && self.terminal() == Some(id)
            && self.here.screen != Home
            && self.prompt.is_none()
            && self.setup.is_none()
    }
    fn open_tool(&mut self, tool: usize, window: &Window, cx: &App) {
        self.docks.suspended_tray = None;
        self.tool = tool;
        self.raised =
            (f32::from(window.viewport_size().height) < COMPACT_HEIGHT).then_some(Raised::Tray);
        if self.raised.is_some() && self.tray_focus.is_none() {
            self.tray_focus = window.focused(cx);
        }
    }
    fn close_tool(&mut self, window: &mut Window) {
        self.tool = 0;
        self.raised = None;
        if let Some(previous) = self.tray_focus.take() {
            window.focus(&previous);
        }
    }
    pub(super) fn saving(&self) -> bool {
        self.docs.values().any(|d| d.saving.is_some())
    }
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.docs.values().any(|d| d.dirty(cx))
    }
    /// The chats whose questions can be read right now in a window this wide.
    /// Home and the project list only count them.
    pub(super) fn chats_on_screen(&self, width: f32) -> Vec<&str> {
        if !matches!(self.setup, None | Some(Requests)) || self.prompt.is_some() {
            return vec![];
        }
        let page = |screen| matches!(screen, Chat | Tasks);
        let visible = self.raised != Some(Raised::Tray) && self.dock_widths(width).drawer.is_none();
        let center = visible && page(self.here.screen);
        let docked = self.right_visible(width)
            && matches!(self.inspector(), Some(Inspector::Chat | Inspector::Tasks));
        let mut chats = Vec::new();
        if (center || docked || self.setup == Some(Requests)) && !self.switching_page() {
            chats.push(self.state().conversation.as_str());
        }
        if visible {
            let tiled = self.tabs.background().filter(|p| page(p.screen));
            chats.extend(tiled.map(|p| p.conversation.as_str()));
        }
        chats
    }
    fn go(&mut self, screen: Screen) {
        self.close_setup();
        if self.here.screen == screen
            && (!self.tabs.multiple() || self.tabs.workspace.selected().is_some())
        {
            return;
        }
        self.back.push(self.here.clone());
        self.forward.clear();
        self.here.screen = screen;
        self.reveal_chat();
        match screen {
            Home => self.docks.left = None,
            Changes => self.docks.left = Some(Explorer::Changes),
            Files => self.docks.left = Some(Explorer::Files),
            _ => {}
        }
        self.tabs.open(&self.here, false);
        self.reference = None;
        self.raised = None;
        self.suspend_prompt();
        if screen == Home {
            self.home_tick = 0;
            self.requested = None;
            self.selecting = None;
        }
    }
    fn query(&self, cx: &App) -> String {
        if self.search {
            self.query
                .as_ref()
                .map(|x| x.read(cx).content.to_lowercase())
                .unwrap_or_default()
        } else {
            String::new()
        }
    }
    fn disconnect_host(&mut self, host: &str, cx: &mut Context<Desktop>) {
        self.connections.remove(host);
        if let Some(f) = &mut self.prompt
            && f.host == host
        {
            if f.target.is_some() {
                f.folder_request = None;
                f.sessions = None;
            } else {
                self.prompt = None;
            }
        }
        if self.here.host == host {
            self.reference = None;
        }
        if let Some(old) = self.hosts.remove(host) {
            let error = t(if old.busy {
                "vibe.uncertain"
            } else {
                "vibe.offline"
            });
            self.accept(
                host,
                VibeHostOverview {
                    version: 0,
                    connected: false,
                    busy: false,
                    progress: None,
                    timing: None,
                    checking_agents: vec![],
                    imports: vec![],
                    ack: String::new(),
                    references: None,
                    folders: None,
                    archived_chats: None,
                    detail: None,
                    home_loading: false,
                    error: error.into(),
                    ..old
                },
                cx,
            );
            cx.notify();
        }
    }
    fn accept(&mut self, host: &str, mut s: VibeHostOverview, cx: &mut Context<Desktop>) {
        if self.outdated_import_reply(host, &s) || self.outdated_archive_reply(host, &s) {
            return;
        }
        if s.connected
            && s.version <= self.host_state(host).version
            && self.pending_prompt(Some(host))
        {
            return;
        }
        self.check_archive_change(host, &mut s);
        self.follow_archived_chats(host, &s);
        self.choices.retain(|(owner, id, revision), _| {
            owner != host
                || s.connected
                    && s.approvals
                        .iter()
                        .any(|a| a.kind == "question" && &a.id == id && a.revision == *revision)
        });
        let follow_selection = self.finish_prompts(host, &mut s, cx);
        if let Some(f) = &self.prompt
            && f.host == host
            && f.command["op"] == "decide"
            && f.input.read(cx).edit_revision() == 0
            && s.connected
            && !s.busy
            && !s
                .approvals
                .iter()
                .any(|a| a.id == f.command["approval"] && a.revision == f.command["revision"])
        {
            self.prompt = None;
        }
        // Debug fixtures bypass Client::overview and supply raw task state.
        #[cfg(debug_assertions)]
        let s = if self.sample {
            let mut state = s;
            state.update_progress("");
            if state.connected && state.installed {
                state.build_imports();
            } else {
                state.imports.clear();
            }
            state
        } else {
            s
        };
        let connection = self.prompt_connection(host);
        if let Some(f) = &mut self.prompt
            && f.host == host
            && let Some(old) = self.hosts.get(host)
            && old.version == f.version
            && matches!(text(&f.command["op"]), "hook" | "removeRole")
            && old.checking_agents != s.checking_agents
            && s.connected
            && !s.busy
            && old.selected() == s.selected()
            && old.conversation == s.conversation
            && f.connection == connection
        {
            // Keep the reviewed project and the specific agent under inspection.
            let agent = f.command["agent"].as_str();
            if agent.is_none_or(|name| {
                old.agents.iter().find(|a| a.agent == name)
                    == s.agents.iter().find(|a| a.agent == name)
            }) {
                f.version = s.version;
            }
        }
        if let Some(f) = &mut self.prompt
            && f.host == host
            && f.command["op"] == "register"
        {
            // Only the original connection may browse for this form.
            if s.connected && s.installed && f.connection == connection {
                f.version = s.version;
            } else {
                f.folder_request = None;
                f.sessions = None;
            }
        }
        let scope = format!("{}:{}", host, s.project);
        let key = format!("{scope}:{}", s.conversation);
        if !s.busy
            && let Some(sent) = self.sent.remove(host)
        {
            self.confirm_send(host, &s, sent, cx);
        }
        // A missing conversation may come back as an empty one even with a
        // matching receipt. Only a project shortcut can resolve to another ID.
        let mut resolved_latest = false;
        if host == self.here.host
            && let Some(selection) = &mut self.selecting
        {
            if !s.connected || !s.installed || (!s.busy && !s.error.is_empty()) {
                selection.receipt = None;
            } else if !s.busy && selection.receipt.as_ref() == Some(&s.ack) {
                if self.here.project == s.project
                    && (selection.latest || self.here.conversation == s.conversation)
                {
                    resolved_latest = selection.latest;
                    self.selecting = None;
                } else {
                    selection.receipt = None;
                }
            }
        }
        // A registration or session import verifies its own receipt before
        // switching the workspace to the returned project.
        if host == self.here.host
            && follow_selection
            && s.connected
            && !s.busy
            && self.requested.is_none()
            && self.selecting.is_none()
            && !self.prompt.as_ref().is_some_and(|f| f.sessions.is_some())
        {
            self.here.project = s.project.clone();
            self.here.conversation = s.conversation.clone();
            self.tabs.resolved(&self.here, resolved_latest);
            let selected = self.task();
            if !selected.is_empty() && !s.tasks.iter().any(|t| t.id == selected) {
                self.select_log_task(String::new());
                let key = self.key();
                self.task_scrolls.get_mut().remove(&key);
            }
        }
        let mut s = s;
        let prior = self.hosts.get(host);
        let left =
            prior.is_some_and(|old| old.project != s.project || old.conversation != s.conversation);
        // A summary can still be delivered after focus has left Home.
        if s.cached_detail_seq.is_none()
            && s.connected
            && s.installed
            && !s.busy
            && (host != self.here.host || (self.requested.is_none() && self.selecting.is_none()))
            && self
                .tabs
                .snapshots
                .get(&key)
                .is_some_and(|p| p.detail_seq() <= s.detail_seq())
        {
            // Paging can supersede the preview without advancing the counter.
            self.tabs.snapshots.remove(&key);
        }
        if host == self.here.host && (!s.connected || !s.installed || self.key() != key || left) {
            self.reference = None;
        }
        if !s.busy {
            let saved = s.detail.as_ref().and_then(|d| d.document.as_ref());
            for ((project, file), doc) in &mut self.docs {
                if project.starts_with(&format!("{host}:"))
                    && let Some(id) = &doc.saving
                    && (!s.connected
                        || id != &s.ack
                        || project != &scope
                        || saved.is_none_or(|d| {
                            &d.file != file || d.text != doc.input.read(cx).content.as_ref()
                        }))
                {
                    doc.saving = None;
                }
            }
        }
        if let Some(d) = &s.detail
            && s.connected
            && !s.busy
            && self
                .hosts
                .get(host)
                .is_none_or(|prev| prev.detail != s.detail || prev.ack != s.ack)
        {
            if !d.folder.is_empty() {
                self.trees.insert(scope.clone(), d.clone());
            }
            if d.git || !d.modules.is_empty() {
                if d.file.is_empty() {
                    self.diff.remove(&key);
                }
                self.changes.insert(key.clone(), d.clone());
            }
            if !d.file.is_empty() {
                self.diff.insert(key, d.clone());
            }
            if let Some(doc) = &d.document {
                self.receive_document(scope, doc, &s, cx);
            }
        }
        // A replacement connection starts with a blank, offline overview. Keep the
        // project metadata needed to render cached chats until it has a real reply.
        if !s.connected
            && s.project.is_empty()
            && s.projects.is_empty()
            && let Some(old) = self.hosts.get_mut(host)
        {
            s.projects = std::mem::take(&mut old.projects);
        }
        if let Some(old) = self.hosts.insert(host.to_string(), s)
            && left
        {
            self.tabs.remember(host, old);
        }
        self.refresh_import(host);
        self.follow_auto_archive(host, resolved_latest, cx);
    }
}
impl Desktop {
    pub(super) fn showing_vibe(&self) -> bool {
        self.local.preferences.vibe_mode
    }
    pub(super) fn set_vibe(&mut self, on: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.switch_vibe(on, cx);
        if on {
            w.focus(&self.focus)
        } else {
            self.group_focus(self.workspace.active, w, cx)
        }
    }
    /// Shows the chat that a notification came from, from either mode.
    pub(super) fn open_vibe_notice(
        &mut self,
        host: &str,
        chat: &dgl_core::vibe::VibeChat,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.vibe_hosts().iter().any(|h| h.id == host) {
            return false;
        }
        if !self.showing_vibe() {
            self.switch_vibe(true, cx);
        }
        let v = &self.vibe;
        let here = v.here.host == host
            && v.here.screen != Home
            && v.state().conversation == chat.conversation
            && !v.switching_page();
        if here {
            self.vibe.suspend_prompt();
            self.vibe.go(Chat);
            self.vibe.reveal_chat();
        } else {
            self.open_vibe(
                host.into(),
                chat.project.clone(),
                Some(chat.conversation.clone()),
                cx,
            );
        }
        // A row of the list is clicked while its window is already being updated.
        let focus = self.focus.clone();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, w, _| w.focus(&focus));
            }
        });
        true
    }
    fn switch_vibe(&mut self, on: bool, cx: &mut Context<Self>) {
        self.local.preferences.vibe_mode = on;
        self.vibe.intro_off = false;
        self.launcher.opened = None;
        self.chrome.stale = true;
        self.vibe.close_setup();
        self.vibe.suspend_prompt();
        self.vibe.reference = None;
        if on {
            self.vibe.auto.clear();
            if !self.vibe.tabs.wide() && self.vibe.hidden_approval().is_none() {
                self.vibe.requested = None;
                self.vibe.selecting = None;
                self.vibe.here.screen = Home;
            }
            self.vibe.home_tick = 0;
        }
        self.save();
        cx.notify()
    }
    // Use the same outline as the manual workspace for text actions only.
    fn vbtn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let id = id.into();
        let label = label.into();
        let spoken: SharedString = match id.as_ref() {
            "v-attach" => t("vibe.reference").into(),
            key if key.starts_with("v-probe-") => {
                let name = key.trim_start_matches("v-probe-");
                let info = self
                    .vibe
                    .target_state()
                    .agents
                    .iter()
                    .find(|a| a.agent == name);
                let hooks = info.map_or(t("agent.unchecked"), |a| text(&a.config["hook_status"]));
                let status = info.map(cli_status).unwrap_or_default();
                format!("{name}  {label}  {hooks}  {status}").into()
            }
            key if key.starts_with("v-hook-")
                || key.starts_with("v-update-")
                || key.starts_with("agent-more-")
                || key.starts_with("agent-events-") =>
            {
                let name = key.split('-').nth(2).unwrap_or_default();
                format!("{name}  {label}").into()
            }
            "v-yes" => self
                .vibe
                .prompt
                .as_ref()
                .filter(|f| !f.context.is_empty())
                .map_or_else(
                    || label.clone(),
                    |f| format!("{label}  {}", f.context).into(),
                ),
            _ => label.clone(),
        };
        self.vbutton(id, spoken, cx, f)
            .justify_center()
            .px(px(9.))
            .rounded_sm()
            .child(div().min_w_0().truncate().child(label))
    }

    fn vrow(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = label.into();
        self.vbutton(id.into(), label.clone(), cx, f)
            .px(px(GUTTER))
            .child(div().min_w_0().truncate().child(label))
    }

    fn vicon(
        &self,
        id: impl Into<SharedString>,
        icon: UiIcon,
        description: impl Into<String>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = description.into();
        let button = self
            .vbutton(id.into(), label.clone().into(), cx, action)
            .px_0()
            .rounded_sm()
            .w(px(CONTROL_HEIGHT));
        self.icon_labelled(button, icon, label)
    }

    /// Leads back to the manual workspace, at the coordinates of the button that led here.
    fn manual_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (icon, description) = mode_target(false);
        self.vicon("vibe-toggle", icon, description, cx, |s, w, cx| {
            s.set_vibe(false, w, cx)
        })
    }

    fn vcheckbox(
        &self,
        id: impl Into<SharedString>,
        name: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.vbutton(
            id.into(),
            format!("{name} · {}", on_off(checked)).into(),
            cx,
            action,
        )
        .gap(px(6.))
        .rounded_sm()
        .child(if checked {
            UiIcon::CheckboxChecked.render(self.palette.accent)
        } else {
            UiIcon::Checkbox.render(self.palette.fg)
        })
        .child(div().min_w_0().flex_auto().child(name))
    }

    fn vbutton(
        &self,
        id: SharedString,
        spoken: SharedString,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let sized = |button: Stateful<Div>| {
            button
                .py_0()
                .px(px(6.))
                .h(px(CONTROL_HEIGHT))
                .flex()
                .items_center()
                .max_w_full()
                .text_size(px(13.))
        };
        // The actions belong to the focused page. Elsewhere a click only focuses the page,
        // and nothing joins the focus ring, the panel anchors or the accessibility tree.
        if let Some(tab) = self.vibe.navigation.still.get() {
            return sized(self.still_button(id.clone())).debug_selector(|| format!("{id}@{tab}"));
        }
        let action: launcher_accessibility::WorkspaceAction = std::rc::Rc::new(f);
        let click = action.clone();
        let keyboard = action.clone();
        let in_prompt = self.vibe.confirmation.building;
        let in_setup = self.vibe.setup_modal.building;
        let focus = self.vibe.navigation.button(&id, cx);
        if in_prompt {
            self.vibe.confirmation.input(focus.clone());
        } else if in_setup {
            self.vibe.setup_modal.input(focus.clone());
        }
        let reveal = self.vibe.navigation.take_reveal(&focus);
        let button = sized(self.button_base(id.clone(), cx, move |s, w, cx| click(s, w, cx)))
            .track_focus(&focus)
            .when(
                matches!(
                    id.as_ref(),
                    "v-switch" | "v-chat-menu" | "v-model" | "v-orch" | "v-fast"
                ) || id.contains(archive::MENU_BUTTON),
                |d| d.child(self.vibe.navigation.marker(id.clone())),
            )
            .when(reveal, |d| {
                d.child(
                    canvas(
                        // The inset canvas doesn't include the focus border.
                        |bounds, window, _| window.request_autoscroll(bounds.dilate(px(1.))),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                if !event.is_held
                    && key.modifiers == Modifiers::default()
                    && matches!(key.key.as_str(), "enter" | "space")
                    && s.dialog.is_none()
                {
                    keyboard(s, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        if self.launch_access.active()
            && (in_prompt
                || (self.vibe.prompt.is_none() && (in_setup || self.vibe.setup.is_none())))
        {
            // Two approval cards can have the same action label.
            let approval = ["v-deny-", "v-approve-", "v-answer-", "v-revise-"]
                .into_iter()
                .find_map(|prefix| id.strip_prefix(prefix))
                .and_then(|key| self.vibe.state().approvals.iter().find(|a| a.id == key));
            let spoken = match approval {
                Some(a) => format!("{spoken}  {}", a.body).into(),
                None => spoken,
            };
            let scope = if in_setup || in_prompt {
                format!("{}:{}", self.vibe.key(), self.vibe.target_host())
            } else {
                self.vibe.key()
            };
            self.launch_access
                .workspace_button(button, (scope, id, spoken), action, focus)
        } else {
            button
        }
    }
    fn cmd(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        q: Value,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.vbtn(id, label, cx, self.cmd_action(q))
    }
    fn cmd_action(
        &self,
        q: Value,
    ) -> impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static {
        let host = self.vibe.target_host().to_owned();
        let version = self.vibe.target_state().version;
        move |s, _, cx| {
            if host == s.vibe.target_host() {
                s.dispatch(version, q.clone(), cx);
            }
        }
    }
    fn ask(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        hint: &'static str,
        q: Value,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let host = self.vibe.target_host().to_owned();
        let connection = self.vibe.prompt_connection(&host);
        let target = (!hint.is_empty())
            .then(|| self.vibe.prompt_target(&q))
            .flatten();
        self.vbtn(id, label, cx, move |s, _, cx| {
            if s.vibe.prompt.is_none()
                && host == s.vibe.target_host()
                && connection == s.vibe.prompt_connection(&host)
                && (hint.is_empty() || target == s.vibe.prompt_target(&q))
            {
                s.form(label, hint, q.clone(), cx)
            }
        })
    }
    fn form(&mut self, label: &str, hint: &str, command: Value, cx: &mut Context<Self>) {
        let host = self.vibe.target_host().to_owned();
        let connection = self.vibe.prompt_connection(&host);
        let target = if hint.is_empty() {
            None
        } else {
            if self.vibe.reopen_form(&command, cx) {
                return;
            }
            let Some(target) = self.vibe.prompt_target(&command) else {
                return;
            };
            Some(target)
        };
        let input = if command["op"] == "revise" {
            cx.new(TextInput::vibe)
        } else {
            field(hint, cx)
        };
        // Pin the visible question to the approval that opened the dialog.
        // The display text isn't part of the reply sent to the host.
        let context = match text(&command["op"]) {
            "install" => {
                let state = self.vibe.target_state();
                let notice = state.runner_notice();
                let consent = t("vibe.consent");
                let host = self.host_label(self.vibe.target_host());
                if notice == consent {
                    format!("{host}\n{consent}")
                } else {
                    format!("{host}\n{notice}\n{consent}")
                }
            }
            "decide" => self
                .vibe
                .state()
                .approvals
                .iter()
                .find(|a| a.id == command["approval"] && a.revision == command["revision"])
                .map(|a| a.body.clone())
                .unwrap_or_default(),
            "fast" => t("vibe.fast_claude").to_owned(),
            "renameRole" => {
                input.update(cx, |i, cx| i.set_content(text(&command["role"]), cx));
                String::new()
            }
            "rolePrompt" => {
                let name = text(&command["role"]);
                if let Some(project) = self.vibe.state().selected() {
                    input.update(cx, |i, cx| {
                        i.set_content(text(&project.settings["roles"][name]["prompt"]), cx)
                    });
                }
                format!("{name}\n{}", t("vibe.role_prompt_note"))
            }
            _ => text(&command["context"]).to_owned(),
        };
        self.vibe.prompt = Some(Prompt {
            hooks: None,
            host,
            version: self.vibe.target_state().version,
            connection,
            target,
            status: prompt::Status::Editing,
            auto_restore: false,
            folder_request: None,
            sessions: None,
            fast: None,
            label: label.into(),
            hint: hint.into(),
            context,
            command,
            input,
        });
    }
    fn confirm_vibe(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.vibe.prompt.clone() else {
            return;
        };
        // Before the host check, so that a notice for another host closes with an explanation.
        if let Some(target) = f.fast {
            self.vibe.prompt = None;
            self.confirm_fast(target, cx);
            return;
        }
        let input = f.input.read(cx);
        if f.host != self.vibe.target_host()
            || f.folder_request.is_some()
            || f.sessions.is_some()
            || input.is_composing()
            || (!f.hint.is_empty()
                && input.content.trim().is_empty()
                && f.command["op"] != "rolePrompt")
            || f.role_error(self.vibe.state(), cx).is_some()
        {
            return;
        }
        if f.target.is_some() {
            if !matches!(text(&f.command["op"]), "addRole" | "comment") {
                self.submit_prompt(&f, cx);
                return;
            }
            if !f.current(&self.vibe) {
                self.snackbar.show_snackbar(t("vibe.stale"));
                return;
            }
        }
        let mut q = f.command;
        if (q["op"] == "install" || f.hooks.is_some())
            && f.connection != self.vibe.prompt_connection(&f.host)
        {
            self.vibe.prompt = None;
            self.snackbar.show_snackbar(t("vibe.stale"));
            return;
        }
        if let Some(review) = f.hooks
            && let Some(detailed) = review.detail_choice()
        {
            q["detailed"] = detailed.into();
        }
        if !f.hint.is_empty() {
            q["text"] = input.content.to_string().into();
        }
        q["confirmed"] = true.into();
        self.vibe.prompt = None;
        if self.vibe.setup == Some(ChatMenu) {
            self.vibe.close_setup();
        }
        match text(&q["op"]) {
            "addRole" => {
                self.vibe.picker = format!("add:{}", text(&q["text"]).trim());
                self.vibe.open_setup(Models);
            }
            "discard" => self.discard_vibe(&q, cx),
            "comment" => self.add_comment(&q, cx),
            "auto" => {
                let host = text(&q["host"]).to_owned();
                self.local.preferences.vibe_auto.push(host);
                self.vibe.home_tick = 0;
                self.save();
            }
            _ => {
                self.dispatch(f.version, q, cx);
            }
        }
    }
    fn navigate(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if screen != Home && self.vibe.here.project.is_empty() {
            self.vibe.open_setup(Projects);
            return;
        }
        self.vibe.go(screen);
        let state = self.vibe.state();
        match screen {
            Files => {
                self.dispatch(state.version, json!({"op":"file","name":"."}), cx);
            }
            Changes => {
                self.dispatch(state.version,json!({"op":"git","workspace":state.workspaces.iter().find(|w|w.status=="review").map(|w|&w.id)}),cx);
            }
            _ => (),
        }
    }
    fn history_vibe(&mut self, next: bool, cx: &mut Context<Self>) {
        let v = &mut self.vibe;
        let (from, to) = if next {
            (&mut v.forward, &mut v.back)
        } else {
            (&mut v.back, &mut v.forward)
        };
        if let Some(place) = from.pop() {
            to.push(v.here.clone());
            v.here = place.clone();
            v.tabs.open(&v.here, false);
            v.requested = None;
            v.selecting = None;
            v.reference = None;
            v.suspend_prompt();
            v.raised = None;
            if !place.project.is_empty() && place.screen != Home {
                self.select_vibe(place.host, place.project, Some(place.conversation), cx);
            }
        }
    }
    fn divider(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        div()
            .flex_shrink_0()
            .debug_selector(move || format!("v-divider-{i}"))
            .bg(rgb(p.line))
            .hover(move |d| d.bg(rgb(p.accent)))
            .when(i == 2, |d| d.h(px(4.)).w_full().cursor_row_resize())
            .when(i != 2, |d| d.w(px(4.)).h_full().cursor_col_resize())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, _| s.vibe.drag = Some(i)),
            )
    }
    pub(super) fn vibe_workspace(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.local.preferences.vibe_yolo.is_none() {
            return self.vibe_intro(cx);
        }
        self.vibe.navigation.begin_frame();
        let p = self.palette;
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        self.vibe.progress_due = None;
        self.vibe.prepare_tabs(width, height, w, cx);
        self.poll_vibe(cx);
        if self.vibe.setup == Some(EditDraft)
            && (self.vibe.expanded_draft.as_ref() != Some(&self.vibe.key())
                || self.vibe.here.screen == Home
                || self.vibe.switching_page()
                || self.vibe.state().selected().is_none())
        {
            self.vibe.close_setup();
        }
        if self.vibe.setup == Some(Requests) && self.vibe.state().approvals.is_empty() {
            self.vibe.close_setup();
        }
        if self.vibe.sizes[0] == 0. {
            self.vibe.sizes = [224., 320., 180.];
        }
        // Collapse a dock on resize. Explicitly opening it in a short window
        // uses the whole pane so it cannot cover Send, Stop or the editor.
        if height < COMPACT_HEIGHT && self.vibe.raised != Some(Raised::Tray) {
            if self.vibe.tool != 0 {
                self.vibe.docks.suspended_tray = Some(std::mem::take(&mut self.vibe.tool));
            }
            self.vibe.tray_focus = None;
        } else if height >= COMPACT_HEIGHT
            && let Some(tool) = self.vibe.docks.suspended_tray.take()
        {
            self.vibe.tool = tool;
        }
        self.vibe.restore_prompt(cx);
        if self.vibe.prompt.is_none() {
            self.vibe.confirmation.restore(w);
        }
        if self.vibe.setup.is_none() {
            self.vibe.setup_modal.restore(w);
        }
        if std::mem::take(&mut self.vibe.reveal_terminal) {
            self.vibe.open_tool(1, w, cx);
        }
        if self.vibe.query.is_none() {
            self.vibe.query = Some(field(t("vibe.search"), cx));
        }
        self.prepare_explorer(width, cx);
        self.prepare_logs(cx);
        let screen = self.vibe.here.screen;
        let strip = self
            .vibe
            .single_strip()
            .then(|| self.vibe_strip(self.vibe.tabs.workspace.active, cx));
        let state = self.vibe.state();
        let count: usize = self
            .vibe
            .hosts
            .values()
            .filter(|s| s.connected)
            .flat_map(|s| &s.summaries)
            .map(|s| s.approvals as usize)
            .sum();
        let path = if self.vibe.switching_page() {
            t("vibe.connect")
        } else {
            state
                .selected()
                .filter(|_| screen != Home)
                .map_or(t("vibe.projects"), |project| project.name.as_str())
        };
        let branch = if state.git["repo"] == false {
            t("vibe.folder")
        } else {
            text(&state.git["branch"])
        };
        let mut bar = toolbar(p)
            .debug_selector(|| "app-toolbar".into())
            .px(px(EDGE))
            .child(self.manual_button(cx))
            .when(width >= 560., |d| {
                d.child(div().font_weight(FontWeight::BOLD).child("DGL"))
            })
            .child(
                self.vbutton(
                    "v-switch".into(),
                    format!("{} · {path}", t("vibe.projects")).into(),
                    cx,
                    |s, _, _| s.vibe.open_setup(Switcher),
                )
                .max_w(px((width * 0.27).min(260.)))
                .gap_1()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(path.to_owned()),
                )
                .child(UiIcon::ChevronDown.render(p.muted)),
            )
            .when(
                width >= 560. && !branch.is_empty() && screen != Home,
                |bar| {
                    bar.child(
                        row()
                            .max_w(px(160.))
                            .text_color(rgb(p.muted))
                            .child(UiIcon::Changes.render(p.muted))
                            .child(div().truncate().child(branch.to_owned())),
                    )
                },
            )
            .child(separator(p))
            .child(self.vicon(
                "v-back",
                UiIcon::ArrowLeft,
                t("vibe.previous"),
                cx,
                |s, _, cx| s.history_vibe(false, cx),
            ))
            .child(self.vicon(
                "v-next",
                UiIcon::ArrowRight,
                t("vibe.forward"),
                cx,
                |s, _, cx| s.history_vibe(true, cx),
            ))
            .child(strip.unwrap_or_else(|| div().flex_1()))
            .child(
                self.vicon(
                    "v-search",
                    UiIcon::Search,
                    t("vibe.search"),
                    cx,
                    |s, w, cx| {
                        s.vibe.search = !s.vibe.search;
                        if s.vibe.search {
                            w.focus(&s.vibe.query.as_ref().unwrap().focus_handle(cx))
                        }
                    },
                )
                .when(self.vibe.search, |d| d.bg(rgb(p.selection))),
            )
            .when(count > 0 && width >= 500., |d| {
                d.child(
                    self.vbutton(
                        "v-approval".into(),
                        format!("{} {count}", t("vibe.approval")).into(),
                        cx,
                        |s, _, _| {
                            s.vibe.filter = 1;
                            if s.vibe.here.screen != Home {
                                s.vibe.go(Home);
                            }
                        },
                    )
                    .native_tooltip(t("vibe.approval"))
                    .gap_1()
                    .child(UiIcon::Approval.render(if count > 0 { p.caution } else { p.muted }))
                    .child(count.to_string())
                    .text_color(rgb(p.caution)),
                )
            })
            .child(separator(p))
            .child(self.vicon(
                "v-config",
                UiIcon::Settings,
                t("common.settings"),
                cx,
                |s, _, _| s.open_settings(settings::SettingsCategory::General),
            ));
        if width > 800. {
            bar = bar.child(self.vicon(
                "v-alerts",
                UiIcon::Bell,
                t("vibe.notifications"),
                cx,
                |s, _, _| s.dialog = Some(Dialog::GeneralNotifications),
            ));
        }
        let (rail, right_rail) = self.rails(width, cx);
        let full_tray = self.vibe.raised == Some(Raised::Tray);
        let panels = self.vibe.dock_widths(width);
        let reserve = |size, side| {
            if size > 0. && panels.drawer != Some(side) {
                size + 4.
            } else {
                0.
            }
        };
        let left_width = reserve(panels.left, Raised::Left);
        let right_width = reserve(panels.right, Raised::Right);
        let center_width = width - RAIL * 2. - left_width - right_width;
        let mut area = div().relative().flex().flex_1().min_h_0().min_w_0();
        let mut drawer = None;
        if panels.left > 0. {
            let left = column()
                .debug_selector(|| "v-left-dock".into())
                .bg(rgb(p.panel))
                .w(px(panels.left))
                .flex_shrink_0()
                .overflow_hidden()
                .child(self.pane_header(0, cx))
                .child(self.vibe_tree(cx));
            if panels.drawer == Some(Raised::Left) {
                drawer = Some(left.left_0());
            } else {
                area = area.child(left).child(self.divider(0, cx));
            }
        }
        let mut body = column().flex_1();
        if !full_tray {
            let mut main = div().flex().flex_1().min_h_0().min_w_0();
            let mut center = column().flex_1().overflow_hidden();
            if self.vibe.search {
                let input = self.vibe.query.clone().unwrap();
                input.update(cx, |i, _| i.palette = p);
                center = center.child(input);
            }
            let tabs = &mut self.vibe.tabs;
            tabs.extra_width = if tabs.multiple() { 0. } else { right_width };
            let (min_w, min_h) = tabs.workspace.layout.minimum();
            let tray = if self.vibe.tool == 0 {
                TOOLBAR_HEIGHT
            } else {
                self.vibe.sizes[2].clamp(
                    MIN_TRAY_HEIGHT,
                    (height * 0.48).min(height - 288.).max(MIN_TRAY_HEIGHT),
                ) + 4.
            };
            let center_height = if tabs.multiple() {
                let search = if self.vibe.search {
                    FIELD_HEIGHT + 2.
                } else {
                    0.
                };
                height - TOOLBAR_HEIGHT - STATUS_HEIGHT - tray - search
            } else {
                height
            };
            tabs.tiled = tabs.multiple() && center_width >= min_w && center_height >= min_h;
            let layout = if tabs.tiled {
                tabs.workspace.layout.clone()
            } else {
                Layout::Group {
                    id: tabs.workspace.active,
                }
            };
            let preview = tabs.preview;
            center = center.child(div().flex_1().min_h_0().min_w_0().child(self.render_layout(
                layout,
                vec![],
                preview,
                size(center_width, center_height),
                None,
                cx,
            )));
            main = main.child(center);
            if panels.right > 0. {
                let right = column()
                    .debug_selector(|| "v-right-dock".into())
                    .bg(rgb(p.panel))
                    .w(px(panels.right))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(self.pane_header(1, cx))
                    .child(match self.vibe.inspector().unwrap() {
                        Inspector::Chat => self.chat_view(panels.right, height, true, cx),
                        Inspector::Logs => self.event_view(true, panels.right >= 680., cx),
                        Inspector::Tasks => self.task_view(true, panels.right >= 600., cx),
                        Inspector::Usage => column().flex_1().child(self.usage_view(panels.right)),
                    });
                if panels.drawer == Some(Raised::Right) {
                    drawer = Some(right.right_0());
                } else {
                    main = main.child(self.divider(1, cx)).child(right);
                }
            }
            body = body.child(main);
            if self.vibe.tool != 0 {
                body = body.child(self.divider(2, cx));
            }
        }
        area =
            area.child(body.child(self.bottom_panel(height, width - RAIL * 2. - left_width, cx)));
        if let Some(panel) = drawer {
            area = area.child(
                panel
                    .id("v-drawer")
                    .occlude()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .shadow_lg(),
            );
        }
        let state = self.vibe.state();
        let status = if screen == Home {
            String::new()
        } else {
            format!(
                "{}   {}",
                self.host_label(&self.vibe.here.host),
                t(if state.connected {
                    "hierarchy.connected"
                } else {
                    "common.disconnected"
                })
            )
        };
        let mut content = column().flex_1().child(bar).child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(rail)
                .child(area)
                .child(right_rail),
        );
        if let Some(drafts) = self.prompt_drafts(cx) {
            content = content.child(drafts);
        }
        let setup = self.setup_panel(w, cx);
        let overlay = self.vibe.prompt.clone().map(|f| {
            let picking = f.folder_request.is_some();
            let sessions = f.sessions.is_some();
            let inputs = (!picking && !sessions && !f.hint.is_empty())
                .then(|| f.input.focus_handle(cx))
                .into_iter()
                .collect();
            self.vibe.confirmation.begin(
                if sessions {
                    "sessions"
                } else if picking {
                    "folders"
                } else {
                    "vibe"
                },
                inputs,
                w,
                cx,
            );
            self.prepare_prompt_input(&f, w, cx);
            let register = f.command["op"] == "register";
            let revise = f.command["op"] == "revise";
            let editing = f.target.is_some() && !picking && !sessions;
            let mut prompt = column()
                .debug_selector(|| "v-prompt".into())
                .w(px(if revise {
                    900.
                } else if f.hooks.is_some() {
                    680.
                } else {
                    480.
                }))
                .max_w_full()
                .when(revise || f.hooks.is_some(), |d| {
                    d.h(px((height - 24.).clamp(0., 600.))).max_h_full()
                })
                .p(px(if f.hooks.is_some() { 12. } else { GUTTER }))
                .gap_2()
                .when(editing, |d| d.max_h_full())
                .when(editing && height < 250., |d| d.p_2().gap_1())
                .rounded_md()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.line))
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(
                    if register || sessions || f.hooks.is_some() {
                        let label = if sessions {
                            t("vibe.import_session")
                        } else if picking {
                            t("vibe.pick_folder")
                        } else {
                            &f.label
                        };
                        format!("{label} · {}", self.host_label(&f.host))
                    } else {
                        f.label.clone()
                    },
                ));
            if let Some(review) = &f.hooks {
                prompt = prompt.child(
                    self.vibe
                        .list("v-hook-review")
                        .min_h_0()
                        .debug_selector(|| "v-hook-review".into())
                        .child(self.hook_review(review, true, cx)),
                );
            } else if !f.context.is_empty() {
                prompt = prompt.child(
                    div()
                        .id("v-prompt-context")
                        .min_h_0()
                        .max_h(px((height - 165.).clamp(60., 320.)))
                        .overflow_y_scroll()
                        .child(f.context.clone()),
                );
            }
            if let Some(import) = &f.sessions {
                prompt = self.session_dialog(prompt, import, height, cx);
            } else if let Some(id) = &f.folder_request {
                prompt = self.folder_dialog(prompt, id, height, cx);
            } else {
                if register {
                    prompt = prompt
                        .child(
                            row()
                                .child(div().flex_1().min_w_0().child(f.input.clone()))
                                .child(self.vbtn(
                                    "v-folder-open",
                                    t("vibe.pick_folder"),
                                    cx,
                                    |s, _, cx| s.pick_project_folder(cx),
                                )),
                        )
                        .child(fit(self.vbtn(
                            "v-session-open",
                            t("vibe.import_session"),
                            cx,
                            |s, _, cx| s.pick_session(cx),
                        )));
                } else if revise {
                    prompt = prompt.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .key_context("VibeComposer")
                            .child(f.input.clone()),
                    );
                } else if !f.hint.is_empty() {
                    prompt = prompt.child(div().flex_shrink_0().child(f.input.clone()));
                }
                if let Some(error) = f
                    .role_error(self.vibe.state(), cx)
                    .or_else(|| f.notice(&self.vibe))
                {
                    prompt = prompt.child(
                        div()
                            .id("v-prompt-error")
                            .debug_selector(|| "v-prompt-error".into())
                            .flex_shrink_0()
                            .max_h(px(if revise {
                                (height - 150.).clamp(20., 54.)
                            } else {
                                (height - 180.).clamp(20., 54.)
                            }))
                            .overflow_y_scroll()
                            .text_color(rgb(p.danger))
                            .child(error.to_owned()),
                    );
                }
                prompt = prompt.child(self.prompt_actions(&f, width, cx));
            }
            self.vibe.confirmation.finish(w);
            div()
                .id("v-prompt-overlay")
                .occlude()
                .absolute()
                .inset_0()
                .p_3()
                .bg(rgba(0x00000099))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(prompt)
        });
        let state = self.vibe.state();
        let offline = screen != Home && !state.connected && !self.vibe.here.host.is_empty();
        let mut reconnect = offline.then(|| {
            self.vbtn("v-offline", t("vibe.offline"), cx, |s, _, _| {
                s.vibe.open_setup(Projects)
            })
            .text_color(rgb(p.caution))
        });
        // The split groups already show their own connection status. Avoid resizing all
        // pages whenever focus crosses between an online and an offline host.
        if !self.vibe.tabs.multiple()
            && let Some(button) = reconnect.take()
        {
            content = content.child(fit(button).px(px(INSET)));
        }
        if screen != Home
            && !state.error.is_empty()
            && !(offline && state.error == t("vibe.offline"))
        {
            content = content.child(
                div()
                    .text_color(rgb(p.danger))
                    .px(px(GUTTER))
                    .py_1()
                    .child(state.error.clone()),
            );
        }
        if !status.is_empty() || state.busy || self.vibe.tabs.multiple() {
            content = content.child(
                row()
                    .px(px(GUTTER))
                    .h(px(STATUS_HEIGHT))
                    .text_size(px(12.))
                    .bg(rgb(p.session_header))
                    .child(div().flex_1().min_w(px(48.)).truncate().child(status))
                    .children(reconnect.map(|button| button.h(px(STATUS_HEIGHT))))
                    .when(state.busy, |d| d.child("…"))
                    .children(
                        (screen != Home)
                            .then(|| self.usage_strip(width, cx))
                            .flatten(),
                    ),
            );
        }
        div()
            .id("desktop")
            .size_full()
            .flex()
            .overflow_hidden()
            .track_focus(&self.focus)
            .tab_group()
            .font_family(platform::UI_FONT)
            .text_size(px(13.))
            .bg(rgb(p.bg))
            .text_color(rgb(p.fg))
            .capture_any_mouse_down(cx.listener(|s, _, _, _| {
                crate::cadence::wake();
                s.pointer.middle_press = None;
            }))
            .on_drag_move::<tabs::DragPage>(cx.listener(|_, _, _, cx| {
                cx.notify();
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if s.vibe.draft_drag.is_some() {
                    s.vibe.resize_draft(e);
                    cx.notify();
                    return;
                }
                if e.dragging()
                    && s.vibe
                        .tabs
                        .pointer
                        .resize(&mut s.vibe.tabs.workspace.layout, e.position)
                {
                    cx.notify();
                }
                if let Some(i) = s.vibe.drag {
                    if !e.dragging() {
                        s.vibe.drag = None;
                        return;
                    }
                    let x = f32::from(e.position.x);
                    s.vibe.sizes[i] = match i {
                        0 => (x - RAIL).clamp(156., (width * 0.26).max(156.)),
                        1 => (width - RAIL - x).clamp(240., (width * 0.37).max(240.)),
                        _ => (height - f32::from(e.position.y) - STATUS_HEIGHT)
                            .clamp(MIN_TRAY_HEIGHT, (height * 0.65).max(MIN_TRAY_HEIGHT)),
                    };
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|s, e, w, cx| {
                s.vibe.draft_drag = None;
                s.vibe.drag = None;
                s.finish_vibe_drag(e, w, cx);
            }))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && s.cancel_rail_drag(w, cx) {
                    return;
                }
                if s.dialog.is_some() {
                    if e.keystroke.key == "escape" {
                        s.dismiss_dialog(cx);
                    }
                    return;
                }
                let key = &e.keystroke;
                if key.key == "escape" && s.vibe.tabs.pointer.dragging_tab.take().is_some() {
                    cx.stop_active_drag(w);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if let Some(prompt) = &s.vibe.prompt {
                    match key.key.as_str() {
                        "tab" => {
                            prompt.input.update(cx, TextInput::commit_composition);
                            s.vibe.confirmation.cycle(key.modifiers.shift, w);
                            s.vibe.navigation.reveal(w.focused(cx));
                        }
                        "escape" if prompt.sessions.is_some() => s.cancel_session_import(w, cx),
                        "escape" if prompt.folder_request.is_some() => s.close_folder_dialog(),
                        "escape" if !e.is_held && !prompt.input.read(cx).is_composing() => {
                            let discard = prompt.target.is_none() || prompt.current(&s.vibe);
                            s.vibe.close_prompt(discard)
                        }
                        "enter"
                            if prompt.input.focus_handle(cx).is_focused(w)
                                && (prompt.command["op"] != "revise"
                                    || key.modifiers.control
                                    || key.modifiers.platform) =>
                        {
                            if !e.is_held {
                                s.confirm_vibe(cx)
                            }
                        }
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                // The inline and expanded editors share the same focus and shortcuts.
                if key.modifiers == Modifiers::default()
                    && matches!(key.key.as_str(), "escape" | "tab")
                    && s.reference_key(&key.key, w, cx)
                {
                    return;
                }
                if key.key == "enter"
                    && (key.modifiers.control || key.modifiers.platform)
                    && s.composer_accepts_key(w, cx)
                {
                    s.send_vibe(cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if s.vibe.setup.is_some() {
                    match key.key.as_str() {
                        _ if s.vibe.setup == Some(ImportSettings)
                            && key.modifiers == Modifiers::default()
                            && s.vibe.navigation.scroll_key("v-import-list", &key.key) => {}
                        "tab" => {
                            s.vibe.setup_modal.cycle(key.modifiers.shift, w);
                            s.vibe.navigation.reveal(w.focused(cx));
                        }
                        "escape"
                            if !e.is_held
                                && s.vibe.setup == Some(Settings)
                                && f32::from(w.viewport_size().width) < 680.
                                && s.vibe.category.is_some() =>
                        {
                            s.vibe.category = None
                        }
                        "escape" if !e.is_held => s.vibe.back_setup(),
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if s.tabs.iter().any(|tab| {
                    s.vibe.terminal_visible(tab.id) && tab.terminal.focus_handle(cx).is_focused(w)
                }) {
                    return;
                }
                if key.key == "tab"
                    && !key.modifiers.platform
                    && !key.modifiers.control
                    && !key.modifiers.alt
                {
                    if key.modifiers.shift {
                        w.focus_prev()
                    } else {
                        w.focus_next()
                    }
                    s.vibe.navigation.reveal(w.focused(cx));
                } else if key.key == "escape" {
                    if e.is_held {
                        return;
                    }
                    let width = f32::from(w.viewport_size().width);
                    if !s.vibe.dismiss_log_popup(width, w, cx) {
                        if s.vibe.search {
                            s.vibe.search = false;
                        } else if s.vibe.raised == Some(Raised::Tray) && s.vibe.tray_focus.is_some()
                        {
                            s.vibe.close_tool(w);
                        } else {
                            s.vibe.raised = None;
                        }
                    }
                } else if key.modifiers.platform || key.modifiers.control {
                    match key.key.as_str() {
                        "s" if s.vibe.here.screen == Files => s.save_vibe(cx),
                        "f" => {
                            s.vibe.search = true;
                            w.focus(&s.vibe.query.as_ref().unwrap().focus_handle(cx));
                        }
                        _ => return,
                    }
                } else {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(content)
            .children(setup)
            .children(overlay)
    }
    fn pane_header(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let label = if i == 0 {
            match self.vibe.explorer() {
                Explorer::Files => "vibe.files",
                Explorer::Changes => "vibe.diff",
                Explorer::Projects => "vibe.projects",
            }
        } else {
            match self.vibe.inspector() {
                Some(Inspector::Tasks) => "vibe.tasks",
                Some(Inspector::Logs) => "vibe.logs",
                Some(Inspector::Usage) => "vibe.usage",
                _ => "vibe.chat",
            }
        };
        let state = self.vibe.state();
        let heading = if i == 1 && self.vibe.inspector() == Some(Inspector::Chat) {
            state
                .chat()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| t("vibe.chat").to_owned())
        } else if i == 1 && self.vibe.inspector() == Some(Inspector::Tasks) {
            format!(
                "{}   {}/{}",
                t(label),
                state.tasks.iter().filter(|t| t.status == "done").count(),
                state.tasks.len()
            )
        } else {
            t(label).to_owned()
        };
        toolbar(self.palette)
            .pr(px(EDGE))
            .gap(px(2.))
            .child(title(heading))
            .when(i == 0 && self.vibe.explorer() == Explorer::Files, |d| {
                d.child(self.vicon(
                    "v-reload-tree",
                    UiIcon::Refresh,
                    t("vibe.refresh"),
                    cx,
                    |s, _, cx| {
                        let name = s
                            .vibe
                            .trees
                            .get(&s.vibe.scope())
                            .map_or(".", |d| d.folder.as_str());
                        s.dispatch(s.vibe.state().version, json!({"op":"file","name":name}), cx);
                    },
                ))
            })
            .when(i == 0 && self.vibe.explorer() == Explorer::Projects, |d| {
                d.child(
                    self.vicon("v-add", UiIcon::Plus, t("vibe.register"), cx, |s, _, _| {
                        s.vibe.open_setup(Projects);
                    }),
                )
            })
            .when(
                i == 1 && self.vibe.inspector() == Some(Inspector::Chat),
                |d| {
                    d.child(self.vicon(
                        "v-chat-menu",
                        UiIcon::More,
                        t("vibe.chat_actions"),
                        cx,
                        |s, _, _| s.vibe.open_setup(ChatMenu),
                    ))
                },
            )
            .when(
                i == 1 && self.vibe.inspector() == Some(Inspector::Usage),
                |d| d.child(self.usage_refresh(&self.vibe.here.host, cx)),
            )
            .child(self.vicon(
                format!("v-close-{i}"),
                UiIcon::Close,
                t("vibe.close_panel"),
                cx,
                move |s, _, _| {
                    s.vibe.raised = None;
                    if i == 0 {
                        s.vibe.hide_left = true
                    } else {
                        s.vibe.hide_right = true
                    }
                },
            ))
    }
    fn tray_max_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let full = self.vibe.raised == Some(Raised::Tray);
        self.vicon(
            "v-max-2",
            if full {
                UiIcon::Restore
            } else {
                UiIcon::Expand
            },
            t(if full { "vibe.restore" } else { "vibe.expand" }),
            cx,
            move |s, _, _| s.vibe.raised = (!full).then_some(Raised::Tray),
        )
    }
}
