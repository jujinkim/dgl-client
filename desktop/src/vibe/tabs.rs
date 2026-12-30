//! Only geometry is persisted. Every group draws its page with the same views, so focus
//! never changes what one shows. Only the focused page owns interactive controls.
use super::*;
use crate::tab_menu::TabMove;
use crate::text_input::StillInput;
use crate::workspace_ui::{DragPreview, PointerState, TabDropTarget};

const LAYOUT_FILE: &str = "vibe-layout.json";
const WIDE: f32 = 840.;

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
    /// Names the scroll positions of this page.
    pub(super) fn page(&self) -> String {
        if self.screen == Home {
            "home".into()
        } else {
            format!("{}:{:?}", self.key(), self.screen)
        }
    }
}

/// Exchanges what a page shows of its chat. Everything else belongs to the host.
pub(super) fn swap_chat(a: &mut VibeHostOverview, b: &mut VibeHostOverview) {
    use std::mem::swap;
    swap(&mut a.project, &mut b.project);
    swap(&mut a.conversation, &mut b.conversation);
    swap(&mut a.conversations, &mut b.conversations);
    swap(&mut a.messages, &mut b.messages);
    swap(&mut a.older, &mut b.older);
    swap(&mut a.tasks, &mut b.tasks);
    swap(&mut a.approvals, &mut b.approvals);
    swap(&mut a.workspaces, &mut b.workspaces);
    swap(&mut a.run, &mut b.run);
    swap(&mut a.status, &mut b.status);
    swap(&mut a.progress, &mut b.progress);
    swap(&mut a.target, &mut b.target);
    swap(&mut a.fast, &mut b.fast);
    swap(&mut a.seq, &mut b.seq);
    swap(&mut a.cached_detail_seq, &mut b.cached_detail_seq);
}

#[derive(Clone)]
pub(super) struct Page {
    pub(super) place: Place,
    latest: bool,
}

