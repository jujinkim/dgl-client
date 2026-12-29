use super::*;
use crate::ui_tests::{ordered_host, redraw, scroll_detail_to, setup};
use gpui::{TestAppContext, VisualTestContext};
// The glob above also brings in the attribute of the same name from gpui.
use std::prelude::v1::test;

const TEXT: &str = "😀 @\"src/한글 日本語.rs\" 비밀 초안";
const KEY: &str = "lab:p:";

#[test]
fn draft_reference_cannot_name_a_credential_or_host_key() {
    use dgl_core::model::valid_id;
    assert!(valid_id("vibe-drafts"));
    assert!(!valid_id(REFERENCE));
    assert!(!REFERENCE.starts_with(&storage::trust_ref("")));
    assert_eq!(REFERENCE, "vibe:drafts:v1");
}

struct Fixture<'a> {
    view: Entity<Desktop>,
    ui: &'a mut VisualTestContext,
    vault: Arc<Memory>,
    now: Instant,
}
impl<'a> Fixture<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let (view, ui) = setup(cx);
        let vault = Arc::new(Memory::default());
        view.update(ui, |s, _| {
            s.local.hosts.push(ordered_host("lab", None));
            s.vibe.keeper.use_vault(vault.clone());
        });
        Self {
            view,
            ui,
            vault,
            // The window's own timer uses the real clock. It must never be ahead of this one.
            now: Instant::now() + Duration::from_secs(3600),
        }
    }
    fn update<T>(&mut self, change: impl FnOnce(&mut Desktop, &mut Context<Desktop>) -> T) -> T {
        self.view.update(self.ui, change)
    }
    fn write(&mut self, key: &str, text: &str) {
        self.update(|s, cx| {
            s.draft(key.into(), cx)
                .update(cx, |i, cx| i.set_content(text, cx))
        });
    }
    fn text(&mut self, key: &str) -> Option<String> {
        self.update(|s, cx| {
            let input = s.vibe.drafts.get(key)?;
            Some(input.read(cx).content.to_string())
        })
    }
    /// Starts whatever is due after this much time, and leaves it running.
    fn start(&mut self, after: Duration) {
        self.now += after;
        let now = self.now;
        self.update(|s, cx| s.tick_drafts(now, cx));
    }
    fn tick(&mut self, after: Duration) {
        self.start(after);
        redraw(self.ui);
    }
    /// Long enough for a change to be noticed and saved.
    fn settle(&mut self) {
        self.tick(LOOK);
        self.tick(SETTLE);
    }
    fn turn(&mut self, on: bool) {
        self.update(|s, cx| s.set_draft_restore(on, cx));
        redraw(self.ui);
    }
    fn on(&mut self) -> bool {
        self.update(|s, _| s.vibe.keeper.on())
    }
    fn choice(&mut self) -> Choice {
        let path = self.update(|s, _| s.vibe.keeper.path.clone());
        std::fs::read(path).map_or_else(
            |_| Choice::default(),
            |bytes| serde_json::from_slice(&bytes).unwrap(),
        )
    }
    fn saved(&self) -> Option<Saved> {
        let saved = self.vault.saved.lock().unwrap();
        saved
            .as_ref()
            .map(|text| serde_json::from_str(text).unwrap())
    }
    fn saved_texts(&self) -> Vec<String> {
        let drafts = self.saved().unwrap_or_default().drafts;
        drafts.into_iter().map(|d| d.text).collect()
    }
    fn fail(&self, error: Option<Error>) {
        *self.vault.error.lock().unwrap() = error;
    }
    fn writes(&self) -> usize {
        *self.vault.writes.lock().unwrap()
    }
    /// What the user was told since the last call.
    fn told(&mut self) -> usize {
        self.update(|s, _| {
            let count = s.snackbar.unread_count();
            s.snackbar.mark_read();
            count
        })
    }
    /// The same files and the same store, but nothing that was in memory.
    fn restart(&mut self) {
        let vault = self.vault.clone();
        self.update(|s, _| {
            let path = s.path.clone();
            s.vibe.drafts.clear();
            s.vibe.initial.clear();
            s.vibe.plans.clear();
            s.vibe.keeper = Keeper::load(&path);
            s.vibe.keeper.use_vault(vault);
        });
    }
    fn files_with(&mut self, text: &str) -> Vec<PathBuf> {
        let folder = self.update(|s, _| {
            s.save();
            s.path.parent().unwrap().to_owned()
        });
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.is_file()
                    && String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains(text)
            })
            .collect()
    }
}

