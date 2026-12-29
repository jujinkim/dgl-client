use super::*;
use crate::shell::{CONTROL_HEIGHT, EDGE, GUTTER, STATUS_HEIGHT, TOOLBAR_HEIGHT, title, toolbar};
use workspace::{DIVIDER, DockEdge, FileId};

/// Pointer drags in progress and the layout bounds they measure against.
#[derive(Default)]
pub(crate) struct PointerState {
    pub dragging_tab: Option<TabId>,
    pub dragging_host: Option<String>,
    pub host_drop: Option<Option<String>>,
    pub rail_drag: Option<crate::rail_order::RailDrag>,
    pub resizing: Option<Vec<bool>>,
    pub resizing_agent_panel: bool,
    pub agent_panel_percent: Option<u8>,
    pub sidebar_bounds: Bounds<Pixels>,
    pub scroll_drag: Option<crate::scrollbar::ScrollDrag>,
    pub split_bounds: HashMap<Vec<bool>, Bounds<Pixels>>,
    pub group_bounds: HashMap<GroupId, Bounds<Pixels>>,
    /// Horizontal scroll of each group's tab strip, read by its display-only scrollbar.
    pub tab_scroll: HashMap<GroupId, ScrollHandle>,
}

pub(super) const INPUT_TOOLS_HEIGHT: f32 = 40.;
const TAB_SCROLLBAR_HEIGHT: f32 = 2.;
const TAB_SCROLLBAR_MIN_THUMB: f32 = 24.;

/// The thumb's `(left, width)` inside a `viewport`-wide track, or `None` when nothing overflows.
/// `offset` is the scroll offset, which runs from 0 down to `-max_offset`.
pub(crate) fn scroll_thumb(viewport: f32, max_offset: f32, offset: f32) -> Option<(f32, f32)> {
    if viewport <= 0. || max_offset <= 0.5 {
        return None;
    }
    let width = (viewport * viewport / (viewport + max_offset))
        .max(TAB_SCROLLBAR_MIN_THUMB)
        .min(viewport);
    let progress = (-offset / max_offset).clamp(0., 1.);
    Some((progress * (viewport - width), width))
}

#[derive(Clone, Copy)]
pub(super) struct TabDropTarget {
    pub group: GroupId,
    pub edge: Option<DockEdge>,
}

struct TabLabel {
    icon: UiIcon,
    name: String,
    host: String,
    detail: Option<String>,
    badge: Option<String>,
    /// The whole label, for the tooltip and the drag preview.
    full: String,
}

#[derive(Clone)]
struct DragTab {
    id: TabId,
    label: String,
}
#[derive(Clone)]
struct DragHost {
    id: String,
    label: String,
}
pub(super) struct DragPreview(pub(super) String);
impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .max_w(px(640.))
            .bg(rgb(0x30343b))
            .text_color(rgb(0xffffff))
            .child(self.0.clone())
    }
}
impl PointerState {
    pub(super) fn tab_drop_target(
        &self,
        workspace: &Workspace,
        tab: TabId,
        position: Point<Pixels>,
        header_height: f32,
        reclaimed_width: f32,
    ) -> Option<TabDropTarget> {
        for group in workspace.layout.groups() {
            let Some(bounds) = self.group_bounds.get(&group) else {
                continue;
            };
            let content_top = bounds.top() + px(header_height + 1.);
            if !bounds.contains(&position) || position.y < content_top {
                continue;
            }
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let x = f32::from(position.x - bounds.left()) / width;
            let y = f32::from(position.y - content_top) / f32::from(bounds.bottom() - content_top);
            let edge = [
                (DockEdge::Left, x),
                (DockEdge::Right, 1. - x),
                (DockEdge::Top, y),
                (DockEdge::Bottom, 1. - y),
            ]
            .into_iter()
            .filter(|(edge, distance)| {
                *distance <= 0.22
                    && workspace.can_split_tab(tab, group, *edge, width + reclaimed_width, height)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(edge, _)| edge);
            return Some(TabDropTarget { group, edge });
        }
        None
    }

    pub(super) fn resize(&self, layout: &mut Layout, point: Point<Pixels>) -> bool {
        if let Some(path) = self.resizing.clone()
            && let Some(bounds) = self.split_bounds.get(&path).copied()
            && let Some(Layout::Split {
                axis,
                ratio,
                first,
                second,
            }) = layout.at_mut(&path)
        {
            let (a, b, length, position) = match axis {
                Axis::Horizontal => (
                    first.minimum().0,
                    second.minimum().0,
                    f32::from(bounds.size.width) - DIVIDER,
                    f32::from(point.x - bounds.left()),
                ),
                Axis::Vertical => (
                    first.minimum().1,
                    second.minimum().1,
                    f32::from(bounds.size.height) - DIVIDER,
                    f32::from(point.y - bounds.top()),
                ),
            };
            if length >= a + b {
                *ratio =
                    (position / length).clamp((a / length).max(0.05), (1. - b / length).min(0.95));
                return true;
            }
        }
        false
    }

    pub(super) fn preview(
        &self,
        id: GroupId,
        target: TabDropTarget,
        p: theme::Palette,
    ) -> Stateful<Div> {
        let mut left = 0.;
        let mut top = 0.;
        let bounds = self.group_bounds.get(&id).copied().unwrap_or_default();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let mut preview_width = width - 2.;
        let mut preview_height = height - 2.;
        let label = match target.edge {
            Some(DockEdge::Left) => t("workspace.split_left"),
            Some(DockEdge::Right) => t("workspace.split_right"),
            Some(DockEdge::Top) => t("workspace.split_above"),
            Some(DockEdge::Bottom) => t("workspace.split_below"),
            None => t("workspace.move_to_this_group"),
        };
        if let Some(edge) = target.edge {
            match edge.axis() {
                Axis::Horizontal => {
                    preview_width = (preview_width - DIVIDER) / 2.;
                    if !edge.leading() {
                        left = preview_width + DIVIDER;
                    }
                }
                Axis::Vertical => {
                    preview_height = (preview_height - DIVIDER) / 2.;
                    if !edge.leading() {
                        top = preview_height + DIVIDER;
                    }
                }
            }
        }
        div()
            .id(SharedString::from(format!("tab-drop-preview-{id}")))
            .debug_selector(move || format!("tab-drop-preview-{id}"))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(preview_width))
            .h(px(preview_height))
            .bg(Hsla::from(rgb(p.accent)).opacity(0.22))
            .border_2()
            .border_color(rgb(p.accent))
            .flex()
            .items_center()
            .justify_center()
            .child(div().px_3().py_2().bg(rgb(p.panel)).child(label))
    }
}