pub(crate) struct Tabs {
    pub(super) workspace: Workspace,
    pub(super) pages: BTreeMap<TabId, Page>,
    pub(crate) pointer: PointerState,
    wide: bool,
    pub(super) tiled: bool,
    pub(super) preview: Option<TabDropTarget>,
    pub(super) snapshots: HashMap<String, VibeHostOverview>,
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
    fn remove(&mut self, tab: TabId) {
        self.workspace.close(tab);
        self.pages.remove(&tab);
        self.prune_snapshots();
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
    // Also check temporarily hidden groups. They can reappear on the next resize.
    pub(super) fn selected_elsewhere(&self, here: &Place, screen: Screen) -> bool {
        self.multiple()
            && self.workspace.groups.iter().any(|(id, group)| {
                *id != self.workspace.active
                    && group.selected.is_some_and(|tab| {
                        let page = &self.pages[&tab];
                        !page.latest
                            && page.place.screen == screen
                            && page.place.host == here.host
                            && page.place.project == here.project
                            && page.place.conversation == here.conversation
                    })
            })
    }
    /// Whether two visible groups show the open file of one project, and with it one editor.
    pub(super) fn repeats_file(&self, place: &Place) -> bool {
        let same = |id: &TabId| {
            let other = &self.pages[id].place;
            other.screen == Files && other.scope() == place.scope()
        };
        let visible = self.workspace.visible_tabs();
        place.screen == Files && self.tiled && visible.iter().filter(|id| same(id)).count() > 1
    }
    // Visibility controls the preview subscription, not the lifetime of its data.
    fn snapshot_pages(&self) -> impl Iterator<Item = &Place> {
        self.pages
            .values()
            .filter(|p| !p.latest && p.place.screen != Home)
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
    pub(super) fn remember(&mut self, host: &str, mut old: VibeHostOverview) {
        let key = self
            .snapshot_pages()
            .find(|p| p.host == host && p.matches(&old))
            .map(Place::key);
        if let Some(key) = key
            && self
                .snapshots
                .get(&key)
                .is_none_or(|s| s.detail_seq() < old.detail_seq())
        {
            let mut chat = VibeHostOverview::default();
            swap_chat(&mut chat, &mut old);
            chat.conversations.retain(|c| c.id == chat.conversation);
            self.snapshots.insert(key, chat);
        }
    }
    pub(super) fn refresh(
        &mut self,
        host: &str,
        current: &VibeHostOverview,
        summary: bool,
        waiting: Option<&Place>,
        conn: &Connection,
    ) -> bool {
        let mut changed = false;
        let pages: Vec<_> = self
            .background()
            .chain(waiting)
            .filter(|p| {
                p.host == host && !p.conversation.is_empty() && matches!(p.screen, Chat | Tasks)
            })
            .cloned()
            .collect();
        for page in pages {
            let key = page.key();
            let after = self.snapshots.get(&key).map_or(0, |s| s.version);
            // Ask for the open chat as well. It keeps its loaded pages when the focused
            // group is about to open another one.
            let view = conn
                .vibe()
                .preview(&page.project, &page.conversation, after);
            if !summary && page.matches(current) && current.cached_detail_seq.is_none() {
                continue;
            }
            if let Some(mut view) = view
                && self
                    .snapshots
                    .get(&key)
                    .is_none_or(|s| s.detail_seq() <= view.detail_seq())
            {
                view.events.clear();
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
    /// Whether the subscription of its host already holds the latest state of this page.
    fn shows_open_chat(&self, place: &Place) -> bool {
        let state = self.host_state(&place.host);
        // Home refreshes only the summary. Its last detail can still be behind the
        // preview after leaving Home, especially while the host is offline.
        place.matches(state)
            && !self
                .tabs
                .snapshots
                .get(&place.key())
                .is_some_and(|s| place.matches(s) && s.detail_seq() >= state.detail_seq())
    }
    /// Whether this tab can be drawn without focus. The current one can as well while the
    /// host selects its chat.
    pub(super) fn can_show(&self, tab: TabId, current: bool) -> bool {
        let Page { place, latest } = &self.tabs.pages[&tab];
        // A shortcut has no conversation yet. Never lend it the explicit New chat draft.
        if *latest || (current && !place.same_page(&self.here)) {
            return false;
        }
        let cached = || {
            self.shows_open_chat(place)
                || self
                    .tabs
                    .snapshots
                    .get(&place.key())
                    .is_some_and(|s| place.matches(s))
        };
        if current {
            // Keep the reconnect pending and draw through with_page. Project files,
            // reviews and explicit new drafts can exist without a chat snapshot.
            if !self.state().connected {
                return cached()
                    || match place.screen {
                        Files => {
                            self.files.contains_key(&place.scope())
                                || self.trees.contains_key(&place.scope())
                        }
                        Changes => self.changes.contains_key(&place.key()),
                        Chat if place.conversation.is_empty() => {
                            self.drafts.contains_key(&place.key())
                        }
                        _ => false,
                    };
            }
            let selecting = self.requested.is_some()
                || self.selecting.as_ref().is_some_and(|s| s.receipt.is_some());
            if !selecting {
                return false;
            }
        }
        !matches!(place.screen, Chat | Tasks) || place.conversation.is_empty() || cached()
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
            keeper: drafts::Keeper::load(path),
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
        if width >= WIDE
            && ((self.raised == Some(Raised::Left) && !tabs.multiple())
                || (self.raised == Some(Raised::Right)
                    && (!tabs.multiple()
                        || match self.docks.right {
                            Some(Inspector::Chat) => tabs.selected_elsewhere(&self.here, Chat),
                            Some(Inspector::Tasks) => tabs.selected_elsewhere(&self.here, Tasks),
                            _ => false,
                        })))
        {
            self.raised = None;
        }
        if !wide || self.raised == Some(Raised::Tray) {
            tabs.tiled = false;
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
        self.tabs.wide && !self.tabs.multiple() && self.raised != Some(Raised::Tray)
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
        v.raised = None;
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
    pub(crate) fn close_vibe_tab(&mut self, tab: TabId, w: &mut Window, cx: &mut Context<Self>) {
        let current = self.vibe.tabs.workspace.selected() == Some(tab);
        self.vibe.tabs.remove(tab);
        if current {
            self.focus_vibe_group(w, cx);
        }
    }
    pub(crate) fn vibe_tab_label(&self, tab: TabId) -> Option<String> {
        let page = self.vibe.tabs.pages.get(&tab)?;
        Some(self.vibe_page_label(&page.place, page.latest))
    }
    /// The tab whose button or close button has the keyboard focus.
    pub(crate) fn vibe_focused_tab(&self, w: &Window) -> Option<TabId> {
        let focused = |id: String| {
            let button = self.vibe.navigation.rendered_button(&id.into());
            button.is_some_and(|focus| focus.is_focused(w))
        };
        let mut tabs = self.vibe.tabs.pages.keys().copied();
        tabs.find(|tab| {
            ["v-tab", "v-close-tab"]
                .iter()
                .any(|id| focused(format!("{id}-{tab}")))
        })
    }
    /// Where the tab menu can move `tab`; empty for a tab without a strip or alone in one.
    pub(crate) fn vibe_tab_moves(&self, tab: TabId) -> Vec<TabMove> {
        let tabs = &self.vibe.tabs;
        let Some(group) = tabs.workspace.group_for(tab).filter(|_| tabs.wide()) else {
            return vec![];
        };
        let ids = &tabs.workspace.groups[&group].tabs;
        let i = ids.iter().position(|t| *t == tab).unwrap();
        let mut moves = vec![];
        for (available, label, before) in [
            (i > 0, "workspace.move_tab_earlier", i.saturating_sub(1)),
            (i + 1 < ids.len(), "workspace.move_tab_later", i + 2),
        ] {
            if available {
                moves.push(TabMove {
                    id: format!("v-{label}"),
                    label: t(label).into(),
                    group,
                    before: ids.get(before).copied(),
                });
            }
        }
        for (i, dest) in tabs.workspace.layout.groups().into_iter().enumerate() {
            if dest != group {
                moves.push(TabMove {
                    id: format!("v-move-{dest}"),
                    label: tr!("workspace.move_to_group", i + 1),
                    group: dest,
                    before: None,
                });
            }
        }
        moves
    }
    pub(crate) fn move_vibe_page(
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
    pub(crate) fn vibe_window_title(&self) -> String {
        if self.local.preferences.vibe_yolo.is_none() {
            return t("vibe.title").into();
        }
        let tabs = &self.vibe.tabs;
        if tabs.wide() {
            if let Some(id) = tabs.workspace.selected() {
                let page = &tabs.pages[&id];
                return self.vibe_page_label(&page.place, page.latest);
            }
            if tabs.multiple() {
                return t("vibe.title").into();
            }
        }
        // A compact window can navigate without changing the saved tab selection.
        self.vibe_page_label(&self.vibe.here, self.vibe.selecting_latest())
    }

    fn vibe_page_label(&self, place: &Place, latest: bool) -> String {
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
            Chat if latest => t("vibe.chat"),
            Chat => place.chat_title(&self.vibe),
            Tasks => t("vibe.tasks"),
            Files => t("vibe.files"),
            Changes => t("vibe.changes"),
            Home => unreachable!(),
        };
        format!("{name} · {project} · {}", self.host_label(&place.host))
            .replace(char::is_control, " ")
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
            let page = &tabs.pages[&tab];
            let label = self.vibe_page_label(&page.place, page.latest);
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
                .on_drag(DragPage(tab, label.clone()), move |page, _, _, cx| {
                    entity.update(cx, |s, cx| {
                        s.vibe.tabs.pointer.dragging_tab = Some(page.0);
                        cx.notify();
                    });
                    cx.new(|_| DragPreview(page.1.clone()))
                })
                .on_drop(cx.listener(move |s, page: &DragPage, w, cx| {
                    s.move_vibe_page(page.0, group, Some(tab), w, cx);
                    cx.stop_propagation();
                }));
            let item = crate::tab_menu::tab_clicks(row(), true, tab, cx)
                .gap_0()
                .border_b_2()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .child(button)
                .child(self.vicon(
                    format!("v-close-tab-{tab}"),
                    UiIcon::Close,
                    t("workspace.close_tab"),
                    cx,
                    move |s, w, cx| s.close_vibe_tab(tab, w, cx),
                ));
            // Like the tab's own buttons, the menu is not offered behind a dialog.
            let offered = self.vibe.prompt.is_none()
                && self.vibe.setup.is_none()
                && !self.vibe_tab_moves(tab).is_empty();
            let spoken = offered.then(|| (self.vibe.key(), tr!("workspace.tab_menu", label)));
            let access = &self.launch_access;
            strip = strip.child(crate::tab_menu::tab_keys(item, tab, access, spoken, cx));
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
        area: Size<f32>,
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
        if tabs.multiple()
            && let Some(place) = selected.map(|tab| &tabs.pages[&tab].place)
            && place.screen != Home
            && !self.vibe.host_state(&place.host).connected
        {
            body = body.child(
                div()
                    .px_2()
                    .text_color(rgb(p.caution))
                    .child(t("vibe.offline")),
            );
        }
        let current = active && (selected.is_some() || !tabs.multiple());
        let height = area.height
            - if tabs.multiple() {
                TOOLBAR_HEIGHT + 2.
            } else {
                0.
            };
        let focused = current && !self.vibe.switching_page();
        let shown = selected.filter(|&tab| self.vibe.can_show(tab, current));
        // The ID is the same with and without focus, and so is everything GPUI keeps below it.
        let page = column()
            .id(("v-page", id))
            .debug_selector(move || format!("v-page-{id}"))
            .flex_1()
            .overflow_hidden()
            .when(!current, |d| {
                d.cursor_pointer().on_click(cx.listener(move |s, _, w, cx| {
                    s.vibe.tabs.workspace.active = id;
                    s.focus_vibe_group(w, cx);
                }))
            });
        body = body.child(if focused {
            page.child(self.page_view(area.width, height, cx))
        } else if let Some(tab) = shown {
            page.child(self.with_page(tab, |s| s.page_view(area.width, height, cx)))
        } else if current {
            page.child(self.page_hint(cx))
        } else if selected.is_some() {
            page.child(
                div()
                    .debug_selector(|| format!("v-loading-{id}"))
                    .p_2()
                    .child(t("preview.loading")),
            )
        } else {
            page.items_center()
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
                ))
        });
        if let Some(target) = preview {
            body = body.child(self.vibe.tabs.pointer.preview(id, target, p));
        }
        body
    }

    /// Why the focused group can't show its page yet.
    fn page_hint(&self, cx: &mut Context<Self>) -> Div {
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
    }

    fn page_view(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let page = self.vibe.here.page();
        let outside = self.vibe.navigation.page.replace(page);
        let view = match self.vibe.here.screen {
            Home => self.overview(width, cx),
            Chat => self.chat_view(width, height, false, cx),
            Files => self.code_view(cx),
            Tasks => self.task_view(false, width >= 520., cx),
            Changes => self.review_view(cx),
        };
        self.vibe.navigation.page.replace(outside);
        view
    }

    /// Draws a page without focus. The views read the workspace's place and the open chat of
    /// its host, so both are lent to this tab until `draw` returns. Nothing is copied.
    pub(super) fn with_page<R>(&mut self, tab: TabId, draw: impl FnOnce(&mut Self) -> R) -> R {
        let v = &mut self.vibe;
        let place = v.tabs.pages[&tab].place.clone();
        let (host, key) = (place.host.clone(), place.key());
        let open = place.screen == Home || v.shows_open_chat(&place);
        let known = (!open).then(|| v.tabs.snapshots.remove(&key)).flatten();
        let keep = known.is_some();
        let mut chat = known.unwrap_or_else(|| VibeHostOverview {
            project: place.project.clone(),
            conversation: place.conversation.clone(),
            ..Default::default()
        });
        // What the host is busy with is no concern of a page that can't act.
        let mut busy = false;
        let mut lend = |v: &mut Panel| {
            if let Some(state) = v.hosts.get_mut(&host) {
                std::mem::swap(&mut state.busy, &mut busy);
                if !open {
                    swap_chat(state, &mut chat);
                }
            }
        };
        lend(v);
        let here = std::mem::replace(&mut v.here, place);
        let requested = v.requested.take();
        let selecting = v.selecting.take();
        let still = v.navigation.still.replace(Some(tab));
        let result = draw(self);
        let v = &mut self.vibe;
        v.navigation.still.set(still);
        v.selecting = selecting;
        v.requested = requested;
        v.here = here;
        lend(v);
        if keep {
            v.tabs.snapshots.insert(key, chat);
        }
        result
    }

    /// An input of the page being drawn. Only the focused page takes text.
    pub(super) fn page_input(&self, input: &Entity<TextInput>) -> AnyElement {
        let Some(tab) = self.vibe.navigation.still.get() else {
            return input.clone().into_any_element();
        };
        let tabs = &self.vibe.tabs;
        let group = tabs
            .workspace
            .group_for(tab)
            .filter(|_| self.vibe.here.screen == Files);
        StillInput::new(input.clone(), group).into_any_element()
    }
}
