//! Only geometry is persisted. The foreground page owns all interactive controls.
//! Other groups render their own data, never callbacks bound to the current host.
use super::*;
use crate::workspace_ui::{DragPreview, PointerState, TabDropTarget};

const LAYOUT_FILE: &str = "vibe-layout.json";
const WIDE: f32 = 840.;
const PREVIEW_MESSAGES: usize = 32;

impl Place {
    pub(super) fn scope(&self) -> String {
        format!("{}:{}", self.host, self.project)
    }
    pub(super) fn key(&self) -> String {
        format!("{}:{}", self.scope(), self.conversation)
    }
    fn matches(&self, s: &VibeHostOverview) -> bool {
        self.project == s.project && self.conversation == s.conversation
    }
    fn same_page(&self, other: &Place) -> bool {
        self.screen == other.screen
            && (self.screen == Home
                || (self.host == other.host
                    && self.project == other.project
                    && self.conversation == other.conversation))
    }
    fn chat<'a>(&self, panel: &'a Panel) -> Option<&'a VibeConversation> {
        let host = panel.host_state(&self.host);
        host.conversations
            .iter()
            .find(|c| host.project == self.project && c.id == self.conversation)
            .or_else(|| panel.tabs.snapshots.get(&self.key())?.chat())
    }
    fn chat_title<'a>(&'a self, panel: &'a Panel) -> &'a str {
        if self.conversation.is_empty() {
            return t("vibe.new");
        }
        self.chat(panel)
            .map(|c| c.name.as_str())
            .or_else(|| {
                panel
                    .host_state(&self.host)
                    .summaries
                    .iter()
                    .find(|c| c.project == self.project && c.conversation == self.conversation)
                    .map(|c| c.name.as_str())
            })
            .unwrap_or(&self.conversation)
    }
    pub(super) fn preview_profile<'a>(&self, panel: &'a Panel) -> &'a Value {
        let choice = if self.conversation.is_empty() {
            panel
                .initial
                .get(&self.key())
                .and_then(|v| v.get("profile"))
        } else {
            self.chat(panel)
                .map(|c| &c.profile)
                .filter(|p| p.is_object())
        };
        choice
            .or_else(|| {
                panel
                    .host_state(&self.host)
                    .projects
                    .iter()
                    .find(|p| p.id == self.project)
                    .map(|p| &p.settings["main"])
            })
            .unwrap_or(&Value::Null)
    }
}

#[derive(Clone)]
struct Page {
    place: Place,
    latest: bool,
}

pub(crate) struct Tabs {
    pub(super) workspace: Workspace,
    pages: BTreeMap<TabId, Page>,
    pub(crate) pointer: PointerState,
    wide: bool,
    pub(super) tiled: bool,
    pub(super) preview: Option<TabDropTarget>,
    pub(super) snapshots: HashMap<String, VibeHostOverview>,
    pub(super) menu: Option<TabId>,
    // Space recovered from the automatic task/chat sidebar on the first split.
    pub(super) extra_width: f32,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new(Layout::default())
    }
}

