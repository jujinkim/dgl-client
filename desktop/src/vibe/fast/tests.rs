use super::*;
use crate::ui_tests::{redraw, setup};
use crate::vibe::tests::click;
use gpui::{TestAppContext, VisualTestContext};
// The glob above also brings in the attribute of the same name from gpui.
use std::prelude::v1::test;

const HOST: &str = "Mac Studio";

fn offered() -> BTreeMap<String, VibeFast> {
    serde_json::from_value(json!({
        "Codex":{"models":["gpt-5"],"model":"gpt-5","session":"s","applied":false},
        "Claude":{"models":["Sonnet"]}, "Grok":{}
    }))
    .unwrap()
}

/// The sample's running chat on a host with two providers that have Fast mode.
fn chat(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    assert!(ui.debug_bounds("v-fast").is_none());
    accept(&view, ui, |state| state.fast = offered());
    (view, ui)
}

fn accept(
    view: &Entity<Desktop>,
    ui: &mut VisualTestContext,
    change: impl FnOnce(&mut VibeHostOverview),
) {
    view.update(ui, |s, cx| {
        let mut state = s.vibe.host_state(HOST).clone();
        state.version += 1;
        change(&mut state);
        s.vibe.accept(HOST, state, cx);
        cx.notify();
    });
    redraw(ui);
}

/// Whether the open menu has this control. `debug_bounds` also remembers earlier frames.
fn offers(view: &Entity<Desktop>, ui: &mut VisualTestContext, id: &'static str) -> bool {
    view.update(ui, |s, cx| {
        let focus = s.vibe.navigation.button(&id.into(), cx);
        s.vibe.setup_modal.contains(&focus)
    })
}

