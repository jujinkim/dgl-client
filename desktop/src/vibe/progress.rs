use super::*;

impl Panel {
    // Use the existing foreground cadence. Long turns don't need to keep
    // the whole IDE at the display's refresh rate, or run a background timer.
    pub(crate) fn tick_progress(&mut self, cx: &mut Context<Desktop>) {
        if self
            .progress_due
            .is_some_and(|due| dgl_core::agent::now_ms() >= due)
        {
            self.progress_due = None;
            cx.notify();
        }
    }
}

fn elapsed(start: f64, now: u64) -> Option<String> {
    let seconds = now.checked_sub((start * 1000.) as u64)? / 1000;
    Some(format!("{:02}:{:02}", seconds / 60, seconds % 60))
}

impl Desktop {
    pub(super) fn chat_progress(&mut self, compact: bool, cx: &mut Context<Self>) -> Option<Div> {
        let state = self.vibe.state();
        if !state.connected {
            return None;
        }
        let progress = state.progress.as_ref()?;
        let p = self.palette;
        let now = dgl_core::agent::now_ms();
        let clock = match progress.deadline {
            Some(end) => {
                let seconds = ((end * 1000.) as u64).saturating_sub(now).div_ceil(1000);
                Some(format!("↓ {:02}:{:02}", seconds / 60, seconds % 60))
            }
            None => progress.started.and_then(|start| elapsed(start, now)),
        };
        let approval = !state.approvals.is_empty();
        let review = progress.phase == "vibe.wait_review";
        let pending = matches!(progress.phase.as_str(), "vibe.sending" | "vibe.stopping");
        let silent = progress.phase == "vibe.no_response";
        let color = if !pending && (approval || review || silent) {
            p.caution
        } else {
            p.accent
        };
        let mut label = t(&progress.phase).to_string();
        if compact && progress.deadline.is_some() {
            label.push_str("  ·  ");
            label.push_str(&progress.detail);
        } else if !progress.agents.is_empty() {
            label.push_str("  ·  ");
            label.push_str(&progress.agents);
        }
        let mut info = column().flex_1().child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(label.clone()),
        );
        let detailed = !compact && !progress.detail.is_empty();
        if detailed {
            info = info.child(
                div()
                    .truncate()
                    .text_color(rgb(p.muted))
                    .child(progress.detail.clone()),
            );
        }
        let mut line = row().w_full().gap_2().text_size(px(12.));
        if progress.animated {
            // A short moving segment indicates activity, never a percentage.
            let pos = (now % 2000) as f32 / 1000.;
            let offset = (1. - (pos - 1.).abs()) * 26.;
            line = line.child(
                div()
                    .debug_selector(|| "v-progress-track".into())
                    .relative()
                    .flex_shrink_0()
                    .w(px(40.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(rgb(p.line))
                    .child(
                        div()
                            .absolute()
                            .left(px(offset))
                            .w(px(14.))
                            .h_full()
                            .rounded_full()
                            .bg(rgb(p.accent)),
                    ),
            );
        } else {
            line = line.child(
                if review {
                    UiIcon::Changes
                } else if approval {
                    UiIcon::Approval
                } else {
                    UiIcon::Tasks
                }
                .render(color),
            );
        }
        line = line.child(info).when_some(clock, |line, time| {
            line.child(div().flex_shrink_0().text_color(rgb(p.muted)).child(time))
        });
        let mut strip = column()
            .debug_selector(|| "v-chat-progress".into())
            .flex_shrink_0()
            .w_full()
            .bg(rgb(p.panel))
            .border_t_1()
            .border_color(rgb(p.line));
        if pending {
            strip = strip.child(line.px(px(GUTTER)).h(px(28.)));
        } else {
            let action = t(if approval {
                "vibe.approval"
            } else if review {
                "vibe.changes"
            } else {
                "vibe.tasks"
            });
            let spoken = if compact && progress.deadline.is_some() {
                format!("{label}\n{}\n{action}", progress.agents)
            } else {
                format!("{label}\n{}\n{action}", progress.detail)
            };
            strip = strip.child(
                self.vbutton(
                    "v-progress-details".into(),
                    spoken.clone().into(),
                    cx,
                    move |s, _, cx| {
                        if approval {
                            s.vibe.open_setup(Requests);
                        } else {
                            s.navigate(if review { Changes } else { Tasks }, cx);
                        }
                    },
                )
                .native_tooltip(spoken)
                .w_full()
                .px(px(GUTTER))
                .h(px(if detailed { 46. } else { 30. }))
                .child(line.child(UiIcon::ChevronRight.render(p.muted))),
            );
        }
        // A read-only page advances with incoming output and other redraws. Only the
        // active chat needs to wake the whole window for its animation or clock.
        if self.vibe.navigation.still.get().is_none() {
            self.vibe.progress_due = if progress.animated {
                Some(now + 50)
            } else {
                progress.deadline.or(progress.started).map(|_| now + 1000)
            };
        }
        Some(strip)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, px};

    #[gpui::test]
    fn a_silent_agent_is_a_notice_that_opens_the_tasks_beside_the_usual_stop(
        cx: &mut TestAppContext,
    ) {
        use crate::ui_tests::{redraw, setup};
        use dgl_core::vibe::VibeQuiet;
        let (view, ui) = setup(cx);
        view.update(ui, |s, cx| {
            s.preview_vibe("chat", cx);
            let mut state = s.vibe.state().clone();
            state.approvals.clear();
            state.review_task.clear();
            state.status = "running".into();
            state.tasks.truncate(1);
            state.tasks[0].status = "running".into();
            state.tasks[0].wait.clear();
            state.tasks[0].quiet = Some(VibeQuiet {
                since: dgl_core::agent::now_ms() as f64 / 1000. - 700.,
                tool: false,
                alive: Some(true),
            });
            s.vibe.accept("Mac Studio", state, cx);
        });
        redraw(ui);
        view.read_with(ui, |s, _| {
            let p = s.vibe.state().progress.as_ref().unwrap();
            assert_eq!(p.phase, "vibe.no_response");
            // The clock keeps counting without the moving bar.
            assert!(!p.animated && s.vibe.progress_due.is_some());
        });
        assert!(ui.debug_bounds("v-progress-track").is_none());
        assert!(ui.debug_bounds("v-stop").is_some());
        super::super::tests::click(ui, "v-progress-details");
        view.read_with(ui, |s, _| {
            assert!(s.vibe.here.screen == super::Tasks);
        });
    }

    #[gpui::test]
    fn a_review_countdown_opens_the_blocking_copy_even_in_a_short_window(cx: &mut TestAppContext) {
        use crate::ui_tests::{redraw, setup};
        use dgl_core::vibe::{VibeChanges, VibeDecision};
        let (view, ui) = setup(cx);
        ui.simulate_resize(gpui::size(px(480.), px(300.)));
        view.update(ui, |s, cx| {
            s.preview_vibe("chat", cx);
            let mut state = s.vibe.state().clone();
            state.tasks.clear();
            state.approvals.clear();
            state.status = "waiting".into();
            state.review_task = "tabs".into();
            state.review_reason = "scope".into();
            state.decision = Some(VibeDecision {
                action: "apply".into(),
                deadline: dgl_core::agent::now_ms() as f64 / 1000. + 120.,
            });
            state.workspaces = ["blocking", "older"]
                .map(|id| VibeChanges {
                    id: id.into(),
                    status: "review".into(),
                    ..Default::default()
                })
                .to_vec();
            s.vibe.accept("Mac Studio", state, cx);
        });
        redraw(ui);
        view.read_with(ui, |s, _| {
            let p = s.vibe.state().progress.as_ref().unwrap();
            assert_eq!(p.phase, "vibe.wait_review");
            assert!(!p.animated && p.deadline.is_some() && s.vibe.progress_due.is_some());
        });
        super::super::tests::click(ui, "v-progress-details");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.sample_request["op"], "git");
            assert_eq!(s.vibe.sample_request["workspace"], "blocking");
        });
    }
}
