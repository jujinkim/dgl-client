//! Memory-only drafts. The core owns queueing and validates the captured destination again.
use super::*;
use dgl_core::{
    connection::{Completion, CompletionOutcome},
    flow::PaneTarget,
};
use unicode_segmentation::UnicodeSegmentation;

mod history;
use history::Page;
pub(super) use history::{History, PANEL_WIDTH};

pub(super) struct Composer {
    pub input: Entity<TextInput>,
    page: Page,
    target: Option<Destination>,
    pub pending: Option<Pending>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pending {
    Text { request: u64, enter: bool },
    Enter { request: u64 },
}
impl Pending {
    fn request(self) -> u64 {
        match self {
            Self::Text { request, .. } | Self::Enter { request } => request,
        }
    }
}

pub(super) fn complete(
    composers: &mut HashMap<TabId, Composer>,
    history: &mut History,
    dialog: &mut Option<Dialog>,
    tab: &Tab,
    selected: bool,
    result: &Completion,
    cx: &mut App,
) -> bool {
    let id = tab.id;
    let Some(composer) = composers.get_mut(&id) else {
        return false;
    };
    let claims = tab.terminal.read(cx).claims();
    if !composer.complete(
        history,
        result,
        Destination::capture(&tab.connection),
        selected,
        |target, bytes| {
            claims.before_input(&tab.connection);
            crate::cadence::wake();
            tab.connection
                .input(target.clone(), bytes)
                .map_err(|e| e.to_string())
        },
        cx,
    ) {
        return false;
    }
    if composer.pending.is_none() && composer.error.is_none() {
        composers.remove(&id);
        if matches!(dialog, Some(Dialog::Compose(tab)) if *tab == id) {
            *dialog = None;
        }
    }
    true
}

/// User-perceived characters: a Hangul syllable or an emoji counts once.
pub(super) fn char_count(text: &str) -> usize {
    text.graphemes(true).count()
}

#[derive(Clone)]
struct Destination {
    target: PaneTarget,
    session: Option<String>,
}
impl Destination {
    fn capture(connection: &Connection) -> Option<Self> {
        Some(Self {
            target: connection.target()?,
            session: connection.state().session.clone(),
        })
    }
    fn matches(&self, current: &Self) -> bool {
        self.session == current.session && self.target.same_input_destination(&current.target)
    }
}

impl Composer {
    fn submit(
        &mut self,
        text: &str,
        enter: bool,
        current: Option<Destination>,
        selected: bool,
        send: impl FnOnce(&PaneTarget, &str) -> Result<u64, String>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let result = (|| {
            if text.is_empty() {
                return Err(t("input.empty_text").into());
            }
            if text.len() > 65536 {
                return Err(t("input.too_large").into());
            }
            let destination = self
                .target
                .as_ref()
                .filter(|destination| {
                    selected
                        && current
                            .as_ref()
                            .is_some_and(|current| destination.matches(current))
                })
                .ok_or(t("input.send_cancelled_target_changed_draft_kept"))?;
            send(&destination.target, text)
        })();
        match result {
            Ok(request) => {
                self.pending = Some(Pending::Text { request, enter });
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn complete(
        &mut self,
        history: &mut History,
        result: &Completion,
        current: Option<Destination>,
        selected: bool,
        send_enter: impl FnOnce(&PaneTarget, Vec<u8>) -> Result<u64, String>,
        cx: &mut App,
    ) -> bool {
        let Some(pending) = self.pending.filter(|p| p.request() == result.request_id) else {
            return false;
        };
        let sent = result.outcome == CompletionOutcome::Sent && result.error.is_none();
        // The field stays read-only from submission through acknowledgement, so it still
        // contains the pre-paste original. Enter is a separate request and never saves again.
        if sent && matches!(pending, Pending::Text { .. }) {
            history.save(self.input.read(cx).content.clone());
        }
        let failure = || {
            result
                .error
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| t("input.send_unconfirmed").into())
        };
        self.pending = None;
        let error = if sent && matches!(pending, Pending::Text { enter: true, .. }) {
            // The paste has completed. Enter is a separate key request to the same destination.
            let next = current
                .as_ref()
                .filter(|current| {
                    selected
                        && self
                            .target
                            .as_ref()
                            .is_some_and(|original| original.matches(current))
                })
                .ok_or_else(|| t("input.cancelled_target_changed").to_string())
                .and_then(|destination| {
                    let bytes = dgl_core::input::TerminalKey::Enter
                        .encode(dgl_core::input::Modifiers::default(), false)
                        .expect("Enter must be encodable");
                    send_enter(&destination.target, bytes)
                });
            match next {
                Ok(request) => {
                    self.pending = Some(Pending::Enter { request });
                    return true;
                }
                Err(error) => Some(Self::enter_error(error)),
            }
        } else if sent {
            None
        } else if matches!(pending, Pending::Enter { .. }) {
            Some(Self::enter_error(failure()))
        } else {
            Some(tr!("input.send_failed_no_resend", failure()))
        };
        self.input.update(cx, |input, cx| {
            input.read_only = false;
            cx.notify();
        });
        if error.is_none() {
            self.input.update(cx, |input, cx| input.set_content("", cx));
            self.target = None;
        }
        self.error = error;
        true
    }

    /// The session this draft is aimed at: the one captured on open, else the live one.
    fn session<'a>(&'a self, current: Option<&'a str>) -> Option<&'a str> {
        self.target
            .as_ref()
            .and_then(|d| d.session.as_deref())
            .or(current)
    }

    fn enter_error(error: String) -> String {
        tr!("input.enter_failed_after_text", error)
    }
}

impl Desktop {
    pub(super) fn open_composer(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let id = tab.id;
        let target = Destination::capture(&tab.connection);
        let composer = self.composers.entry(id).or_insert_with(|| {
            let input = cx.new(TextInput::multiline);
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            Composer {
                input,
                page: Page::Editor,
                target: None,
                pending: None,
                error: None,
            }
        });
        composer.page = Page::Editor;
        if composer.pending.is_none() {
            composer.target = target;
        }
        self.launcher.opened = None;
        self.menu = None;
        self.dialog = Some(Dialog::Compose(id));
    }

    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Preview(preview)) = &self.dialog {
            preview.release(cx);
        }
        // Second-level settings pages return to their category; settings close.
        match self.dialog {
            Some(Dialog::AgentHooks(..)) if self.agents.hud.choices.take().is_some() => {
                cx.notify();
                return;
            }
            Some(Dialog::Preset(ref edit)) if edit.settings => {
                self.dialog = Some(Dialog::Settings);
                cx.notify();
                return;
            }
            Some(Dialog::LaunchEditor(_)) => {
                self.return_from_launch_editor();
                cx.notify();
                return;
            }
            Some(Dialog::TerminalFont) => {
                self.settings_back();
                cx.notify();
                return;
            }
            Some(Dialog::TabMenu(menu)) => self.tab_menu_closed(menu, cx),
            Some(Dialog::Settings) => {
                self.cancel_import_preview();
                self.clear_shortcut_drag();
            }
            _ => {}
        }
        if let Some(Dialog::Compose(id)) = self.dialog
            && let Some(composer) = self.composers.get_mut(&id)
        {
            if composer.back() {
                cx.notify();
                return;
            }
            // Preserve the visible draft without carrying an abandoned IME session into reopening.
            composer
                .input
                .update(cx, |input, cx| input.end_composition(cx));
        }
        self.dialog = None;
    }