fn request(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> Value {
    view.update(ui, |s, _| std::mem::take(&mut s.vibe.sample_request))
}

#[test]
fn notes_tell_a_saved_choice_from_what_the_provider_confirmed() {
    let fast = |applied, pending, model: &str| VibeFast {
        models: vec!["a".into()],
        applied,
        pending,
        model: model.into(),
        ..Default::default()
    };
    let paused = |applied, model| VibeFast {
        cooldown: true,
        ..fast(applied, false, model)
    };
    for (on, state, main, running, key) in [
        (false, fast(None, false, ""), "a", false, None),
        (
            true,
            fast(None, false, ""),
            "a",
            false,
            Some("vibe.fast_ready"),
        ),
        (
            true,
            fast(None, true, "a"),
            "a",
            true,
            Some("vibe.fast_next"),
        ),
        (
            true,
            fast(None, false, "a"),
            "a",
            true,
            Some("vibe.fast_checking"),
        ),
        (
            true,
            fast(Some(true), false, "a"),
            "a",
            true,
            Some("vibe.fast_applied"),
        ),
        (
            true,
            fast(Some(false), true, "a"),
            "a",
            true,
            Some("vibe.fast_waiting"),
        ),
        (
            false,
            fast(Some(true), true, "a"),
            "a",
            true,
            Some("vibe.fast_ending"),
        ),
        (
            false,
            fast(None, true, "a"),
            "a",
            true,
            Some("vibe.fast_ending"),
        ),
        (
            true,
            paused(Some(false), "a"),
            "a",
            true,
            Some("vibe.fast_cooldown"),
        ),
        // Display priority only: a reported cooldown wins even without an applied value.
        // The runner clears it when the task ends, though the provider's limit may go on.
        (
            true,
            paused(None, ""),
            "a",
            false,
            Some("vibe.fast_cooldown"),
        ),
        (
            true,
            paused(Some(true), "a"),
            "a",
            true,
            Some("vibe.fast_applied"),
        ),
        (false, paused(Some(false), "a"), "a", true, None),
        // Another provider can still take over, so its choice is not about the model in use.
        (
            true,
            fast(None, false, ""),
            "",
            true,
            Some("vibe.fast_ready"),
        ),
        (
            true,
            VibeFast::default(),
            "a",
            false,
            Some("vibe.fast_unavailable"),
        ),
    ] {
        assert_eq!(
            note(on, &state, main, running),
            key.map(|k| t(k).to_owned())
        );
    }
    let other = Some(tr!("vibe.fast_model", "b"));
    assert_eq!(note(true, &fast(None, false, ""), "b", false), other);
    assert_eq!(note(true, &fast(None, false, "b"), "a", true), other);
}

#[gpui::test]
fn each_provider_is_chosen_alone_and_claude_asks_before_its_first_use(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    click(ui, "v-fast");
    assert!(offers(&view, ui, "v-fast-Codex"));
    // Without a supported model there is nothing to choose.
    assert!(ui.debug_bounds("v-fast-Grok").is_none() && ui.debug_bounds("v-fast-Agy").is_none());
    click(ui, "v-fast-Codex");
    let q = request(&view, ui);
    assert_eq!(
        (&q["op"], &q["agent"], &q["enabled"], &q["session"]),
        (&json!("fast"), &json!("Codex"), &json!(true), &json!("s"))
    );
    assert!(!text(&q["run"]).is_empty());
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert!(s.vibe.fast_on("Codex") && !s.vibe.fast_on("Claude"));
        assert!(s.local.preferences.vibe_fast_consent.is_empty());
    });

    click(ui, "v-fast-Claude");
    view.read_with(ui, |s, _| {
        assert_eq!(
            s.vibe.prompt.as_ref().unwrap().context,
            t("vibe.fast_claude")
        );
    });
    click(ui, "v-no");
    assert!(request(&view, ui).is_null());
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.fast_on("Claude"));
        assert!(s.local.preferences.vibe_fast_consent.is_empty());
    });

    click(ui, "v-fast-Claude");
    // An answer streams on while the notice is being read.
    accept(&view, ui, |_| ());
    click(ui, "v-yes");
    let q = request(&view, ui);
    assert_eq!(
        (&q["agent"], &q["enabled"]),
        (&json!("Claude"), &json!(true))
    );
    // The core only takes the exact request of the snapshot.
    assert!(q.get("confirmed").is_none());
    view.read_with(ui, |s, _| {
        assert!(s.vibe.fast_on("Codex") && s.vibe.fast_on("Claude"));
        let saved = dgl_core::model::LocalState::decode(&std::fs::read(&s.path).unwrap()).unwrap();
        assert_eq!(saved.preferences.vibe_fast_consent[HOST], ["Claude"]);
    });
    for expected in [false, true] {
        click(ui, "v-fast-Claude");
        view.read_with(ui, |s, _| {
            assert!(s.vibe.prompt.is_none());
            assert_eq!(s.vibe.fast_on("Claude"), expected);
        });
    }

    // Support can end while the choice is on. It can only be taken back then.
    accept(&view, ui, |state| {
        state.fast.get_mut("Codex").unwrap().models.clear();
    });
    assert!(!offers(&view, ui, "v-fast-Codex"));
    click(ui, "v-fast-off-Codex");
    assert_eq!(request(&view, ui)["enabled"], false);
    assert!(!offers(&view, ui, "v-fast-off-Codex"));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none()));
}

#[gpui::test]
fn a_new_chat_keeps_its_choice_and_only_sends_supported_providers(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    click(ui, "v-nav-List");
    click(ui, "v-new");
    let key = view.read_with(ui, |s, _| s.vibe.key());
    click(ui, "v-fast");
    click(ui, "v-fast-Codex");
    click(ui, "v-fast-Claude");
    click(ui, "v-no");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.initial[&key], json!({"fast":{"Codex":true}}));
    });
    // Off is the default, so taking it back leaves no choice behind.
    click(ui, "v-fast-Codex");
    view.read_with(ui, |s, _| assert!(!s.vibe.initial.contains_key(&key)));
    click(ui, "v-fast-Codex");
    click(ui, "v-fast-Claude");
    click(ui, "v-yes");
    ui.simulate_keystrokes("escape");
    redraw(ui);

    click(ui, "v-project-Mac Studio-1");
    click(ui, "v-new");
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.fast_on("Codex") && !s.vibe.fast_on("Claude"))
    });
    click(ui, "v-back");
    click(ui, "v-back");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.key(), key);
        assert!(s.vibe.fast_on("Codex") && s.vibe.fast_on("Claude"));
    });

    accept(&view, ui, |state| {
        state.fast.get_mut("Codex").unwrap().models.clear();
    });
    view.update(ui, |s, cx| {
        s.vibe.drafts[&key].update(cx, |i, cx| i.set_content("first", cx));
        s.vibe.sample_request = Value::Null;
    });
    redraw(ui);
    click(ui, "v-send");
    let q = request(&view, ui);
    assert_eq!(q["initial"], json!({"fast":{"Claude":true}}));
    assert_eq!(q["text"], "first");
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.initial.contains_key(&key));
        assert!(!s.vibe.state().conversation.is_empty() && s.vibe.fast_on("Claude"));
    });
}

