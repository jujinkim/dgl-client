use super::*;

const MARGIN: f32 = 8.;
const WIDTH: f32 = 360.;

fn next_update(at: u64, now: u64) -> Option<u64> {
    let elapsed = now.saturating_sub(at);
    let unit = match elapsed {
        0..60_000 => 1_000,
        60_000..3_600_000 => 60_000,
        _ => return None,
    };
    Some(at.saturating_add(elapsed / unit * unit + unit))
}

pub(super) fn notice_time(at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(at) / 1000;
    match seconds {
        0..60 => tr!("notification.seconds_ago", seconds),
        60..3600 => tr!("notification.minutes_ago", seconds / 60),
        _ => i64::try_from(at)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_else(|| "—".into()),
    }
}

impl Desktop {
    pub(super) fn issue_color(&self, severity: Severity) -> u32 {
        match severity {
            Severity::Warning => self.palette.danger,
            Severity::Caution => self.palette.caution,
        }
    }

    fn recent_issues(&self, now: u64) -> Stateful<Div> {
        let mut body = div().id("recent-issues").flex().flex_col().gap_2();
        if self.snackbar.recent.is_empty() {
            return body.child(t("agent.no_notifications_received"));
        }
        for n in &self.snackbar.recent {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(self.palette.line))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(self.issue_color(n.severity)))
                                    .child(n.severity.label()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(self.palette.muted))
                                    .child(notice_time(n.at, now)),
                            ),
                    )
                    .child(div().text_sm().child(n.message.clone())),
            );
        }
        body
    }
    pub(super) fn render_notification_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let general = matches!(self.dialog, Some(Dialog::GeneralNotifications));
        let now = dgl_core::agent::now_ms();
        let (list, update, anchor) = if general {
            (
                self.recent_issues(now),
                self.snackbar
                    .recent
                    .iter()
                    .filter_map(|n| next_update(n.at, now))
                    .min(),
                self.agents.general_anchor.clone(),
            )
        } else {
            (
                self.recent_agents(now, cx),
                self.agents
                    .inbox
                    .recent
                    .iter()
                    .filter_map(|n| next_update(n.event.at, now))
                    .min(),
                self.agents.anchor.clone(),
            )
        };
        self.agents.next_age_update = update;
        let panel = div()
            .id("notification-panel")
            .debug_selector(|| "notification-panel".into())
            .w(px(
                WIDTH.min((f32::from(viewport.width) - 2. * MARGIN).max(0.))
            ))
            .max_h(px((f32::from(viewport.height) - 60.).max(0.)))
            .flex()
            .flex_col()
            .min_h_0()
            .p_3()
            .gap_2()
            .bg(rgb(self.palette.panel))
            .border_1()
            .border_color(rgb(self.palette.line))
            .rounded_lg()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("notification-title")
                            .text_lg()
                            .flex_1()
                            .child(t(if general {
                                "notification.general"
                            } else {
                                "notification.session"
                            }))
                            .native_tooltip(t("notification.recent_limit_note")),
                    )
                    .child(self.button(
                        "close-notifications",
                        t("common.close"),
                        cx,
                        |s, _, cx| s.dismiss_dialog(cx),
                    )),
            )
            .child(
                div()
                    .id("notification-list")
                    .debug_selector(|| "notification-list".into())
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.modal.scroll)
                    .child(list),
            );
        self.popover_overlay("notification-overlay", panel.into_any_element(), anchor, cx)
    }
    /// A click-away layer holding `panel` above the control whose bounds `anchor` tracks.
    pub(super) fn popover_overlay(
        &self,
        id: &'static str,
        panel: AnyElement,
        anchor: Rc<RefCell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.popover_backdrop(id, cx).child(AtNotificationButton {
            child: panel,
            anchor,
        })
    }

    pub(super) fn popover_backdrop(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.dismiss_dialog(cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, w, cx| {
                    s.dismiss_dialog(cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
    }
}

fn panel_origin(
    anchor: Bounds<Pixels>,
    panel: Size<Pixels>,
    viewport: Size<Pixels>,
) -> Point<Pixels> {
    point(
        px(f32::from(anchor.right() - panel.width).clamp(
            MARGIN,
            (f32::from(viewport.width - panel.width) - MARGIN).max(MARGIN),
        )),
        px(f32::from(anchor.top() - panel.height) - MARGIN).max(px(MARGIN)),
    )
}

/// Resolve after the status button's prepaint, including the first resize frame.
pub(super) struct AtNotificationButton {
    pub(super) child: AnyElement,
    pub(super) anchor: Rc<RefCell<Bounds<Pixels>>>,
}
impl IntoElement for AtNotificationButton {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for AtNotificationButton {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        (
            window.request_layout(
                Style {
                    position: Position::Absolute,
                    ..Default::default()
                },
                [child],
                cx,
            ),
            child,
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bounds = window.layout_bounds(*child);
        let origin = panel_origin(*self.anchor.borrow(), bounds.size, window.viewport_size());
        window.with_element_offset(origin - bounds.origin, |w| {
            self.child.prepaint(w, cx);
        });
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{next_update, notice_time};
    use dgl_core::tr;
    #[test]
    fn relative_times_advance_at_the_event_boundaries_then_stop() {
        let at = 3142;
        for (elapsed, next) in [
            (0, 1000),
            (59_999, 60_000),
            (60_000, 120_000),
            (3_599_999, 3_600_000),
        ] {
            assert_eq!(next_update(at, at + elapsed), Some(at + next));
        }
        assert_eq!(next_update(at, at + 3_600_000), None);
        assert_eq!(
            notice_time(at, at + 59_999),
            tr!("notification.seconds_ago", 59)
        );
        assert_eq!(
            notice_time(at, at + 60_000),
            tr!("notification.minutes_ago", 1)
        );
        assert_eq!(notice_time(at, at + 3_600_000).len(), 5);
    }
}
