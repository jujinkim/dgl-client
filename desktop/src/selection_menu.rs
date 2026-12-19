//! A local terminal selection is passive until it is right-clicked.
use super::*;
use crate::terminal::{Link, LinkClick, SelectionRequest};

pub(super) struct Menu {
    terminal: Entity<Terminal>,
    selection: SelectionRequest,
}

#[derive(Clone, Copy)]
enum Action {
    Copy,
    JoinLines,
    Paste,
    Open,
    CopyLink,
}

impl Menu {
    pub(super) fn current(&self, desktop: &Desktop) -> bool {
        let Some(tab) = desktop.active_tab() else {
            return false;
        };
        if tab.files_shown || tab.terminal != self.terminal {
            return false;
        }
        let state = tab.connection.state();
        self.selection
            .target
            .as_ref()
            .is_none_or(|target| state.accepts_pointer() && state.accepts_output(target))
            && self
                .selection
                .paste
                .as_ref()
                .is_none_or(|input| state.input_target().as_ref() == Some(input))
    }
}

/// Match Android: remove each line break and adjacent spaces/tabs, preserving
/// spaces within a line and whitespace at the outer edges of the selection.
fn without_line_breaks(text: &str) -> String {
    let mut joined = String::with_capacity(text.len());
    let mut lines = text.split(['\r', '\n']).enumerate().peekable();
    while let Some((index, mut line)) = lines.next() {
        if index > 0 {
            line = line.trim_start_matches([' ', '\t']);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches([' ', '\t']);
        }
        joined.push_str(line);
    }
    joined
}

impl Desktop {
    pub(super) fn terminal_selection(
        &mut self,
        terminal: Entity<Terminal>,
        selection: &SelectionRequest,
        cx: &mut Context<Self>,
    ) {
        let menu = Menu {
            terminal,
            selection: selection.clone(),
        };
        if self.dialog.is_none() && menu.current(self) {
            self.menu = None;
            self.dialog = Some(Dialog::TerminalSelection(Rc::new(menu)));
            cx.notify();
        }
    }

    fn selection_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(Dialog::TerminalSelection(menu)) = self.dialog.clone() else {
            return;
        };
        self.dismiss_dialog(cx);
        cx.notify();
        if !menu.current(self) {
            return;
        }
        let selection = &menu.selection;
        let text = match action {
            Action::Copy => selection.text.to_string(),
            Action::JoinLines => without_line_breaks(&selection.text),
            Action::CopyLink => {
                let Some(link) = &selection.link else { return };
                link.destination().to_owned()
            }
            Action::Open => {
                // Use the same destination review as Command/Ctrl+click.
                if let (Some(target), Some(link)) = (&selection.target, &selection.link) {
                    self.terminal_link(
                        menu.terminal.clone(),
                        &LinkClick {
                            target: target.clone(),
                            link: link.clone(),
                        },
                        cx,
                    );
                }
                return;
            }
            Action::Paste => {
                let Some(target) = &selection.paste else {
                    return;
                };
                let text = cx
                    .read_from_clipboard()
                    .and_then(|i| i.text())
                    .filter(|s| !s.is_empty());
                let result = match text {
                    Some(text) => menu
                        .terminal
                        .update(cx, |t, cx| t.paste_from_menu(target, &text, cx)),
                    None => Err(t("input.clipboard_empty").into()),
                };
                if let Err(message) = result {
                    self.snackbar.caution(message, SnackbarDuration::Short);
                }
                return;
            }
        };
        if text.is_empty() {
            self.snackbar
                .caution(t("terminal.nothing_to_copy"), SnackbarDuration::Short);
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn render_selection_menu(
        &self,
        menu: Rc<Menu>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = &menu.selection;
        let viewport = window.viewport_size();
        let mut panel = div()
            .id("terminal-selection-menu")
            .debug_selector(|| "terminal-selection-menu".into())
            .w(px(if s.link.is_some() { 288. } else { 238. }))
            .max_w((viewport.width - px(16.)).max(px(1.)))
            .max_h((viewport.height - px(16.)).max(px(1.)))
            .flex()
            .flex_col()
            .p_1()
            .track_scroll(&self.modal.scroll)
            .overflow_y_scroll()
            .bg(rgb(self.palette.panel))
            .border_1()
            .border_color(rgb(self.palette.line))
            .rounded_md()
            .shadow_lg()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                let key = &e.keystroke;
                match platform::app_shortcut_for(key) {
                    Some(platform::AppShortcut::Copy) => this.selection_action(Action::Copy, cx),
                    Some(platform::AppShortcut::Paste) => this.selection_action(Action::Paste, cx),
                    _ if !key.modifiers.modified() && matches!(key.key.as_str(), "up" | "down") => {
                        this.modal.cycle(key.key == "up", w);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                w.prevent_default();
            }));
        let mut item = |id: &'static str, label: &'static str, action| {
            let shortcut = match action {
                Action::Copy => Some(if cfg!(target_os = "macos") {
                    "⌘C"
                } else {
                    "Ctrl+Shift+C"
                }),
                Action::Paste => Some(if cfg!(target_os = "macos") {
                    "⌘V"
                } else {
                    "Ctrl+Shift+V"
                }),
                _ => None,
            };
            self.button_base(id, cx, move |this, _, cx| this.selection_action(action, cx))
                .w_full()
                .h(px(30.))
                .rounded_sm()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().min_w_0().truncate().child(label))
                .when_some(shortcut, |row, hint| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(self.palette.muted))
                            .child(hint),
                    )
                })
        };
        panel = panel.child(item("selection-copy", t("terminal.copy"), Action::Copy));
        if s.text.contains(['\r', '\n']) {
            panel = panel.child(item(
                "selection-join",
                t("terminal.copy_without_line_breaks"),
                Action::JoinLines,
            ));
        }
        if s.paste.is_some() {
            panel = panel.child(item("selection-paste", t("common.paste"), Action::Paste));
        }
        if let Some(link) = &s.link {
            let address = link.destination();
            let (open, copy) = match link {
                Link::Web(_) => (t("terminal.open_link"), t("terminal.copy_link")),
                Link::File(_) => (t("preview.open"), t("preview.copy")),
            };
            panel = panel.child(
                div()
                    .id("selection-destination")
                    .flex_shrink_0()
                    .mt_1()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(self.palette.line))
                    .text_xs()
                    .text_color(rgb(self.palette.muted))
                    .truncate()
                    .child(address.to_owned())
                    .native_tooltip(address.to_owned()),
            );
            if s.target.is_some() {
                panel = panel.child(item("selection-open", open, Action::Open));
            }
            panel = panel.child(item("selection-copy-link", copy, Action::CopyLink));
        }
        self.popover_backdrop("terminal-selection-overlay", cx)
            .child(anchored().position(s.position).child(panel))
    }
}