#[gpui::test]
fn drafts_stay_in_memory_until_this_device_asks_for_a_sealed_copy(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.settle();
    f.update(|s, cx| s.flush_drafts(cx));
    assert!(!f.on() && f.choice() == Choice::default());
    assert!(f.saved().is_none() && f.writes() == 0);
    f.restart();
    f.settle();
    assert_eq!(f.text(KEY), None);
}

#[gpui::test]
fn a_restart_brings_back_the_whole_new_chat_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    let options =
        json!({"profile":{"agent":"Codex","model":"gpt-5","effort":"low"},"orchestrate":2});
    let selected = "😀 ".len().."😀 @\"src/한글 日本語.rs\"".len();
    f.write(KEY, TEXT);
    f.write("lab:q:", "다른 프로젝트");
    // Neither a reply in an existing chat nor blank text belongs to the copy.
    f.write("lab:p:c", "reply");
    f.write("lab:r:", " \n");
    f.update(|s, cx| {
        s.vibe.drafts[KEY].update(cx, |i, cx| i.restore_selection(selected.clone(), true, cx));
        s.vibe.initial.insert(KEY.into(), options.clone());
        s.vibe.plans.insert(KEY.into());
    });
    f.turn(true);
    assert!(f.on());
    assert_eq!(
        f.choice(),
        Choice {
            restore: true,
            cleanup: false
        }
    );
    assert_eq!(f.saved_texts(), [TEXT, "다른 프로젝트"]);
    // The settings, which can be shared, and the choice say nothing about the drafts.
    assert!(f.files_with("비밀 초안").is_empty());
    assert_eq!(f.files_with("\"restore\"").len(), 1);

    f.restart();
    f.settle();
    assert_eq!(f.text(KEY).as_deref(), Some(TEXT));
    assert_eq!(f.text("lab:q:").as_deref(), Some("다른 프로젝트"));
    assert_eq!((f.text("lab:p:c"), f.text("lab:r:")), (None, None));
    f.update(|s, cx| {
        let input = s.vibe.drafts[KEY].read(cx);
        assert_eq!(input.selection_range(), selected);
        assert_eq!(input.cursor_offset(), selected.start);
        assert_eq!(s.vibe.initial[KEY], options);
        assert!(s.vibe.plans.contains(KEY));
        assert!(!s.vibe.initial.contains_key("lab:q:") && !s.vibe.plans.contains("lab:q:"));
        assert!(s.vibe.has_new_draft("lab", "p", cx));
    });
    // Restoring is no change, and nothing was sent or shown because of it.
    assert_eq!(f.writes(), 1);
    assert_eq!(f.told(), 0);
}

#[gpui::test]
fn explicit_options_survive_without_text_or_a_composer_but_do_not_mark_the_project(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new(cx);
    let profile = json!({"profile":{"agent":"Codex","model":"gpt-5","effort":"low"}});
    let level = json!({"orchestrate":0});
    f.write(KEY, "");
    f.write("lab:blank:", " \n");
    f.update(|s, _| {
        let v = &mut s.vibe;
        v.initial.insert(KEY.into(), profile.clone());
        v.initial.insert("lab:q:".into(), level.clone());
        v.plans.insert("lab:r:".into());
        v.initial.insert("lab:empty:".into(), json!({}));
        v.initial.insert("lab:p:c".into(), profile.clone());
        v.plans.insert("lab:p:c".into());
        v.plans.insert("removed:p:".into());
    });
    f.settle();
    assert!(f.saved().is_none());
    f.turn(true);
    assert_eq!(f.saved_texts(), ["", "", ""]);
    assert!(f.files_with("gpt-5").is_empty());
    f.restart();
    f.settle();
    f.update(|s, cx| {
        let v = &s.vibe;
        assert_eq!(v.initial.len(), 2);
        assert_eq!(v.initial[KEY], profile);
        assert_eq!(v.initial["lab:q:"], level);
        assert_eq!(v.plans.len(), 1);
        assert!(v.plans.contains("lab:r:"));
        for project in ["p", "q", "r"] {
            assert!(!v.has_new_draft("lab", project, cx));
        }
    });
    assert_eq!(f.writes(), 1);
    f.turn(false);
    assert!(f.saved().is_none());
}

