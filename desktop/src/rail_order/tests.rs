use super::{FILE, RailGroup::*, RailIcon::*, RailOrder};
use crate::Desktop;
use crate::ui_tests::{redraw, setup};
use gpui::{
    AppContext, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};

#[test]
fn defaults_and_stable_ids_survive_a_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    let mut order = RailOrder::load(&path);
    assert_eq!(order.icons(Manual), [Explorer, Sftp]);
    assert_eq!(
        order.icons(VibeLeft),
        [Files, Projects, Changes, Home, ManageProjects]
    );
    assert_eq!(order.icons(VibeRight), [Chat, Tasks, Usage, Settings]);
    assert!(!order.drop_at(Manual, Explorer, 1));
    assert!(!order.drop_at(VibeLeft, Tasks, 0));
    assert!(order.drop_at(Manual, Explorer, 2));
    assert!(order.drop_at(VibeLeft, Home, 1));
    assert!(order.drop_at(VibeRight, Chat, 3));
    order.save(&path).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "manual": ["sftp", "explorer"],
            "vibeLeft": ["files", "home", "projects", "changes", "manage-projects"],
            "vibeRight": ["tasks", "usage", "chat", "settings"],
        })
    );
    assert_eq!(RailOrder::load(&path), order);
}

#[test]
fn unknown_duplicate_and_missing_icons_do_not_discard_the_users_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    for invalid in ["broken", "{}", "[]"] {
        std::fs::write(&path, invalid).unwrap();
        assert_eq!(RailOrder::load(&path), RailOrder::default());
    }
    std::fs::write(
        &path,
        r#"{
        "manual": false,
        "vibeLeft": ["home", "removed", "files", "tasks", "home", 42, "projects"],
        "vibeRight": ["settings", "usage", "tasks"]
    }"#,
    )
    .unwrap();
    let order = RailOrder::load(&path);
    assert_eq!(order.icons(Manual), [Explorer, Sftp]);
    assert_eq!(
        order.icons(VibeLeft),
        [Home, ManageProjects, Files, Projects, Changes]
    );
    assert_eq!(order.icons(VibeRight), [Chat, Settings, Usage, Tasks]);
}

#[test]
fn every_icon_can_move_to_each_position_and_restore_by_id() {
    for group in super::RailGroup::ALL {
        let icons = group.default_icons();
        for (from, &icon) in icons.iter().enumerate() {
            for to in 0..icons.len() {
                let mut order = RailOrder::default();
                // Drop above an earlier button or below a later one.
                let slot = if to > from { to + 1 } else { to };
                assert_eq!(order.drop_at(group, icon, slot), from != to);
                let mut expected = icons.to_vec();
                expected.remove(from);
                expected.insert(to, icon);
                assert_eq!(order.icons(group), expected);
                let saved = order.icons(group).iter().map(|icon| icon.id());
                assert_eq!(group.restore(saved), expected);
            }
        }
    }
}