impl Desktop {
    pub(super) fn toggle_menu(&mut self, id: String) {
        self.menu = if self.menu.as_ref() == Some(&id) {
            None
        } else {
            Some(id)
        };
    }
    fn toggle_expanded(&mut self, id: String) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
    }
    pub(super) fn group_focus(
        &mut self,
        group: GroupId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.active = group;
        if let Some(id) = self.workspace.selected() {
            self.activate_tab(id);
        }
        window.focus(&self.active_focus(cx));
        cx.notify();
    }
    /// Scrolls the active group's tab strip so its selected tab is visible. Session panel
    /// selections call this; clicking the tab bar or terminal leaves the strip alone.
    pub(super) fn reveal_selected_tab(&mut self) {
        let group = self.workspace.active;
        let Some(selected) = self.workspace.selected() else {
            return;
        };
        // Index among the strip's rendered children, which skip tabs without a slot.
        let Some(index) = self.workspace.groups[&group]
            .tabs
            .iter()
            .filter(|id| self.tab_label(**id).is_some())
            .position(|id| *id == selected)
        else {
            return;
        };
        self.pointer
            .tab_scroll
            .entry(group)
            .or_default()
            .scroll_to_item(index);
    }
    fn tab_drop_target(&self, tab: TabId, position: Point<Pixels>) -> Option<TabDropTarget> {
        if self.dialog.is_some() || self.snackbar.showing_action_feedback() {
            return None;
        }
        // A single group's tabs sit in the app's toolbar, above the group.
        let header = if self.toolbar_group().is_some() {
            0.
        } else {
            TOOLBAR_HEIGHT
        };
        self.pointer
            .tab_drop_target(&self.workspace, tab, position, header, 0.)
    }
    fn drop_tab(
        &mut self,
        tab: TabId,
        target: TabDropTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(edge) = target.edge {
            let Some(bounds) = self.pointer.group_bounds.get(&target.group) else {
                return;
            };
            if !self.workspace.split_tab(
                tab,
                target.group,
                edge,
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ) {
                return;
            }
            self.save_layout();
        } else if self.workspace.groups[&target.group].tabs.contains(&tab) {
            self.workspace.select(target.group, tab);
        } else {
            self.workspace.move_tab(tab, target.group, None);
        }
        self.group_focus(self.workspace.active, w, cx);
    }
    pub fn render_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !cx.has_active_drag()
            && (self.pointer.dragging_tab.is_some()
                || self.pointer.dragging_host.is_some()
                || self.pointer.host_drop.is_some()
                || self.pointer.rail_drag.is_some())
        {
            self.pointer.dragging_tab = None;
            self.pointer.dragging_host = None;
            self.pointer.host_drop = None;
            self.pointer.rail_drag = None;
            // Cleared here without a notification: the chrome must not reuse its paint.
            self.chrome.stale = true;
        }
        let preview = self.pointer.dragging_tab.and_then(|tab| {
            self.tab_drop_target(tab, window.mouse_position())
                .filter(|target| {
                    target.edge.is_some()
                        || !self.workspace.groups[&target.group].tabs.contains(&tab)
                })
        });
        let p = self.palette;
        self.chrome.retain_groups(&self.workspace.groups);
        let viewport_width = f32::from(window.viewport_size().width);
        if self.showing_vibe() {
            return self.vibe_workspace(window, cx);
        }
        let sidebar_width = self.sidebar_width();
        let agent_sidebar_width = self.agent_sidebar_width(viewport_width - sidebar_width);
        // The host list's cached view draws the status panel only without the right sidebar.
        let right = agent_sidebar_width.is_some();
        let placement_changed = std::mem::replace(&mut self.agents.hud.right, right) != right;
        let sidebar = self.chrome(
            crate::chrome::Part::Sidebar,
            StyleRefinement::default()
                .w(px(sidebar_width))
                .flex_shrink_0()
                .h_full(),
            placement_changed,
            cx,
        );
        let agent_sidebar = agent_sidebar_width.map(|width| {
            self.chrome(
                crate::chrome::Part::AgentSidebar,
                StyleRefinement::default()
                    .w(px(width))
                    .flex_shrink_0()
                    .h_full(),
                false,
                cx,
            )
        });
        let workspace_width =
            (viewport_width - sidebar_width - agent_sidebar_width.unwrap_or(0.)).max(0.);
        let focused_files = self.focused_files(window, cx);
        let terminal_area = {
            let layout = self.workspace.layout.clone();
            let area = size(workspace_width, f32::from(window.viewport_size().height));
            let workspace = self.render_layout(layout, vec![], preview, area, focused_files, cx);
            // The shortcut bar draws the active terminal's sticky modifiers, which change
            // without a `Desktop` notification.
            let modifiers = self
                .active_tab()
                .map(|tab| tab.terminal.read(cx).modifiers(cx))
                .unwrap_or_default();
            let modifiers_changed =
                std::mem::replace(&mut self.chrome.modifiers, modifiers) != modifiers;
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(workspace))
                .child(
                    self.chrome(
                        crate::chrome::Part::InputTools,
                        StyleRefinement::default()
                            .w_full()
                            .h(px(INPUT_TOOLS_HEIGHT))
                            .flex_shrink_0(),
                        modifiers_changed,
                        cx,
                    ),
                )
        };
        let toolbar = self.manual_toolbar(viewport_width, cx);
        div()
            .id("desktop")
            .size_full()
            .relative()
            .font_family(platform::UI_FONT)
            .text_size(px(13.))
            .bg(rgb(p.bg))
            .text_color(rgb(p.fg))
            .track_focus(&self.focus)
            // Any keyboard or pointer press resumes the frame rate before its effects arrive.
            .capture_any_mouse_down(|_, _, _| crate::cadence::wake())
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                crate::cadence::wake();
                if e.keystroke.key == "escape" && s.cancel_rail_drag(w, cx) {
                    return;
                }
                if e.keystroke.key == "escape"
                    && (s.pointer.dragging_tab.is_some() || s.pointer.dragging_host.is_some())
                    && cx.has_active_drag()
                {
                    s.pointer.dragging_tab = None;
                    s.pointer.dragging_host = None;
                    s.pointer.host_drop = None;
                    cx.stop_active_drag(w);
                    cx.stop_propagation();
                    w.prevent_default();
                    cx.notify();
                    return;
                }
                if s.settings.dragging.is_some() && e.keystroke.key == "escape" {
                    s.settings.dragging = None;
                    cx.stop_active_drag(w);
                    cx.stop_propagation();
                    w.prevent_default();
                    cx.notify();
                    return;
                }
                if s.launcher.opened.is_some() && e.keystroke.key == "escape" {
                    s.launcher_escape(w, cx);
                    return;
                }
                if s.dialog.is_some() {
                    match e.keystroke.key.as_str() {
                        "tab" => {
                            s.modal.cycle(e.keystroke.modifiers.shift, w);
                            cx.stop_propagation();
                            w.prevent_default();
                        }
                        "escape" => {
                            s.dismiss_dialog(cx);
                            cx.stop_propagation();
                            w.prevent_default();
                        }
                        "enter" => {
                            if matches!(s.dialog, Some(Dialog::Settings))
                                && s.accent_input.focus_handle(cx).is_focused(w)
                                && !s.accent_input.read(cx).is_composing()
                            {
                                s.apply_accent(cx);
                                cx.stop_propagation();
                                w.prevent_default();
                            }
                            if let Some(Dialog::Prompt { input, .. }) = &s.dialog
                                && input.focus_handle(cx).is_focused(w)
                                && !input.read(cx).is_composing()
                            {
                                s.accept_name(cx);
                                cx.stop_propagation();
                                w.prevent_default();
                            }
                            if let Some(Dialog::FileName { input, .. }) = &s.dialog
                                && input.focus_handle(cx).is_focused(w)
                                && !input.read(cx).is_composing()
                            {
                                s.accept_file_name(cx);
                                cx.stop_propagation();
                                w.prevent_default();
                            }
                        }
                        _ => {}
                    }
                    cx.notify();
                    return;
                }
                if s.showing_vibe() {
                    return;
                }
                if s.editor_shortcut(&e.keystroke, w, cx) {
                    cx.stop_propagation();
                    w.prevent_default();
                    return;
                }
                use platform::AppShortcut::*;
                match platform::app_shortcut_for(&e.keystroke) {
                    Some(NewSession) => {
                        s.prompt(t("workspace.create_session"), PromptOp::Session, cx)
                    }
                    Some(NewHost) => s.edit(None, cx),
                    Some(CloseTab) => {
                        if let Some(id) = s.workspace.selected() {
                            s.request_close(id, cx);
                        }
                    }
                    Some(Settings) => s.open_settings(settings::SettingsCategory::General),
                    Some(Refresh) => s.refresh(cx),
                    Some(SelectTab(n)) => {
                        let Some(id) = s.workspace.groups[&s.workspace.active]
                            .tabs
                            .get(n - 1)
                            .copied()
                        else {
                            return;
                        };
                        s.workspace.select(s.workspace.active, id);
                        s.group_focus(s.workspace.active, w, cx);
                    }
                    // Copy and paste belong to the focused view; quit is a key action.
                    Some(Copy | Paste | Quit) | None => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_drag_move::<DragTab>(cx.listener(|_, _, _, cx| {
                cx.notify();
                cx.stop_propagation();
            }))
            .on_drag_move::<DragHost>(cx.listener(|s, _, _, cx| {
                s.pointer.host_drop = None;
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if s.dialog.is_some() {
                    return;
                }
                if !e.dragging() {
                    s.pointer.scroll_drag = None;
                    if s.pointer.resizing_agent_panel {
                        s.pointer.resizing_agent_panel = false;
                        s.pointer.agent_panel_percent = None;
                        cx.notify();
                    }
                } else if s.pointer.resizing_agent_panel {
                    let bounds = s.pointer.sidebar_bounds;
                    if bounds.size.height > px(0.) {
                        let fraction = f32::from(bounds.bottom() - e.position.y)
                            / f32::from(bounds.size.height);
                        s.pointer.agent_panel_percent =
                            Some((fraction * 100.).round().clamp(15., 75.) as u8);
                        cx.notify();
                    }
                } else if let Some(drag) = &s.pointer.scroll_drag {
                    drag.move_to(e.position);
                    cx.notify();
                }
                if s.pointer.resize(&mut s.workspace.layout, e.position) {
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|s, e: &MouseUpEvent, w, cx| {
                if let Some(tab) = s.pointer.dragging_tab.take() {
                    if cx.has_active_drag()
                        && e.button == MouseButton::Left
                        && let Some(target) = s.tab_drop_target(tab, e.position)
                    {
                        cx.stop_active_drag(w);
                        s.drop_tab(tab, target, w, cx);
                        cx.stop_propagation();
                    }
                    cx.notify();
                }
                s.pointer.scroll_drag = None;
                if e.button == MouseButton::Left
                    && std::mem::take(&mut s.pointer.resizing_agent_panel)
                {
                    if let Some(percent) = s.pointer.agent_panel_percent.take() {
                        s.local.preferences.agent_status.sidebar_height_percent = Some(percent);
                        s.save();
                    }
                    cx.notify();
                }
                if s.pointer.resizing.take().is_some() {
                    s.save_layout();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(toolbar)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(sidebar)
                            .child(terminal_area)
                            .children(agent_sidebar),
                    )
                    .child(
                        self.chrome(
                            crate::chrome::Part::StatusBar,
                            StyleRefinement::default()
                                .w_full()
                                .h(px(STATUS_HEIGHT))
                                .flex_shrink_0(),
                            false,
                            cx,
                        ),
                    ),
            )
            .children(self.render_launcher(window, cx))
    }
    /// The rail and the host and session explorer. A cached view of its own
    /// (`chrome::Part::Sidebar`): it reads `Desktop` only, never the window or a terminal.
    pub(crate) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> Div {
        let explorer = (!self.chrome.explorer_hidden).then(|| self.render_explorer(cx));
        div()
            .w(px(self.sidebar_width()))
            .flex_shrink_0()
            .h_full()
            .flex()
            .child(self.manual_rail(cx))
            .children(explorer)
    }
    fn render_explorer(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let sidebar_view = cx.entity();
        let mut sidebar = div()
            .debug_selector(|| "session-sidebar".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .relative()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        sidebar_view.update(cx, |s, _| s.pointer.sidebar_bounds = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .bg(rgb(p.panel))
            .border_r_1()
            .border_color(rgb(p.line));
        let hosts_header = toolbar(p)
            .debug_selector(|| "hosts-header".into())
            .pr(px(EDGE))
            .gap(px(2.))
            .child(title(t("common.hosts")))
            .child(
                self.tool_icon("add", UiIcon::Plus, t("host.add"), cx, |s, _, cx| {
                    s.edit(None, cx)
                }),
            )
            .child(self.tool_icon(
                "hide-explorer",
                UiIcon::Close,
                t("workspace.hide_explorer"),
                cx,
                |s, _, _| s.chrome.explorer_hidden = true,
            ));
        let mut hosts: Vec<_> = self
            .host_order
            .ids()
            .iter()
            .filter_map(|id| self.local.hosts.iter().find(|h| &h.id == id).cloned())
            .collect();
        let mut explorer = div()
            .id("explorer")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1();
        hosts.insert(0, self.local_host());
        for host in hosts {
            let is_local = local_host::Target::of(&host) == local_host::Target::Local;
            let id = host.id.clone();
            let open = host.clone();
            let toggle_host = host.clone();
            let refresh_host = host.clone();
            let expanded = self.host_expanded(&id);
            let active_host = self.on_active_host(&id);
            let source = expanded.then(|| self.tree_source(&id)).flatten();
            let browse = source
                .as_ref()
                .is_some_and(|s| s.connection.is_some() && s.state.browses_sessions());
            let refreshing = source.as_ref().is_some_and(|s| s.refreshing);
            let create_on = source.as_ref().and_then(|s| s.connection.clone());
            let menu_id = format!("host-menu-{id}");
            let toggle = menu_id.clone();
            let before = id.clone();
            let drop_id = id.clone();
            let next = self
                .host_order
                .ids()
                .iter()
                .position(|i| i == &id)
                .and_then(|i| self.host_order.ids().get(i + 1))
                .cloned();
            let drag_view = cx.entity();
            let before_line =
                !is_local && self.pointer.host_drop.as_ref() == Some(&Some(id.clone()));
            let after_line = !is_local && next.is_none() && self.pointer.host_drop == Some(None);
            explorer = explorer.child(
                div()
                    .id(SharedString::from(format!("host-row-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("host-row-{id}")
                    })
                    .relative()
                    .flex()
                    .items_center()
                    .h(px(36.))
                    .pl_1()
                    .pr(px(EDGE))
                    .on_drag_move::<DragHost>(cx.listener(
                        move |s, e: &DragMoveEvent<DragHost>, _, cx| {
                            if e.bounds.contains(&e.event.position) {
                                if is_local {
                                    return;
                                }
                                s.pointer.host_drop =
                                    Some(if e.event.position.y < e.bounds.center().y {
                                        Some(before.clone())
                                    } else {
                                        next.clone()
                                    });
                                cx.notify();
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |s, dragged: &DragHost, _, cx| {
                        if s.pointer.dragging_host.as_ref() == Some(&dragged.id)
                            && let Some(before) = s.pointer.host_drop.take()
                            && s.local.hosts.iter().any(|h| h.id == drop_id)
                            && s.host_order.drop_before(&dragged.id, before.as_deref())
                        {
                            s.save_host_order();
                        }
                        s.pointer.dragging_host = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .when(before_line || after_line, |d| {
                        d.child(
                            div()
                                .debug_selector(|| "host-drop-indicator".into())
                                .absolute()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(rgb(p.accent))
                                .when(before_line, |d| d.top_0())
                                .when(after_line, |d| d.bottom_0()),
                        )
                    })
                    .when(active_host, |d| d.bg(rgb(p.selection)))
                    // A collapsed host stands in for the current tab's session row.
                    .when(active_host && !expanded, |d| {
                        d.child(self.current_mark(format!("host-current-{id}")))
                    })
                    .child(
                        self.button(
                            format!("expand-host-{id}"),
                            if expanded {
                                UiIcon::ChevronDown
                            } else {
                                UiIcon::ChevronRight
                            },
                            cx,
                            move |s, _, cx| {
                                s.menu = None;
                                s.toggle_host(&toggle_host, cx);
                                cx.notify();
                            },
                        )
                        .w(px(28.))
                        .px_0()
                        .flex_shrink_0(),
                    )
                    .child(
                        self.button(
                            format!("host-{id}"),
                            if host.favorite {
                                ButtonLabel::IconText(UiIcon::Star, host.alias.clone().into())
                            } else {
                                ButtonLabel::Text(host.alias.clone().into())
                            },
                            cx,
                            move |s, w, cx| {
                                s.open(open.clone(), cx);
                                s.group_focus(s.workspace.active, w, cx);
                                s.reveal_selected_tab();
                            },
                        )
                        // Host rows are list items; the row itself carries the selection.
                        .rounded_none()
                        .border_color(gpui::transparent_black())
                        .px_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(!is_local, |d| {
                            d.cursor_move().on_drag(
                                DragHost {
                                    id: id.clone(),
                                    label: host.alias.clone(),
                                },
                                move |host, _, _, cx| {
                                    drag_view.update(cx, |s, cx| {
                                        s.pointer.dragging_host = Some(host.id.clone());
                                        s.pointer.host_drop = None;
                                        s.menu = None;
                                        cx.notify();
                                    });
                                    cx.new(|_| DragPreview(host.label.clone()))
                                },
                            )
                        }),
                    )
                    .when(expanded, |d| {
                        d.child(
                            self.button(
                                format!("new-session-{id}"),
                                UiIcon::Plus,
                                cx,
                                move |s, _, cx| {
                                    if let Some(connection) = create_on.clone().filter(|_| browse) {
                                        s.prompt_on(
                                            connection,
                                            t("workspace.create_session"),
                                            PromptOp::Session,
                                            cx,
                                        );
                                    }
                                },
                            )
                            .w(px(28.))
                            .px_0()
                            .flex_shrink_0()
                            .when(!browse, |d| d.opacity(0.35)),
                        )
                        .child(
                            self.icon_button(
                                format!("refresh-sessions-{id}"),
                                UiIcon::Refresh,
                                t("workspace.refresh_sessions"),
                                cx,
                                move |s, _, cx| {
                                    s.refresh_host(&refresh_host, cx);
                                    cx.notify();
                                },
                            )
                            .w(px(28.))
                            .px_0()
                            .flex_shrink_0()
                            .when(refreshing, |d| d.opacity(0.35)),
                        )
                    })
                    .child(
                        self.button(menu_id.clone(), UiIcon::More, cx, move |s, _, _| {
                            s.toggle_menu(toggle.clone())
                        })
                        .flex_shrink_0(),
                    ),
            );
            if self.menu.as_ref() == Some(&menu_id) {
                explorer = explorer.child(self.host_menu(&host, is_local, cx));
            }
            if expanded {
                explorer = explorer.child(self.render_host_tree(&host, source, cx));
            }
        }
        // One scrolling list: each host row carries its own collapsible session tree,
        // so the sessions of several hosts show at once.
        sidebar = sidebar.child(
            div()
                .debug_selector(|| "host-section".into())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(hosts_header)
                .child(explorer),
        );
        if let Some(panel) = self.agent_status_sidebar(cx) {
            sidebar = sidebar.child(panel);
        }
        sidebar
    }
    /// The composer button, terminal shortcut keys and CLI launcher under the workspace.
    /// A cached view of its own (`chrome::Part::InputTools`).
    pub(crate) fn render_input_tools(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut shortcuts = div()
            .id("shortcut-bar")
            .debug_selector(|| "shortcut-bar".into())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .h_full()
            .overflow_x_scroll()
            .text_xs()
            .bg(rgb(p.panel));
        // Shortcut keys type into a terminal, so an SFTP tab leaves them out.
        if let Some(tab) = self.active_tab() {
            let terminal = tab.terminal.clone();
            let mut shown = Vec::new();
            for &key in &self.local.preferences.terminal_shortcuts {
                if shown.contains(&key) {
                    continue;
                }
                shown.push(key);
                let label = key.label();
                let t = terminal.clone();
                shortcuts = shortcuts.child(
                    self.input_button(format!("key-{label}"), label, cx, move |_, w, cx| {
                        t.update(cx, |t, cx| t.shortcut(key, cx));
                        w.focus(&t.focus_handle(cx));
                    })
                    .h(px(CONTROL_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .bg(rgb(if matches!(key, dgl_core::input::TerminalShortcut::Modifier(m) if terminal.read(cx).modifiers(cx).contains(m)) { p.selection } else { p.panel }))
                    .border_color(rgb(if matches!(key, dgl_core::input::TerminalShortcut::Modifier(m) if terminal.read(cx).modifiers(cx).contains(m)) { p.accent } else { p.line })),
                );
            }
        }
        div()
            .debug_selector(|| "terminal-input-tools".into())
            .flex()
            .items_center()
            .w_full()
            .h(px(INPUT_TOOLS_HEIGHT))
            .px(px(EDGE))
            .gap(px(6.))
            .flex_shrink_0()
            .bg(rgb(p.panel))
            .border_t_1()
            .border_color(rgb(p.line))
            .child(
                self.input_button("open-composer", t("input.compose_text"), cx, |s, _, cx| {
                    s.open_composer(cx)
                })
                .h(px(CONTROL_HEIGHT))
                .flex()
                .items_center()
                .rounded_sm()
                .when(self.active_tab().is_none(), |d| {
                    d.opacity(0.35).cursor_default()
                }),
            )
            .child(shortcuts)
            .child(self.launcher_button(cx))
    }
    /// The selected tab's connection status, agent button and notifications.
    pub(crate) fn render_status_bar(&mut self, wide: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let chip = self.agent_status_chip(wide, cx);
        let unread = self.agents.inbox.recent.iter().filter(|n| !n.read).count();
        let files = self.active_files().map(|id| &self.files[&id]);
        let status = files
            .map(|files| {
                [&files.source().0.alias, "SFTP", files.path()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .map(hierarchy::display_text)
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .or_else(|| {
                self.active_tab().map(|tab| {
                    let state = tab.connection.state();
                    [
                        hierarchy::display_text(&tab.host.alias),
                        hierarchy::phase_label(&state.phase).into(),
                        hierarchy::target_label(
                            &state.remote,
                            state.session.as_deref(),
                            state.pane.as_deref(),
                        ),
                    ]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
                        + &state.error.map(|e| format!(" · {e}")).unwrap_or_default()
                })
            })
            .unwrap_or_else(|| t("workspace.empty_group").into());
        let status_host = self
            .active_source()
            .map(|(host, _)| hierarchy::display_text(&host.alias));
        let status_detail = status_host
            .as_ref()
            .and_then(|host| status.strip_prefix(&format!("{host} · ")))
            .unwrap_or(&status)
            .to_string();
        div()
            .debug_selector(|| "status-bar".into())
            .w_full()
            .h(px(STATUS_HEIGHT))
            .flex_shrink_0()
            .px(px(GUTTER))
            .flex()
            .items_center()
            .bg(rgb(p.session_header))
            .text_xs()
            .child(
                div()
                    .id("connection-status")
                    .debug_selector(|| "connection-status".into())
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .native_tooltip(status.clone())
                    .when_some(status_host, |d, host| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(160.))
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(host),
                        )
                    })
                    .child(div().flex_1().min_w_0().truncate().child(status_detail)),
            )
            .when_some(chip, |d, chip| d.child(chip.ml_2()))
            .child(
                div()
                    .debug_selector(|| "status-actions".into())
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    // Preserve the prior focus until the modal records it.
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .child(self.notification_button(false, unread, cx))
                    .child(self.notification_button(true, self.snackbar.unread_count(), cx)),
            )
    }
    fn notification_button(
        &self,
        general: bool,
        unread: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = if general {
            "general-notifications"
        } else {
            "agent-notifications"
        };
        let p = self.palette;
        self.button_base(id, cx, move |s, _, _| {
            s.dialog = if matches!(
                (&s.dialog, general),
                (Some(Dialog::Notifications), false) | (Some(Dialog::GeneralNotifications), true)
            ) {
                None
            } else {
                Some(if general {
                    Dialog::GeneralNotifications
                } else {
                    Dialog::Notifications
                })
            };
        })
        .child(
            canvas(
                {
                    let anchor = if general {
                        &self.agents.general_anchor
                    } else {
                        &self.agents.anchor
                    }
                    .clone();
                    move |bounds, _, _| {
                        // The canvas is inset by the button's 1px border.
                        *anchor.borrow_mut() = bounds.dilate(px(1.))
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .w(px(56.))
        .h(px(24.))
        .p_0()
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .native_tooltip(t(if general {
            "notification.general"
        } else {
            "notification.session"
        }))
        .child(
            div()
                .debug_selector(move || {
                    if general {
                        "general-icon"
                    } else {
                        "notification-icon"
                    }
                    .into()
                })
                .child(
                    (if general {
                        UiIcon::Bell
                    } else {
                        UiIcon::Response
                    })
                    .render(p.fg),
                ),
        )
        .when(unread > 0, |d| {
            d.child(
                div()
                    .debug_selector(move || {
                        if general {
                            "unread-general"
                        } else {
                            "unread-notifications"
                        }
                        .into()
                    })
                    .w(px(24.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(p.accent_fill))
                    .text_color(rgb(p.on_accent))
                    .text_size(px(10.))
                    .line_height(px(14.))
                    .text_center()
                    .child(if unread > 99 {
                        "99+".into()
                    } else {
                        unread.to_string()
                    }),
            )
        })
    }
    fn layout_pointer(&mut self) -> &mut PointerState {
        if self.showing_vibe() {
            &mut self.vibe.tabs.pointer
        } else {
            &mut self.pointer
        }
    }

    pub(super) fn render_layout(
        &mut self,
        layout: Layout,
        path: Vec<bool>,
        preview: Option<TabDropTarget>,
        area: Size<f32>,
        focused_files: Option<FileId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match layout {
            Layout::Group { id } if self.showing_vibe() => self
                .vibe_group(id, preview.filter(|p| p.group == id), area, cx)
                .into_any_element(),
            Layout::Group { id } => self
                .render_group(
                    id,
                    preview.filter(|p| p.group == id),
                    area.width,
                    focused_files,
                    cx,
                )
                .into_any_element(),
            Layout::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let p = self.palette;
                let horizontal = axis == Axis::Horizontal;
                let (length, a, b) = if horizontal {
                    (area.width, first.minimum().0, second.minimum().0)
                } else {
                    (area.height, first.minimum().1, second.minimum().1)
                };
                let available = (length - DIVIDER).max(0.);
                // A saved split can become too small on resize. Vibe reserves the tray
                // and status bar before splitting, so its vertical minima apply here too.
                let ratio = if (horizontal || self.showing_vibe()) && available >= a + b {
                    let min = a / available;
                    ratio.clamp(min, (1. - b / available).max(min))
                } else {
                    ratio
                };
                let child_area = |fraction| {
                    if horizontal {
                        size(available * fraction, area.height)
                    } else {
                        size(area.width, available * fraction)
                    }
                };
                let mut left = path.clone();
                left.push(false);
                let mut right = path.clone();
                right.push(true);
                let first =
                    self.render_layout(*first, left, preview, child_area(ratio), focused_files, cx);
                let second = self.render_layout(
                    *second,
                    right,
                    preview,
                    child_area(1. - ratio),
                    focused_files,
                    cx,
                );
                let entity = cx.entity();
                let measure = path.clone();
                let drag = path.clone();
                div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .relative()
                    .flex()
                    .when(!horizontal, |d| d.flex_col())
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                entity.update(cx, |s, _| {
                                    s.layout_pointer()
                                        .split_bounds
                                        .insert(measure.clone(), bounds);
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex_basis(px(0.))
                            .map(|mut d| {
                                d.style().flex_grow = Some(ratio);
                                d
                            })
                            .when(horizontal, |d| d.h_full())
                            .when(!horizontal, |d| d.w_full())
                            .child(first),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("divider-{path:?}")))
                            .flex_shrink_0()
                            .bg(rgb(p.line))
                            .when(horizontal, |d| {
                                d.w(px(DIVIDER)).h_full().cursor_col_resize()
                            })
                            .when(!horizontal, |d| {
                                d.h(px(DIVIDER)).w_full().cursor_row_resize()
                            })
                            .hover(move |d| d.bg(rgb(p.accent)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, _, _, cx| {
                                    s.layout_pointer().resizing = Some(drag.clone());
                                    cx.stop_propagation();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex_basis(px(0.))
                            .map(|mut d| {
                                d.style().flex_grow = Some(1. - ratio);
                                d
                            })
                            .when(horizontal, |d| d.h_full())
                            .when(!horizontal, |d| d.w_full())
                            .child(second),
                    )
                    .into_any_element()
            }
        }
    }
    /// What a tab shows of its terminal or SFTP browser, `None` for a tab that is gone.
    fn tab_label(&self, id: TabId) -> Option<TabLabel> {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
            return Some(TabLabel {
                icon: UiIcon::Terminal,
                name: tab.name(),
                host: hierarchy::display_text(&tab.host.alias),
                detail: tab.session_heading(),
                badge: None,
                full: tab.label(),
            });
        }
        let id = self.tab_files(id)?;
        let files = &self.files[&id];
        let running = self.running_transfers(id);
        Some(TabLabel {
            icon: UiIcon::Folder,
            name: "SFTP".into(),
            host: hierarchy::display_text(&files.source().0.alias),
            detail: Some(files.folder_name().to_owned()).filter(|name| !name.is_empty()),
            badge: (running > 0).then(|| tr!("files.tab_transfers", running)),
            full: [files.title(), files.path().to_owned()]
                .iter()
                .filter(|s| !s.is_empty())
                .map(|s| hierarchy::display_text(s))
                .collect::<Vec<_>>()
                .join(" · "),
        })
    }
    /// A group's tab strip and split tools. A cached view of its own
    /// (`chrome::Part::GroupHeader`): it reads `Desktop` only.
    pub(crate) fn render_group_header(&mut self, id: GroupId, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let Some(group) = self.workspace.groups.get(&id) else {
            return div();
        };
        let selected = group.selected;
        let ids = group.tabs.clone();
        let groups = &self.workspace.groups;
        self.pointer
            .tab_scroll
            .retain(|g, _| groups.contains_key(g));
        let scroll = self.pointer.tab_scroll.entry(id).or_default().clone();
        let mut header = div()
            .id(SharedString::from(format!("group-tabs-{id}")))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .flex()
            .items_center()
            .on_drop(cx.listener(move |s, tab: &DragTab, w, cx| {
                s.workspace.move_tab(tab.id, id, None);
                s.group_focus(id, w, cx);
            }));
        // Alone in the only group, a tab has nowhere to move.
        let movable = ids.len() > 1 || self.workspace.groups.len() > 1;
        for tab_id in ids.clone() {
            let Some(label) = self.tab_label(tab_id) else {
                continue;
            };
            let menu = format!("tab-menu-{tab_id}");
            let toggle = menu.clone();
            let drag_view = cx.entity();
            let is_selected = selected == Some(tab_id);
            // Only the active group's selected tab is the current one and gets the accent bar.
            let is_current = is_selected && self.workspace.active == id;
            let full = label.full;
            let detail = |text: String| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(p.muted))
                    .text_size(px(11.))
                    .child(text)
            };
            header = header.child(
                div()
                    .id(SharedString::from(format!("tab-item-{tab_id}")))
                    .debug_selector(move || format!("tab-item-{tab_id}"))
                    .relative()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h_full()
                    .pr_1()
                    // A hovered tab is tinted weakly; the control under the cursor adds `selection`.
                    .when(!is_selected, |d| d.hover(move |s| s.bg(rgb(p.hover))))
                    .child(
                        self.button_base(format!("tab-{tab_id}"), cx, move |s, w, cx| {
                            s.workspace.select(id, tab_id);
                            s.group_focus(id, w, cx);
                        })
                        .h_full()
                        .py_0()
                        .pl(px(12.))
                        .pr_1()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .min_w_0()
                        .max_w(px(300.))
                        .child(
                            label
                                .icon
                                .render(if is_current { p.accent } else { p.muted }),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("tab-title-{tab_id}"))
                                .flex_shrink_0()
                                .max_w(px(180.))
                                .truncate()
                                // Tabs in the background fade so the selected one stands out.
                                .when(!is_selected, |d| d.text_color(rgb(p.muted)))
                                .child(hierarchy::tab_title(&label.name)),
                        )
                        .child(
                            detail(label.host)
                                .debug_selector(move || format!("tab-host-{tab_id}"))
                                .flex_shrink_0()
                                .max_w(px(96.)),
                        )
                        .when_some(label.badge, |d, badge| {
                            d.child(
                                self.info_badge(badge)
                                    .debug_selector(move || format!("tab-files-badge-{tab_id}"))
                                    .flex_shrink_0()
                                    .border_color(rgb(p.accent))
                                    .text_color(rgb(p.fg)),
                            )
                        })
                        // What the session or browser shows now, when that adds to the name.
                        .when_some(label.detail, |d, text| {
                            d.child(
                                detail(hierarchy::tab_title(&text))
                                    .debug_selector(move || format!("tab-session-{tab_id}")),
                            )
                        })
                        .native_tooltip(full.clone())
                        .cursor_move()
                        .on_drag(
                            DragTab {
                                id: tab_id,
                                label: full,
                            },
                            move |tab, _, _, cx| {
                                drag_view.update(cx, |s, cx| {
                                    s.pointer.dragging_tab = Some(tab.id);
                                    s.menu = None;
                                    cx.notify();
                                });
                                cx.new(|_| DragPreview(tab.label.clone()))
                            },
                        )
                        .on_drop(cx.listener(
                            move |s, tab: &DragTab, w, cx| {
                                s.workspace.move_tab(tab.id, id, Some(tab_id));
                                s.group_focus(id, w, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
                    .when(movable, |d| {
                        d.child(
                            self.button(menu.clone(), UiIcon::More, cx, move |s, _, _| {
                                s.toggle_menu(toggle.clone())
                            })
                            .size(px(24.))
                            .p_0()
                            .rounded_sm(),
                        )
                    })
                    .child(
                        self.button(
                            format!("close-{tab_id}"),
                            UiIcon::Close,
                            cx,
                            move |s, _, cx| s.request_close(tab_id, cx),
                        )
                        .size(px(24.))
                        .p_0()
                        .rounded_sm(),
                    )
                    .when(is_selected, |d| {
                        d.child(
                            div()
                                .debug_selector(move || {
                                    let state = if is_current { "current" } else { "selected" };
                                    format!("tab-{state}-{tab_id}")
                                })
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(2.))
                                .bg(rgb(if is_current {
                                    p.accent
                                } else {
                                    p.control_border
                                })),
                        )
                    }),
            );
        }
        // Display-only: the track has no handlers, so pressing it does nothing.
        let thumb_color = rgb(p.control_border);
        let header = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .debug_selector(move || format!("tab-scrollbar-{id}"))
                    .w_full()
                    .h(px(TAB_SCROLLBAR_HEIGHT))
                    .flex_shrink_0()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                // Read at paint time so the thumb matches this frame's layout.
                                let viewport = f32::from(scroll.bounds().size.width);
                                let max = f32::from(scroll.max_offset().width);
                                let offset = f32::from(scroll.offset().x);
                                if let Some((left, width)) = scroll_thumb(viewport, max, offset) {
                                    let thumb = Bounds::new(
                                        point(bounds.left() + px(left), bounds.top()),
                                        size(px(width), bounds.size.height),
                                    );
                                    window.paint_quad(
                                        fill(thumb, thumb_color)
                                            .corner_radii(px(TAB_SCROLLBAR_HEIGHT / 2.)),
                                    );
                                }
                            },
                        )
                        .size_full(),
                    ),
            );
        let bounds = self
            .pointer
            .group_bounds
            .get(&id)
            .copied()
            .unwrap_or_default();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let mut tools = div()
            .id(SharedString::from(format!("group-tools-{id}")))
            .debug_selector(move || format!("group-tools-{id}"))
            .flex()
            .items_center()
            .flex_shrink_0()
            .px_1()
            .h_full();
        if self.workspace.groups.len() > 1 {
            tools = tools.child(self.tool_icon(
                format!("merge-{id}"),
                UiIcon::Merge,
                UiIcon::Merge.description(),
                cx,
                move |s, w, cx| {
                    s.workspace.merge(id);
                    s.save_layout();
                    s.group_focus(s.workspace.active, w, cx);
                },
            ));
        }
        for (axis, label) in [
            (Axis::Horizontal, UiIcon::SplitHorizontal),
            (Axis::Vertical, UiIcon::SplitVertical),
        ] {
            let enabled = self.workspace.can_split(id, axis, width, height);
            tools = tools.child(
                self.tool_icon(
                    format!("split-{id}-{axis:?}"),
                    label,
                    label.description(),
                    cx,
                    move |s, w, cx| {
                        if s.workspace.split(id, axis, width, height) {
                            s.save_layout();
                            s.group_focus(s.workspace.active, w, cx);
                        }
                    },
                )
                .when(!enabled, |d| d.opacity(0.35).cursor_default()),
            );
        }
        div()
            .debug_selector(move || format!("group-header-{id}"))
            .flex()
            .items_center()
            .size_full()
            .bg(rgb(p.panel))
            // The app's toolbar draws the line under a single group's tabs.
            .when(self.toolbar_group().is_none(), |d| {
                d.border_b_1().border_color(rgb(p.line))
            })
            .child(header)
            .child(tools)
    }
    fn render_group(
        &mut self,
        id: GroupId,
        preview: Option<TabDropTarget>,
        width: f32,
        focused_files: Option<FileId>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let group = &self.workspace.groups[&id];
        let selected = group.selected;
        let ids = group.tabs.clone();
        let entity = cx.entity();
        let split = self.toolbar_group().is_none();
        let header = split.then(|| {
            div()
                .w_full()
                .h(px(TOOLBAR_HEIGHT))
                .flex_shrink_0()
                .child(self.chrome(
                    crate::chrome::Part::GroupHeader(id),
                    StyleRefinement::default().size_full(),
                    false,
                    cx,
                ))
        });
        let mut body = div()
            .id(SharedString::from(format!("group-{id}")))
            .size_full()
            .min_h_0()
            .min_w_0()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            // The active one of several groups is outlined; a single one needs no frame.
            .when(split, |d| {
                d.border_1()
                    .border_color(rgb(if self.workspace.active == id {
                        p.accent
                    } else {
                        p.line
                    }))
            })
            .capture_any_mouse_down(cx.listener(move |s, _, _, cx| {
                if s.dialog.is_none() {
                    s.workspace.active = id;
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |s, cx| {
                            if s.pointer.group_bounds.insert(id, bounds) != Some(bounds) {
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(header);
        for tab_id in ids {
            if self.menu.as_deref() == Some(&format!("tab-menu-{tab_id}")) {
                let mut menu = div()
                    .flex()
                    .flex_wrap()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .px(px(GUTTER))
                    .py(px(6.))
                    .bg(rgb(p.panel))
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .text_xs();
                for (delta, label) in [
                    (-1i32, t("workspace.move_left")),
                    (1, t("workspace.move_right")),
                ] {
                    menu = menu.child(self.button(
                        format!("reorder-{tab_id}-{delta}"),
                        label,
                        cx,
                        move |s, _, _| {
                            let tabs = &s.workspace.groups[&id].tabs;
                            let at = tabs.iter().position(|t| *t == tab_id).unwrap();
                            let before = if delta < 0 {
                                tabs.get(at.saturating_sub(1)).copied()
                            } else {
                                tabs.get(at + 2).copied()
                            };
                            s.workspace.move_tab(tab_id, id, before);
                            s.menu = None;
                        },
                    ));
                }
                for dest in self
                    .workspace
                    .layout
                    .groups()
                    .into_iter()
                    .filter(|g| *g != id)
                {
                    menu = menu.child(self.button(
                        format!("move-{tab_id}-{dest}"),
                        tr!("workspace.move_to_group", dest),
                        cx,
                        move |s, w, cx| {
                            s.workspace.move_tab(tab_id, dest, None);
                            s.menu = None;
                            s.group_focus(dest, w, cx);
                        },
                    ));
                }
                body = body.child(menu);
            }
        }
        let pane_toolbar = self.chrome.toolbar_heights.get(&id).copied().map(|height| {
            self.chrome(
                crate::chrome::Part::PaneToolbar(id),
                StyleRefinement::default()
                    .w_full()
                    .h(height)
                    .flex_shrink_0(),
                false,
                cx,
            )
        });
        if let Some(files) = selected.and_then(|tab| self.tab_files(tab)) {
            body = body.child(
                self.file_panel(files, width, focused_files == Some(files), cx)
                    .flex_1(),
            );
        } else if let Some(tab) = selected.and_then(|tid| self.tabs.iter().find(|t| t.id == tid)) {
            let terminal = tab.terminal.clone();
            let state = tab.connection.state();
            body = body.child(match pane_toolbar {
                Some(cached) => cached,
                // Not laid out yet: this frame measures it.
                None => self.render_pane_toolbar(tab, id, cx).into_any_element(),
            });
            if tab.host.id == local_host::ID
                && matches!(
                    state.error,
                    Some(
                        dgl_core::Error::LocalToolMissing
                            | dgl_core::Error::LocalToolUnsupported
                            | dgl_core::Error::LocalToolPermission
                    )
                )
            {
                let (install, url) = local_host::installation();
                let message = match state.error {
                    Some(dgl_core::Error::LocalToolPermission) => {
                        t("workspace.local_permission_hint")
                    }
                    Some(dgl_core::Error::LocalToolUnsupported) => {
                        t("workspace.local_requirements")
                    }
                    _ => t("workspace.local_install_hint"),
                };
                let mut panel = div()
                    .id("local-installation")
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(message);
                if let Some(command) = install {
                    panel = panel.child(command).child(self.button(
                        "copy-local-install",
                        t("workspace.local_copy_command"),
                        cx,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.into()))
                        },
                    ));
                }
                if cfg!(target_os = "windows") {
                    panel = panel.child(t("workspace.local_psmux_zip_hint"));
                }
                panel = panel
                    .child(self.button(
                        "open-local-guide",
                        t("workspace.local_open_guide"),
                        cx,
                        move |_, _, cx| cx.open_url(url),
                    ))
                    .child(self.button(
                        "recheck-local-tool",
                        t("workspace.local_check_again"),
                        cx,
                        move |s, _, cx| {
                            s.workspace.active = id;
                            s.reconnect(cx);
                        },
                    ));
                body = body.child(panel);
            }

            let mut area = div()
                .debug_selector(move || format!("terminal-area-{id}"))
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(terminal);
            if state.offers_retry() && !state.retry_exhausted() {
                let retry_connection = tab.connection.clone();
                let stop_connection = tab.connection.clone();
                let mut retry_controls =
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .text_xs()
                        .child(self.button(
                            format!("retry-now-{id}"),
                            t("workspace.retry_refresh"),
                            cx,
                            move |s, _, _| {
                                s.submit(&retry_connection, Action::RetryNow);
                            },
                        ));
                if state.reconnecting() {
                    retry_controls = retry_controls.child(self.button(
                        format!("stop-retry-{id}"),
                        t("workspace.stop_retrying"),
                        cx,
                        move |s, _, _| {
                            s.submit(&stop_connection, Action::StopRetrying);
                        },
                    ));
                }
                // Retry controls disappear at Ready. Keep them out of the layout
                // so the first attach already uses the final terminal dimensions.
                area = area.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .occlude()
                        .bg(rgb(p.panel))
                        .p_2()
                        .text_xs()
                        .child(state.retry_message().unwrap_or_else(|| {
                            if tab.host.id == local_host::ID {
                                t("workspace.local_connecting").into()
                            } else {
                                t("workspace.connecting_ssh").into()
                            }
                        }))
                        .child(retry_controls),
                );
            }
            if state.phase == Phase::TrustRequired {
                let tab_id = tab.id;
                let host = tab.host.clone();
                let fingerprint = state.fingerprint.clone().unwrap_or_default();
                body = body
                    .child(div().p_3().child(tr!(
                        "workspace.first_connection_prompt",
                        host.endpoint(),
                        fingerprint
                    )))
                    .child(self.button(
                        format!("trust-{id}"),
                        t("workspace.trust_after_verify"),
                        cx,
                        move |s, _, cx| {
                            let endpoint = host.endpoint();
                            if let Err(e) = storage::write(
                                &storage::trust_ref(&endpoint),
                                &Credential {
                                    password: fingerprint.clone(),
                                    private_key: String::new(),
                                    passphrase: String::new(),
                                },
                            ) {
                                s.snackbar.show_snackbar_with_duration(
                                    tr!("workspace.host_key_save_failed", storage::describe(&e)),
                                    SnackbarDuration::Long,
                                );
                                return;
                            }
                            s.local.trust.insert(endpoint, fingerprint.clone());
                            if s.save() {
                                s.workspace.active = id;
                                let pending = s
                                    .tabs
                                    .iter_mut()
                                    .find(|t| t.id == tab_id)
                                    .and_then(|t| t.preset.take())
                                    .filter(|p| p.request.is_none());
                                s.reconnect(cx);
                                if let Some(mut pending) = pending
                                    && let Some(tab) = s.tabs.iter_mut().find(|t| t.id == tab_id)
                                {
                                    pending.generation =
                                        tab.connection.state().generation.connection;
                                    tab.preset = Some(pending);
                                }
                            }
                        },
                    ));
            }
            if waits_for_session(&state.phase) {
                area = area.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_3()
                        .child(
                            div()
                                .debug_selector(move || format!("select-session-hint-{id}"))
                                .text_center()
                                .text_color(rgb(p.muted))
                                .child(if tab.preset.is_some() {
                                    t("presets.connecting")
                                } else {
                                    t("workspace.select_or_create_session")
                                }),
                        ),
                );
            }
            if state.retry_exhausted() {
                let connection = tab.connection.clone();
                area = area.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w_full()
                                .max_w(px(240.))
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .p_2()
                                .rounded_md()
                                .bg(rgb(p.panel))
                                .text_color(rgb(p.fg))
                                .child(t("workspace.reconnection_failed"))
                                .child(
                                    self.button(
                                        format!("retry-center-{id}"),
                                        t("workspace.try_reconnecting_again"),
                                        cx,
                                        move |s, _, _| {
                                            s.submit(&connection, Action::RetryNow);
                                        },
                                    )
                                    .w_full()
                                    .max_w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis(),
                                ),
                        ),
                );
            }
            body = body.child(area);
        } else {
            body = body.child(
                div()
                    .id(SharedString::from(format!("empty-{id}")))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(p.muted))
                    .child(tr!("workspace.group", id))
                    .child(t("workspace.empty_group_hint"))
                    .on_click(cx.listener(move |s, _, w, cx| s.group_focus(id, w, cx)))
                    .on_drop(cx.listener(move |s, tab: &DragTab, w, cx| {
                        s.workspace.move_tab(tab.id, id, None);
                        s.group_focus(id, w, cx);
                    })),
            );
        }
        if let Some(target) = preview {
            body = body.child(self.pointer.preview(id, target, p));
        }
        body
    }
    fn host_menu(&self, host: &HostProfile, is_local: bool, cx: &mut Context<Self>) -> Div {
        let id = &host.id;
        let mut menu = self.sidebar_menu(4.);
        let mut actions = Self::sidebar_menu_actions();
        let mut delete = None;
        if !is_local {
            if self.active_tab().is_some_and(|t| t.host.id == host.id) {
                menu = menu.child(self.sidebar_menu_group(
                    "common.connection",
                    None,
                    None,
                    self.host_connection_controls(host, cx),
                ));
            }
            let edit_host = host.clone();
            actions = actions.child(self.sidebar_menu_button(
                format!("edit-{id}"),
                t("common.edit"),
                cx,
                move |s, _, cx| {
                    s.menu = None;
                    s.edit(Some(edit_host.clone()), cx);
                },
            ));
            let delete_host = host.clone();
            let title = tr!("workspace.delete_host_named", host.alias);
            let tooltip = title.clone();
            delete = Some(
                self.button_base(format!("delete-{id}"), cx, move |s, _, _| {
                    s.menu = None;
                    s.dialog = Some(Dialog::Delete {
                        title: title.clone(),
                        operation: DeleteOp::Host(delete_host.clone()),
                    });
                })
                .rounded_sm()
                .text_color(rgb(self.palette.muted))
                .native_tooltip(tooltip)
                .child(t("workspace.delete_ellipsis")),
            );
        }
        let setup_host = host.clone();
        actions = actions.child(
            self.sidebar_menu_button(
                format!("agent-setup-{id}"),
                t("agent.integration"),
                cx,
                move |s, _, _| {
                    s.menu = None;
                    if let Some(tab) = s
                        .active_tab()
                        .filter(|t| t.host.id == setup_host.id)
                        .or_else(|| s.tabs.iter().rev().find(|t| t.host.id == setup_host.id))
                    {
                        s.dialog = Some(Dialog::Agents(
                            tab.connection.clone(),
                            setup_host.alias.clone(),
                            None,
                        ));
                    } else {
                        s.snackbar
                            .caution(t("workspace.connect_host_first"), SnackbarDuration::Short);
                    }
                },
            )
            .when(is_local, |d| d.col_span_full()),
        );
        menu.child(self.sidebar_menu_group(
            "common.host",
            Some(hierarchy::display_text(&host.alias)),
            delete,
            actions,
        ))
    }

    fn host_connection_controls(&self, host: &HostProfile, cx: &mut Context<Self>) -> Div {
        let mut controls = Self::sidebar_menu_actions();
        if let Some(tab) = self.active_tab().filter(|t| t.host.id == host.id) {
            let tid = tab.id;
            let state = tab.connection.state();
            let handle = state.handle;
            let host_id = host.id.clone();
            let show_reconnect = !state.can_retry_now();
            if show_reconnect {
                let retry_host = host_id.clone();
                controls = controls.child(self.sidebar_menu_button(
                    "host-reconnect",
                    t("workspace.reconnect"),
                    cx,
                    move |s, _, cx| {
                        if s.matches_selected_connection(&retry_host, tid, handle)
                            && s.active_tab()
                                .is_some_and(|t| !t.connection.state().can_retry_now())
                        {
                            s.menu = None;
                            s.reconnect(cx);
                        }
                    },
                ));
            }
            controls = controls.child(
                self.sidebar_menu_button(
                    "host-disconnect",
                    t("common.disconnect"),
                    cx,
                    move |s, _, cx| {
                        if s.matches_selected_connection(&host_id, tid, handle) {
                            s.menu = None;
                            s.request_close(tid, cx);
                        }
                    },
                )
                .when(!show_reconnect, |d| d.col_span_full()),
            );
        }
        controls
    }
    pub(super) fn matches_selected_connection(&self, host: &str, tid: TabId, handle: u64) -> bool {
        self.active_tab().is_some_and(|t| {
            t.id == tid && t.host.id == host && t.connection.state().handle == handle
        })
    }
    fn tree_button(
        &self,
        id: impl Into<SharedString>,
        label: hierarchy::Label,
        pane: bool,
        preset: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let full = label.full_text();
        let id = id.into();
        let title_id = format!("{id}-title");
        let detail_id = format!("{id}-detail");
        let star_id = format!("{id}-preset-star");
        self.button_base(id, cx, action)
            .flex_1()
            .flex_shrink()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .py(px(5.))
            .native_tooltip(full)
            .child(
                div()
                    .id(ElementId::Name(title_id.clone().into()))
                    .debug_selector(move || title_id)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .font_weight(if pane {
                        FontWeight::NORMAL
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(preset, |d| d.child(self.preset_star(star_id)))
                    .child(
                        div()
                            .min_w_0()
                            .line_clamp(1)
                            .text_ellipsis()
                            .child(label.title),
                    ),
            )
            .child(
                div()
                    .id(ElementId::Name(detail_id.clone().into()))
                    .debug_selector(move || detail_id)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(self.palette.muted))
                    .when(!label.subtitle.is_empty(), |d| {
                        d.child(div().flex_1().min_w_0().truncate().child(label.subtitle))
                    })
                    .child(
                        self.info_badge(label.detail)
                            .flex_shrink()
                            .min_w_0()
                            .max_w(px(124.)),
                    ),
            )
    }
    fn info_badge(&self, text: impl Into<SharedString>) -> Div {
        div()
            .px_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.palette.line))
            .text_color(rgb(self.palette.muted))
            .text_size(px(10.))
            .line_height(px(14.))
            .truncate()
            .child(text.into())
    }
    /// The session tree under an expanded host row, indented below its name.
    fn render_host_tree(
        &mut self,
        host: &HostProfile,
        source: Option<host_tree::TreeSource>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let id = host.id.clone();
        let missing = self
            .local
            .session_presets
            .get(&id)
            .into_iter()
            .flatten()
            .filter(|(name, _)| {
                !source
                    .as_ref()
                    .filter(|s| s.connection.is_some() && s.state.browses_sessions())
                    .is_some_and(|s| {
                        s.state
                            .remote
                            .sessions
                            .iter()
                            .any(|live| &live.name == *name)
                    })
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let body = match source {
            Some(source) => self.render_tree_state(host, &source, cx),
            None => div()
                .debug_selector(|| "session-empty".into())
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(p.muted))
                .child(t("workspace.connect_host_first"))
                .into_any_element(),
        };
        div()
            .debug_selector(move || format!("host-tree-{id}"))
            .flex()
            .flex_col()
            .pl(px(GUTTER))
            .pb_1()
            .child(body)
            .children(
                missing
                    .into_iter()
                    .map(|name| self.preset_row(host, name, cx)),
            )
    }
    pub(super) fn render_tree_state(
        &mut self,
        host: &HostProfile,
        source: &host_tree::TreeSource,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tree = div().debug_selector(|| "session-tree".into());
        let state = &source.state;
        let connection = source.connection.as_ref();
        let browse = connection.is_some() && state.browses_sessions();
        if connection.is_none() {
            // A closed probe's rows still open tabs; refreshing lists them again.
            tree = tree.child(
                div()
                    .debug_selector(|| "session-list-paused".into())
                    .px_3()
                    .text_xs()
                    .text_color(rgb(self.palette.muted))
                    .child(t("workspace.list_paused")),
            );
        } else if !browse && state.remote.sessions.is_empty() {
            // Keep cached rows at the same coordinates while the connection recovers.
            // The status bar already displays the phase; only an empty tree needs a hint.
            tree = tree.child(
                div()
                    .debug_selector(|| "session-list-waiting".into())
                    .px_3()
                    .text_xs()
                    .child(tr!(
                        "workspace.name_waiting_list",
                        hierarchy::phase_label(&state.phase)
                    )),
            );
        } else if state.remote.sessions.is_empty()
            && let Some(connection) = connection.cloned()
        {
            tree = tree.child(
                self.button_base(
                    format!("add-session-row-{}", host.id),
                    cx,
                    move |s, _, cx| {
                        s.prompt_on(
                            connection.clone(),
                            t("workspace.create_session"),
                            PromptOp::Session,
                            cx,
                        );
                    },
                )
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .child(UiIcon::Plus.render(self.palette.fg))
                .child(t("workspace.add_session")),
            );
        }
        let presets = self.local.session_presets.get(&host.id);
        for row in hierarchy::rows(&state.remote, self.local.preferences.show_all_hierarchy) {
            if !browse
                && state
                    .remote
                    .sessions
                    .iter()
                    .find(|s| s.id == row.session)
                    .is_some_and(|s| presets.is_some_and(|m| m.contains_key(&s.name)))
            {
                continue;
            }
            tree = tree.child(self.render_hierarchy_row(&row, 0, host, connection, state, cx));
        }
        tree.into_any_element()
    }
    /// The tree can come from another tab of the host while the active one has no fresh
    /// listing, so on the active tab's host only its own session keeps the highlight.
    pub(super) fn row_selected(
        &self,
        host: &str,
        row: &hierarchy::Row,
        state: &dgl_core::connection::State,
    ) -> bool {
        let Some(session) = self
            .active_source()
            .filter(|(h, _)| h.id == host)
            .and_then(|(_, session)| session)
        else {
            return row.selected(state);
        };
        let shown = self
            .session_tab(host, session)
            .and_then(|id| self.tabs.iter().find(|t| t.id == id));
        row.session == session
            && (row.kind == hierarchy::Kind::Session
                || shown.is_some_and(|tab| row.selected(&tab.connection.state())))
    }
    fn render_hierarchy_row(
        &self,
        row: &hierarchy::Row,
        depth: usize,
        host: &HostProfile,
        connection: Option<&Arc<Connection>>,
        state: &Arc<dgl_core::connection::State>,
        cx: &mut Context<Self>,
    ) -> Div {
        let browse = connection.is_some() && state.browses_sessions();
        let p = self.palette;
        let expand = format!("{}/{}", host.id, row.key);
        let toggle = expand.clone();
        let menu_id = format!("{expand}/menu");
        let menu = menu_id.clone();
        let menu_open = browse && self.menu.as_ref() == Some(&menu_id);
        let c = connection.cloned();
        let open_host = host.clone();
        let listed = state.clone();
        let generation = state.generation.connection;
        let target = row.clone();
        let session_row = row.kind == hierarchy::Kind::Session;
        let open_tab = if session_row {
            self.session_tab(&host.id, &row.session)
        } else {
            None
        };
        let preset = state
            .remote
            .sessions
            .iter()
            .find(|s| session_row && s.id == row.session)
            .filter(|s| {
                self.local
                    .session_presets
                    .get(&host.id)
                    .is_some_and(|m| m.contains_key(&s.name))
            })
            .map(|s| s.name.clone());
        let id = match row.kind {
            hierarchy::Kind::Session => format!("session-{}", row.session),
            hierarchy::Kind::Window => {
                format!("window-{}-{}", row.session, row.window.as_deref().unwrap())
            }
            hierarchy::Kind::Pane => format!(
                "pane-{}-{}-{}",
                row.session,
                row.window.as_deref().unwrap(),
                row.pane.as_deref().unwrap()
            ),
        };
        let progress = preset
            .as_ref()
            .filter(|name| open_tab.is_none() && self.preset_opening(host, name))
            .map(|_| self.preset_progress(&id));
        let mut line = div()
            .id(SharedString::from(format!("row-{expand}")))
            .relative()
            .flex()
            .items_center()
            .pl(px(depth as f32 * 20.))
            .when(self.row_selected(&host.id, row, state), |d| {
                d.bg(rgb(p.selection))
            });
        // The current tab's session row carries the accent frame; other selected rows keep the fill.
        let current = session_row
            && self.active_source().is_some_and(|(h, session)| {
                h.id == host.id && session == Some(row.session.as_str())
            });
        for guide in 0..depth {
            line = line.child(
                div()
                    .absolute()
                    .left(px(guide as f32 * 20. + 4.))
                    .top_0()
                    .bottom_0()
                    .w(px(1.))
                    .bg(rgb(p.line)),
            );
        }
        let expand_button = if row.children.is_empty() {
            None
        } else {
            Some(
                self.button(
                    format!("expand-{expand}"),
                    if self.expanded.contains(&expand) {
                        UiIcon::ChevronDown
                    } else {
                        UiIcon::ChevronRight
                    },
                    cx,
                    move |s, _, _| s.toggle_expanded(toggle.clone()),
                )
                .w(px(28.))
                .px_0(),
            )
        };
        line = line
            .child(self.tree_button(
                id,
                row.label.clone(),
                row.kind == hierarchy::Kind::Pane,
                preset.is_some(),
                cx,
                move |s, w, cx| {
                    let window = (!session_row).then(|| target.window.clone()).flatten();
                    let pane = (!session_row).then(|| target.pane.clone()).flatten();
                    let opened = match (open_tab, &preset, &c) {
                        // Focusing a rendered tab is local, even if the listing reconnects.
                        (Some(id), _, _) => s.activate_tab(id).then_some(id),
                        (_, Some(name), _) => {
                            s.open_preset(&open_host, name, cx);
                            None
                        }
                        (_, _, Some(c)) => {
                            s.select_session_tab(c, generation, &target.session, window, pane, cx)
                        }
                        (_, _, None) => s.route_session(
                            open_host.clone(),
                            &target.session,
                            window,
                            pane,
                            &listed,
                            cx,
                        ),
                    };
                    if opened.is_some() {
                        s.group_focus(s.workspace.active, w, cx);
                        s.reveal_selected_tab();
                    }
                },
            ))
            .children(progress)
            .when_some(expand_button, |d, button| d.child(button))
            .when_some(connection, |d, connection| {
                let mut controls = div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .items_end()
                    .justify_between()
                    .child(
                        self.button(menu_id, UiIcon::More, cx, move |s, _, _| {
                            s.toggle_menu(menu.clone())
                        })
                        .w(px(28.))
                        .px_0()
                        .when(menu_open, |d| {
                            d.rounded_sm()
                                .bg(rgb(p.selection))
                                .border_color(rgb(p.accent))
                        }),
                    );
                controls.style().align_self = Some(gpui::AlignSelf::Stretch);
                d.child(controls.children(row.window.as_ref().and_then(|window| {
                    self.agent_badge(connection.clone(), host, window, state, cx)
                })))
            });
        if current {
            line = line.child(self.current_mark(format!("session-current-{}", row.session)));
        }
        let mut body = div().flex().flex_col().child(line);
        if menu_open && let Some(connection) = connection {
            body = body.child(self.hierarchy_menu(row, depth, host, connection, state, cx));
        }
        if self.expanded.contains(&expand) {
            for child in &row.children {
                body = body.child(self.render_hierarchy_row(
                    child,
                    depth + 1,
                    host,
                    connection,
                    state,
                    cx,
                ));
            }
        }
        body
    }
    fn hierarchy_menu(
        &self,
        row: &hierarchy::Row,
        depth: usize,
        host: &HostProfile,
        connection: &Arc<Connection>,
        state: &dgl_core::connection::State,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let mut menu = self.sidebar_menu(depth as f32 * 20. + 4.);
        let name_button = |id: String,
                           label: &'static str,
                           title: &'static str,
                           operation: PromptOp,
                           cx: &mut Context<Self>| {
            let c = connection.clone();
            self.sidebar_menu_button(id, label, cx, move |s, _, cx| {
                s.menu = None;
                s.prompt_on(c.clone(), title, operation.clone(), cx);
            })
        };
        let delete = |id: String,
                      kind: &'static str,
                      name: &str,
                      operation: Operation,
                      cx: &mut Context<Self>| {
            let c = connection.clone();
            let title = format!("{} · {name}", tr!("common.delete_named", kind));
            let tooltip = title.clone();
            self.button_base(id, cx, move |s, _, _| {
                s.menu = None;
                s.dialog = Some(Dialog::Delete {
                    title: title.clone(),
                    operation: DeleteOp::Remote(c.clone(), operation.clone()),
                });
            })
            .rounded_sm()
            .text_color(rgb(p.muted))
            .native_tooltip(tooltip)
            .child(t("workspace.delete_ellipsis"))
        };
        if row.kind == hierarchy::Kind::Session {
            let id = &row.session;
            let mut controls = Self::sidebar_menu_actions()
                .child(name_button(
                    format!("new-window-{id}"),
                    t("workspace.create_window_ellipsis"),
                    t("workspace.create_window"),
                    PromptOp::Window(id.clone()),
                    cx,
                ))
                .child(name_button(
                    format!("rename-session-{id}"),
                    t("common.rename_ellipsis"),
                    t("workspace.rename_session"),
                    PromptOp::RenameSession(id.clone()),
                    cx,
                ));
            if let Some(session) = state.remote.sessions.iter().find(|s| &s.id == id) {
                let host_id = host.id.clone();
                let name = session.name.clone();
                if !dgl_core::vibe::manager_session(&name) {
                    let source = connection.clone();
                    let host = host_id.clone();
                    let target = session.clone();
                    let generation = state.generation.connection;
                    controls = controls.child(self.sidebar_menu_button(
                        format!("vibe-session-{id}"),
                        t("vibe.open_session"),
                        cx,
                        move |s, w, cx| {
                            s.menu = None;
                            s.open_vibe_session(&host, &source, generation, &target, w, cx);
                        },
                    ));
                }
                let exists = self
                    .local
                    .session_presets
                    .get(&host_id)
                    .is_some_and(|m| m.contains_key(&name));
                let c = connection.clone();
                let target = id.clone();
                let generation = state.generation.connection;
                controls = controls.child(self.sidebar_menu_button(
                    format!("preset-{id}"),
                    t(if exists {
                        "presets.remove"
                    } else {
                        "presets.register"
                    }),
                    cx,
                    move |s, _, cx| {
                        s.menu = None;
                        if exists {
                            s.remove_preset(&host_id, &name);
                        } else {
                            let state = c.state();
                            if state.generation.connection != generation {
                                return;
                            }
                            let lookup = c
                                .action(Action::PresetDirectory {
                                    session: target.clone(),
                                    generation,
                                })
                                .ok()
                                .map(|id| (state.handle, generation, id));
                            s.edit_preset(&host_id, None, &name, lookup, false, cx);
                        }
                    },
                ));
            }
            if host.id != local_host::ID {
                let pane = state
                    .pane
                    .clone()
                    .filter(|_| state.session.as_ref() == Some(id));
                let name = state
                    .remote
                    .sessions
                    .iter()
                    .find(|s| &s.id == id)
                    .map(|s| s.name.clone());
                controls = controls.child(
                    self.file_open_button(host.clone(), Some(id.clone()), pane, name, cx)
                        .col_span_full(),
                );
            }
            menu = menu.child(self.sidebar_menu_group(
                "common.session",
                Some(row.label.title.clone()),
                Some(delete(
                    format!("kill-session-{id}"),
                    t("common.session"),
                    &row.label.title,
                    Operation::KillSession { target: id.clone() },
                    cx,
                )),
                controls,
            ));
        }
        let Some(window) = &row.window else {
            return menu;
        };
        if row.kind != hierarchy::Kind::Pane {
            let name = state
                .remote
                .windows
                .iter()
                .find(|w| &w.id == window)
                .map(|w| hierarchy::window_label(&state.remote, w).title)
                .unwrap_or_else(|| t("hierarchy.unnamed_window").to_owned());
            let controls = Self::sidebar_menu_actions().child(
                name_button(
                    format!("rename-{window}"),
                    t("common.rename_ellipsis"),
                    t("workspace.rename_window"),
                    PromptOp::RenameWindow(window.clone()),
                    cx,
                )
                .col_span_full(),
            );
            let close = delete(
                format!("kill-{window}"),
                t("common.window"),
                &name,
                Operation::KillWindow {
                    target: window.clone(),
                },
                cx,
            );
            menu = menu.child(self.sidebar_menu_group(
                "common.window",
                Some(name),
                Some(close),
                controls,
            ));
        }
        if let Some(active) = state
            .remote
            .panes
            .iter()
            .find(|p| &p.window == window && p.active)
        {
            let mut controls = Self::sidebar_menu_actions();
            for (horizontal, icon, label, description) in [
                (
                    true,
                    UiIcon::SplitHorizontal,
                    t("workspace.split_left_right"),
                    t("workspace.split_pane_horizontally"),
                ),
                (
                    false,
                    UiIcon::SplitVertical,
                    t("workspace.split_top_bottom"),
                    t("workspace.split_pane_vertically"),
                ),
            ] {
                let c = connection.clone();
                let session = row.session.clone();
                let window = window.clone();
                let pane = active.id.clone();
                let generation = state.generation.connection;
                controls = controls.child(
                    self.button(
                        format!("split-{pane}-{horizontal}"),
                        (icon, label),
                        cx,
                        move |s, w, cx| {
                            s.menu = None;
                            if let Some(id) = s.select_session_tab(
                                &c,
                                generation,
                                &session,
                                Some(window.clone()),
                                Some(pane.clone()),
                                cx,
                            ) {
                                let operation = Operation::Split {
                                    target: pane.clone(),
                                    horizontal,
                                };
                                let tab = s.tabs.iter_mut().find(|t| t.id == id).unwrap();
                                let state = tab.connection.state();
                                if let Some(pending) = tab
                                    .pending_target
                                    .as_mut()
                                    .or_else(|| tab.selecting.as_mut().map(|(_, t)| t))
                                    .filter(|t| {
                                        t.session == session && t.pane.as_ref() == Some(&pane)
                                    })
                                {
                                    pending.operation = Some(operation);
                                } else if state.phase == Phase::Ready
                                    && !state.checking
                                    && state.session.as_ref() == Some(&session)
                                    && state.window.as_ref() == Some(&window)
                                    && state.pane.as_ref() == Some(&pane)
                                    && let Err(e) = tab
                                        .connection
                                        .session_action(&state, Action::Manage { operation })
                                {
                                    s.snackbar
                                        .show_snackbar(tr!("connection.request_failed", e));
                                }
                                s.group_focus(s.workspace.active, w, cx);
                            }
                        },
                    )
                    .justify_center()
                    .px_1()
                    .native_tooltip(description),
                );
            }
            let id = &active.id;
            controls = controls.child(
                name_button(
                    format!("rename-pane-{id}"),
                    t("workspace.rename_title_ellipsis"),
                    t("workspace.rename_pane"),
                    PromptOp::RenamePane(id.clone()),
                    cx,
                )
                .col_span_full(),
            );
            let name = hierarchy::pane_label(active).title;
            let close = delete(
                format!("kill-{id}"),
                t("common.pane"),
                &name,
                Operation::KillPane { target: id.clone() },
                cx,
            );
            menu = menu.child(self.sidebar_menu_group(
                "workspace.active_pane",
                Some(name),
                Some(close),
                controls,
            ));
        }
        menu
    }

    fn sidebar_menu(&self, indent: f32) -> Div {
        div()
            .ml(px(indent))
            .mr_1()
            .my_1()
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(self.palette.line))
            .bg(rgb(self.palette.line))
            .text_xs()
    }

    fn sidebar_menu_actions() -> Div {
        div().grid().grid_cols(2).gap_1()
    }

    pub(super) fn sidebar_menu_button(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let id = id.into();
        let label = div()
            .debug_selector(|| format!("{id}-label"))
            .min_w_0()
            .text_center()
            .child(label);
        self.outlined(self.button_base(id, cx, action))
            .px_1()
            .flex()
            .items_center()
            .justify_center()
            .child(label)
    }

    fn sidebar_menu_group(
        &self,
        heading_key: &'static str,
        target: Option<String>,
        header_action: Option<Stateful<Div>>,
        actions: Div,
    ) -> Div {
        let p = self.palette;
        div()
            .debug_selector(|| format!("sidebar-menu-{heading_key}"))
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .pb_2()
            .pt_1()
            .bg(rgb(p.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(heading_key)),
                    )
                    .when_some(target, |d, target| {
                        d.child(
                            div()
                                .id(heading_key)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(p.muted))
                                .native_tooltip(target.clone())
                                .child(target),
                        )
                    })
                    .children(header_action),
            )
            .child(actions)
    }
}

/// A connected tab without a tmux target asks for a session instead of showing a blank grid.
fn waits_for_session(phase: &Phase) -> bool {
    *phase == Phase::Selecting
}

#[cfg(test)]
mod tests {
    use super::waits_for_session;
    use dgl_core::connection::Phase::*;

    #[test]
    fn only_session_selection_shows_the_session_hint() {
        assert!(waits_for_session(&Selecting));
        for phase in [
            Closed,
            Connecting,
            TrustRequired,
            Authenticating,
            Restoring,
            Ready,
            Reconnecting,
            MissingSession,
            Failed,
            Shell,
        ] {
            assert!(!waits_for_session(&phase), "{phase:?}");
        }
    }
}