#[cfg(test)]
mod tests {
    use super::{Credential, Dialog, Link, SelectionRequest, without_line_breaks};
    use crate::ui_tests::{ordered_host, redraw, setup_with_runtime};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use std::sync::Arc;

    #[test]
    fn join_removes_only_breaks_and_adjacent_horizontal_whitespace() {
        assert_eq!(
            without_line_breaks("  a b \t\r\n  한 글\n\t\n c  "),
            "  a b한 글c  "
        );
        assert_eq!(without_line_breaks("a\rb\n c"), "abc");
        assert_eq!(without_line_breaks(" \n\t\r\n"), "");
        assert_eq!(without_line_breaks("한 글  "), "한 글  ");
    }

    #[gpui::test]
    fn selection_menu_fits_the_window_and_keeps_copy_separate_from_the_link(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (view, ui) = setup_with_runtime(cx, Arc::new(runtime));
        ui.simulate_resize(size(px(400.), px(300.)));
        ui.update(|w, _| w.activate_window());
        let terminal = view.update(ui, |s, cx| {
            s.create_tab(
                ordered_host("selection", None),
                Credential::default(),
                None,
                cx,
            );
            s.active_tab().unwrap().terminal.clone()
        });
        redraw(ui);
        let focus = ui.update(|w, cx| w.focused(cx));
        let url = format!("https://example.org/{}", "x".repeat(250));
        let open = |ui: &mut VisualTestContext| {
            terminal.update(ui, |_, cx| {
                cx.emit(SelectionRequest {
                    position: point(px(398.), px(296.)),
                    text: "first row \n  second".into(),
                    link: Some(Link::Web(url.clone())),
                    target: None,
                    paste: None,
                })
            });
            redraw(ui);
            assert!(view.read_with(ui, |s, _| matches!(
                s.dialog,
                Some(Dialog::TerminalSelection(_))
            )));
        };
        let clipboard = |ui: &mut VisualTestContext| {
            ui.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        };
        let click = |ui: &mut VisualTestContext, id: &'static str| {
            let center = ui.debug_bounds(id).unwrap().center();
            ui.simulate_click(center, Modifiers::default());
            redraw(ui);
            assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
        };
        open(ui);
        let panel = ui.debug_bounds("terminal-selection-menu").unwrap();
        assert!(
            panel.left() >= px(0.) && panel.right() <= px(400.),
            "{panel:?}"
        );
        assert!(
            panel.top() >= px(0.) && panel.bottom() <= px(300.),
            "{panel:?}"
        );
        assert!(view.read_with(ui, |s, _| !s.modal.built("selection-paste")));
        assert!(terminal.read_with(ui, |t, _| !t.enabled));
        click(ui, "selection-copy-link");
        assert_eq!(clipboard(ui), Some(url.clone()));
        assert_eq!(ui.update(|w, cx| w.focused(cx)), focus);
        open(ui);
        click(ui, "selection-join");
        assert_eq!(clipboard(ui).as_deref(), Some("first rowsecond"));
        open(ui);
        ui.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-shift-c"
        });
        redraw(ui);
        assert_eq!(clipboard(ui).as_deref(), Some("first row \n  second"));
        assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
        open(ui);
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
        open(ui);
        ui.simulate_click(point(px(10.), px(110.)), Modifiers::default());
        redraw(ui);
        assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
        assert!(terminal.read_with(ui, |t, cx| t.enabled && t.captured_inputs(cx).is_empty()));
        open(ui);
        view.update(ui, |s, cx| {
            s.create_tab(ordered_host("other", None), Credential::default(), None, cx);
            cx.notify();
        });
        redraw(ui);
        assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    }
}
