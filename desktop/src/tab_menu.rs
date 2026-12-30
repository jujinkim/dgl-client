//! Right and middle clicks on a tab of either strip: the manual workspace's or Vibe's.
//! Vibe's tabs take the keyboard focus, so they also open the menu from there.
use super::*;
use crate::launcher_accessibility::LauncherAccessibility;
use std::cell::Cell;

/// The tab under the pointer, which need not be the selected one.
#[derive(Clone, Copy)]
pub(super) struct Menu {
    vibe: bool,
    tab: TabId,
    position: Point<Pixels>,
    /// A resize can hide the strip, so the menu closes with it.
    viewport: Size<Pixels>,
    /// The tab that had the keyboard focus, which need not be `tab`.
    focused: Option<TabId>,
    /// The window has been active since the menu opened.
    activated: bool,
}

/// One place the menu can move its tab to.
pub(super) struct TabMove {
    pub id: String,
    pub label: String,
    pub group: GroupId,
    pub before: Option<TabId>,
}

impl Menu {
    #[cfg(test)]
    pub(super) fn tab(&self) -> TabId {
        self.tab
    }
    /// Whether the user left the window. A right click can reach an inactive window
    /// before the click activates it, so only a window that was active counts as left.
    pub(super) fn window_left(&mut self, window: &Window) -> bool {
        let active = window.is_window_active();
        self.activated |= active;
        self.activated && !active
    }
    pub(super) fn current(&self, desktop: &Desktop, window: &Window) -> bool {
        self.viewport == window.viewport_size() && !desktop.tab_moves(self).is_empty()
    }
}

