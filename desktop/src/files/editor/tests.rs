//! The tab menu and middle clicks against an open SFTP edit.
use super::{DeleteOp, Dialog, Document, Editor, EditorClose};
use crate::Desktop;
use crate::files::tests::{click, files_tab};
use crate::tab_menu::tests::press;
use crate::ui_tests::{redraw, setup};
use crate::workspace::{Axis, TabId};
use gpui::{
    Entity, FocusHandle, Focusable, MouseButton, TestAppContext, VisualTestContext, px, size,
};

const DRAFT: &str = "draft";

/// Group 1 with a terminal and an SFTP tab editing an unsaved draft, and group 2 with a
/// terminal of its own. Group 1 is active.
fn edit_beside_a_terminal(
    cx: &mut TestAppContext,
) -> (Entity<Desktop>, &mut VisualTestContext, TabId, TabId) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1400.), px(800.)));
    ui.update(|w, _| w.activate_window());
    let (edited, other) = view.update(ui, |s, cx| {
        let (edited, id) = files_tab(s, cx);
        let editor = Editor::new(Document::Memory("saved".into()), cx);
        editor
            .input
            .update(cx, |input, cx| input.set_content(DRAFT, cx));
        s.files.get_mut(&id).unwrap().editor = Some(editor);
        let host = crate::ui_tests::ordered_host("other", None);
        let other = s.create_tab(host, Default::default(), None, cx);
        assert!(s.workspace.split(1, Axis::Horizontal, 1400., 800.));
        s.workspace.move_tab(other, 2, None);
        s.workspace.select(1, edited);
        cx.notify();
        (edited, other)
    });
    redraw(ui);
    click(ui, "editor-find-1");
    (view, ui, edited, other)
}