fn drag_to(ui: &mut VisualTestContext, id: &'static str, to: Point<Pixels>) {
    let from = ui.debug_bounds(id).unwrap().center();
    ui.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(
        from + point(px(6.), px(0.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ui.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    redraw(ui);
}

fn release(ui: &mut VisualTestContext, to: Point<Pixels>) {
    ui.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    redraw(ui);
}

#[gpui::test]
fn first_move_shows_the_drop_and_keeps_the_host_menu(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    redraw(ui);
    let menu = ui.debug_bounds("host-menu-:local").unwrap().center();
    ui.simulate_click(menu, Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("agent-setup-:local").is_some());

    let from = ui.debug_bounds("nav-sftp").unwrap().center();
    let first = ui.debug_bounds("nav-explorer").unwrap();
    // A single motion can cross the drag threshold and reach the target.
    ui.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(first.center(), MouseButton::Left, Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("rail-drop-indicator").unwrap().bottom() <= first.top());
    assert_eq!(
        ui.debug_bounds("rail-drag-preview").unwrap().center(),
        first.center()
    );
    view.read_with(ui, |s, _| assert!(!s.path.with_file_name(FILE).exists()));
    release(ui, first.center());
    assert_eq!(ui.debug_bounds("nav-sftp").unwrap(), first);
    view.read_with(ui, |s, _| {
        assert_eq!(s.menu.as_deref(), Some("host-menu-:local"))
    });
    ui.simulate_click(menu, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.menu.is_none()));
}

#[gpui::test]
fn only_left_release_can_commit_a_drag(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    redraw(ui);
    let to = ui.debug_bounds("nav-sftp").unwrap().center();
    drag_to(ui, "nav-explorer", to);
    assert!(ui.debug_bounds("rail-drop-indicator").is_some());
    ui.simulate_mouse_down(to, MouseButton::Right, Modifiers::default());
    ui.simulate_mouse_up(to, MouseButton::Right, Modifiers::default());
    redraw(ui);
    release(ui, to);
    view.read_with(ui, |s, _| {
        assert!(!s.chrome.explorer_hidden);
        assert_eq!(s.rail_order, RailOrder::default());
        assert!(!s.path.with_file_name(FILE).exists());
    });
}

#[gpui::test]
fn manual_drag_previews_commits_and_keeps_the_click_action(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    redraw(ui);
    let (path, runtime) = view.update(ui, |s, _| {
        assert!(s.save());
        (s.path.clone(), s.runtime.clone())
    });
    let settings = std::fs::read(&path).unwrap();
    let first = ui.debug_bounds("nav-explorer").unwrap();
    let last = ui.debug_bounds("nav-sftp").unwrap();
    drag_to(ui, "nav-explorer", last.center());
    assert!(ui.debug_bounds("rail-drop-indicator").unwrap().top() >= last.bottom());
    view.read_with(ui, |s, _| {
        assert_eq!(s.rail_order, RailOrder::default());
        assert!(!s.path.with_file_name(FILE).exists());
    });
    release(ui, last.center());
    assert_eq!(ui.debug_bounds("nav-explorer").unwrap(), last);
    assert_eq!(ui.debug_bounds("nav-sftp").unwrap(), first);
    view.read_with(ui, |s, _| {
        assert!(!s.chrome.explorer_hidden);
        assert_eq!(RailOrder::load(&s.path.with_file_name(FILE)), s.rail_order);
    });
    assert_eq!(std::fs::read(&path).unwrap(), settings);
    let stored = dgl_core::model::LocalState::read(&path);
    let restored = ui.update(|_, cx| cx.new(|cx| Desktop::new(runtime, path, stored, cx)));
    restored.read_with(ui, |s, _| {
        assert_eq!(s.rail_order.icons(Manual), [Sftp, Explorer])
    });
    ui.simulate_click(last.center(), Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.chrome.explorer_hidden));
}

#[gpui::test]
fn vibe_rails_move_across_the_spacer_but_not_between_sides(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let left = ui.debug_bounds("v-nav-Files").unwrap();
    let right = ui.debug_bounds("v-nav-Chat").unwrap();
    drag_to(ui, "v-nav-Settings", left.center());
    assert!(ui.debug_bounds("rail-drop-indicator").is_none());
    release(ui, left.center());
    view.read_with(ui, |s, _| assert_eq!(s.rail_order, RailOrder::default()));
    for (id, target) in [("v-nav-Home", left), ("v-nav-Settings", right)] {
        drag_to(ui, id, target.center());
        assert!(ui.debug_bounds("rail-drop-indicator").unwrap().bottom() <= target.top());
        release(ui, target.center());
        assert_eq!(ui.debug_bounds(id).unwrap(), target);
    }
    view.read_with(ui, |s, _| {
        assert_eq!(s.rail_order.icons(Manual), [Explorer, Sftp]);
        assert_eq!(RailOrder::load(&s.path.with_file_name(FILE)), s.rail_order);
    });
    assert!(ui.debug_bounds("v-setup-panel").is_none());
    ui.simulate_click(right.center(), Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("v-setup-panel").is_some());
}

#[gpui::test]
fn moving_the_active_vibe_tool_keeps_its_panel_and_toggle(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1280.), px(760.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let page = |ui: &mut VisualTestContext| ui.debug_bounds("v-page-1").unwrap();
    let full = page(ui);
    let usage = ui.debug_bounds("v-nav-Usage").unwrap();
    let settings = ui.debug_bounds("v-nav-Settings").unwrap();
    ui.simulate_click(usage.center(), Modifiers::default());
    redraw(ui);
    let with_panel = page(ui);
    assert!(with_panel.right() < full.right());
    drag_to(ui, "v-nav-Usage", settings.center());
    assert!(ui.debug_bounds("rail-drop-indicator").unwrap().top() >= settings.bottom());
    release(ui, settings.center());
    assert_eq!(page(ui), with_panel);
    assert_eq!(ui.debug_bounds("v-nav-Usage").unwrap(), settings);
    ui.simulate_click(settings.center(), Modifiers::default());
    redraw(ui);
    assert_eq!(page(ui), full);
}

#[gpui::test]
fn escape_outside_drop_and_right_drag_leave_no_order_file(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let focus = view.read_with(ui, |s, _| s.focus.clone());
    ui.update(|w, _| w.focus(&focus));
    redraw(ui);
    let from = ui.debug_bounds("nav-sftp").unwrap().center();
    let to = ui.debug_bounds("nav-explorer").unwrap().center();
    drag_to(ui, "nav-sftp", to);
    assert!(ui.debug_bounds("rail-drop-indicator").is_some());
    ui.simulate_keystrokes("escape");
    release(ui, to);
    let outside = to + point(px(300.), px(0.));
    drag_to(ui, "nav-sftp", outside);
    release(ui, outside);
    ui.simulate_mouse_down(from, MouseButton::Right, Modifiers::default());
    ui.simulate_mouse_move(to, MouseButton::Right, Modifiers::default());
    ui.simulate_mouse_up(to, MouseButton::Right, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.pointer.rail_drag.is_none());
        assert_eq!(s.rail_order, RailOrder::default());
        assert!(!s.path.with_file_name(FILE).exists());
    });
}