#[gpui::test]
fn late_restore_respects_new_choices_even_if_plan_was_switched_back_off(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    for key in [KEY, "lab:q:", "lab:r:", "lab:s:"] {
        f.write(key, "old");
        f.update(|s, _| {
            s.vibe.initial.insert(key.into(), json!({"orchestrate":2}));
            s.vibe.plans.insert(key.into());
        });
    }
    f.turn(true);
    f.restart();
    f.start(LOOK);
    f.update(|s, cx| {
        s.vibe.initial.insert(KEY.into(), json!({"orchestrate":0}));
        s.vibe.plans.insert("lab:q:".into());
        s.vibe.mark_options_edited("lab:r:");
        s.vibe.plans.insert("lab:r:".into());
        s.vibe.mark_options_edited("lab:r:");
        s.vibe.plans.remove("lab:r:");
        s.draft("lab:s:".into(), cx).update(cx, |i, cx| {
            i.replace_range(0..0, "x", cx);
            i.replace_range(0..1, "", cx);
        });
    });
    redraw(f.ui);
    f.settle();
    f.update(|s, cx| {
        assert_eq!(s.vibe.initial.len(), 1);
        assert_eq!(s.vibe.initial[KEY], json!({"orchestrate":0}));
        assert_eq!(s.vibe.plans.len(), 1);
        assert!(s.vibe.plans.contains("lab:q:"));
        for project in ["p", "q", "r", "s"] {
            assert!(!s.vibe.has_new_draft("lab", project, cx));
        }
    });
    assert_eq!(f.saved_texts(), ["", ""]);
}

#[gpui::test]
fn text_from_before_the_answer_and_unknown_hosts_win_over_the_copy(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, "old");
    f.write("lab:q:", "kept");
    f.turn(true);
    f.restart();
    f.start(LOOK);
    f.write(KEY, "newer");
    redraw(f.ui);
    assert_eq!(f.text(KEY).as_deref(), Some("newer"));
    assert_eq!(f.text("lab:q:").as_deref(), Some("kept"));
    f.settle();
    assert_eq!(f.saved_texts(), ["newer", "kept"]);
    // A host that was removed takes its drafts out of the copy.
    f.update(|s, _| s.local.hosts.clear());
    f.restart();
    f.settle();
    assert_eq!((f.text(KEY), f.text("lab:q:")), (None, None));
    f.settle();
    assert!(f.saved().is_none());
}

#[gpui::test]
fn typing_saves_after_a_pause_and_at_the_latest_after_five_seconds(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.turn(true);
    let writes = f.writes();
    f.write(KEY, "a");
    f.tick(LOOK);
    f.tick(Duration::from_millis(600));
    assert_eq!(f.writes(), writes);
    f.tick(LOOK);
    assert_eq!(
        (f.writes(), f.saved_texts()),
        (writes + 1, vec!["a".into()])
    );
    // Steady typing. The first change is seen at the first look.
    for n in 0..10 {
        f.write(KEY, &format!("a{n}"));
        f.tick(LOOK);
        assert_eq!(f.writes(), writes + 1, "{n}");
    }
    f.write(KEY, "a10");
    f.tick(LOOK);
    assert_eq!(
        (f.writes(), f.saved_texts()),
        (writes + 2, vec!["a10".into()])
    );
    f.settle();
    assert_eq!(f.writes(), writes + 2);
}