#[gpui::test]
fn the_menu_fits_small_windows_and_leaves_send_and_stop_alone(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    for (w, h) in [(1440., 900.), (840., 600.), (700., 520.), (400., 300.)] {
        ui.simulate_resize(size(px(w), px(h)));
        accept(&view, ui, |state| state.fast.clear());
        let fixed = ["v-stop", "v-send", "v-chat-body"].map(|id| ui.debug_bounds(id).unwrap());
        accept(&view, ui, |state| state.fast = offered());
        let now = ["v-stop", "v-send", "v-chat-body"].map(|id| ui.debug_bounds(id).unwrap());
        assert_eq!(now, fixed, "{w} x {h}");
        // The strip scrolls, and the keyboard brings the button into view.
        ui.update(|w, cx| w.focus(&view.read(cx).vibe.navigation.button(&"v-model".into(), cx)));
        ui.simulate_keystrokes("tab");
        redraw(ui);
        let chip = ui.debug_bounds("v-fast").unwrap();
        assert!(
            chip.left() >= fixed[2].left() && chip.right() <= fixed[0].left(),
            "{w} x {h}"
        );
        assert_eq!(chip.center().y, fixed[1].center().y);
        ui.simulate_keystrokes("enter");
        redraw(ui);
        let menu = ui.debug_bounds("v-setup-panel").unwrap();
        assert!(menu.left() >= px(0.) && menu.right() <= px(w) && menu.top() >= px(0.));
        assert!(menu.bottom() <= px(h));
        assert!(h < 600. || menu.bottom() <= chip.top());
        ui.simulate_keystrokes("escape");
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none()));
        assert_eq!(ui.debug_bounds("v-send").unwrap(), fixed[1]);
    }
}

#[gpui::test]
fn a_background_page_shows_its_own_choice(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    accept(&view, ui, |state| {
        state.fast.get_mut("Codex").unwrap().enabled = true;
    });
    view.update(ui, |s, _| {
        let mut open = s.vibe.host_state(HOST).clone();
        let mut other = VibeHostOverview::default();
        super::super::tabs::swap_chat(&mut open, &mut other);
        assert!(open.fast.is_empty() && other.fast["Codex"].enabled);
        assert!(s.vibe.fast_on("Codex"));
    });
}