impl Tabs {
    fn new(layout: Layout) -> Self {
        Self {
            workspace: Workspace::new(layout),
            pages: Default::default(),
            pointer: Default::default(),
            wide: false,
            tiled: false,
            preview: None,
            snapshots: Default::default(),
            menu: None,
            extra_width: 0.,
        }
    }
    pub(super) fn wide(&self) -> bool {
        self.wide
    }
    pub(super) fn multiple(&self) -> bool {
        self.wide && self.workspace.groups.len() > 1
    }
    fn reveal(&mut self) {
        self.menu = None;
        let w = &self.workspace;
        if let Some(id) = w.selected()
            && let Some(index) = w.groups[&w.active].tabs.iter().position(|t| *t == id)
        {
            self.pointer
                .tab_scroll
                .entry(w.active)
                .or_default()
                .scroll_to_item(index);
        }
    }
    pub(super) fn open(&mut self, place: &Place, latest: bool) {
        if !self.wide {
            return;
        }
        let existing = self
            .pages
            .iter()
            .find_map(|(&id, p)| (p.latest == latest && p.place.same_page(place)).then_some(id));
        let id = if let Some(id) = existing {
            self.workspace
                .select(self.workspace.group_for(id).unwrap(), id);
            id
        } else {
            self.workspace.add_tab()
        };
        self.pages.insert(
            id,
            Page {
                place: place.clone(),
                latest,
            },
        );
        self.reveal();
    }
    // The server resolves a project shortcut and assigns a conversation ID on first send.
    pub(super) fn resolved(&mut self, place: &Place, latest: bool) {
        if place.screen == Home {
            return;
        }
        let Some(id) = self.workspace.selected() else {
            return;
        };
        let Some(page) = self.pages.get(&id) else {
            return;
        };
        if page.latest {
            // The reply can arrive while a resize temporarily hides the tab strip.
            if !latest || page.place.host != place.host || page.place.project != place.project {
                return;
            }
        } else if !self.wide || page.place.same_page(place) {
            return;
        }
        if self
            .pages
            .iter()
            .any(|(&other, p)| other != id && !p.latest && p.place.same_page(place))
        {
            self.remove(id);
            self.open(place, false);
        } else {
            self.pages.insert(
                id,
                Page {
                    place: place.clone(),
                    latest: false,
                },
            );
            self.prune_snapshots();
        }
    }
    pub(super) fn close_files(&mut self, scope: &str) {
        let ids: Vec<_> = self
            .pages
            .iter()
            .filter_map(|(&id, page)| {
                (page.place.screen == Files && page.place.scope() == scope).then_some(id)
            })
            .collect();
        for id in ids {
            self.remove(id);
        }
    }
    fn remove(&mut self, tab: TabId) {
        self.workspace.close(tab);
        self.pages.remove(&tab);
        self.prune_snapshots();
        self.menu = None;
    }
    pub(super) fn background(&self) -> impl Iterator<Item = &Place> {
        self.workspace.groups.iter().filter_map(|(g, group)| {
            if !self.tiled || *g == self.workspace.active {
                return None;
            }
            let page = self.pages.get(&group.selected?)?;
            (!page.latest && page.place.screen != Home).then_some(&page.place)
        })
    }
    // Visibility controls the preview subscription, not the lifetime of its data.
    fn snapshot_pages(&self) -> impl Iterator<Item = &Place> {
        self.pages
            .values()
            .filter(|p| !p.latest && matches!(p.place.screen, Chat | Tasks))
            .map(|p| &p.place)
    }
    fn prune_snapshots(&mut self) {
        if !self.snapshots.is_empty() {
            let open: HashSet<_> = self.snapshot_pages().map(Place::key).collect();
            self.snapshots.retain(|key, _| open.contains(key));
        }
    }
    pub(super) fn forget_host(&mut self, host: &str) {
        for page in self.pages.values().filter(|p| p.place.host == host) {
            self.snapshots.remove(&page.place.key());
        }
    }
    pub(super) fn sent(&mut self, key: &str, conversation: &str) {
        for page in self.pages.values_mut() {
            if !page.latest
                && page.place.screen != Home
                && page.place.conversation.is_empty()
                && page.place.key() == key
            {
                page.place.conversation = conversation.to_string();
                self.snapshots.remove(key);
            }
        }
    }
    pub(super) fn remember(&mut self, host: &str, old: &VibeHostOverview) {
        let key = self
            .snapshot_pages()
            .find(|p| p.host == host && p.matches(old))
            .map(Place::key);
        if let Some(key) = key {
            self.snapshots.insert(
                key,
                VibeHostOverview {
                    project: old.project.clone(),
                    conversation: old.conversation.clone(),
                    conversations: old.chat().cloned().into_iter().collect(),
                    messages: old.messages[old.messages.len().saturating_sub(PREVIEW_MESSAGES)..]
                        .to_vec(),
                    tasks: old.tasks.clone(),
                    status: old.status.clone(),
                    approvals: old.approvals.clone(),
                    seq: old.seq,
                    ..Default::default()
                },
            );
        }
    }
    pub(super) fn refresh(
        &mut self,
        host: &str,
        current: &VibeHostOverview,
        summary: bool,
        conn: &Connection,
    ) -> bool {
        let mut changed = false;
        let pages: Vec<_> = self
            .background()
            .filter(|p| {
                p.host == host
                    && !p.conversation.is_empty()
                    && (summary || !p.matches(current))
                    && matches!(p.screen, Chat | Tasks)
            })
            .cloned()
            .collect();
        for page in pages {
            let key = page.key();
            let after = self.snapshots.get(&key).map_or(0, |s| s.version);
            if let Some(mut view) = conn
                .vibe()
                .preview(&page.project, &page.conversation, after)
            {
                // Preview replies omit conversation names and model overrides.
                // Keep only this chat's metadata from its last foreground visit.
                if let Some(previous) = self.snapshots.get_mut(&key) {
                    if view.seq < previous.seq {
                        continue;
                    }
                    view.conversations = std::mem::take(&mut previous.conversations);
                }
                view.events.clear();
                view.messages
                    .drain(..view.messages.len().saturating_sub(PREVIEW_MESSAGES));
                self.snapshots.insert(key, view);
                changed = true;
            }
        }
        changed
    }
    fn size(&self, group: GroupId) -> (f32, f32) {
        let bounds = self
            .pointer
            .group_bounds
            .get(&group)
            .copied()
            .unwrap_or_default();
        (
            f32::from(bounds.size.width) + self.extra_width,
            f32::from(bounds.size.height),
        )
    }
    fn target(&self, tab: TabId, point: Point<Pixels>) -> Option<TabDropTarget> {
        if self.multiple() && !self.tiled {
            return None;
        }
        self.pointer.tab_drop_target(
            &self.workspace,
            tab,
            point,
            if self.multiple() { TOOLBAR_HEIGHT } else { 0. },
            self.extra_width,
        )
    }
}

