use super::{Axis, Credential, Dialog, GroupId, TabId};
use crate::Desktop;
use crate::ui_tests::{ordered_host, redraw, setup};
use gpui::{
    Entity, FocusHandle, Focusable, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    point, px, size,
};

pub(crate) fn press(ui: &mut VisualTestContext, id: &'static str, button: MouseButton) {
    let at = ui
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    ui.simulate_mouse_down(at, button, Modifiers::default());
    ui.simulate_mouse_up(at, button, Modifiers::default());
    redraw(ui);
}

/// Activates the focused button, which GPUI does on the key's release.
pub(crate) fn enter(ui: &mut VisualTestContext) {
    ui.simulate_keystrokes("enter");
    ui.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    redraw(ui);
}

/// Opens `count` terminal tabs, numbered from 1; the last one is selected.
fn open(view: &Entity<Desktop>, ui: &mut VisualTestContext, count: usize) {
    ui.simulate_resize(size(px(1200.), px(800.)));
    ui.update(|w, _| w.activate_window());
    view.update(ui, |s, cx| {
        for i in 1..=count {
            let host = ordered_host(&format!("host-{i}"), None);
            s.create_tab(host, Credential::default(), None, cx);
        }
        cx.notify();
    });
    redraw(ui);
}

fn target(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> Option<TabId> {
    view.read_with(ui, |s, _| match &s.dialog {
        Some(Dialog::TabMenu(menu)) => Some(menu.tab),
        None => None,
        Some(_) => panic!("another dialog is open"),
    })
}

/// The group's tabs, the selected one, and whether that one's terminal has focus.
fn state(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> (Vec<TabId>, Option<TabId>, bool) {
    ui.update(|w, cx| {
        let s = view.read(cx);
        let focused = s
            .active_tab()
            .is_some_and(|tab| tab.terminal.focus_handle(cx).is_focused(w));
        let group = &s.workspace.groups[&s.workspace.active];
        (group.tabs.clone(), group.selected, focused)
    })
}

#[gpui::test]
fn right_click_opens_the_menu_of_a_background_tab_without_selecting_it(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    open(&view, ui, 1);
    // Alone in the only group, a tab has nowhere to move and no menu.
    press(ui, "tab-1", MouseButton::Right);
    assert_eq!(target(&view, ui), None);

    open(&view, ui, 2);
    press(ui, "tab-3", MouseButton::Left);
    assert_eq!(state(&view, ui), (vec![1, 2, 3], Some(3), true));
    // The former menu button is gone, and the close button takes its place.
    assert!(ui.debug_bounds("tab-menu-1").is_none());
    let (item, tab, close) = (
        ui.debug_bounds("tab-item-1").unwrap(),
        ui.debug_bounds("tab-1").unwrap(),
        ui.debug_bounds("close-1").unwrap(),
    );
    assert!(close.left() - tab.right() < px(1.) && item.contains(&close.center()));

    for area in ["tab-1", "close-1"] {
        press(ui, area, MouseButton::Right);
        assert_eq!(target(&view, ui), Some(1));
        view.read_with(ui, |s, _| {
            assert_eq!(s.workspace.selected(), Some(3));
            assert!(s.modal.built("reorder-1--1") && s.modal.built("reorder-1-1"));
        });
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert_eq!(target(&view, ui), None);
        assert_eq!(state(&view, ui), (vec![1, 2, 3], Some(3), true));
    }
    // Moving left from the first place changes nothing, as before.
    press(ui, "tab-1", MouseButton::Right);
    press(ui, "reorder-1--1", MouseButton::Left);
    assert_eq!(target(&view, ui), None);
    assert_eq!(state(&view, ui), (vec![1, 2, 3], Some(3), true));
    press(ui, "tab-1", MouseButton::Right);
    ui.simulate_keystrokes("down");
    enter(ui);
    assert_eq!(state(&view, ui), (vec![2, 1, 3], Some(1), true));
    press(ui, "tab-3", MouseButton::Right);
    press(ui, "reorder-3--1", MouseButton::Left);
    assert_eq!(state(&view, ui), (vec![2, 3, 1], Some(3), true));

    // A press outside closes the menu without reaching the tab below it.
    press(ui, "tab-1", MouseButton::Right);
    ui.simulate_click(point(px(600.), px(600.)), Modifiers::default());
    redraw(ui);
    assert_eq!(target(&view, ui), None);
    assert_eq!(state(&view, ui), (vec![2, 3, 1], Some(3), true));
    press(ui, "tab-2", MouseButton::Left);
    assert_eq!(state(&view, ui), (vec![2, 3, 1], Some(2), true));
}

#[gpui::test]
fn the_menu_moves_its_own_tab_between_groups_and_closes_with_it(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    open(&view, ui, 2);
    let split = |s: &mut Desktop, axis| assert!(s.workspace.split(1, axis, 1200., 800.));
    view.update(ui, |s, cx| {
        split(s, Axis::Horizontal);
        split(s, Axis::Vertical);
        cx.notify();
    });
    redraw(ui);
    press(ui, "tab-1", MouseButton::Right);
    view.read_with(ui, |s, _| {
        assert_eq!(s.workspace.groups[&1].selected, Some(2));
        for id in ["reorder-1--1", "reorder-1-1", "move-1-2", "move-1-3"] {
            assert!(s.modal.built(id), "{id}");
        }
        assert!(!s.modal.built("move-1-1"));
    });
    press(ui, "move-1-2", MouseButton::Left);
    view.read_with(ui, |s, _| {
        assert_eq!(s.workspace.groups[&1].tabs, vec![2]);
        assert_eq!(s.workspace.groups[&2].tabs, vec![1]);
        assert_eq!(s.workspace.active, 2);
    });
    assert_eq!(state(&view, ui), (vec![1], Some(1), true));

    // One tab per group can still move to another group.
    press(ui, "tab-2", MouseButton::Right);
    assert_eq!(target(&view, ui), Some(2));
    view.update(ui, |s, cx| {
        s.close_tab(2);
        cx.notify();
    });
    redraw(ui);
    assert_eq!(target(&view, ui), None);
    press(ui, "tab-1", MouseButton::Right);
    assert_eq!(target(&view, ui), Some(1));
    ui.simulate_resize(size(px(1100.), px(800.)));
    redraw(ui);
    assert_eq!(target(&view, ui), None);
}

#[gpui::test]
fn middle_click_closes_like_the_close_button(cx: &mut TestAppContext) {
    // A background tab, then the selected one.
    for (tab, close) in [("tab-1", "close-1"), ("tab-3", "close-3")] {
        let mut results = vec![];
        for (id, button) in [(close, MouseButton::Left), (tab, MouseButton::Middle)] {
            let (view, ui) = setup(cx);
            open(&view, ui, 3);
            press(ui, id, button);
            assert!(view.read_with(ui, |s, _| s.dialog.is_none() && s.tabs.len() == 2));
            results.push(state(&view, ui));
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0].0.len(), 2);
    }
}

#[gpui::test]
fn only_a_whole_middle_click_on_one_tab_closes_it(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    open(&view, ui, 3);
    let plain = Modifiers::default();
    let first = ui.debug_bounds("tab-1").unwrap().center();
    let second = ui.debug_bounds("tab-2").unwrap().center();
    let away = point(px(600.), px(600.));
    for (down, up) in [(first, second), (first, away), (away, first)] {
        ui.simulate_mouse_down(down, MouseButton::Middle, plain);
        ui.simulate_mouse_move(up, MouseButton::Middle, plain);
        ui.simulate_mouse_up(up, MouseButton::Middle, plain);
        redraw(ui);
        assert_eq!(state(&view, ui).0, vec![1, 2, 3]);
    }
    // Neither button drags, and a middle click during a drag does not close.
    for button in [MouseButton::Middle, MouseButton::Right] {
        ui.simulate_mouse_down(first, button, plain);
        ui.simulate_mouse_move(second, button, plain);
        assert!(!ui.update(|_, cx| cx.has_active_drag()));
        ui.simulate_mouse_up(second, button, plain);
        ui.simulate_keystrokes("escape");
        redraw(ui);
    }
    ui.simulate_mouse_down(first, MouseButton::Left, plain);
    ui.simulate_mouse_move(point(first.x + px(20.), first.y), MouseButton::Left, plain);
    redraw(ui);
    assert!(ui.update(|_, cx| cx.has_active_drag()));
    ui.simulate_mouse_down(first, MouseButton::Middle, plain);
    ui.simulate_mouse_up(first, MouseButton::Middle, plain);
    redraw(ui);
    assert_eq!(view.read_with(ui, |s, _| s.tabs.len()), 3);
}

/// Splits group 1 and moves tab 2 to the new group 2. Tab 1 and its terminal stay active.
fn split_terminals(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> [FocusHandle; 2] {
    open(view, ui, 2);
    let focus = view.update(ui, |s, cx| {
        assert!(s.workspace.split(1, Axis::Horizontal, 1200., 800.));
        s.workspace.move_tab(2, 2, None);
        cx.notify();
        [0, 1].map(|i| s.tabs[i].terminal.focus_handle(cx))
    });
    redraw(ui);
    press(ui, "tab-1", MouseButton::Left);
    assert!(ui.update(|w, _| focus[0].is_focused(w)));
    focus
}

/// What each terminal was sent since the last call.
fn sent(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> Vec<Vec<Vec<u8>>> {
    view.update(ui, |s, cx| {
        let take = |tab: &crate::Tab, cx: &mut gpui::Context<Desktop>| {
            tab.terminal.update(cx, |t, cx| {
                let sent = t.captured_inputs(cx);
                t.clear_captured_inputs(cx);
                sent
            })
        };
        s.tabs.iter().map(|tab| take(tab, cx)).collect()
    })
}

fn active(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> (GroupId, Option<TabId>) {
    view.read_with(ui, |s, _| (s.workspace.active, s.workspace.selected()))
}

#[gpui::test]
fn cancelling_the_menu_of_another_group_keeps_typing_where_it_was(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let focus = split_terminals(&view, ui);
    sent(&view, ui);
    for area in ["tab-2", "close-2"] {
        for outside in [false, true] {
            press(ui, area, MouseButton::Right);
            assert_eq!(target(&view, ui), Some(2));
            assert_eq!(active(&view, ui), (1, Some(1)));
            if outside {
                // Over the other group's terminal.
                let away = ui.debug_bounds("terminal-area-2").unwrap().center();
                ui.simulate_click(away, Modifiers::default());
            } else {
                ui.simulate_keystrokes("escape");
            }
            redraw(ui);
            assert_eq!(target(&view, ui), None);
            assert_eq!(active(&view, ui), (1, Some(1)));
            assert!(ui.update(|w, _| focus[0].is_focused(w)));
            ui.simulate_keystrokes("enter");
            let sent = sent(&view, ui);
            assert_eq!((sent[0].len(), sent[1].len()), (1, 0), "{sent:?}");
        }
    }
    // A press below the tabs still goes to that group.
    press(ui, "terminal-area-2", MouseButton::Right);
    assert_eq!(active(&view, ui), (2, Some(2)));
}

#[gpui::test]
fn a_tab_that_closes_behind_the_menu_hands_the_focus_to_the_active_one(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let focus = split_terminals(&view, ui);
    view.update(ui, |s, cx| {
        let id = s.create_tab(ordered_host("third", None), Credential::default(), None, cx);
        assert_eq!((id, s.workspace.active), (3, 1));
        s.workspace.select(1, 1);
        cx.notify();
    });
    redraw(ui);
    ui.update(|w, _| w.focus(&focus[0]));
    press(ui, "tab-2", MouseButton::Right);
    view.update(ui, |s, _| s.close_tab(1));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert_eq!(state(&view, ui), (vec![3], Some(3), true));
}

#[gpui::test]
fn middle_click_in_another_group_closes_without_going_there(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let focus = split_terminals(&view, ui);
    view.update(ui, |s, _| {
        s.workspace.active = 2;
    });
    view.update(ui, |s, cx| {
        s.create_tab(ordered_host("third", None), Credential::default(), None, cx);
        s.workspace.active = 1;
        cx.notify();
    });
    redraw(ui);
    ui.update(|w, _| w.focus(&focus[0]));
    // The selected tab of the other group, then its last one.
    for (id, left) in [("tab-3", Some(2)), ("tab-2", None)] {
        press(ui, id, MouseButton::Middle);
        view.read_with(ui, |s, _| {
            assert!(s.dialog.is_none());
            assert_eq!(s.workspace.groups[&2].selected, left);
        });
        assert_eq!(state(&view, ui), (vec![1], Some(1), true));
    }
}

#[gpui::test]
fn the_menu_survives_the_activation_of_its_window_and_closes_when_it_is_left(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    open(&view, ui, 2);
    press(ui, "tab-2", MouseButton::Left);
    let is_active = |ui: &mut VisualTestContext| ui.update(|w, _| w.is_window_active());
    assert!(is_active(ui));
    press(ui, "tab-1", MouseButton::Right);
    ui.deactivate_window();
    redraw(ui);
    assert_eq!(target(&view, ui), None, "left while the menu was open");

    // The press comes first and the activation after it.
    assert!(!is_active(ui));
    press(ui, "tab-1", MouseButton::Right);
    assert_eq!(target(&view, ui), Some(1));
    if cfg!(target_os = "macos") {
        assert!(is_active(ui), "the menu takes the keyboard");
    }
    ui.update(|w, _| w.activate_window());
    redraw(ui);
    assert!(is_active(ui));
    assert_eq!(target(&view, ui), Some(1));
    ui.deactivate_window();
    redraw(ui);
    assert_eq!(target(&view, ui), None);
    ui.update(|w, _| w.activate_window());
    redraw(ui);
    assert_eq!(state(&view, ui), (vec![1, 2], Some(2), true));
}

#[gpui::test]
fn a_window_that_stays_inactive_keeps_its_menu(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    open(&view, ui, 1);
    ui.deactivate_window();
    redraw(ui);
    press(ui, "tab-1", MouseButton::Right);
    assert!(
        !ui.update(|w, _| w.is_window_active()),
        "no menu, no activation"
    );
    open(&view, ui, 1);
    ui.deactivate_window();
    redraw(ui);
    // Without the request that a right click makes on macOS.
    ui.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.open_tab_menu(false, 1, point(px(300.), px(20.)), w, cx)
        })
    });
    for _ in 0..3 {
        redraw(ui);
        assert!(!ui.update(|w, _| w.is_window_active()));
        assert_eq!(target(&view, ui), Some(1));
    }
    press(ui, "reorder-1-1", MouseButton::Left);
    assert_eq!(state(&view, ui), (vec![2, 1], Some(1), true));
}
