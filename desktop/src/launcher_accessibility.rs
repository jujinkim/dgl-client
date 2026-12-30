//! GPUI 0.2 has no semantic controls. Publish launcher and Vibe buttons through AccessKit.
use super::*;
use accesskit::{HasPopup, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use accesskit_xplat::{Adapter, EventHandler, WindowEvent};
use dgl_core::agent::Agent;
use raw_window_handle::HasWindowHandle;
use std::{cell::RefCell, rc::Rc};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Control {
    Menu,
    Run(Agent),
    Bypass(Agent),
    Option(Agent, usize),
    Settings,
}

struct Events(mpsc::UnboundedSender<WindowEvent>);
impl EventHandler for Events {
    fn handle_accesskit_event(&self, event: WindowEvent) {
        let _ = self.0.send(event);
    }
}

#[derive(Default, Clone)]
pub(super) struct LauncherAccessibility(Option<Rc<RefCell<Bridge>>>);
struct Bridge {
    adapter: Option<Adapter>,
    active: bool,
    tree: Option<TreeUpdate>,
    // Keep node identities stable while toggling, and retire them when the menu closes.
    ids: HashMap<Control, NodeId>,
    workspace: HashMap<WorkspaceKey, NodeId>,
    actions: HashMap<NodeId, WorkspaceAction>,
    next_id: u64,
    nodes: Vec<(NodeId, Node)>,
    trigger: Option<Node>,
    /// The open tab menu. Only its items are offered while it is there.
    tab_menu: Option<Node>,
    /// The published tree shows the tab menu, so its actions are the menu's.
    in_tab_menu: bool,
    focus: NodeId,
}

const ROOT: NodeId = NodeId(0);
const MENU: NodeId = NodeId(1);
const TAB_MENU: NodeId = NodeId(2);

pub(super) type WorkspaceAction = Rc<dyn Fn(&mut Desktop, &mut Window, &mut Context<Desktop>)>;
// Keep the same focused node across refreshes, but never reuse it for a different
// conversation, control or label.
type WorkspaceKey = (String, SharedString, SharedString);
enum Target {
    Launcher(Control),
    Workspace(WorkspaceKey, WorkspaceAction, FocusHandle),
    /// Opens a menu and has no focus of its own.
    MenuButton(WorkspaceKey, WorkspaceAction),
    MenuItem(WorkspaceKey, WorkspaceAction, FocusHandle),
}

/// The visible part of `bounds`, in physical pixels.
fn set_bounds(node: &mut Node, bounds: Bounds<Pixels>, window: &Window) {
    let clipped = bounds.intersect(&window.content_mask().bounds);
    let scale = window.scale_factor() as f64;
    let coord = |n: Pixels| f32::from(n) as f64 * scale;
    if clipped.size.width > px(0.) && clipped.size.height > px(0.) {
        node.set_bounds(Rect::new(
            coord(clipped.left()),
            coord(clipped.top()),
            coord(clipped.right()),
            coord(clipped.bottom()),
        ));
    }
}

impl LauncherAccessibility {
    pub(super) fn install(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return Self::default();
        };
        let (tx, mut events) = mpsc::unbounded_channel();
        let adapter = Adapter::with_combined_handler(handle.as_raw(), Arc::new(Events(tx)));
        let access = Self::new(Some(adapter));
        cx.spawn_in(window, async move |view, cx| {
            while let Some(event) = events.recv().await {
                if view
                    .update_in(cx, |s, window, cx| {
                        let Some(bridge) = &s.launch_access.0 else {
                            return;
                        };
                        let mut bridge = bridge.borrow_mut();
                        match event {
                            WindowEvent::InitialTreeRequested => {
                                bridge.tree = None;
                                bridge.active = true;
                            }
                            WindowEvent::AccessibilityDeactivated => {
                                bridge.active = false;
                                bridge.tree = None;
                                bridge.workspace.clear();
                                bridge.actions.clear();
                                bridge.nodes.clear();
                            }
                            WindowEvent::ActionRequested(request) => {
                                drop(bridge);
                                s.accessibility_action(&request, window, cx);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        access
    }

    fn new(adapter: Option<Adapter>) -> Self {
        Self(Some(Rc::new(RefCell::new(Bridge {
            active: adapter.is_none(),
            adapter,
            tree: None,
            ids: HashMap::new(),
            workspace: HashMap::new(),
            actions: HashMap::new(),
            next_id: 3,
            nodes: Vec::new(),
            trigger: None,
            tab_menu: None,
            in_tab_menu: false,
            focus: ROOT,
        }))))
    }

    pub(super) fn control(
        &self,
        element: Stateful<Div>,
        key: Control,
        label: &str,
        description: &str,
        checked: Option<bool>,
        enabled: bool,
    ) -> Stateful<Div> {
        self.publish(
            element,
            Target::Launcher(key),
            label,
            description,
            checked,
            enabled,
        )
    }

    pub(super) fn active(&self) -> bool {
        self.0.as_ref().is_some_and(|b| b.borrow().active)
    }

    pub(super) fn workspace_button(
        &self,
        element: Stateful<Div>,
        key: WorkspaceKey,
        action: WorkspaceAction,
        focus: FocusHandle,
    ) -> Stateful<Div> {
        let label = key.2.clone();
        self.publish(
            element,
            Target::Workspace(key, action, focus),
            &label,
            "",
            None,
            true,
        )
    }

    /// A control that only a screen reader reaches: `element` marks its place.
    pub(super) fn menu_button(
        &self,
        element: Stateful<Div>,
        key: WorkspaceKey,
        action: WorkspaceAction,
    ) -> Stateful<Div> {
        let label = key.2.clone();
        let target = Target::MenuButton(key, action);
        self.publish(element, target, &label, "", None, true)
    }

    pub(super) fn menu_item(
        &self,
        element: Stateful<Div>,
        key: WorkspaceKey,
        action: WorkspaceAction,
        focus: FocusHandle,
    ) -> Stateful<Div> {
        let label = key.2.clone();
        let target = Target::MenuItem(key, action, focus);
        self.publish(element, target, &label, "", None, true)
    }

    /// The panel around the items of the tab menu.
    pub(super) fn menu(&self, element: Stateful<Div>, label: &str) -> Stateful<Div> {
        let Some(bridge) = self.0.clone().filter(|b| b.borrow().active) else {
            return element;
        };
        let mut node = Node::new(Role::Menu);
        node.set_label(label);
        element.child(
            canvas(
                move |bounds, window, _| {
                    set_bounds(&mut node, bounds, window);
                    bridge.borrow_mut().tab_menu = Some(node);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    fn publish(
        &self,
        element: Stateful<Div>,
        target: Target,
        label: &str,
        description: &str,
        checked: Option<bool>,
        enabled: bool,
    ) -> Stateful<Div> {
        let Some(bridge) = &self.0 else {
            return element;
        };
        if !bridge.borrow().active {
            return element;
        }
        let bridge = bridge.clone();
        let mut node = Node::new(match target {
            Target::MenuItem(..) => Role::MenuItem,
            _ if checked.is_some() => Role::CheckBox,
            _ => Role::Button,
        });
        if matches!(target, Target::MenuButton(..)) {
            node.set_has_popup(HasPopup::Menu);
        }
        node.set_label(label);
        if !description.is_empty() {
            node.set_description(description);
        }
        if let Some(checked) = checked {
            node.set_toggled(checked.into());
        }
        if enabled {
            node.add_action(accesskit::Action::Click);
        } else {
            node.set_disabled();
        }
        element.child(
            canvas(
                move |bounds, window, _| {
                    let mut bridge = bridge.borrow_mut();
                    if !bridge.active {
                        return;
                    }
                    set_bounds(&mut node, bounds, window);
                    let (target, focus) = match target {
                        Target::Launcher(key) => (Err(key), None),
                        Target::Workspace(key, action, focus)
                        | Target::MenuItem(key, action, focus) => (Ok((key, action)), Some(focus)),
                        Target::MenuButton(key, action) => (Ok((key, action)), None),
                    };
                    match target {
                        Err(Control::Menu) => bridge.trigger = Some(node),
                        Err(key) => {
                            let id = match bridge.ids.get(&key) {
                                Some(&id) => id,
                                None => {
                                    let id = NodeId(bridge.next_id);
                                    bridge.next_id += 1;
                                    bridge.ids.insert(key, id);
                                    id
                                }
                            };
                            bridge.nodes.push((id, node));
                        }
                        Ok((key, action)) => {
                            let id = match bridge.workspace.get(&key) {
                                Some(&id) => id,
                                None => {
                                    let id = NodeId(bridge.next_id);
                                    bridge.next_id += 1;
                                    bridge.workspace.insert(key, id);
                                    id
                                }
                            };
                            if focus.is_some_and(|focus| focus.is_focused(window)) {
                                bridge.focus = id;
                            }
                            if bridge.actions.insert(id, action).is_none() {
                                bridge.nodes.push((id, node));
                            }
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(super) fn begin_frame(&self) {
        if let Some(bridge) = &self.0 {
            let mut bridge = bridge.borrow_mut();
            bridge.actions.clear();
            bridge.nodes.clear();
            bridge.tab_menu = None;
        }
    }

    pub(super) fn finish(
        &self,
        root: Stateful<Div>,
        open: bool,
        available: bool,
        workspace: bool,
    ) -> Stateful<Div> {
        let Some(bridge) = &self.0 else { return root };
        if !bridge.borrow().active {
            return root;
        }
        let bridge = bridge.clone();
        root.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut bridge = bridge.borrow_mut();
                    if !bridge.active {
                        return;
                    }
                    let mut nodes = std::mem::take(&mut bridge.nodes);
                    if !open && !workspace {
                        nodes.clear();
                    }
                    if !open || workspace {
                        bridge.ids.clear();
                    }
                    if !workspace {
                        bridge.actions.clear();
                    }
                    let tab_menu = bridge.tab_menu.take();
                    bridge.in_tab_menu = tab_menu.is_some();
                    if tab_menu.is_some() {
                        nodes.retain(|(_, node)| node.role() == Role::MenuItem);
                        let kept: Vec<_> = nodes.iter().map(|(id, _)| *id).collect();
                        bridge.actions.retain(|id, _| kept.contains(id));
                    }
                    let Bridge {
                        workspace: ids,
                        actions,
                        ..
                    } = &mut *bridge;
                    ids.retain(|_, id| actions.contains_key(id));
                    if available
                        && !workspace
                        && let Some(mut trigger) = bridge.trigger.clone()
                    {
                        trigger.set_expanded(open);
                        nodes.insert(0, (MENU, trigger));
                    }
                    let mut root = Node::new(Role::Window);
                    root.set_label("DaGaLi");
                    let children: Vec<_> = nodes.iter().map(|(id, _)| *id).collect();
                    if !children.contains(&bridge.focus) {
                        bridge.focus = ROOT;
                    }
                    if let Some(mut menu) = tab_menu {
                        menu.set_children(children);
                        root.set_children(vec![TAB_MENU]);
                        nodes.push((TAB_MENU, menu));
                    } else {
                        root.set_children(children);
                    }
                    nodes.push((ROOT, root));
                    let tree = TreeUpdate {
                        tree_id: TreeId::ROOT,
                        tree: Some(TreeInfo::new(ROOT)),
                        nodes,
                        focus: bridge.focus,
                    };
                    if let Some(adapter) = &mut bridge.adapter {
                        let bounds = window.bounds();
                        let scale = window.scale_factor() as f64;
                        let physical = |p: Pixels| f32::from(p) as f64 * scale;
                        let origin = (physical(bounds.left()), physical(bounds.top()));
                        let rect = |s: Size<Pixels>| {
                            Rect::from_origin_size(origin, (physical(s.width), physical(s.height)))
                        };
                        adapter.set_window_bounds(rect(bounds.size), rect(window.viewport_size()));
                        adapter.set_focus(window.is_window_active());
                    }
                    if bridge.tree.as_ref() != Some(&tree) {
                        if let Some(adapter) = &mut bridge.adapter {
                            adapter.update_if_active(|| tree.clone());
                        }
                        bridge.tree = Some(tree);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

impl Desktop {
    fn accessibility_action(
        &mut self,
        request: &accesskit::ActionRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bridge) = self.launch_access.0.clone() else {
            return;
        };
        let mut bridge = bridge.borrow_mut();
        let in_tab_menu = matches!(self.dialog, Some(Dialog::TabMenu(_)));
        if request.action != accesskit::Action::Click
            || (self.dialog.is_some() && !in_tab_menu)
            // The request can come from the tree before the menu opened or closed.
            || bridge.in_tab_menu != in_tab_menu
        {
            return;
        }
        if self.showing_vibe() || in_tab_menu {
            let action = bridge.actions.get(&request.target_node).cloned();
            bridge.focus = request.target_node;
            drop(bridge);
            if let Some(action) = action {
                action(self, window, cx);
                cx.notify();
            }
            return;
        }
        let control = if request.target_node == MENU {
            Some(Control::Menu)
        } else {
            bridge
                .ids
                .iter()
                .find_map(|(key, &id)| (id == request.target_node).then_some(*key))
        };
        bridge.focus = request.target_node;
        drop(bridge);
        if let Some(control) = control {
            self.activate_launcher_control(control, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Agent, Control, HasPopup, LauncherAccessibility, Role};
    use gpui::{Modifiers, TestAppContext};

    #[gpui::test]
    fn vibe_buttons_publish_names_and_retire_actions_on_mode_change(cx: &mut TestAppContext) {
        let (view, cx) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        view.update(cx, |s, cx| {
            s.launch_access = access.clone();
            s.preview_vibe("home", cx);
        });
        crate::ui_tests::redraw(cx);
        let action = {
            let state = access.0.as_ref().unwrap().borrow();
            let tree = state.tree.as_ref().unwrap();
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(super::t("vibe.files")))
                .unwrap();
            assert_eq!(node.role(), Role::Button);
            assert!(node.bounds().is_some());
            assert!(tree.nodes.iter().any(|(_, n)| {
                n.label()
                    .is_some_and(|s| s.contains("Reconnect after sleep"))
            }));
            state.actions[id].clone()
        };
        cx.update(|w, cx| view.update(cx, |s, cx| action(s, w, cx)));
        crate::ui_tests::redraw(cx);
        assert!(cx.debug_bounds("v-entry-0").is_some());
        view.update(cx, |s, cx| s.preview_vibe("chat", cx));
        crate::ui_tests::redraw(cx);
        {
            let state = access.0.as_ref().unwrap().borrow();
            for key in ["v-approve-qa", "v-deny-qa"] {
                assert!(state.workspace.keys().any(|(_, id, spoken)| {
                    id == key && spoken.contains("cargo test --locked -p dgl-core")
                }));
            }
        }
        cx.update(|w, cx| view.update(cx, |s, cx| s.set_vibe(false, w, cx)));
        crate::ui_tests::redraw(cx);
        let state = access.0.as_ref().unwrap().borrow();
        assert!(state.workspace.is_empty() && state.actions.is_empty());
    }

    #[gpui::test]
    fn vibe_setup_exposes_only_the_active_popup_and_names_each_cli(cx: &mut TestAppContext) {
        let (view, ui) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        view.update(ui, |s, cx| {
            s.launch_access = access.clone();
            s.preview_vibe("settings", cx);
        });
        crate::ui_tests::redraw(ui);
        let exposed = |id: &str, label: &str| {
            access
                .0
                .as_ref()
                .unwrap()
                .borrow()
                .workspace
                .keys()
                .any(|(_, key, spoken)| key == id && spoken.contains(label))
        };
        assert!(exposed("v-probe-Codex", "Codex"));
        assert!(exposed("v-probe-Codex", super::t("vibe.turn_ready")));
        assert!(exposed("v-probe-Claude", super::t("vibe.ready")));
        assert!(!exposed("v-nav-Home", ""));
        let rename = ui.debug_bounds("v-project-name").unwrap().center();
        ui.simulate_click(rename, Modifiers::default());
        crate::ui_tests::redraw(ui);
        assert!(exposed("v-no", "") && !exposed("v-probe-Codex", ""));
        ui.simulate_keystrokes("escape");
        crate::ui_tests::redraw(ui);
        assert!(exposed("v-probe-Codex", "Codex") && !exposed("v-no", ""));
        ui.simulate_keystrokes("escape");
        crate::ui_tests::redraw(ui);
        assert!(exposed("v-nav-Home", "") && !exposed("v-probe-Codex", ""));
    }

    #[gpui::test]
    fn vibe_project_rows_speak_their_state_time_draft_and_menu(cx: &mut TestAppContext) {
        let (view, ui) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        ui.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1200.)));
        view.update(ui, |s, cx| {
            s.launch_access = access.clone();
            s.preview_vibe("drafts", cx);
        });
        crate::ui_tests::redraw(ui);
        let spoken = |id: &str| {
            let state = access.0.as_ref().unwrap().borrow();
            state
                .workspace
                .keys()
                .find(|(_, key, _)| key == id)
                .map(|(_, _, spoken)| spoken.to_string())
        };
        let time = super::t("vibe.last_completed").split("{0}");
        let time = time.max_by_key(|part| part.len()).unwrap().to_owned();
        // The shape in front of the name is spoken, and so is the time in full.
        let row = spoken("v-setup-c-1").unwrap();
        assert!(row.contains("Improve login errors") && row.contains(super::t("vibe.done")));
        assert!(row.contains(&time));
        assert!(!spoken("v-setup-c-2").unwrap().contains(&time));
        let draft = super::t("vibe.draft");
        assert!(
            spoken("v-setup-project-Mac Studio-0")
                .unwrap()
                .contains(draft)
        );
        assert!(
            !spoken("v-setup-project-Mac Studio-1")
                .unwrap()
                .contains(draft)
        );
        let menu = spoken("v-setup-actions-Mac Studio-0").unwrap();
        assert!(menu.contains("DGL") && menu.contains(super::t("vibe.project_actions")));
        view.update(ui, |s, cx| s.preview_vibe("archived", cx));
        crate::ui_tests::redraw(ui);
        let row = spoken("v-archived-a1").unwrap();
        assert!(row.contains(super::t("vibe.archived")) && row.contains(&time));
        assert!(!spoken("v-archived-a2").unwrap().contains(&time));
        // What lies behind the dialog is not offered.
        assert!(spoken("v-c-1").is_none() && spoken("v-send").is_none());
    }

    #[gpui::test]
    fn vibe_confirmation_exposes_only_its_actions_and_follows_keyboard_focus(
        cx: &mut TestAppContext,
    ) {
        let (view, ui) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        view.update(ui, |s, cx| {
            s.launch_access = access.clone();
            s.preview_vibe("edit", cx);
        });
        crate::ui_tests::redraw(ui);
        let center = ui.debug_bounds("v-doc-cancel").unwrap().center();
        ui.simulate_click(center, Modifiers::default());
        let focused = || {
            let state = access.0.as_ref().unwrap().borrow();
            let tree = state.tree.as_ref().unwrap();
            assert_eq!(state.actions.len(), 2);
            assert_eq!(tree.nodes.len(), 3); // Window and two buttons.
            let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
            assert_eq!(node.role(), Role::Button);
            assert!(node.bounds().is_some());
            node.label().unwrap().to_owned()
        };
        crate::ui_tests::redraw(ui);
        assert_eq!(focused(), super::t("vibe.cancel"));
        ui.simulate_keystrokes("tab");
        crate::ui_tests::redraw(ui);
        assert!(focused().contains(super::t("editor.discard_note")));
        ui.simulate_keystrokes("escape");
        crate::ui_tests::redraw(ui);
        let state = access.0.as_ref().unwrap().borrow();
        assert!(state.actions.len() > 2);
        assert!(!state.workspace.keys().any(|(_, key, _)| key == "v-yes"));
    }

    #[gpui::test]
    fn vibe_tab_menus_open_and_act_through_the_tree(cx: &mut TestAppContext) {
        let (view, ui) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        ui.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        view.update(ui, |s, cx| {
            s.launch_access = access.clone();
            s.preview_vibe("chat", cx);
        });
        crate::ui_tests::redraw(ui);
        let state = || access.0.as_ref().unwrap().borrow();
        let find = |id: &str| {
            let state = state();
            let mut keys = state.workspace.iter();
            keys.find(|((_, key, _), _)| key == id).map(|(_, id)| *id)
        };
        let node = |id| {
            let state = state();
            let mut nodes = state.tree.as_ref().unwrap().nodes.iter();
            nodes.find(|(n, _)| *n == id).unwrap().1.clone()
        };
        // The only tab of the only group has nowhere to move, and so no menu.
        assert!(find("v-tab-1").is_some() && find("v-tab-menu-1").is_none());
        for id in ["v-split-1-Horizontal", "v-new"] {
            let center = ui.debug_bounds(id).unwrap().center();
            ui.simulate_click(center, Modifiers::default());
            crate::ui_tests::redraw(ui);
        }
        let button = node(find("v-tab-menu-1").unwrap());
        assert_eq!(button.role(), Role::Button);
        assert_eq!(button.has_popup(), Some(HasPopup::Menu));
        assert!(button.supports_action(accesskit::Action::Click) && button.bounds().is_some());
        let label = button.label().unwrap().to_owned();
        assert!(label.contains("Reconnect after sleep"));

        let press = |ui: &mut gpui::VisualTestContext, id: &str| {
            let request = accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: find(id).unwrap(),
                data: None,
            };
            ui.update(|w, cx| view.update(cx, |s, cx| s.accessibility_action(&request, w, cx)));
            crate::ui_tests::redraw(ui);
        };
        press(ui, "v-tab-menu-1");
        {
            let state = state();
            let tree = state.tree.as_ref().unwrap();
            // The window, the menu and its one item. The page behind is not offered.
            assert_eq!(tree.nodes.len(), 3);
            assert_eq!(state.actions.len(), 1);
            assert_eq!(
                tree.focus,
                state.workspace.values().copied().next().unwrap()
            );
        }
        let menu = node(super::TAB_MENU);
        assert_eq!((menu.role(), menu.label()), (Role::Menu, Some(&*label)));
        let item = find("v-move-2").unwrap();
        assert_eq!(menu.children(), [item]);
        assert_eq!(node(super::ROOT).children(), [super::TAB_MENU]);
        let item = node(item);
        assert_eq!(item.role(), Role::MenuItem);
        assert!(item.label().is_some() && item.bounds().is_some());

        // Cancelling offers the page again, and a choice moves the tab.
        ui.simulate_keystrokes("escape");
        crate::ui_tests::redraw(ui);
        assert!(find("v-move-2").is_none() && find("v-send").is_some());
        press(ui, "v-tab-menu-1");
        press(ui, "v-move-2");
        view.read_with(ui, |s, _| assert!(s.dialog.is_none()));
        assert!(find("v-move-2").is_none() && find("v-tab-menu-1").is_some());
        // Both tabs now sit in the second group, so the first offers to move back.
        press(ui, "v-tab-menu-1");
        assert!(find("v-move-1").is_some() && find("v-move-2").is_none());
        // Another dialog in its place takes no action from the menu.
        let stale = find("v-move-1").unwrap();
        view.update(ui, |s, _| s.dialog = Some(super::Dialog::Settings));
        ui.update(|w, cx| {
            let request = accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: stale,
                data: None,
            };
            view.update(cx, |s, cx| s.accessibility_action(&request, w, cx));
        });
        crate::ui_tests::redraw(ui);
        assert!(view.read_with(ui, |s, _| matches!(s.dialog, Some(super::Dialog::Settings))));
        assert!(state().actions.is_empty());
    }

    #[gpui::test]
    fn launcher_tree_exposes_full_option_label_description_and_checked_state(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = crate::ui_tests::setup(cx);
        let access = LauncherAccessibility::new(None);
        let full = "Option with a name longer than the menu label";
        view.update(cx, |s, cx| {
            s.launch_access = access.clone();
            s.update_agent_launch(Agent::Claude, |config| {
                let opt = &mut config.options[0];
                opt.name = full.into();
                opt.description = "Detailed screen reader description".into();
            });
            cx.notify();
        });
        crate::ui_tests::redraw(cx);
        let center = cx.debug_bounds("cli-launcher").unwrap().center();
        cx.simulate_click(center, Modifiers::default());
        crate::ui_tests::redraw(cx);
        let check = |checked| {
            let state = access.0.as_ref().unwrap().borrow();
            let id = state.ids[&Control::Option(Agent::Claude, 0)];
            let node = &state
                .tree
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1;
            assert_eq!(node.role(), Role::CheckBox);
            assert_eq!(node.label(), Some(full));
            assert_eq!(
                node.description(),
                Some("Detailed screen reader description")
            );
            assert_eq!(
                node.toggled(),
                Some(if checked {
                    accesskit::Toggled::True
                } else {
                    accesskit::Toggled::False
                })
            );
            assert!(node.bounds().is_some());
        };
        check(false);
        let bypass = || {
            let state = access.0.as_ref().unwrap().borrow();
            let id = state.ids[&Control::Bypass(Agent::Claude)];
            let node = &state
                .tree
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(key, _)| *key == id)
                .unwrap()
                .1;
            assert_eq!(node.role(), Role::CheckBox);
            assert_eq!(node.label(), Some("Bypass"));
            assert!(node.description().unwrap().contains("Claude Code"));
            node.toggled().unwrap()
        };
        assert_eq!(bypass(), accesskit::Toggled::False);
        let center = cx
            .debug_bounds("launch-Claude Code-bypass")
            .unwrap()
            .center();
        cx.simulate_click(center, Modifiers::default());
        crate::ui_tests::redraw(cx);
        assert_eq!(bypass(), accesskit::Toggled::True);
        check(false);
        let center = cx
            .debug_bounds("launch-Claude Code-option-0")
            .unwrap()
            .center();
        cx.simulate_click(center, Modifiers::default());
        crate::ui_tests::redraw(cx);
        check(true);
        cx.simulate_keystrokes("escape");
        crate::ui_tests::redraw(cx);
        assert!(access.0.as_ref().unwrap().borrow().ids.is_empty());
    }
}