#[gpui::test]
fn a_confirmed_message_leaves_the_copy_at_once_and_a_failed_one_stays(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.write("lab:q:", "other");
    f.turn(true);
    let reply = |f: &mut Fixture, ack: &str, error: &str| {
        f.update(|s, cx| {
            s.vibe.here.host = "lab".into();
            s.vibe.here.project = "p".into();
            s.vibe.here.conversation.clear();
            s.vibe
                .remember_send("sent".into(), Some(TEXT.into()), false, cx);
            let version = s.vibe.host_state("lab").version + 1;
            let state = VibeHostOverview {
                version,
                connected: true,
                installed: true,
                project: "p".into(),
                conversation: "created".into(),
                ack: ack.into(),
                error: error.into(),
                ..Default::default()
            };
            s.vibe.accept("lab", state, cx);
        });
        f.tick(Duration::ZERO);
    };
    reply(&mut f, "", "stale");
    f.settle();
    assert_eq!(f.saved_texts(), [TEXT, "other"]);
    reply(&mut f, "sent", "");
    assert_eq!(f.saved_texts(), ["other"]);
    f.restart();
    f.settle();
    assert_eq!(f.text(KEY), None);
}

#[gpui::test]
fn a_store_that_refuses_leaves_the_option_off_and_the_draft_in_memory(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.fail(Some(Error::Storage));
    f.turn(true);
    assert!(!f.on());
    assert!(!f.choice().restore);
    assert_eq!(f.told(), 1);
    assert_eq!(f.text(KEY).as_deref(), Some(TEXT));
    assert!(f.saved().is_none() && f.files_with("비밀 초안").is_empty());
    // It has to be turned on again. The cleanup of what may be left needs no click.
    f.fail(None);
    f.settle();
    assert!(!f.on() && f.saved().is_none());
    f.turn(true);
    assert!(f.on());
    // More than the store takes is refused as well, not cut and not written elsewhere.
    f.write(KEY, &"긴".repeat(MAX_BYTES));
    f.settle();
    assert_eq!(f.told(), 1);
    assert_eq!(f.saved_texts(), [TEXT]);
    assert_eq!(f.text(KEY).unwrap().chars().count(), MAX_BYTES);
}

#[gpui::test]
fn a_failed_save_is_told_once_and_tried_again_with_the_next_change(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, "first");
    f.turn(true);
    f.fail(Some(Error::Storage));
    f.write(KEY, "second");
    f.settle();
    assert_eq!(f.told(), 1);
    f.fail(None);
    f.settle();
    f.write(KEY, "third");
    f.settle();
    assert_eq!(f.saved_texts(), ["first"]);
    f.tick(RETRY);
    f.settle();
    assert_eq!(f.saved_texts(), ["third"]);
    assert_eq!(f.told(), 0);
}

#[gpui::test]
fn an_unreadable_copy_is_never_replaced(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.turn(true);
    let good = f.vault.saved.lock().unwrap().clone();
    f.restart();
    f.fail(Some(Error::Storage));
    f.tick(LOOK);
    f.write(KEY, "written meanwhile");
    f.settle();
    f.update(|s, cx| s.flush_drafts(cx));
    assert_eq!(*f.vault.saved.lock().unwrap(), good);
    assert_eq!(f.told(), 1);
    assert_eq!(f.text(KEY).as_deref(), Some("written meanwhile"));
    // The copy of a newer version is left alone too.
    let newer = r#"{"version":2,"drafts":[]}"#.to_owned();
    f.fail(None);
    *f.vault.saved.lock().unwrap() = Some(newer.clone());
    f.restart();
    f.settle();
    f.write(KEY, "again");
    f.settle();
    f.update(|s, cx| s.flush_drafts(cx));
    assert_eq!(*f.vault.saved.lock().unwrap(), Some(newer));
}