/// The document, its search field and its replacement field.
fn fields(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> [FocusHandle; 3] {
    view.read_with(ui, |s, cx| {
        let editor = s.files[&1].editor.as_ref().unwrap();
        [&editor.input, &editor.query, &editor.replacement].map(|input| input.focus_handle(cx))
    })
}

fn contents(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> [String; 3] {
    view.read_with(ui, |s, cx| {
        let editor = s.files[&1].editor.as_ref().unwrap();
        [&editor.input, &editor.query, &editor.replacement]
            .map(|input| input.read(cx).content.to_string())
    })
}

fn leak(id: String) -> &'static str {
    id.leak()
}

#[gpui::test]
fn cancelling_a_tab_menu_returns_to_the_same_field_of_the_document(cx: &mut TestAppContext) {
    let (view, ui, edited, other) = edit_beside_a_terminal(cx);
    let fields = fields(&view, ui);
    let mut typed = contents(&view, ui);
    assert_eq!(typed[0], DRAFT);
    // Another group's tab, a background tab of the same group, and the edited tab itself.
    for target in [other, 1, edited] {
        for (i, field) in fields.iter().enumerate() {
            ui.update(|w, _| w.focus(field));
            redraw(ui);
            for outside in [false, true] {
                press(ui, leak(format!("tab-{target}")), MouseButton::Right);
                assert!(view.read_with(ui, |s, _| matches!(s.dialog, Some(Dialog::TabMenu(_)))));
                // Nothing typed while the menu is open reaches the document.
                ui.simulate_input("x");
                if outside {
                    ui.simulate_click(gpui::point(px(700.), px(600.)), Default::default());
                } else {
                    ui.simulate_keystrokes("escape");
                }
                redraw(ui);
                assert!(
                    ui.update(|w, _| field.is_focused(w)),
                    "field {i} of {target}"
                );
                view.read_with(ui, |s, _| {
                    assert!(s.dialog.is_none());
                    assert_eq!(
                        (s.workspace.active, s.workspace.selected()),
                        (1, Some(edited))
                    );
                });
                assert_eq!(contents(&view, ui), typed);
            }
            ui.simulate_input("k");
            redraw(ui);
            typed[i] = contents(&view, ui)[i].clone();
            assert_eq!(
                typed[i].matches('k').count(),
                1 + typed[i].matches("kk").count()
            );
            assert_eq!(contents(&view, ui), typed, "field {i} took the key");
        }
        // Start over with one key per field.
        view.update(ui, |s, cx| {
            let editor = s.files[&1].editor.as_ref().unwrap();
            for (input, text) in [
                (&editor.input, DRAFT),
                (&editor.query, ""),
                (&editor.replacement, ""),
            ] {
                input.update(cx, |input, cx| input.set_content(text, cx));
            }
        });
        typed = [DRAFT.into(), String::new(), String::new()];
    }
}

#[gpui::test]
fn a_field_that_closed_behind_the_menu_gives_way_to_the_active_tab(cx: &mut TestAppContext) {
    let (view, ui, edited, other) = edit_beside_a_terminal(cx);
    let [_, query, _] = fields(&view, ui);
    let menu = |ui: &mut VisualTestContext| {
        ui.update(|w, _| w.focus(&query));
        redraw(ui);
        press(ui, leak(format!("tab-{other}")), MouseButton::Right);
        assert!(view.read_with(ui, |s, _| matches!(s.dialog, Some(Dialog::TabMenu(_)))));
    };
    // The search closes, then the whole document, then its tab.
    menu(ui);
    view.update(ui, |s, _| {
        s.files
            .get_mut(&1)
            .unwrap()
            .editor
            .as_mut()
            .unwrap()
            .searching = false;
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    let [input, ..] = fields(&view, ui);
    assert!(ui.update(|w, _| input.is_focused(w)));

    view.update(ui, |s, _| {
        s.files
            .get_mut(&1)
            .unwrap()
            .editor
            .as_mut()
            .unwrap()
            .searching = true;
    });
    menu(ui);
    let list = view.update(ui, |s, _| {
        let browser = s.files.get_mut(&1).unwrap();
        browser.editor = None;
        browser.focus.clone()
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, _| list.is_focused(w)));

    press(ui, leak(format!("tab-{other}")), MouseButton::Right);
    let terminal = view.update(ui, |s, cx| {
        s.close_tab(edited);
        assert_eq!(s.workspace.selected(), Some(1));
        s.active_focus(cx)
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, _| terminal.is_focused(w)));
}

#[gpui::test]
fn middle_click_asks_before_dropping_an_unsaved_edit(cx: &mut TestAppContext) {
    let (view, ui, edited, other) = edit_beside_a_terminal(cx);
    let asks = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            let target = match &s.dialog {
                Some(Dialog::Delete {
                    operation: DeleteOp::DiscardEditor(EditorClose::Browser(tab)),
                    ..
                }) => Some(*tab),
                Some(_) => panic!("another dialog is open"),
                None => None,
            };
            assert_eq!(s.files.contains_key(&1), s.tab_files(edited).is_some());
            target
        })
    };
    let [_, query, _] = fields(&view, ui);
    ui.update(|w, _| w.focus(&query));
    redraw(ui);
    // The close button and a middle click ask the same, and cancelling keeps the draft.
    for (id, button) in [
        (format!("close-{edited}"), MouseButton::Left),
        (format!("tab-{edited}"), MouseButton::Middle),
    ] {
        press(ui, leak(id), button);
        assert_eq!(asks(ui), Some(edited));
        click(ui, "cancel-dialog");
        assert_eq!(asks(ui), None);
        assert_eq!(contents(&view, ui)[0], DRAFT);
        // Any left press outside a field takes the focus from it.
        if button == MouseButton::Middle {
            assert!(ui.update(|w, _| query.is_focused(w)));
        }
        ui.update(|w, _| w.focus(&query));
        redraw(ui);
    }
    // From another group, the question does not go to the document's group either.
    press(ui, leak(format!("tab-{other}")), MouseButton::Left);
    let terminal = view.read_with(ui, |s, cx| s.active_focus(cx));
    press(ui, leak(format!("tab-{edited}")), MouseButton::Middle);
    assert_eq!(asks(ui), Some(edited));
    click(ui, "cancel-dialog");
    assert!(view.read_with(ui, |s, _| s.workspace.active == 2 && s.files[&1].editing()));
    assert!(ui.update(|w, _| terminal.is_focused(w)));
    press(ui, leak(format!("tab-{edited}")), MouseButton::Middle);
    click(ui, "confirm-delete");
    assert_eq!(asks(ui), None);
    view.read_with(ui, |s, _| {
        assert!(s.files.is_empty());
        assert_eq!(
            (s.workspace.active, s.workspace.selected()),
            (2, Some(other))
        );
    });
    assert!(ui.update(|w, _| terminal.is_focused(w)));
}

#[gpui::test]
fn closing_another_tab_leaves_the_cursor_in_the_search_field(cx: &mut TestAppContext) {
    let (view, ui, edited, other) = edit_beside_a_terminal(cx);
    let [_, query, _] = fields(&view, ui);
    ui.update(|w, _| w.focus(&query));
    redraw(ui);
    // A background tab of the same group, then the tab of the other group.
    for tab in [1, other] {
        press(ui, leak(format!("tab-{tab}")), MouseButton::Middle);
        view.read_with(ui, |s, _| {
            assert!(s.dialog.is_none() && s.workspace.group_for(tab).is_none());
            assert_eq!(
                (s.workspace.active, s.workspace.selected()),
                (1, Some(edited))
            );
        });
        assert!(ui.update(|w, _| query.is_focused(w)));
        ui.simulate_input("k");
    }
    let [document, search, _] = contents(&view, ui);
    assert_eq!((document.as_str(), search.as_str()), (DRAFT, "kk"));
}