/// Opens the menu on a right click and closes the tab on a middle click, over the whole
/// tab including its close button.
pub(super) fn tab_clicks<E: InteractiveElement>(
    element: E,
    vibe: bool,
    tab: TabId,
    cx: &mut Context<Desktop>,
) -> E {
    element
        // Neither button selects the tab, so the focus stays where it is. Vibe's buttons
        // would take it on any press.
        .capture_any_mouse_down(|e, w, _| {
            if acts_on_tab(e.button) {
                w.prevent_default();
            }
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                s.open_tab_menu(vibe, tab, e.position, w, cx);
                // macOS leaves the window inactive on a right click, and the keys and the
                // click elsewhere that close the menu would go unnoticed.
                #[cfg(target_os = "macos")]
                if matches!(s.dialog, Some(Dialog::TabMenu(_))) && !w.is_window_active() {
                    cx.activate(true);
                    w.activate_window();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |s, _, _, cx| {
                if !cx.has_active_drag() {
                    s.pointer.middle_press = Some((vibe, tab));
                }
            }),
        )
        // GPUI reports clicks of the left button only.
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(move |s, _, w, cx| {
                if s.pointer.middle_press.take() == Some((vibe, tab)) {
                    if vibe {
                        s.close_vibe_tab(tab, w, cx);
                    } else {
                        s.request_close(tab, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }),
        )
}

/// Buttons that act on the tab under the pointer without going to it.
pub(super) fn acts_on_tab(button: MouseButton) -> bool {
    matches!(button, MouseButton::Right | MouseButton::Middle)
}

/// Whether `key` is a context menu key. macOS reports `fn` with every function key.
fn opens_menu(key: &Keystroke) -> bool {
    let m = key.modifiers;
    let shift = match key.key.as_str() {
        "f10" => true,
        "menu" => false,
        _ => return false,
    };
    m.shift == shift && !(m.control || m.alt || m.platform)
}

/// Opens the menu of a Vibe tab from the keyboard and from a screen reader, below the tab.
/// `spoken` names the menu in `scope` and is `None` while the tab is not offered.
pub(super) fn tab_keys(
    element: Div,
    tab: TabId,
    access: &LauncherAccessibility,
    spoken: Option<(String, String)>,
    cx: &mut Context<Desktop>,
) -> Div {
    let below = Rc::new(Cell::new(Point::default()));
    let measured = below.clone();
    let open = Rc::new(
        move |s: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>| {
            s.open_tab_menu(true, tab, below.get(), w, cx)
        },
    );
    let key = open.clone();
    element
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if !e.is_held && opens_menu(&e.keystroke) {
                key(s, w, cx);
            }
        }))
        .child(
            canvas(
                move |bounds, window, _| {
                    // The strip can have scrolled the tab out of view.
                    let strip = window.content_mask().bounds;
                    let x = bounds.left().min(strip.right()).max(strip.left());
                    measured.set(point(x, bounds.bottom()));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .when_some(spoken, |d, (scope, label)| {
            let id = format!("v-tab-menu-{tab}");
            // Draws nothing. No platform adapter offers a context menu action, so the menu
            // needs a control of its own, clear of the tab's.
            let strip = div()
                .id(SharedString::from(id.clone()))
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(2.));
            d.child(access.menu_button(strip, (scope, id.into(), label.into()), open))
        })
}

impl Desktop {
    fn open_tab_menu(
        &mut self,
        vibe: bool,
        tab: TabId,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = Menu {
            vibe,
            tab,
            position,
            viewport: w.viewport_size(),
            focused: if vibe {
                self.vibe_focused_tab(w)
            } else {
                w.focused(cx).and_then(|focus| self.focus_owner(&focus, cx))
            },
            activated: w.is_window_active(),
        };
        if self.dialog.is_some() || cx.has_active_drag() || !menu.current(self, w) {
            return;
        }
        self.menu = None;
        self.dialog = Some(Dialog::TabMenu(menu));
        // Preserve the prior focus until the modal records it.
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    /// Empty for a tab that is gone or has nowhere to move.
    fn tab_moves(&self, menu: &Menu) -> Vec<TabMove> {
        if menu.vibe != self.showing_vibe() {
            return vec![];
        }
        let tab = menu.tab;
        if menu.vibe {
            return self.vibe_tab_moves(tab);
        }
        let Some(group) = self.workspace.group_for(tab) else {
            return vec![];
        };
        let tabs = &self.workspace.groups[&group].tabs;
        // Alone in the only group, a tab has nowhere to move.
        if tabs.len() < 2 && self.workspace.groups.len() < 2 {
            return vec![];
        }
        let at = tabs.iter().position(|t| *t == tab).unwrap();
        let mut moves: Vec<_> = [
            (-1, t("workspace.move_left"), at.saturating_sub(1)),
            (1, t("workspace.move_right"), at + 2),
        ]
        .into_iter()
        .map(|(delta, label, before)| TabMove {
            id: format!("reorder-{tab}-{delta}"),
            label: label.into(),
            group,
            before: tabs.get(before).copied(),
        })
        .collect();
        for dest in self.workspace.layout.groups() {
            if dest != group {
                moves.push(TabMove {
                    id: format!("move-{tab}-{dest}"),
                    label: tr!("workspace.move_to_group", dest),
                    group: dest,
                    before: None,
                });
            }
        }
        moves
    }

    /// The focus returns to where it was. A target that closed or went out of sight while
    /// the menu was open gives way to what is active now.
    pub(super) fn tab_menu_closed(&mut self, menu: Menu, cx: &App) {
        let gone = match menu.focused {
            Some(tab) if menu.vibe => self.vibe_tab_label(tab).is_none(),
            Some(tab) => {
                let owner = self.modal.previous().and_then(|f| self.focus_owner(f, cx));
                owner != Some(tab) || !self.workspace.visible_tabs().contains(&tab)
            }
            None => self.modal.previous().is_none(),
        };
        if gone {
            self.modal.restore_to(if menu.vibe {
                self.focus.clone()
            } else {
                self.active_focus(cx)
            });
        }
    }

    fn move_from_menu(&mut self, menu: Menu, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_dialog(cx);
        let Some(to) = self.tab_moves(&menu).into_iter().find(|m| m.id == id) else {
            return;
        };
        if menu.vibe {
            self.move_vibe_page(menu.tab, to.group, to.before, w, cx);
            self.modal.restore_to(self.focus.clone());
        } else {
            self.workspace.move_tab(menu.tab, to.group, to.before);
            if let Some(id) = self.workspace.selected() {
                self.activate_tab(id);
            }
            self.keep_active_focus(cx);
        }
    }

    pub(super) fn render_tab_menu(
        &self,
        menu: Menu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let viewport = window.viewport_size();
        let name = if menu.vibe {
            self.vibe_tab_label(menu.tab)
        } else {
            self.tab_label(menu.tab).map(|label| label.full)
        }
        .unwrap_or_default();
        let title = tr!("workspace.tab_menu", name);
        let mut panel = div()
            .id("tab-context-menu")
            .debug_selector(|| "tab-context-menu".into())
            .w(px(238.))
            .max_w((viewport.width - px(16.)).max(px(1.)))
            .max_h((viewport.height - px(16.)).max(px(1.)))
            .flex()
            .flex_col()
            .p_1()
            .track_scroll(&self.modal.scroll)
            .overflow_y_scroll()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_md()
            .shadow_lg()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                let shift = e.keystroke.modifiers.shift;
                match e.keystroke.key.as_str() {
                    "up" => s.modal.cycle(true, w),
                    "down" => s.modal.cycle(false, w),
                    // Vibe's root leaves these to the dialog.
                    "tab" => s.modal.cycle(shift, w),
                    "escape" => s.dismiss_dialog(cx),
                    _ => return,
                }
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
            }))
            // Names the target, which can be a tab in the background.
            .child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .truncate()
                    .child(title.clone()),
            );
        for TabMove { id, label, .. } in self.tab_moves(&menu) {
            let action = Rc::new({
                let id = id.clone();
                move |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    s.move_from_menu(menu, &id, w, cx)
                }
            });
            let click = action.clone();
            let item = self
                .button_base(id.clone(), cx, move |s, w, cx| click(s, w, cx))
                .w_full()
                .h(px(30.))
                .flex_shrink_0()
                .rounded_sm()
                .flex()
                .items_center()
                .child(div().min_w_0().truncate().child(label.clone()));
            let focus = self.modal.built_button(&id).expect("just built");
            let key = ("tab-menu".into(), id.into(), label.into());
            panel = panel.child(self.launch_access.menu_item(item, key, action, focus));
        }
        let panel = self.launch_access.menu(panel, &title);
        self.popover_backdrop("tab-menu-overlay", cx)
            .child(anchored().position(menu.position).child(panel))
    }
}

#[cfg(test)]
pub(crate) mod tests;