impl Panel {
    pub(super) fn selecting_latest(&self) -> bool {
        self.requested
            .as_ref()
            .is_some_and(|(_, q)| q["latest"] == true)
            || self.selecting.as_ref().is_some_and(|s| s.latest)
    }
    pub(super) fn switching_page(&self) -> bool {
        self.here.screen != Home
            && (self.requested.is_some()
                || self.selecting.is_some()
                || !self.here.matches(self.state()))
    }
    pub(super) fn home_summary(&self) -> bool {
        self.here.screen == Home
            && (!self.tabs.multiple()
                || self.tabs.workspace.selected().is_some()
                || self.here.host.is_empty())
    }
    pub(crate) fn with_layout(path: &std::path::Path) -> Self {
        Self {
            tabs: Tabs::new(Layout::load(&path.with_file_name(LAYOUT_FILE))),
            ..Self::default()
        }
    }
    pub(super) fn prepare_tabs(&mut self, width: f32, height: f32, window: &Window, cx: &App) {
        let wide = width >= WIDE && height >= COMPACT_HEIGHT;
        let latest = self.selecting_latest();
        let tabs = &mut self.tabs;
        if wide != tabs.wide {
            tabs.wide = wide;
            if self.here.screen != Home
                || !tabs.multiple()
                || tabs.workspace.selected().is_some()
                || tabs.pages.is_empty()
            {
                tabs.open(&self.here, latest);
            }
        }
        if !wide || self.maximized.is_some() {
            tabs.tiled = false;
            tabs.menu = None;
        }
        tabs.pointer
            .group_bounds
            .retain(|id, _| tabs.workspace.groups.contains_key(id));
        tabs.pointer
            .tab_scroll
            .retain(|id, _| tabs.workspace.groups.contains_key(id));
        if !cx.has_active_drag() || !wide {
            tabs.pointer.dragging_tab = None;
        }
        tabs.preview = tabs.pointer.dragging_tab.and_then(|tab| {
            tabs.target(tab, window.mouse_position()).filter(|target| {
                target.edge.is_some() || !tabs.workspace.groups[&target.group].tabs.contains(&tab)
            })
        });
    }
    pub(super) fn single_strip(&self) -> bool {
        self.tabs.wide && !self.tabs.multiple() && self.maximized.is_none()
    }
}

#[derive(Clone)]
pub(super) struct DragPage(TabId, String);