    pub(super) fn send_composer(&mut self, enter: bool, cx: &mut Context<Self>) {
        let Some(Dialog::Compose(id)) = self.dialog else {
            return;
        };
        let selected = self.workspace.selected() == Some(id);
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let composer = self.composers.get_mut(&id).unwrap();
        if composer.page != Page::Editor
            || composer.pending.is_some()
            || composer.input.read(cx).is_composing()
        {
            return;
        }
        let text = composer.input.read(cx).content.to_string();
        composer.submit(
            &text,
            enter,
            Destination::capture(&tab.connection),
            selected,
            |target, text| {
                let bytes = tab
                    .terminal
                    .update(cx, |t, cx| t.prepare_paste(target, text, cx))?;
                // A user send: claim the window back first if another client took it.
                tab.terminal.read(cx).claims().before_input(&tab.connection);
                crate::cadence::wake();
                tab.connection
                    .input(target.clone(), bytes)
                    .map_err(|e| tr!("input.send_failed_draft_kept", e))
            },
        );
        composer.input.update(cx, |input, cx| {
            input.read_only = composer.pending.is_some();
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn render_composer(&self, id: TabId, cx: &mut Context<Self>) -> Div {
        let composer = &self.composers[&id];
        let palette = self.palette;
        let session = self.tabs.iter().find(|t| t.id == id).map(|tab| {
            let state = tab.connection.state();
            let name = composer
                .session(state.session.as_deref())
                .map(|s| hierarchy::session_name(&state.remote, s))
                .unwrap_or_else(|| t("common.select_session").into());
            format!("{} · {name}", hierarchy::display_text(&tab.host.alias))
        });
        let count = char_count(&composer.input.read(cx).content);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("composer-title")
                            .text_xl()
                            .child(t("input.compose_text"))
                            .native_tooltip(t("input.enter_hint")),
                    )
                    .when_some(session, |d, session| {
                        d.child(
                            div()
                                .debug_selector(|| "composer-session".into())
                                .text_sm()
                                .text_color(rgb(palette.muted))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(tr!("input.target_session", session)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(composer.input.clone())
                    .child(
                        div()
                            .debug_selector(|| "composer-count".into())
                            .flex()
                            .justify_end()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(tr!("input.character_count", count)),
                    ),
            )
            .when_some(composer.error.clone(), |d, error| {
                d.child(div().text_color(rgb(0xd63751)).child(error))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Composer, Destination, History, Pending, TextInput, char_count};
    use dgl_core::{
        Error,
        connection::{Completion, CompletionOutcome},
        flow::{Generation, PaneTarget},
    };
    use gpui::{App, AppContext};

    fn destination() -> Destination {
        Destination {
            session: Some("$1".into()),
            target: PaneTarget {
                connection: 1,
                pane_id: "%2".into(),
                generation: Generation {
                    connection: 1,
                    pane: 3,
                    size: 4,
                },
            },
        }
    }
    fn draft(cx: &mut App) -> Composer {
        Composer {
            page: super::Page::Editor,
            input: cx.new(|cx| {
                let mut i = TextInput::multiline(cx);
                i.set_content("한글\n초안 😀", cx);
                i
            }),
            target: Some(destination()),
            pending: None,
            error: None,
        }
    }
    fn result(request_id: u64, error: Option<Error>) -> Completion {
        Completion {
            value: None,
            request_id,
            outcome: if error.is_some() {
                CompletionOutcome::Failed
            } else {
                CompletionOutcome::Sent
            },
            error,
        }
    }
    fn complete_without_enter(
        composer: &mut Composer,
        history: &mut History,
        result: &Completion,
        cx: &mut App,
    ) -> bool {
        composer.complete(
            history,
            result,
            Some(destination()),
            true,
            |_, _| panic!("unexpected Enter"),
            cx,
        )
    }

    #[gpui::test]
    fn shows_the_captured_session_and_counts_user_perceived_characters(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut composer = draft(cx);
            assert_eq!(composer.session(Some("$9")), Some("$1"));
            composer.target = None;
            assert_eq!(composer.session(Some("$9")), Some("$9"));
            assert_eq!(composer.session(None), None);
        });
        assert_eq!(char_count(""), 0);
        assert_eq!(char_count("한글\n초안 😀"), 7);
        assert_eq!(char_count("👨‍👩‍👧e\u{301}"), 2);
    }

    #[gpui::test]
    fn rejects_empty_oversized_changed_and_missing_destinations_without_submitting(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut composer = draft(cx);
            let original = destination();
            let mut mutations = vec![None];
            for field in 0..6 {
                let mut changed = original.clone();
                match field {
                    0 => changed.session = Some("$2".into()),
                    1 => changed.target.connection += 1,
                    2 => changed.target.generation.connection += 1,
                    3 => changed.target.generation.pane += 1,
                    4 => changed.target.pane_id = "%9".into(),
                    _ => changed.session = None,
                }
                mutations.push(Some(changed));
            }
            for current in mutations {
                composer.submit("hello", true, current, true, |_, _| {
                    panic!("stale draft entered input queue")
                });
                assert!(composer.error.is_some());
                assert!(composer.pending.is_none());
            }
            composer.submit("hello", true, Some(original.clone()), false, |_, _| {
                panic!("inactive tab submitted")
            });
            for text in [String::new(), "한".repeat(21846)] {
                composer.submit(&text, true, Some(original.clone()), true, |_, _| {
                    panic!("invalid size submitted")
                });
                assert!(composer.error.is_some());
            }
            assert_eq!(composer.input.read(cx).content.as_ref(), "한글\n초안 😀");
        });
    }

    #[gpui::test]
    fn resize_allows_one_submission_and_only_matching_success_clears_the_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut composer = draft(cx);
            let mut history = History::new(10);
            let mut resized = destination();
            resized.target.generation.size += 9;
            let text = composer.input.read(cx).content.to_string();
            let mut calls = 0;
            composer.submit(&text, true, Some(resized.clone()), true, |_, text| {
                calls += 1;
                assert_eq!(text, "한글\n초안 😀");
                Ok(17)
            });
            composer.submit(&text, false, Some(resized), true, |_, _| {
                panic!("duplicate submitted")
            });
            assert_eq!(calls, 1);
            assert_eq!(
                composer.pending,
                Some(Pending::Text {
                    request: 17,
                    enter: true
                })
            );
            assert!(!complete_without_enter(
                &mut composer,
                &mut history,
                &result(16, None),
                cx
            ));
            assert_eq!(composer.input.read(cx).content.as_ref(), text);
            assert!(complete_without_enter(
                &mut composer,
                &mut history,
                &result(17, Some(Error::Network)),
                cx
            ));
            assert!(composer.error.is_some());
            assert_eq!(composer.input.read(cx).content.as_ref(), text);
            assert!(composer.pending.is_none());
            assert!(history.texts().is_empty());
            // A manual retry can fail synchronously; neither failure retries itself.
            composer.submit(&text, true, Some(destination()), true, |_, _| {
                Err("queue full".into())
            });
            assert_eq!(composer.error.as_deref(), Some("queue full"));
            assert!(composer.pending.is_none());
            composer.submit(&text, false, Some(destination()), true, |_, _| Ok(18));
            assert!(complete_without_enter(
                &mut composer,
                &mut history,
                &result(18, None),
                cx
            ));
            assert_eq!(history.texts(), [text.as_str()]);
            assert!(composer.input.read(cx).content.is_empty());
            assert!(composer.error.is_none());
        });
    }