#[gpui::test]
fn claude_consent_is_scoped_per_host_and_rejects_stale_host(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    // Prepare a second host with the same Fast-capable Claude model.
    view.update(ui, |s, cx| {
        let mut build = s.vibe.host_state(HOST).clone();
        build.version += 1;
        s.vibe.accept("Build", build, cx);
        cx.notify();
    });
    redraw(ui);

    // Open Claude consent on Mac Studio, then switch host before confirming.
    click(ui, "v-fast");
    click(ui, "v-fast-Claude");
    view.update(ui, |s, cx| {
        assert!(s.vibe.prompt.is_some());
        s.vibe.here.host = "Build".into();
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-yes");
    assert!(request(&view, ui).is_null());
    view.read_with(ui, |s, _| {
        assert!(s.local.preferences.vibe_fast_consent.is_empty());
        assert!(!s.vibe.fast_on("Claude"));
    });

    // Confirm on Mac Studio, then switch back to Build: Build must still ask for consent.
    view.update(ui, |s, cx| {
        // The refused notice has closed by itself, and the menu behind it is still open.
        assert!(s.vibe.prompt.is_none() && s.vibe.setup == Some(Fast));
        s.vibe.here.host = HOST.into();
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-fast-Claude");
    click(ui, "v-yes");
    assert_eq!(request(&view, ui)["agent"], "Claude");
    view.update(ui, |s, cx| {
        assert_eq!(s.local.preferences.vibe_fast_consent[HOST], ["Claude"]);
        assert!(!s.local.preferences.vibe_fast_consent.contains_key("Build"));
        s.vibe.here.host = "Build".into();
        s.vibe.setup = None;
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-fast");
    click(ui, "v-fast-Claude");
    view.read_with(ui, |s, _| {
        assert_eq!(
            s.vibe.prompt.as_ref().unwrap().context,
            t("vibe.fast_claude")
        );
    });
    click(ui, "v-no");
    assert!(request(&view, ui).is_null());
    view.read_with(ui, |s, _| {
        assert!(!s.local.preferences.vibe_fast_consent.contains_key("Build"));
    });
}

fn notice(view: &Entity<Desktop>, ui: &mut VisualTestContext) -> Option<String> {
    view.update(ui, |s, _| {
        s.snackbar.current.take().map(|bar| bar.request.message)
    })
}

/// A refused notice closes with an explanation. It leaves no consent, choice or request behind.
fn refused(view: &Entity<Desktop>, ui: &mut VisualTestContext, case: &str, reason: &str) {
    view.update(ui, |s, _| s.snackbar.current = None);
    click(ui, "v-yes");
    assert_eq!(notice(view, ui).as_deref(), Some(reason), "{case}");
    assert!(request(view, ui).is_null(), "{case}");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none(), "{case}");
        assert!(s.local.preferences.vibe_fast_consent.is_empty(), "{case}");
        assert!(!s.vibe.fast_on("Claude"), "{case}");
        assert!(
            s.vibe.initial.values().all(|o| o["fast"]["Claude"] != true),
            "{case}"
        );
    });
}

fn ask_claude(view: &Entity<Desktop>, ui: &mut VisualTestContext) {
    if view.read_with(ui, |s, _| s.vibe.setup != Some(Fast)) {
        click(ui, "v-fast");
    }
    // Opening the page itself asked for a snapshot.
    request(view, ui);
    click(ui, "v-fast-Claude");
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_some()));
}

#[gpui::test]
fn consent_that_cannot_be_saved_turns_nothing_on(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    let blocked = tempfile::tempdir().unwrap();
    let path = view.update(ui, |s, _| {
        s.local
            .preferences
            .vibe_fast_consent
            .insert("Build".into(), vec!["Claude".into()]);
        std::mem::replace(&mut s.path, blocked.path().to_path_buf())
    });
    for draft in [false, true] {
        if draft {
            ui.simulate_keystrokes("escape");
            redraw(ui);
            click(ui, "v-nav-List");
            click(ui, "v-new");
        }
        ask_claude(&view, ui);
        view.update(ui, |s, _| s.snackbar.current = None);
        click(ui, "v-yes");
        let failed = tr!("app.settings_save_failed", dgl_core::Error::Storage);
        assert_eq!(notice(&view, ui), Some(failed));
        assert!(request(&view, ui).is_null());
        view.read_with(ui, |s, _| {
            assert!(s.vibe.prompt.is_none() && !s.vibe.fast_on("Claude"));
            assert!(s.vibe.initial.is_empty());
            // Only the new consent is taken back.
            let agreed = &s.local.preferences.vibe_fast_consent;
            assert_eq!(agreed.len(), 1);
            assert_eq!(agreed["Build"], ["Claude"]);
        });
    }
    // Nothing was queued, and the next try has to ask again.
    view.update(ui, |s, _| s.path = path);
    accept(&view, ui, |_| ());
    view.read_with(ui, |s, _| assert!(!s.vibe.fast_on("Claude")));
    ask_claude(&view, ui);
    click(ui, "v-yes");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.fast_on("Claude"));
        assert_eq!(s.local.preferences.vibe_fast_consent[HOST], ["Claude"]);
    });
}