impl Desktop {
    fn save_vibe_layout(&mut self) {
        if let Err(e) = self
            .vibe
            .tabs
            .workspace
            .layout
            .save(&self.path.with_file_name(LAYOUT_FILE))
        {
            self.snackbar.show_snackbar_with_duration(
                tr!("app.layout_save_failed", e),
                SnackbarDuration::Long,
            );
        }
    }
    fn focus_vibe_group(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let v = &mut self.vibe;
        v.tabs.reveal();
        w.focus(&self.focus);
        v.reference = None;
        v.maximized = None;
        let Some(id) = v.tabs.workspace.selected() else {
            v.requested = None;
            v.selecting = None;
            v.here.screen = Home;
            v.tick = 0;
            cx.notify();
            return;
        };
        let Page { place, latest } = v.tabs.pages[&id].clone();
        if !v.here.same_page(&place) || latest || v.switching_page() {
            v.back.push(v.here.clone());
            v.forward.clear();
            let need_selection = place.screen != Home
                && (latest
                    || v.here.screen == Home
                    || v.here.host != place.host
                    || !place.matches(v.state())
                    || !v.state().connected
                    || v.state().busy
                    || v.requested.is_some()
                    || v.selecting.is_some());
            v.here = place.clone();
            v.requested = None;
            v.selecting = None;
            v.tick = 0;
            if need_selection {
                self.select_vibe(
                    place.host,
                    place.project,
                    (!latest).then_some(place.conversation),
                    cx,
                );
            }
        }
        cx.notify();
    }
    fn move_vibe_page(
        &mut self,
        tab: TabId,
        group: GroupId,
        before: Option<TabId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vibe.tabs.workspace.move_tab(tab, group, before);
        self.focus_vibe_group(w, cx);
    }
    pub(super) fn finish_vibe_drag(
        &mut self,
        e: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = &mut self.vibe.tabs;
        if tabs.pointer.resizing.take().is_some() {
            self.save_vibe_layout();
            return;
        }
        let Some(tab) = tabs.pointer.dragging_tab.take() else {
            return;
        };
        cx.notify();
        if !cx.has_active_drag() || e.button != MouseButton::Left {
            return;
        }
        let Some(target) = tabs.target(tab, e.position) else {
            return;
        };
        cx.stop_active_drag(w);
        cx.stop_propagation();
        let (width, height) = tabs.size(target.group);
        if let Some(edge) = target.edge {
            if !tabs
                .workspace
                .split_tab(tab, target.group, edge, width, height)
            {
                return;
            }
            self.save_vibe_layout();
        } else if tabs.workspace.group_for(tab) == Some(target.group) {
            tabs.workspace.select(target.group, tab);
        } else {
            tabs.workspace.move_tab(tab, target.group, None);
        }
        self.focus_vibe_group(w, cx);
    }
    fn vibe_page_label(&self, page: &Page) -> String {
        let place = &page.place;
        if place.screen == Home {
            return t("vibe.home").into();
        }
        let state = self.vibe.host_state(&place.host);
        let project = state
            .projects
            .iter()
            .find(|p| p.id == place.project)
            .map(|p| p.name.as_str())
            .unwrap_or(&place.project);
        let name = match place.screen {
            Chat if page.latest => t("vibe.chat"),
            Chat => place.chat_title(&self.vibe),
            Tasks => t("vibe.tasks"),
            Files => t("vibe.files"),
            Changes => t("vibe.changes"),
            Home => unreachable!(),
        };
        format!("{name} · {project} · {}", self.host_label(&place.host))
    }

