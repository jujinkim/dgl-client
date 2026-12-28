use super::*;

#[derive(Clone, Copy)]
enum PaneAction {
    Split(bool),
    Focus(char),
    Resize(char),
    Close,
}

impl Desktop {
    fn pane_action(
        &mut self,
        tab_id: TabId,
        action: PaneAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self
            .workspace
            .groups
            .iter()
            .find_map(|(id, g)| (g.selected == Some(tab_id)).then_some(*id))
        else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        let connection = tab.connection.clone();
        let state = connection.state();
        if state.phase != Phase::Ready {
            return;
        }
        let Some(target) = state.pane.clone() else {
            return;
        };
        let operation = match action {
            PaneAction::Split(horizontal) => Operation::Split { target, horizontal },
            PaneAction::Focus(direction) => Operation::FocusPane { target, direction },
            PaneAction::Resize(direction) => Operation::ResizePane { target, direction },
            PaneAction::Close => Operation::KillPane { target },
        };
        self.group_focus(group, window, cx);
        if let Operation::KillPane { target } = &operation {
            self.dialog = Some(Dialog::Delete {
                title: tr!("pane.close_named", target),
                operation: DeleteOp::Remote(connection, operation),
            });
        } else {
            self.submit(&connection, Action::Manage { operation });
        }
    }

    /// The pane toolbar of `group`'s selected tab, as `chrome::Part::PaneToolbar` renders it.
    pub(super) fn render_group_pane_toolbar(
        &self,
        group: crate::workspace::GroupId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.workspace
            .groups
            .get(&group)
            .and_then(|g| g.selected)
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map_or_else(
                || Empty.into_any_element(),
                |tab| self.render_pane_toolbar(tab, group, cx).into_any_element(),
            )
    }
    /// The toolbar wraps with its group's width. It reports the height it laid out with,
    /// which the cached view of the next frames is given (`Chrome::toolbar_heights`).
    pub(super) fn render_pane_toolbar(
        &self,
        tab: &Tab,
        group: crate::workspace::GroupId,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let tab_id = tab.id;
        let state = tab.connection.state();
        let enabled = state.phase == Phase::Ready && state.pane.is_some();
        let categories = [
            (
                "split",
                t("pane.split"),
                &[
                    (
                        UiIcon::SplitHorizontal,
                        t("pane.split_horizontally"),
                        PaneAction::Split(true),
                    ),
                    (
                        UiIcon::SplitVertical,
                        t("pane.split_vertically"),
                        PaneAction::Split(false),
                    ),
                ][..],
            ),
            (
                "focus",
                t("pane.navigate"),
                &[
                    (
                        UiIcon::ArrowLeft,
                        t("pane.focus_pane_left"),
                        PaneAction::Focus('L'),
                    ),
                    (
                        UiIcon::ArrowRight,
                        t("pane.focus_pane_right"),
                        PaneAction::Focus('R'),
                    ),
                    (
                        UiIcon::ArrowUp,
                        t("pane.focus_pane_above"),
                        PaneAction::Focus('U'),
                    ),
                    (
                        UiIcon::ArrowDown,
                        t("pane.focus_pane_below"),
                        PaneAction::Focus('D'),
                    ),
                ][..],
            ),
            (
                "resize",
                t("pane.resize"),
                &[
                    (
                        UiIcon::ArrowLeft,
                        t("pane.resize_left"),
                        PaneAction::Resize('L'),
                    ),
                    (
                        UiIcon::ArrowRight,
                        t("pane.resize_right"),
                        PaneAction::Resize('R'),
                    ),
                    (
                        UiIcon::ArrowUp,
                        t("pane.resize_up"),
                        PaneAction::Resize('U'),
                    ),
                    (
                        UiIcon::ArrowDown,
                        t("pane.resize_down"),
                        PaneAction::Resize('D'),
                    ),
                ][..],
            ),
            (
                "close",
                t("common.close"),
                &[(UiIcon::Close, t("pane.close_current"), PaneAction::Close)][..],
            ),
        ];
        let entity = cx.entity();
        let mut toolbar = div()
            .debug_selector(move || format!("tmux-toolbar-{tab_id}"))
            .w_full()
            .flex()
            .flex_shrink_0()
            .items_start()
            .gap_1()
            .px(px(crate::shell::EDGE))
            .py_1()
            .bg(rgb(p.panel))
            .border_b_1()
            .border_color(rgb(p.line))
            .text_xs();
        let mut tools = div()
            .flex_1()
            .min_w_0()
            // A group narrower than one category cuts it off instead of covering the SFTP button.
            .overflow_hidden()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_1();
        let last = categories.len() - 1;
        for (place, (key, title, actions)) in categories.into_iter().enumerate() {
            let mut category = div()
                .debug_selector(move || format!("tmux-category-{tab_id}-{key}"))
                .flex()
                .items_center()
                .flex_shrink_0()
                .child(div().px_1().text_color(rgb(p.muted)).child(title));
            for (index, &(label, description, action)) in actions.iter().enumerate() {
                category = category.child(
                    self.icon_button(
                        format!("tmux-{tab_id}-{key}-{index}"),
                        label,
                        description,
                        cx,
                        move |s, w, cx| s.pane_action(tab_id, action, w, cx),
                    )
                    .px(px(6.))
                    .rounded_sm()
                    .when(!enabled, |d| d.opacity(0.35).cursor_default()),
                );
            }
            // It ends a category, so that a wrapped line never starts with it.
            tools =
                tools.child(category.when(place < last, |d| d.child(crate::shell::separator(p))));
        }
        toolbar = toolbar.child(tools);
        if tab.host.id != local_host::ID {
            toolbar = toolbar.child(
                self.button_base(format!("tab-files-{tab_id}"), cx, move |s, _, cx| {
                    s.open_tab_files(tab_id, cx)
                })
                .rounded_sm()
                .h(px(30.))
                .flex()
                .items_center()
                .gap(px(5.))
                .native_tooltip(t("workspace.open_sftp"))
                .child(UiIcon::Folder.render(p.fg))
                .child("SFTP"),
            );
        }
        // Measured around the toolbar so that its border counts.
        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let height = bounds.size.height;
                        let changed = entity.update(cx, |s, _| {
                            s.chrome.toolbar_heights.insert(group, height) != Some(height)
                        });
                        if changed {
                            // A notification while drawing does not schedule a frame.
                            let entity = entity.clone();
                            cx.defer(move |cx| entity.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(toolbar)
    }
}
