//! Project workspace. Only the selected host has a live detail subscription.
//! Inputs and document buffers are keyed by host/project/chat, never by tab index.
use super::*;
use dgl_core::vibe::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod activity;
mod agents;
mod code;
mod folders;
mod logs;
mod markdown;
mod navigation;
mod provider;
mod references;
#[cfg(debug_assertions)]
mod sample;
mod sessions;
mod setup;
mod tabs;
mod tasks;
#[cfg(test)]
mod tests;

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
    Settings,
    Projects,
    Models,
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
    generation: Option<u64>,
    folder_request: Option<String>,
    sessions: Option<sessions::Import>,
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
    selecting: Option<String>,
    tick: u64,
    home_tick: u64,
    drafts: HashMap<String, Entity<TextInput>>,
    reference: Option<references::Search>,
    initial: HashMap<String, Value>,
    sent: HashMap<String, PendingDraft>,
    prompt: Option<Prompt>,
    confirmation: modal::Modal,
    setup: Option<Setup>,
    expanded_agent: Option<dgl_core::agent::Agent>,
    setup_modal: modal::Modal,
    project_host: Option<String>,
    registration: Option<(String, String)>,
    navigation: navigation::Navigation,
    query: Option<Entity<TextInput>>,
    search: bool,
    sort: bool,
    filter: usize,
    task_scroll: ScrollHandle,
    graph_open: Option<bool>,
    assignment: Option<VibeApproval>,
    picker: String,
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
    maximized: Option<usize>,
    pub(super) creating: HashMap<(u64, u64), (String, u64)>,
    terminals: HashMap<String, Vec<TabId>>,
    terminal: Option<TabId>,
    reveal_terminal: bool,
    chats: HashMap<String, activity::ChatList>,
    auto: HashMap<String, u64>,
    #[cfg(debug_assertions)]
    sample: bool,
}
const TOOLBAR_HEIGHT: f32 = 38.;
const CONTROL_HEIGHT: f32 = 28.;
const GUTTER: f32 = 10.;
const STATUS_HEIGHT: f32 = 26.;
// The tray has a tab strip, a toolbar and at least one complete home log row.
const MIN_TRAY_HEIGHT: f32 = TOOLBAR_HEIGHT * 2. + 44.;

fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn row() -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .flex_shrink_0()
        .gap(px(4.))
}
fn toolbar(p: theme::Palette) -> Div {
    row()
        .w_full()
        .h(px(TOOLBAR_HEIGHT))
        .px(px(GUTTER))
        .bg(rgb(p.panel))
        .border_b_1()
        .border_color(rgb(p.line))
}
fn separator(p: theme::Palette) -> Div {
    div()
        .flex_shrink_0()
        .mx_1()
        .w(px(1.))
        .h(px(18.))
        .bg(rgb(p.line))
}
fn group(p: theme::Palette) -> Div {
    column()
        .flex_shrink_0()
        .bg(rgb(p.panel))
        .border_1()
        .border_color(rgb(p.line))
        .rounded_sm()
        .gap_2()
        .p(px(GUTTER))
}
fn title(label: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .flex_1()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn profile(v: &Value) -> String {
    ["agent", "model", "effort"]
        .map(|k| text(&v[k]))
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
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
fn field(hint: &str, cx: &mut Context<Desktop>) -> Entity<TextInput> {
    let value = cx.new(|cx| {
        let mut input = TextInput::new("", hint, false, cx).with_tab_stop();
        input.compact = true;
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
        "review" => ("±", t("vibe.review"), p.caution),
        "done" => ("✓", t("vibe.done"), p.fg),
        "stopped" => ("■", t("vibe.stopped"), p.muted),
        "stopping" => ("■", t("vibe.stopping"), p.muted),
        "proposed" => ("◇", t("vibe.proposed"), p.caution),
        "queued" => ("○", t("vibe.queued"), p.muted),
        "applied" => ("✓", t("vibe.applied"), p.fg),
        "clean" => ("✓", t("vibe.clean"), p.fg),
        _ => ("○", "", p.muted),
    }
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
    fn composer_profile(&self) -> &Value {
        self.initial_options()
            .and_then(|v| v.get("profile"))
            .unwrap_or_else(|| self.state().profile())
    }
    fn orchestrating(&self) -> bool {
        if let Some(chat) = self.state().chat() {
            return chat.orchestrate == 1;
        }
        self.initial_options()
            .and_then(|v| v["orchestrate"].as_bool())
            .unwrap_or_else(|| {
                self.state()
                    .selected()
                    .is_some_and(|p| p.settings["orchestrate"] == true)
            })
    }
    pub(super) fn attached(&mut self, scope: String, id: TabId) {
        self.terminals.retain(|_, tabs| {
            tabs.retain(|&tab| tab != id);
            !tabs.is_empty()
        });
        self.terminals.entry(scope.clone()).or_default().push(id);
        if self.scope() == scope {
            self.terminal = Some(id);
        }
    }
    pub(super) fn terminal_visible(&self, id: TabId) -> bool {
        self.tool == 1
            && self.terminal == Some(id)
            && self
                .terminals
                .get(&self.scope())
                .is_some_and(|tabs| tabs.contains(&id))
            && self.here.screen != Home
            && self.maximized.is_none_or(|i| i == 2)
            && self.prompt.is_none()
            && self.setup.is_none()
    }
    fn open_tool(&mut self, tool: usize, window: &Window, cx: &App) {
        self.tool = tool;
        self.maximized = (f32::from(window.viewport_size().height) < COMPACT_HEIGHT).then_some(2);
        if self.maximized.is_some() && self.tray_focus.is_none() {
            self.tray_focus = window.focused(cx);
        }
    }
    fn close_tool(&mut self, window: &mut Window) {
        self.tool = 0;
        self.maximized = None;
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
    fn go(&mut self, screen: Screen) {
        self.close_setup();
        if self.here.screen == screen
            && (!self.tabs.multiple() || self.tabs.workspace.selected().is_some())
        {
            self.hide_left = !self.hide_left;
            return;
        }
        self.back.push(self.here.clone());
        self.forward.clear();
        self.here.screen = screen;
        self.tabs.open(&self.here, false);
        self.reference = None;
        self.maximized = None;
        self.prompt = None;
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
        if self.target_host() == host {
            self.prompt = None;
            self.registration = None;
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
                    ack: String::new(),
                    references: None,
                    folders: None,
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
    fn accept(&mut self, host: &str, s: VibeHostOverview, cx: &mut Context<Desktop>) {
        if !s.busy
            && let Some((_, id)) = self.registration.take_if(|(target, _)| target == host)
            && self.target_host() == host
            && s.connected
            && s.ack == id
            && s.selected().is_some()
        {
            self.enter_project(host, s.project.clone(), s.conversation.clone());
        }
        if let Some(f) = &mut self.prompt
            && f.host == host
            && f.command["op"] == "register"
        {
            // Reads advance the version. Only follow them on the original host connection.
            if s.connected
                && s.installed
                && f.generation
                    == self
                        .connections
                        .get(host)
                        .map(|c| c.state().generation.connection)
            {
                f.version = s.version;
            } else {
                self.prompt = None;
            }
        }
        let scope = format!("{}:{}", host, s.project);
        let key = format!("{scope}:{}", s.conversation);
        if !s.busy
            && let Some(sent) = self.sent.remove(host)
            && s.connected
            && s.ack == sent.id
        {
            self.tabs.sent(&sent.key, &s.conversation);
            let unchanged = match self.drafts.get(&sent.key) {
                Some(input) => input.update(cx, |i, cx| {
                    if i.is_composing()
                        || i.content.as_ref() != sent.text.as_deref().unwrap_or_default()
                    {
                        return false;
                    }
                    if sent.text.is_some() {
                        i.set_content("", cx);
                    }
                    true
                }),
                None => sent.text.is_none(),
            };
            if unchanged && self.initial.get(&sent.key) == sent.initial.as_ref() {
                self.initial.remove(&sent.key);
            }
        }
        // A late snapshot of the old conversation must not rename the selected tab.
        if host == self.here.host
            && (!s.connected || (!s.busy && self.selecting.as_ref() == Some(&s.ack)))
        {
            self.selecting = None;
        }
        // An import must verify the session and the registration receipt
        // before switching the workspace to the returned project.
        if host == self.here.host
            && s.connected
            && !s.busy
            && self.requested.is_none()
            && self.selecting.is_none()
            && !self.prompt.as_ref().is_some_and(|f| f.sessions.is_some())
        {
            if self.here.project != s.project {
                self.terminal = self
                    .terminals
                    .get(&scope)
                    .and_then(|tabs| tabs.last().copied());
            }
            self.here.project = s.project.clone();
            self.here.conversation = s.conversation.clone();
            self.tabs.resolved(&self.here);
            let selected = self.task();
            if !selected.is_empty() && !s.tasks.iter().any(|t| t.id == selected) {
                self.select_log_task(String::new());
                self.task_scroll = ScrollHandle::new();
            }
        }
        if host == self.here.host
            && (!s.connected
                || !s.installed
                || self.key() != key
                || self.hosts.get(host).is_some_and(|prev| {
                    prev.project != s.project || prev.conversation != s.conversation
                }))
        {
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
        if let Some(old) = self.hosts.get(host)
            && (old.project != s.project || old.conversation != s.conversation)
        {
            self.tabs.remember(host, old);
        }
        self.hosts.insert(host.to_string(), s);
    }
}
impl Desktop {
    pub(super) fn showing_vibe(&self) -> bool {
        self.local.preferences.vibe_mode
    }
    pub(super) fn set_vibe(&mut self, on: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.local.preferences.vibe_mode = on;
        self.launcher.opened = None;
        self.chrome.stale = true;
        self.vibe.close_setup();
        self.vibe.prompt = None;
        self.vibe.reference = None;
        if on {
            self.vibe.auto.clear();
            if !self.vibe.tabs.wide() {
                self.vibe.requested = None;
                self.vibe.selecting = None;
                self.vibe.here.screen = Home;
            }
            self.vibe.home_tick = 0;
            w.focus(&self.focus)
        } else {
            self.group_focus(self.workspace.active, w, cx)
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
        self.outlined(self.vbutton(id, spoken, cx, f))
            .justify_center()
            .px(px(9.))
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
            .w(px(CONTROL_HEIGHT));
        self.icon_labelled(button, icon, label)
    }

    fn vbutton(
        &self,
        id: SharedString,
        spoken: SharedString,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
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
        let button = self
            .button_base(id.clone(), cx, move |s, w, cx| click(s, w, cx))
            .track_focus(&focus)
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
            }))
            .py_0()
            .px(px(6.))
            .h(px(CONTROL_HEIGHT))
            .flex()
            .items_center()
            .max_w_full()
            .text_size(px(13.));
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
        let host = self.vibe.target_host().to_owned();
        let version = self.vibe.target_state().version;
        self.vbtn(id, label, cx, move |s, _, cx| {
            if host == s.vibe.target_host() {
                s.dispatch(version, q.clone(), cx);
            }
        })
    }
    fn ask(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        hint: &'static str,
        q: Value,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.vbtn(id, label, cx, move |s, _, cx| {
            s.form(label, hint, q.clone(), cx)
        })
    }
    fn form(&mut self, label: &str, hint: &str, command: Value, cx: &mut Context<Self>) {
        let input = field(hint, cx);
        // Pin the visible question to the approval that opened the dialog.
        // The display text isn't part of the reply sent to the host.
        let context = match text(&command["op"]) {
            "install" => t("vibe.consent").to_owned(),
            "decide" => self
                .vibe
                .state()
                .approvals
                .iter()
                .find(|a| a.id == command["approval"] && a.revision == command["revision"])
                .map(|a| a.body.clone())
                .unwrap_or_default(),
            _ => text(&command["context"]).to_owned(),
        };
        self.vibe.prompt = Some(Prompt {
            hooks: None,
            host: self.vibe.target_host().to_owned(),
            version: self.vibe.target_state().version,
            generation: self
                .vibe
                .connections
                .get(self.vibe.target_host())
                .map(|c| c.state().generation.connection),
            folder_request: None,
            sessions: None,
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
        let input = f.input.read(cx);
        if f.host != self.vibe.target_host()
            || f.folder_request.is_some()
            || f.sessions.is_some()
            || input.is_composing()
            || (!f.hint.is_empty() && input.content.trim().is_empty())
        {
            return;
        }
        let mut q = f.command;
        if let Some(review) = f.hooks {
            if f.generation
                != self
                    .vibe
                    .connections
                    .get(&f.host)
                    .map(|c| c.state().generation.connection)
            {
                self.vibe.prompt = None;
                self.snackbar.show_snackbar(t("vibe.stale"));
                return;
            }
            if let Some(detailed) = review.detail_choice() {
                q["detailed"] = detailed.into();
            }
        }
        if !f.hint.is_empty() {
            q["text"] = input.content.to_string().into();
        }
        q["confirmed"] = true.into();
        if q["op"] == "register" {
            if let Some(id) = self.dispatch(f.version, q, cx) {
                self.vibe.registration = Some((f.host, id));
                self.vibe.prompt = None;
            }
            return;
        }
        self.vibe.prompt = None;
        match text(&q["op"]) {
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
            v.prompt = None;
            v.maximized = None;
            if !place.project.is_empty() && place.screen != Home {
                self.select_vibe(place.host, place.project, Some(place.conversation), cx);
            }
        }
    }
    fn divider(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        div()
            .flex_shrink_0()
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
        self.vibe.navigation.begin_frame();
        let p = self.palette;
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        self.vibe.prepare_tabs(width, height, w, cx);
        self.poll_vibe(cx);
        if self.vibe.sizes[0] == 0. {
            self.vibe.sizes = [224., 320., 180.];
            self.vibe.tool = if height >= 680. { 2 } else { 0 };
        }
        // Collapse a dock on resize. Explicitly opening it in a short window
        // uses the whole pane so it cannot cover Send, Stop or the editor.
        if height < COMPACT_HEIGHT && self.vibe.maximized.is_none() {
            self.vibe.tool = 0;
            self.vibe.tray_focus = None;
        }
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
            t("vibe.connect").to_string()
        } else if screen == Home {
            t("vibe.home").to_string()
        } else {
            [
                state.selected().map(|p| p.name.clone()),
                state.chat().map(|c| c.name.clone()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("  /  ")
        };
        let mut bar = toolbar(p)
            .px_2()
            .child(self.vbtn("vibe-toggle", t("vibe.manual"), cx, |s, w, cx| {
                s.set_vibe(false, w, cx)
            }))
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
            .child(strip.unwrap_or_else(|| title(path)))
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
            .child(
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
                .when(count > 0, |d| d.text_color(rgb(p.caution))),
            )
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
        let mut rail = column()
            .w(px(40.))
            .bg(rgb(p.panel))
            .border_r_1()
            .border_color(rgb(p.line))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .py_1();
        enum Destination {
            Page(Screen),
            Popup(Setup),
        }
        use Destination::{Page, Popup};
        for (target, icon, label) in [
            (Page(Home), UiIcon::Home, "vibe.home"),
            (Popup(Projects), UiIcon::Projects, "vibe.projects"),
            (Page(Chat), UiIcon::Response, "vibe.chat"),
            (Page(Files), UiIcon::Folder, "vibe.files"),
            (Page(Tasks), UiIcon::Tasks, "vibe.tasks"),
            (Page(Changes), UiIcon::Changes, "vibe.changes"),
            (Popup(Settings), UiIcon::Settings, "vibe.setup"),
        ] {
            let (id, selected) = match target {
                Page(page) => (format!("v-nav-{page:?}"), page == screen),
                Popup(panel) => (format!("v-nav-{panel:?}"), Some(panel) == self.vibe.setup),
            };
            rail = rail.child(
                self.vbutton(
                    id.into(),
                    t(label).into(),
                    cx,
                    move |s, _, cx| match target {
                        Page(page) => s.navigate(page, cx),
                        Popup(panel) => s.vibe.open_setup(panel),
                    },
                )
                .native_tooltip(t(label))
                .child(
                    icon.render(if selected { p.accent } else { p.fg })
                        .size(px(19.)),
                )
                .w(px(34.))
                .h(px(if height < COMPACT_HEIGHT {
                    CONTROL_HEIGHT
                } else {
                    34.
                }))
                .justify_center()
                .rounded_sm()
                .when(selected, |d| d.bg(rgb(p.selection))),
            );
        }
        let max = self.vibe.maximized;
        let left = max == Some(0) || (max.is_none() && !self.vibe.hide_left && width >= 700.);
        let can_dock_right = !self.vibe.tabs.multiple()
            && !self.vibe.switching_page()
            && width >= 1020.
            && (matches!(screen, Chat | Files | Changes | Tasks)
                || (screen == Home && state.connected && !state.tasks.is_empty()));
        let right = max == Some(1) || (max.is_none() && !self.vibe.hide_right && can_dock_right);
        let left_width = if left {
            self.vibe.sizes[0].min(width * 0.32) + 4.
        } else {
            0.
        };
        let right_width = if right {
            self.vibe.sizes[1].min(width * 0.36) + 4.
        } else {
            0.
        };
        let center_width = width - 40. - left_width - right_width;
        let mut area = div().flex().flex_1().min_h_0().min_w_0();
        if left {
            area = area.child(
                column()
                    .bg(rgb(p.panel))
                    .when(max.is_none(), |d| d.w(px(left_width - 4.)).flex_shrink_0())
                    .when(max.is_some(), |d| d.flex_1())
                    .child(self.pane_header(0, cx))
                    .child(self.vibe_tree(cx)),
            );
            if max.is_none() {
                area = area.child(self.divider(0, cx));
            }
        }
        let mut body = column().flex_1();
        let mut main = div().flex().flex_1().min_h_0().min_w_0();
        if max.is_none() {
            let mut center = column().flex_1().overflow_hidden();
            if self.vibe.search {
                let input = self.vibe.query.clone().unwrap();
                input.update(cx, |i, _| i.palette = p);
                center = center.child(input);
            }
            if !left && matches!(screen, Files | Changes) {
                center = center.child(
                    self.vstrip("v-files-menu")
                        .child(self.vbtn(
                            "v-show-tree",
                            t(if screen == Files {
                                "vibe.files"
                            } else {
                                "vibe.diff"
                            }),
                            cx,
                            |s, _, _| s.vibe.maximized = Some(0),
                        ))
                        .child(
                            self.vbtn("v-show-chat", t("vibe.chat"), cx, |s, _, _| s.vibe.go(Chat)),
                        ),
                );
            }
            let tabs = &mut self.vibe.tabs;
            tabs.extra_width = right_width;
            let (min_w, min_h) = tabs.workspace.layout.minimum();
            let tray = if self.vibe.tool == 0 {
                TOOLBAR_HEIGHT
            } else {
                self.vibe.sizes[2].clamp(
                    MIN_TRAY_HEIGHT,
                    (height * 0.48).min(height - 288.).max(MIN_TRAY_HEIGHT),
                ) + 4.
            };
            tabs.tiled = tabs.multiple()
                && center_width >= min_w
                && height - TOOLBAR_HEIGHT - STATUS_HEIGHT - tray >= min_h;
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
                center_width,
                None,
                cx,
            )));
            main = main.child(center);
        }
        if right {
            if max.is_none() {
                main = main.child(self.divider(1, cx));
            }
            let mut side = column()
                .bg(rgb(p.panel))
                .when(max.is_some(), |d| d.flex_1())
                .when(max.is_none(), |d| d.w(px(right_width - 4.)).flex_shrink_0())
                .child(self.pane_header(1, cx));
            side = side.child(match screen {
                Files | Changes => self.chat_view(
                    if max.is_some() {
                        width - 40.
                    } else {
                        right_width - 4.
                    },
                    true,
                    cx,
                ),
                Tasks => self.event_view(true, max == Some(1) && width >= 680., cx),
                _ => self.task_view(true, false, cx),
            });
            main = main.child(side)
        }
        if max != Some(2) {
            body = body.child(main);
        }
        if max.is_none() || max == Some(2) {
            if self.vibe.tool != 0 && max.is_none() {
                body = body.child(self.divider(2, cx));
            }
            body = body.child(self.bottom_panel(height, width - 40. - left_width, cx));
        }
        if max != Some(0) {
            area = area.child(body);
        }
        let state = self.vibe.state();
        let status = format!(
            " {}   {}   {}     {}  {}    ◆ {}    {}",
            self.host_label(&self.vibe.here.host),
            if state.connected { "●" } else { "○" },
            if state.git["repo"] == false {
                t("vibe.folder")
            } else {
                text(&state.git["branch"])
            },
            t("vibe.diff"),
            state.git["count"].as_u64().unwrap_or(0),
            state.approvals.len(),
            profile(self.vibe.composer_profile())
        );
        let mut content = column()
            .flex_1()
            .child(bar)
            .child(div().flex().flex_1().min_h_0().child(rail).child(area));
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
            f.input.update(cx, |i, _| i.palette = p);
            let register = f.command["op"] == "register";
            let mut prompt = column()
                .w(px(480.))
                .max_w_full()
                .p_3()
                .gap_2()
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
                        .flex_initial()
                        .flex_shrink_0()
                        .debug_selector(|| "v-hook-review".into())
                        .max_h(px((height - 165.).clamp(80., 430.)))
                        .child(self.hook_review(review, true, cx)),
                );
            } else if !f.context.is_empty() {
                prompt = prompt.child(
                    div()
                        .id("v-prompt-context")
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
                        .child(self.vbtn(
                            "v-session-open",
                            t("vibe.import_session"),
                            cx,
                            |s, _, cx| s.pick_session(cx),
                        ));
                } else if !f.hint.is_empty() {
                    prompt = prompt.child(f.input.clone());
                }
                prompt = prompt.child(
                    row()
                        .flex_wrap()
                        .justify_end()
                        .child(
                            self.vbtn("v-no", t("vibe.cancel"), cx, |s, _, _| s.vibe.prompt = None),
                        )
                        .child(
                            self.vbtn("v-yes", f.label.clone(), cx, |s, _, cx| s.confirm_vibe(cx))
                                .bg(rgb(p.selection))
                                .when(f.hooks.as_ref().is_some_and(|h| !h.install), |button| {
                                    button.text_color(rgb(p.danger))
                                }),
                        ),
                );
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
        if offline {
            content = content.child(
                self.vbtn("v-offline", t("vibe.offline"), cx, |s, _, _| {
                    s.vibe.open_setup(Projects)
                })
                .text_color(rgb(p.caution)),
            );
        }
        if screen != Home
            && !state.error.is_empty()
            && !(offline && state.error == t("vibe.offline"))
        {
            content = content.child(
                div()
                    .text_color(rgb(p.danger))
                    .px_2()
                    .child(state.error.clone()),
            );
        }
        content = content.child(
            row()
                .px_1()
                .h(px(STATUS_HEIGHT))
                .text_size(px(12.))
                .bg(rgb(p.session_header))
                .child(div().flex_1().truncate().child(status))
                .when(state.busy, |d| d.child("…"))
                .when(can_dock_right && max.is_none(), |bar| {
                    bar.child(
                        self.vicon(
                            "v-right",
                            UiIcon::PanelRight,
                            t(if self.vibe.hide_right {
                                "agent_status.show_panel"
                            } else {
                                "vibe.close_panel"
                            }),
                            cx,
                            |s, _, _| s.vibe.hide_right = !s.vibe.hide_right,
                        )
                        .h(px(STATUS_HEIGHT)),
                    )
                }),
        );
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
            .capture_any_mouse_down(|_, _, _| crate::cadence::wake())
            .on_drag_move::<tabs::DragPage>(cx.listener(|_, _, _, cx| {
                cx.notify();
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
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
                        0 => (x - 40.).clamp(135., width * 0.32),
                        1 => (width - x).clamp(180., width * 0.36),
                        _ => (height - f32::from(e.position.y) - STATUS_HEIGHT)
                            .clamp(MIN_TRAY_HEIGHT, height * 0.65),
                    };
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|s, e, w, cx| {
                s.vibe.drag = None;
                s.finish_vibe_drag(e, w, cx);
            }))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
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
                if key.key == "escape"
                    && s.vibe.prompt.is_none()
                    && s.vibe.setup.is_none()
                    && s.vibe.tabs.menu.take().is_some()
                {
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if let Some(prompt) = &s.vibe.prompt {
                    match key.key.as_str() {
                        "tab" => {
                            s.vibe.confirmation.cycle(key.modifiers.shift, w);
                            s.vibe.navigation.reveal(w.focused(cx));
                        }
                        "escape" if prompt.sessions.is_some() => s.cancel_session_import(w, cx),
                        "escape" if prompt.folder_request.is_some() => s.close_folder_dialog(),
                        "escape" => s.vibe.prompt = None,
                        "enter" if prompt.input.focus_handle(cx).is_focused(w) && !e.is_held => {
                            s.confirm_vibe(cx)
                        }
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if s.vibe.setup.is_some() {
                    match key.key.as_str() {
                        "tab" => {
                            s.vibe.setup_modal.cycle(key.modifiers.shift, w);
                            s.vibe.navigation.reveal(w.focused(cx));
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
                if key.modifiers == Modifiers::default()
                    && matches!(key.key.as_str(), "escape" | "tab")
                    && s.reference_key(&key.key, w, cx)
                {
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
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
                    if s.vibe.maximized == Some(2) && s.vibe.tray_focus.is_some() {
                        s.vibe.close_tool(w);
                    }
                    s.vibe.maximized = None;
                    s.vibe.search = false;
                } else if key.modifiers.platform || key.modifiers.control {
                    match key.key.as_str() {
                        "enter"
                            if s.vibe.prompt.is_none()
                                && s.vibe
                                    .drafts
                                    .get(&s.vibe.key())
                                    .is_some_and(|field| field.focus_handle(cx).is_focused(w)) =>
                        {
                            s.send_vibe(cx)
                        }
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
        let label = match (i, self.vibe.here.screen) {
            (0, Files) => "vibe.files",
            (0, Changes) => "vibe.diff",
            (0, Tasks) => "vibe.tasks",
            (0, _) => "vibe.projects",
            (_, Chat | Home) => "vibe.tasks",
            (_, Tasks) => "vibe.logs",
            _ => "vibe.chat",
        };
        let state = self.vibe.state();
        let heading = if i == 1 && matches!(self.vibe.here.screen, Chat | Home) {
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
            .pr_1()
            .gap(px(2.))
            .child(title(heading))
            .when(i == 0, |d| {
                d.child(
                    self.vicon("v-add", UiIcon::Plus, t("vibe.register"), cx, |s, _, _| {
                        s.vibe.open_setup(Projects);
                    }),
                )
            })
            .child(self.max_btn(i, cx))
            .child(self.vicon(
                format!("v-close-{i}"),
                UiIcon::Close,
                t("vibe.close_panel"),
                cx,
                move |s, _, _| {
                    s.vibe.maximized = None;
                    if i == 0 {
                        s.vibe.hide_left = true
                    } else {
                        s.vibe.hide_right = true
                    }
                },
            ))
    }
    fn max_btn(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let full = self.vibe.maximized == Some(i);
        self.vicon(
            format!("v-max-{i}"),
            if full {
                UiIcon::Restore
            } else {
                UiIcon::Expand
            },
            t(if full { "vibe.restore" } else { "vibe.expand" }),
            cx,
            move |s, _, _| s.vibe.maximized = (!full).then_some(i),
        )
    }
}