    pub(super) fn vibe_strip(&mut self, group: GroupId, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let scroll = self
            .vibe
            .tabs
            .pointer
            .tab_scroll
            .entry(group)
            .or_default()
            .clone();
        let tabs = &self.vibe.tabs;
        let g = &tabs.workspace.groups[&group];
        let mut strip = div()
            .id(("v-tabs", group))
            .track_scroll(&scroll)
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .on_drop(cx.listener(move |s, page: &DragPage, w, cx| {
                s.move_vibe_page(page.0, group, None, w, cx)
            }));
        for &tab in &g.tabs {
            let label = self.vibe_page_label(&tabs.pages[&tab]);
            let entity = cx.entity();
            let selected = g.selected == Some(tab);
            let button = self
                .vrow(
                    format!("v-tab-{tab}"),
                    label.clone(),
                    cx,
                    move |s, w, cx| {
                        s.vibe.tabs.workspace.select(group, tab);
                        s.focus_vibe_group(w, cx);
                    },
                )
                .max_w(px((tabs.size(group).0 - 152.).clamp(84., 212.)))
                .native_tooltip(label.clone())
                .cursor_move()
                .on_drag(DragPage(tab, label), move |page, _, _, cx| {
                    entity.update(cx, |s, cx| {
                        s.vibe.tabs.pointer.dragging_tab = Some(page.0);
                        s.vibe.tabs.menu = None;
                        cx.notify();
                    });
                    cx.new(|_| DragPreview(page.1.clone()))
                })
                .on_drop(cx.listener(move |s, page: &DragPage, w, cx| {
                    s.move_vibe_page(page.0, group, Some(tab), w, cx);
                    cx.stop_propagation();
                }));
            strip = strip.child(
                row()
                    .gap_0()
                    .border_b_2()
                    .border_color(rgb(if selected { p.accent } else { p.line }))
                    .child(button)
                    .when(g.tabs.len() > 1 || tabs.multiple(), |d| {
                        d.child(self.vicon(
                            format!("v-tab-menu-{tab}"),
                            UiIcon::More,
                            tr!(
                                "workspace.tab_menu",
                                self.vibe_page_label(&tabs.pages[&tab])
                            ),
                            cx,
                            move |s, _, _| {
                                let menu = &mut s.vibe.tabs.menu;
                                *menu = (*menu != Some(tab)).then_some(tab);
                            },
                        ))
                    })
                    .child(self.vicon(
                        format!("v-close-tab-{tab}"),
                        UiIcon::Close,
                        t("workspace.close_tab"),
                        cx,
                        move |s, w, cx| {
                            let current = s.vibe.tabs.workspace.selected() == Some(tab);
                            s.vibe.tabs.remove(tab);
                            if current {
                                s.focus_vibe_group(w, cx);
                            }
                        },
                    )),
            );
        }
        let mut bar = row()
            .h(px(TOOLBAR_HEIGHT))
            .bg(rgb(p.panel))
            .flex_1()
            .gap_0()
            .child(strip);
        if tabs.multiple() {
            bar = bar.child(self.vicon(
                format!("v-merge-{group}"),
                UiIcon::Merge,
                t("workspace.merge_adjacent"),
                cx,
                move |s, w, cx| {
                    if s.vibe.tabs.workspace.merge(group) {
                        s.save_vibe_layout();
                        s.focus_vibe_group(w, cx);
                    }
                },
            ));
        }
        let (width, height) = tabs.size(group);
        for (axis, icon, label) in [
            (
                Axis::Horizontal,
                UiIcon::SplitHorizontal,
                "workspace.split_app_left_right",
            ),
            (
                Axis::Vertical,
                UiIcon::SplitVertical,
                "workspace.split_app_top_bottom",
            ),
        ] {
            let enabled = tabs.workspace.can_split(group, axis, width, height)
                && (!tabs.multiple() || tabs.tiled);
            bar = bar.child(
                self.vicon(
                    format!("v-split-{group}-{axis:?}"),
                    icon,
                    t(label),
                    cx,
                    move |s, w, cx| {
                        if enabled && s.vibe.tabs.workspace.split(group, axis, width, height) {
                            s.save_vibe_layout();
                            s.focus_vibe_group(w, cx);
                        }
                    },
                )
                .when(!enabled, |d| d.opacity(0.35).cursor_default()),
            );
        }
        bar
    }
}