#[gpui::test]
fn a_notice_for_a_chat_that_changed_meanwhile_is_refused(cx: &mut TestAppContext) {
    type Change = fn(&mut VibeHostOverview);
    let (view, ui) = chat(cx);
    let original = view.read_with(ui, |s, _| s.vibe.host_state(HOST).clone());
    let stale = t("vibe.stale");
    let changes: [(&str, &str, Change); 11] = [
        ("project", stale, |s| s.project = "other".into()),
        ("chat", stale, |s| s.conversation = "other".into()),
        ("archived", stale, |s| {
            let id = s.conversation.clone();
            let chat = s.conversations.iter_mut().find(|c| c.id == id);
            chat.unwrap().archived = 1;
        }),
        ("run ended", stale, |s| {
            s.status.clear();
            s.run.clear();
        }),
        ("other run", stale, |s| s.run = "other".into()),
        ("stopping", stale, |s| s.status = "stopping".into()),
        ("session", stale, |s| {
            s.fast.get_mut("Claude").unwrap().session = "other".into();
        }),
        ("busy", stale, |s| s.busy = true),
        ("offline", stale, |s| s.connected = false),
        ("turn model", stale, |s| {
            s.fast.get_mut("Claude").unwrap().model = "Sonnet".into();
        }),
        ("support", t("vibe.fast_unavailable"), |s| {
            s.fast.get_mut("Claude").unwrap().models.clear();
        }),
    ];
    for (case, reason, change) in changes {
        ask_claude(&view, ui);
        accept(&view, ui, change);
        refused(&view, ui, case, reason);
        let version = view.read_with(ui, |s, _| s.vibe.host_state(HOST).version);
        accept(&view, ui, |state| {
            *state = original.clone();
            state.version = version + 1;
        });
        // The refused request does not come back with the old page.
        assert!(request(&view, ui).is_null(), "{case}");
    }

    // The provider takes over with a model that has no Fast mode.
    ask_claude(&view, ui);
    let unsupported = |s: &mut VibeHostOverview| {
        s.fast.get_mut("Claude").unwrap().model = "Haiku".into();
    };
    accept(&view, ui, unsupported);
    let reason = tr!("vibe.fast_model", "Haiku");
    refused(&view, ui, "unsupported", &reason);
    // Then it does not even ask, also not after the costs were accepted.
    for agreed in [false, true] {
        view.update(ui, |s, _| {
            s.snackbar.current = None;
            if agreed {
                s.local
                    .preferences
                    .vibe_fast_consent
                    .insert(HOST.into(), vec!["Claude".into()]);
            }
        });
        click(ui, "v-fast-Claude");
        assert_eq!(notice(&view, ui).as_ref(), Some(&reason));
        assert!(request(&view, ui).is_null());
        view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_none()));
    }
}

#[gpui::test]
fn a_notice_for_a_new_chat_belongs_to_that_draft(cx: &mut TestAppContext) {
    let (view, ui) = chat(cx);
    click(ui, "v-nav-List");
    click(ui, "v-new");
    let (key, place) = view.read_with(ui, |s, _| (s.vibe.key(), s.vibe.here.clone()));
    let stale = t("vibe.stale");

    ask_claude(&view, ui);
    view.update(ui, |s, cx| {
        s.vibe.here.project = "other".into();
        cx.notify();
    });
    redraw(ui);
    refused(&view, ui, "project", stale);
    view.update(ui, |s, cx| {
        s.vibe.here = place;
        cx.notify();
    });
    redraw(ui);

    // The same page can hold another draft, such as a restored one.
    ask_claude(&view, ui);
    view.update(ui, |s, cx| {
        s.vibe.drafts[&key].update(cx, |i, cx| i.set_content("restored", cx));
    });
    redraw(ui);
    refused(&view, ui, "text", stale);
    ask_claude(&view, ui);
    view.update(ui, |s, _| {
        let options = json!({"profile":{"agent":"Claude","model":"Sonnet"}});
        s.vibe.initial.insert(key.clone(), options);
    });
    refused(&view, ui, "options", stale);
    view.update(ui, |s, _| s.vibe.initial.remove(&key));

    // The version moves on without the draft being touched.
    ask_claude(&view, ui);
    accept(&view, ui, |_| ());
    click(ui, "v-yes");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.initial[&key], json!({"fast":{"Claude":true}}));
        assert_eq!(s.local.preferences.vibe_fast_consent[HOST], ["Claude"]);
    });
}