#[gpui::test]
fn turning_it_off_deletes_the_copy_and_keeps_what_is_open(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.turn(true);
    f.turn(false);
    assert!(!f.on() && f.saved().is_none());
    assert_eq!(f.choice(), Choice::default());
    assert_eq!(f.text(KEY).as_deref(), Some(TEXT));
    // A locked store is told, remembered and tried again by the next start.
    f.turn(true);
    f.fail(Some(Error::Storage));
    f.turn(false);
    assert!(!f.on());
    assert_eq!(
        f.choice(),
        Choice {
            restore: false,
            cleanup: true
        }
    );
    assert_eq!(f.told(), 1);
    assert_eq!(f.saved_texts(), [TEXT]);
    f.settle();
    assert_eq!(f.told(), 0);
    f.fail(None);
    f.restart();
    f.settle();
    assert!(f.saved().is_none() && f.choice() == Choice::default());
    // It was turned off, so that copy was not shown again either.
    assert_eq!(f.text(KEY), None);
}

#[gpui::test]
fn a_save_that_is_still_running_cannot_bring_a_deleted_copy_back(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, "first");
    f.turn(true);
    f.write(KEY, "second");
    f.tick(LOOK);
    f.start(SETTLE);
    f.turn(false);
    assert!(f.saved().is_none());
    assert_eq!(f.choice(), Choice::default());
    // Not even when its thread comes after the newer one.
    f.update(|s, _| {
        let store = s.vibe.keeper.store.clone();
        let late = store.run(1, Job::Write(sealed("late".into())));
        assert_eq!(late.unwrap_err(), Error::Cancelled);
    });
    assert!(f.saved().is_none());
}

#[gpui::test]
fn quitting_saves_the_last_words_and_finishes_a_cleanup(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, "first");
    f.turn(true);
    f.write(KEY, "last words");
    f.update(|s, cx| s.flush_drafts(cx));
    assert_eq!(f.saved_texts(), ["last words"]);
    let writes = f.writes();
    f.update(|s, cx| s.flush_drafts(cx));
    assert_eq!(f.writes(), writes);
    f.fail(Some(Error::Storage));
    f.turn(false);
    f.fail(None);
    f.update(|s, cx| s.flush_drafts(cx));
    assert!(f.saved().is_none() && f.choice() == Choice::default());
}

#[gpui::test]
fn closing_the_window_saves_what_was_just_typed(cx: &mut TestAppContext) {
    let vault = {
        let mut f = Fixture::new(cx);
        f.turn(true);
        f.write(KEY, "just typed");
        #[cfg(windows)]
        f.update(|_, cx| {
            std::rc::Rc::new(crate::windows_shutdown::Shutdown::default()).install(cx);
        });
        let vault = f.vault.clone();
        let Fixture { view, ui, .. } = f;
        drop(view);
        ui.update(|window, _| window.remove_window());
        ui.run_until_parked();
        vault
    };
    cx.run_until_parked();
    let saved = vault.saved.lock().unwrap().clone().unwrap();
    assert!(saved.contains("just typed"));
}

#[gpui::test]
fn the_setting_shows_the_choice_of_this_device(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.update(|s, _| s.open_settings(crate::settings::SettingsCategory::Agents));
    redraw(f.ui);
    scroll_detail_to(&f.view, f.ui, "vibe-draft-restore");
    crate::vibe::tests::click(f.ui, "vibe-draft-restore");
    assert!(f.on());
    assert_eq!(f.saved_texts(), [TEXT]);
    crate::vibe::tests::click(f.ui, "vibe-draft-restore");
    assert!(!f.on() && f.saved().is_none());
}