impl Desktop {
    pub(crate) fn vibe_group(
        &mut self,
        id: GroupId,
        preview: Option<TabDropTarget>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let entity = cx.entity();
        let active = id == self.vibe.tabs.workspace.active;
        let selected = self.vibe.tabs.workspace.groups[&id].selected;
        let mut body = column()
            .id(("v-group", id))
            .debug_selector(move || format!("v-group-{id}"))
            .size_full()
            .relative()
            .overflow_hidden()
            .when(self.vibe.tabs.multiple(), |d| {
                d.border_1()
                    .border_color(rgb(if active { p.accent } else { p.line }))
            })
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |s, cx| {
                            if s.vibe.tabs.pointer.group_bounds.insert(id, bounds) != Some(bounds) {
                                cx.notify();
                            }
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        if self.vibe.tabs.multiple() {
            body = body.child(self.vibe_strip(id, cx).flex_none().w_full());
        }
        let tabs = &self.vibe.tabs;
        let ids = &tabs.workspace.groups[&id].tabs;
        if let Some(tab) = tabs.menu
            && let Some(i) = ids.iter().position(|&t| t == tab)
        {
            let mut menu = self.vstrip("v-move-menu");
            for (available, label, before) in [
                (
                    i > 0,
                    "workspace.move_tab_earlier",
                    ids.get(i.saturating_sub(1)).copied(),
                ),
                (
                    i + 1 < ids.len(),
                    "workspace.move_tab_later",
                    ids.get(i + 2).copied(),
                ),
            ] {
                if available {
                    menu = menu.child(self.vbtn(
                        format!("v-{label}"),
                        t(label),
                        cx,
                        move |s, w, cx| s.move_vibe_page(tab, id, before, w, cx),
                    ));
                }
            }
            for (i, dest) in tabs.workspace.layout.groups().into_iter().enumerate() {
                if dest != id {
                    menu = menu.child(self.vbtn(
                        format!("v-move-{dest}"),
                        tr!("workspace.move_to_group", i + 1),
                        cx,
                        move |s, w, cx| s.move_vibe_page(tab, dest, None, w, cx),
                    ));
                }
            }
            body = body.child(menu);
        }
        if active && (selected.is_some() || !self.vibe.tabs.multiple()) {
            let screen = self.vibe.here.screen;
            let content = if self.vibe.switching_page() {
                let state = self.vibe.state();
                let hint = if !state.connected || !state.installed {
                    t("vibe.connect")
                } else if self
                    .vibe
                    .selecting
                    .as_ref()
                    .is_some_and(|s| s.receipt.is_none())
                {
                    t("vibe.stale")
                } else {
                    t("preview.loading")
                };
                column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(hint)
                    .child(
                        self.vbtn("v-select-project", t("vibe.projects"), cx, |s, _, _| {
                            s.vibe.open_setup(Projects)
                        }),
                    )
            } else {
                match screen {
                    Home => self.overview(width, cx),
                    Chat => self.chat_view(width, false, cx),
                    Files
                        if !self.vibe.files.contains_key(&self.vibe.scope())
                            && !self.vibe.tabs.multiple() =>
                    {
                        self.chat_view(width, false, cx)
                    }
                    Files => self.code_view(cx),
                    Tasks => self.task_view(false, width >= 520., cx),
                    Changes => self.review_view(cx),
                }
            };
            body = body.child(content);
        } else {
            let mut content = column()
                .id(("v-page", id))
                .debug_selector(move || format!("v-page-{id}"))
                .flex_1()
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.vibe.tabs.workspace.active = id;
                    s.focus_vibe_group(w, cx);
                }));
            if let Some(tab) = selected {
                content = content.child(self.vibe_preview(tab, cx));
            } else {
                content = content
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .text_center()
                            .px_2()
                            .child(t("vibe.empty_group")),
                    )
                    .child(self.vbtn(
                        format!("v-open-group-{id}"),
                        t("vibe.projects"),
                        cx,
                        move |s, w, cx| {
                            s.vibe.tabs.workspace.active = id;
                            s.focus_vibe_group(w, cx);
                            s.vibe.open_setup(Projects);
                        },
                    ));
            }
            body = body.child(content);
        }
        if let Some(target) = preview {
            body = body.child(self.vibe.tabs.pointer.preview(id, target, p));
        }
        body
    }

    // Links and code-copy buttons belong to the active transcript only.
    fn preview_message(&self, tab: TabId, m: &VibeMessage, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut body = column().w_full().gap_1().text_size(px(14.));
        if m.blocks.is_empty() {
            body = body.child(m.body.clone());
        }
        for (i, block) in m.blocks.iter().enumerate() {
            body = body.child(match block {
                VibeBlock::Code { text, .. } => div()
                    .p_2()
                    .bg(rgb(p.input))
                    .font_family(platform::TERMINAL_FONT)
                    .text_size(px(13.))
                    .child(text.clone()),
                _ => self.markdown(
                    &format!("v-preview-{tab}-{}-{i}", m.seq),
                    "",
                    std::slice::from_ref(block),
                    &[],
                    cx,
                ),
            });
        }
        let connected = self.vibe.state().connected;
        match m.exchange.as_ref().filter(|_| m.role != "reply") {
            Some(x) if x.excerpt.is_empty() => self.exchange(m, x, body),
            Some(x) => self.exchange(m, x, div().text_size(px(14.)).child(x.excerpt.clone())),
            None => activity::message(p, m, connected, self.logo(&m.agent, 16.), body),
        }
        .flex_shrink_0()
        .debug_selector(|| format!("v-preview-message-{tab}-{}", m.seq))
    }

    fn chat_preview(
        &self,
        tab: TabId,
        place: &Place,
        state: Option<&VibeHostOverview>,
        cx: &mut Context<Self>,
    ) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let host = v.host_state(&place.host);
        let model = profile(place.preview_profile(v));
        let mut bar = toolbar(p).flex_shrink().min_h(px(CONTROL_HEIGHT)).child(
            title(place.chat_title(v).to_owned())
                .debug_selector(|| format!("v-preview-title-{tab}")),
        );
        if !host.connected {
            bar = bar.child(div().text_color(rgb(p.caution)).child(t("vibe.offline")));
        }
        // Follow the tail without changing the foreground ListState or its reading position.
        let mut rows = list(("v-preview", tab))
            .w_full()
            .max_w(px(840.))
            // In a minimum-height split reserve a line for the start hint.
            .min_h(px(TOOLBAR_HEIGHT))
            .flex_col_reverse()
            .px(px(GUTTER))
            .py_1()
            .gap_2();
        if let Some(s) = state {
            if !s.status.is_empty() {
                bar = bar.child(badge(p, &s.status));
            }
            for approval in s.approvals.iter().rev() {
                rows = rows.child(
                    self.approval_card(approval, s, None, None)
                        .debug_selector(|| format!("v-preview-approval-{tab}-{}", approval.id)),
                );
            }
            for m in s.messages.iter().rev().take(PREVIEW_MESSAGES) {
                rows = rows.child(self.preview_message(tab, m, cx));
            }
        }
        if state.is_none() && !place.conversation.is_empty() {
            rows = rows.child(preview_notice(tab, "preview.loading"));
        } else if state.is_none_or(|s| s.messages.is_empty() && s.approvals.is_empty()) {
            rows = rows.child(
                div()
                    .flex_shrink_0()
                    .debug_selector(|| format!("v-preview-start-{tab}"))
                    .child(activity::start_hint(
                        &model,
                        (host.project == place.project).then_some(host),
                    )),
            );
        }
        // Reading the text is intentional. Mounting the TextInput here would
        // give an inactive page focus, IME and send actions.
        let draft = v.drafts.get(&place.key()).map(|d| &d.read(cx).content);
        let input = div()
            .h(px(62.))
            .min_h(px(CONTROL_HEIGHT))
            .px_1()
            .py(px(2.))
            .bg(rgb(p.input))
            .border_1()
            .border_color(rgb(p.line))
            .text_size(px(14.))
            .line_height(px(22.))
            .overflow_hidden();
        let input = if let Some(text) = draft.filter(|d| !d.is_empty()) {
            input
                .debug_selector(|| format!("v-preview-draft-{tab}"))
                .child(text.clone())
        } else {
            input
                .debug_selector(|| format!("v-preview-placeholder-{tab}"))
                .text_color(rgb(p.muted))
                .child(t("vibe.message"))
        };
        let composer = activity::composer_panel(p)
            .flex_shrink()
            .child(input)
            .child(
                row()
                    .flex_shrink()
                    .min_h(px(CONTROL_HEIGHT))
                    .h(px(TOOLBAR_HEIGHT))
                    .text_size(px(13.))
                    .child(
                        title(activity::model_label(model))
                            .debug_selector(|| format!("v-preview-model-{tab}")),
                    )
                    .child(div().text_color(rgb(p.muted)).child(t("vibe.read"))),
            );
        column()
            .flex_1()
            .items_center()
            .bg(rgb(p.bg))
            .child(bar)
            .child(rows)
            .child(composer)
    }

    fn vibe_preview(&self, tab: TabId, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let page = &v.tabs.pages[&tab];
        let place = &page.place;
        let key = place.key();
        let scope = place.scope();
        let current = v.host_state(&place.host);
        let state = if place.matches(current) && !v.home_summary() {
            Some(current)
        } else {
            v.tabs
                .snapshots
                .get(&key)
                .or_else(|| place.matches(current).then_some(current))
        };
        let mut content = column().flex_1().overflow_hidden();
        if place.screen != Home && (place.screen != Chat || page.latest) && !current.connected {
            content = content.child(
                div()
                    .px_2()
                    .text_color(rgb(p.caution))
                    .child(t("vibe.offline")),
            );
        }
        // A project shortcut has no conversation yet. Its empty ID must
        // never expose the draft of the project's explicit New chat tab.
        if page.latest {
            return content.child(preview_notice(tab, "preview.loading"));
        }
        let mut rows = list(("v-preview", tab)).p_2().gap_2();
        match place.screen {
            Home => {
                for (host, s) in v.hosts.iter().filter(|(_, s)| s.connected) {
                    for item in &s.summaries {
                        rows = rows.child(
                            group(p).gap_1().child(item.name.clone()).child(
                                row()
                                    .child(title(self.host_label(host)))
                                    .child(badge(p, &item.status)),
                            ),
                        );
                    }
                }
            }
            Chat => return content.child(self.chat_preview(tab, place, state, cx)),
            Tasks => {
                if let Some(s) = state {
                    if s.tasks.is_empty() {
                        rows = rows.child(preview_notice(tab, "vibe.empty"));
                    }
                    for task in &s.tasks {
                        rows = rows.child(
                            group(p)
                                .gap_1()
                                .child(badge(p, &task.status))
                                .child(tasks::task_name(task))
                                .child(activity::goal(task)),
                        );
                    }
                } else {
                    rows = rows.child(preview_notice(tab, "preview.loading"));
                }
            }
            Files => {
                if let Some(name) = v.files.get(&scope)
                    && let Some(doc) = v.docs.get(&(scope.clone(), name.clone()))
                {
                    content = content.child(activity::section(p, name));
                    rows = rows
                        .font_family(platform::TERMINAL_FONT)
                        .child(doc.input.read(cx).content.clone());
                } else if let Some(tree) = v.trees.get(&scope) {
                    if tree.entries.is_empty() {
                        rows = rows.child(preview_notice(tab, "files.empty"));
                    }
                    for entry in &tree.entries {
                        rows = rows.child(entry.name.clone());
                    }
                } else {
                    rows = rows.child(preview_notice(tab, "vibe.open_tree"));
                }
            }
            Changes => {
                if let Some(diff) = v.diff.get(&key) {
                    content = content.child(activity::section(p, &diff.file));
                    rows = rows.font_family(platform::TERMINAL_FONT).child(
                        diff.lines
                            .iter()
                            .map(|l| l.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                } else if let Some(changes) = v.changes.get(&key) {
                    for file in &changes.files {
                        rows = rows.child(file.clone());
                    }
                    if changes.files.is_empty() {
                        rows = rows.child(preview_notice(tab, "vibe.clean"));
                    }
                } else {
                    rows = rows.child(preview_notice(tab, "preview.loading"));
                }
            }
        }
        content.child(rows)
    }
}

fn preview_notice(tab: TabId, key: &'static str) -> Div {
    div()
        .debug_selector(|| {
            let kind = if key == "preview.loading" {
                "loading"
            } else {
                "empty"
            };
            format!("v-preview-{kind}-{tab}")
        })
        .p_2()
        .child(t(key))
}