    #[gpui::test]
    fn enter_waits_for_matching_text_success_and_its_own_completion(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut composer = draft(cx);
            let mut history = History::new(10);
            let text = composer.input.read(cx).content.to_string();
            composer.submit(&text, true, Some(destination()), true, |_, sent| {
                assert_eq!(sent, text);
                Ok(17)
            });
            composer.input.update(cx, |i, _| i.read_only = true);
            assert!(!complete_without_enter(
                &mut composer,
                &mut history,
                &result(16, None),
                cx
            ));
            let mut resized = destination();
            resized.target.generation.size += 1;
            let mut enters = 0;
            assert!(composer.complete(
                &mut history,
                &result(17, None),
                Some(resized.clone()),
                true,
                |target, bytes| {
                    enters += 1;
                    assert_eq!(target, &resized.target);
                    assert_eq!(bytes, b"\r");
                    Ok(18)
                },
                cx
            ));
            assert_eq!(enters, 1);
            assert_eq!(history.texts(), [text.as_str()]);
            history.save("saved in another tab".into());
            assert_eq!(composer.pending, Some(Pending::Enter { request: 18 }));
            assert_eq!(composer.input.read(cx).content.as_ref(), text);
            assert!(composer.input.read(cx).read_only);
            assert!(!complete_without_enter(
                &mut composer,
                &mut history,
                &result(17, None),
                cx
            ));
            composer.submit(&text, true, Some(destination()), true, |_, _| {
                panic!("duplicate text")
            });
            assert!(complete_without_enter(
                &mut composer,
                &mut history,
                &result(18, None),
                cx
            ));
            assert!(composer.pending.is_none());
            assert!(composer.input.read(cx).content.is_empty());
            assert_eq!(history.texts(), ["saved in another tab", text.as_str()]);
            assert!(!composer.input.read(cx).read_only);
        });
    }

    #[gpui::test]
    fn enter_failure_preserves_delivered_text_without_replaying(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for failure in 0..3 {
                let mut composer = draft(cx);
                let mut history = History::new(10);
                let text = composer.input.read(cx).content.to_string();
                composer.submit(&text, true, Some(destination()), true, |_, _| Ok(17));
                composer.input.update(cx, |i, _| i.read_only = true);
                assert!(composer.complete(
                    &mut history,
                    &result(17, None),
                    Some(destination()),
                    true,
                    |_, _| if failure == 0 {
                        Err("queue full".into())
                    } else {
                        Ok(18)
                    },
                    cx
                ));
                assert_eq!(history.texts(), [text.as_str()]);
                if failure != 0 {
                    let completion = if failure == 1 {
                        result(18, Some(Error::Network))
                    } else {
                        Completion {
                            value: None,
                            request_id: 18,
                            outcome: CompletionOutcome::Cancelled,
                            error: None,
                        }
                    };
                    assert!(complete_without_enter(
                        &mut composer,
                        &mut history,
                        &completion,
                        cx
                    ));
                }
                assert!(composer.pending.is_none());
                assert_eq!(composer.input.read(cx).content.as_ref(), text);
                assert!(!composer.input.read(cx).read_only);
                assert!(composer.error.as_ref().unwrap().contains("Enter"));
                assert!(!complete_without_enter(
                    &mut composer,
                    &mut history,
                    &result(17, None),
                    cx
                ));
                assert!(!complete_without_enter(
                    &mut composer,
                    &mut history,
                    &result(18, None),
                    cx
                ));
            }
        });
    }

    #[gpui::test]
    fn changed_destinations_after_text_and_unsent_completions_never_send_enter(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            for change in 0..8 {
                let mut composer = draft(cx);
                let mut history = History::new(10);
                let text = composer.input.read(cx).content.to_string();
                composer.submit(&text, true, Some(destination()), true, |_, _| Ok(17));
                let mut changed = destination();
                match change {
                    0 => changed.session = Some("$2".into()),
                    1 => changed.target.connection += 1,
                    2 => changed.target.generation.connection += 1,
                    3 => changed.target.generation.pane += 1,
                    4 => changed.target.pane_id = "%9".into(),
                    _ => {}
                }
                let mut completion = result(17, None);
                if change == 7 {
                    completion.outcome = CompletionOutcome::Cancelled;
                }
                assert!(composer.complete(
                    &mut history,
                    &completion,
                    (change != 5).then_some(changed),
                    change != 6,
                    |_, _| panic!("Enter sent to changed destination or after cancellation"),
                    cx
                ));
                assert!(composer.pending.is_none());
                assert_eq!(composer.input.read(cx).content.as_ref(), text);
                assert!(composer.error.is_some());
                assert_eq!(history.texts().is_empty(), change == 7);
            }
        });
    }
}