#[gpui::test]
fn send_confirmation_keeps_option_only_edits_and_retyped_identical_text(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.turn(true);
    for edit in [
        "model",
        "effort",
        "level",
        "plan",
        "same text",
        "restored plan",
    ] {
        f.write(KEY, TEXT);
        let options = f.update(|s, cx| {
            let v = &mut s.vibe;
            v.here.host = "lab".into();
            v.here.project = "p".into();
            v.here.conversation.clear();
            v.initial.insert(
                KEY.into(),
                json!({
                    "profile":{"agent":"Codex","model":"gpt-5","effort":"low"},"orchestrate":1
                }),
            );
            v.plans.insert(KEY.into());
            v.remember_send("send".into(), Some(TEXT.into()), true, cx);
            match edit {
                "model" => v.initial.get_mut(KEY).unwrap()["profile"]["model"] = "other".into(),
                "effort" => v.initial.get_mut(KEY).unwrap()["profile"]["effort"] = "high".into(),
                "level" => v.initial.get_mut(KEY).unwrap()["orchestrate"] = 2.into(),
                "plan" => {
                    v.plans.remove(KEY);
                }
                "restored plan" => {
                    v.mark_options_edited(KEY);
                    v.plans.remove(KEY);
                    v.plans.insert(KEY.into());
                }
                "same text" => v.drafts[KEY].update(cx, |i, cx| {
                    i.replace_range(0..TEXT.len(), "", cx);
                    i.replace_range(0..0, TEXT, cx);
                }),
                _ => unreachable!(),
            }
            let options = v.initial[KEY].clone();
            v.accept(
                "lab",
                VibeHostOverview {
                    version: v.host_state("lab").version + 1,
                    connected: true,
                    installed: true,
                    project: "p".into(),
                    conversation: "created".into(),
                    ack: "send".into(),
                    ..Default::default()
                },
                cx,
            );
            assert!(v.sent.is_empty());
            assert_eq!(v.initial[KEY], options);
            assert_eq!(v.plans.contains(KEY), edit != "plan");
            options
        });
        assert_eq!(f.text(KEY).as_deref(), Some(TEXT), "{edit}");
        f.settle();
        let draft = f.saved().unwrap().drafts.pop().unwrap();
        assert_eq!(draft.text, TEXT, "{edit}");
        assert_eq!(draft.options, options);
        assert_eq!(draft.plan, edit != "plan");
    }
}

#[gpui::test]
fn clearing_the_text_during_send_keeps_the_remaining_choices_across_restart(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    f.turn(true);
    f.update(|s, cx| {
        let v = &mut s.vibe;
        v.here.host = "lab".into();
        v.here.project = "p".into();
        v.initial.insert(KEY.into(), json!({"orchestrate": 3}));
        v.plans.insert(KEY.into());
        v.remember_send("sent".into(), Some(TEXT.into()), true, cx);
        v.drafts[KEY].update(cx, |i, cx| i.set_content("", cx));
        v.accept(
            "lab",
            VibeHostOverview {
                version: 1,
                connected: true,
                installed: true,
                project: "p".into(),
                conversation: "created".into(),
                ack: "sent".into(),
                ..Default::default()
            },
            cx,
        );
        assert!(v.sent.is_empty());
    });
    f.settle();
    assert_eq!(f.saved_texts(), [""]);
    f.restart();
    f.settle();
    f.update(|s, cx| {
        assert_eq!(s.vibe.initial[KEY], json!({"orchestrate":3}));
        assert!(s.vibe.plans.contains(KEY));
        assert!(!s.vibe.has_new_draft("lab", "p", cx));
    });
}

#[gpui::test]
fn a_matching_receipt_alone_cannot_clear_a_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx);
    f.write(KEY, TEXT);
    for mismatch in [
        "host",
        "project",
        "offline",
        "error",
        "generation",
        "missing chat",
    ] {
        f.update(|s, cx| {
            let v = &mut s.vibe;
            v.here.host = "lab".into();
            v.here.project = "p".into();
            v.here.conversation.clear();
            v.remember_send("send".into(), Some(TEXT.into()), false, cx);
            let mut state = VibeHostOverview {
                version: v.host_state("lab").version + 1,
                connected: true,
                installed: true,
                project: "p".into(),
                conversation: "created".into(),
                ack: "send".into(),
                ..Default::default()
            };
            match mismatch {
                "host" => {
                    v.accept("other", state, cx);
                    assert!(v.sent.remove("lab").is_some());
                    return;
                }
                "project" => state.project = "q".into(),
                "offline" => state.connected = false,
                "error" => state.error = "stale".into(),
                "generation" => v.sent.get_mut("lab").unwrap().generation = Some(7),
                "missing chat" => state.conversation.clear(),
                _ => unreachable!(),
            }
            v.accept("lab", state, cx);
            assert!(v.sent.is_empty());
        });
        assert_eq!(f.text(KEY).as_deref(), Some(TEXT), "{mismatch}");
    }
}
