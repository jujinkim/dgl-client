use super::{
    Desktop, ImportSettings, Settings, Step, Value, VibeHostOverview, json, t, value_label,
};
use crate::ui_tests::{redraw, setup};
use crate::vibe::tests::click;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};

const HOST: &str = "Mac Studio";

fn roles(cx: &mut TestAppContext, w: f32, h: f32) -> (Entity<Desktop>, &mut VisualTestContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(w), px(h)));
    view.update(ui, |s, cx| s.preview_vibe("roles", cx));
    redraw(ui);
    (view, ui)
}

// Debug bounds can outlive a removed button. Check the modal's active controls.
fn enabled(view: &Entity<Desktop>, ui: &mut VisualTestContext, id: &'static str) -> bool {
    view.read_with(ui, |s, cx| {
        s.vibe
            .setup_modal
            .contains(&s.vibe.navigation.button(&id.into(), cx))
    })
}

fn update(
    view: &Entity<Desktop>,
    ui: &mut VisualTestContext,
    change: impl FnOnce(&mut VibeHostOverview),
) {
    view.update(ui, |s, cx| {
        let mut next = s.vibe.state().clone();
        next.version += 1;
        change(&mut next);
        s.vibe.accept(HOST, next, cx);
    });
    redraw(ui);
}

#[gpui::test]
fn candidates_are_local_and_comparing_or_cancelling_does_not_send(cx: &mut TestAppContext) {
    let (view, ui) = roles(cx, 1100., 760.);
    view.update(ui, |s, cx| {
        let mut other = s.vibe.state().clone();
        other.projects[1].id = "other".into();
        s.vibe.accept("Other account", other, cx);
    });
    update(&view, ui, |state| {
        state.projects[2].name = state.projects[1].name.clone();
        state.projects[3].settings["main"] = Value::Null;
    });
    let before = view.read_with(ui, |s, _| s.vibe.state().clone());
    click(ui, "v-import-project");
    for id in ["v-import-from-0", "v-import-from-3", "v-import-from-other"] {
        assert!(!enabled(&view, ui, id));
    }
    click(ui, "v-import-from-2");
    view.read_with(ui, |s, _| {
        let shown = &s.vibe.import.as_ref().unwrap().source;
        assert_eq!(shown.path, "/work/API Server");
        assert_eq!(shown.notice, t("vibe.import_same"));
        assert!(shown.items.iter().all(|row| row.state == "kept"));
    });
    assert!(!enabled(&view, ui, "v-import-apply"));
    click(ui, "v-import-source");
    click(ui, "v-import-from-1");
    assert!(enabled(&view, ui, "v-import-apply"));
    click(ui, "v-import-cancel");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(Settings));
        assert_eq!(s.vibe.category, Some(1));
        assert!(s.vibe.import.is_none() && s.vibe.sample_request.is_null());
        assert_eq!(s.vibe.state(), &before);
    });
    update(&view, ui, |state| state.projects.truncate(1));
    click(ui, "v-import-project");
    assert!(ui.debug_bounds("v-import-empty").is_some());
    assert!(!enabled(&view, ui, "v-import-from-1"));
    assert!(!enabled(&view, ui, "v-import-apply"));
}

#[gpui::test]
fn review_scrolls_in_the_same_frame_and_restores_keyboard_focus(cx: &mut TestAppContext) {
    for (w, h) in [(400., 300.), (680., 520.), (1240., 800.)] {
        let (view, ui) = roles(cx, w, h);
        let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
        let frame = bounds(ui, "v-setup-panel");
        let focus = |ui: &mut VisualTestContext, id: &'static str| {
            view.read_with(ui, |s, cx| s.vibe.navigation.button(&id.into(), cx))
        };
        let entry = focus(ui, "v-import-project");
        ui.update(|win, _| win.focus(&entry));
        ui.simulate_keystrokes("enter");
        redraw(ui);
        assert_eq!(frame, bounds(ui, "v-setup-panel"));
        let source = focus(ui, "v-import-from-1");
        for _ in 0..8 {
            if ui.update(|win, _| source.is_focused(win)) {
                break;
            }
            ui.simulate_keystrokes("tab");
            redraw(ui);
        }
        assert!(ui.update(|win, _| source.is_focused(win)));
        assert!(frame.contains(&bounds(ui, "v-import-from-1").center()));
        ui.simulate_keystrokes("space");
        redraw(ui);
        assert_eq!(frame, bounds(ui, "v-setup-panel"));
        let current = bounds(ui, "v-import-0-vibe.import_current");
        let next = bounds(ui, "v-import-0-vibe.import_next");
        if w == 400. {
            assert!(current.bottom() <= next.top(), "{current:?} {next:?}");
        } else if w == 1240. {
            assert!(current.right() <= next.left(), "{current:?} {next:?}");
        }
        assert!(next.right() <= frame.right());
        let apply = bounds(ui, "v-import-apply");
        assert!(apply.right() <= frame.right() && apply.bottom() <= frame.bottom());
        ui.simulate_keystrokes("end");
        redraw(ui);
        let last = bounds(ui, "v-import-item-5");
        assert!(
            last.bottom() <= apply.top() && last.top() >= frame.top(),
            "{w} {last:?} {apply:?}"
        );
        assert_eq!(apply, bounds(ui, "v-import-apply"));
        ui.simulate_keystrokes("home tab tab");
        redraw(ui);
        let confirm = focus(ui, "v-import-apply");
        assert!(ui.update(|win, _| confirm.is_focused(win)));
        ui.simulate_keystrokes("escape");
        redraw(ui);
        // Navigation drops handles for controls that were off screen for several frames.
        let source = focus(ui, "v-import-from-1");
        assert!(ui.update(|win, _| source.is_focused(win)));
        ui.simulate_keystrokes("escape");
        redraw(ui);
        let entry = focus(ui, "v-import-project");
        assert!(ui.update(|win, _| entry.is_focused(win)));
        view.read_with(ui, |s, _| assert!(s.vibe.sample_request.is_null()));
    }
}

#[gpui::test]
fn apply_uses_the_latest_version_and_replaces_only_the_compared_settings(cx: &mut TestAppContext) {
    let (view, ui) = roles(cx, 1100., 760.);
    update(&view, ui, |state| {
        state.projects[1].settings["roles"]["Docs"] = state.projects[1].settings["main"].clone();
        state.projects[0].settings["roles"]["Docs"] = state.projects[0].settings["main"].clone();
        state.projects[1].settings["main"] = json!({"agent":"Claude","model":"Sonnet","effort":""});
        state.conversations[0].profile = state.projects[0].settings["main"].clone();
    });
    click(ui, "v-import-project");
    click(ui, "v-import-from-1");
    let preview = view.read_with(ui, |s, _| s.vibe.import.as_ref().unwrap().source.clone());
    let rows: Vec<_> = preview
        .items
        .iter()
        .map(|i| (&*i.kind, &*i.name, &*i.state))
        .collect();
    assert_eq!(
        rows,
        [
            ("main", "", "changed"),
            ("role", "Docs", "changed"),
            ("role", "Review", "added"),
            ("role", "UX", "removed"),
            ("fallback", "1", "changed"),
            ("fallback", "2", "changed"),
            ("level", "", "changed"),
        ]
    );
    assert_eq!(
        value_label(&preview.items[0].next),
        format!("Claude · Sonnet · {}", t("vibe.default"))
    );
    assert_eq!(value_label(&preview.items[3].next), t("vibe.import_unset"));
    assert_eq!(
        value_label(&preview.items[6].next),
        format!("2  {}", t("vibe.level_2"))
    );
    update(&view, ui, |state| {
        state.projects[0].revision += 2;
        state.projects[0].settings["isolate"] = false.into();
        state.projects[0].settings["autoPlan"] = true.into();
        state.projects[0].settings["autoApply"] = false.into();
    });
    let before = view.read_with(ui, |s, _| s.vibe.state().clone());
    click(ui, "v-import-apply");
    view.read_with(ui, |s, _| {
        assert_eq!(
            s.vibe.sample_request,
            json!({"op":"importSettings","source":"1",
            "token":preview.token,"confirmed":true})
        );
        assert_eq!(s.vibe.setup, Some(Settings));
        assert_eq!(s.vibe.category, Some(1));
        let after = s.vibe.state();
        assert_eq!(after.version, before.version + 1);
        assert_eq!(after.ack, after.version.to_string());
        assert_eq!(after.conversations, before.conversations);
        assert_eq!(after.projects[1..], before.projects[1..]);
        let new = &after.projects[0].settings;
        for key in ["main", "roles", "fallback", "orchestrate", "discuss"] {
            assert_eq!(new[key], before.projects[1].settings[key]);
        }
        for key in ["isolate", "autoPlan", "autoApply"] {
            assert_eq!(new[key], before.projects[0].settings[key]);
        }
    });
    assert!(enabled(&view, ui, "v-picker-role:Review"));
    assert!(!enabled(&view, ui, "v-picker-role:UX"));
}

#[gpui::test]
fn discovery_updates_validation_but_changed_or_missing_sources_need_a_new_review(
    cx: &mut TestAppContext,
) {
    let (view, ui) = roles(cx, 1100., 760.);
    click(ui, "v-import-project");
    click(ui, "v-import-from-1");
    let preview = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| s.vibe.import.as_ref().unwrap().source.clone())
    };
    let shown = preview(ui);
    let agents = view.read_with(ui, |s, _| s.vibe.state().agents.clone());
    update(&view, ui, |state| {
        state.projects[1].name = "renamed".into();
        state.agents[0].models.clear();
    });
    assert!(!enabled(&view, ui, "v-import-apply"));
    let blocked = preview(ui);
    assert_eq!(
        (blocked.name, blocked.token),
        (shown.name.clone(), shown.token.clone())
    );
    assert_eq!(blocked.notice, t("vibe.import_blocked"));
    assert_eq!(blocked.items[0].error, t("vibe.model_error"));
    assert!(ui.debug_bounds("v-import-notice").is_some());
    update(&view, ui, |state| {
        state.agents = agents;
        state.busy = true;
    });
    assert_eq!(preview(ui), shown);
    assert!(!enabled(&view, ui, "v-import-apply"));
    view.read_with(ui, |s, _| {
        assert_eq!(
            s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
            t("vibe.busy")
        );
    });
    update(&view, ui, |state| state.busy = false);
    assert!(enabled(&view, ui, "v-import-apply"));
    update(&view, ui, |state| {
        state.projects[1].settings["main"]["effort"] = "high".into()
    });
    assert_eq!(preview(ui), shown);
    assert!(!enabled(&view, ui, "v-import-apply"));
    update(&view, ui, |state| {
        state.projects[1].settings["main"]["effort"] = "low".into()
    });
    assert!(!enabled(&view, ui, "v-import-apply"));
    click(ui, "v-setup-back");
    click(ui, "v-import-from-1");
    assert!(enabled(&view, ui, "v-import-apply"));
    update(&view, ui, |state| state.projects.retain(|p| p.id != "1"));
    assert!(!enabled(&view, ui, "v-import-apply"));
    view.read_with(ui, |s, _| {
        assert!(matches!(s.vibe.import.as_ref().unwrap().step, Step::Stale));
        assert!(s.vibe.sample_request.is_null());
    });
}

#[gpui::test]
fn disconnect_or_new_target_invalidates_a_review_even_if_the_source_returns(
    cx: &mut TestAppContext,
) {
    let (view, ui) = roles(cx, 1100., 760.);
    click(ui, "v-import-project");
    click(ui, "v-import-from-1");
    view.update(ui, |s, cx| {
        let next = s.vibe.state().clone();
        let review = s.vibe.import.as_ref().unwrap();
        let (target, token) = (review.target.clone(), review.source.token.clone());
        s.vibe.disconnect_host(HOST, cx);
        assert!(s.vibe.state().imports.is_empty());
        assert_eq!(s.vibe.state().error, t("vibe.offline"));
        assert_eq!(
            s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
            t("vibe.offline")
        );
        s.vibe.accept(HOST, next, cx);
        assert_eq!(
            s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
            t("vibe.stale")
        );
        s.apply_import(&target, &token, cx);
        assert!(s.vibe.sample_request.is_null());
    });
    redraw(ui);
    assert!(!enabled(&view, ui, "v-import-apply"));
    click(ui, "v-setup-back");
    click(ui, "v-import-from-1");
    assert!(enabled(&view, ui, "v-import-apply"));
    update(&view, ui, |state| state.project = "2".into());
    assert!(!enabled(&view, ui, "v-import-apply"));
}

#[gpui::test]
fn a_late_click_must_match_the_current_connection_and_comparison(cx: &mut TestAppContext) {
    let (view, ui) = roles(cx, 1100., 760.);
    click(ui, "v-import-project");
    click(ui, "v-import-from-1");
    view.update(ui, |s, cx| {
        let shown = s.vibe.import.as_ref().unwrap();
        let (target, token) = (shown.target.clone(), shown.source.token.clone());
        let mut old = target.clone();
        old.connection.1 += 1;
        s.apply_import(&old, &token, cx);
        s.apply_import(&target, "superseded", cx);
        s.vibe.import_not_ready();
        s.apply_import(&target, &token, cx);
        assert!(s.vibe.sample_request.is_null());
        assert_eq!(
            s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
            t("vibe.busy")
        );
        assert!(s.vibe.rechecking_import(HOST));
    });
    redraw(ui);
    assert!(!enabled(&view, ui, "v-import-apply"));
    view.update(ui, |s, cx| {
        // Rechecking reads the current overview even when its version did not change.
        let same = s.vibe.state().clone();
        s.vibe.accept(HOST, same, cx);
        assert!(!s.vibe.rechecking_import(HOST));
        assert!(s.vibe.sample_request.is_null());
    });
    redraw(ui);
    assert!(enabled(&view, ui, "v-import-apply"));
    view.update(ui, |s, cx| {
        let before = s.vibe.state().projects.clone();
        let shown = s.vibe.import.as_ref().unwrap();
        let (target, token) = (shown.target.clone(), shown.source.token.clone());
        s.apply_import(&target, &token, cx);
        assert!(s.vibe.import_saving());
        assert_eq!(s.vibe.state().projects, before);
        s.vibe.sample_request = Value::Null;
        s.apply_import(&target, &token, cx);
        assert!(s.vibe.sample_request.is_null());
    });
    redraw(ui);
    view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, Some(Settings)));
}

#[gpui::test]
fn an_old_receipt_or_host_error_cannot_complete_or_retry_an_import(cx: &mut TestAppContext) {
    let (view, ui) = roles(cx, 1100., 760.);
    click(ui, "v-import-project");
    for error in ["", "rejected"] {
        click(ui, "v-import-from-1");
        view.update(ui, |s, cx| {
            let mut older = s.vibe.state().clone();
            let review = s.vibe.import.as_mut().unwrap();
            review.step = Step::Saving("receipt".into());
            let (target, token) = (review.target.clone(), review.source.token.clone());
            s.apply_import(&target, &token, cx);
            let mut busy = older.clone();
            busy.version += 1;
            busy.busy = true;
            s.vibe.accept(HOST, busy, cx);
            older.ack = "receipt".into();
            s.vibe.accept(HOST, older, cx);
            assert!(s.vibe.import_saving() && s.vibe.state().busy);
        });
        redraw(ui);
        assert!(!enabled(&view, ui, "v-import-apply"));
        assert!(!enabled(&view, ui, "v-import-cancel"));
        update(&view, ui, |state| {
            state.ack = "unrelated".into();
            state.busy = false;
            state.error = error.into();
        });
        assert!(!enabled(&view, ui, "v-import-apply"));
        update(&view, ui, |state| state.ack = "receipt".into());
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.setup, Some(ImportSettings));
            assert_eq!(s.vibe.state().error, error);
            assert_eq!(
                s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
                if error.is_empty() {
                    t("vibe.uncertain")
                } else {
                    error
                }
            );
            assert!(matches!(
                s.vibe.import.as_ref().unwrap().step,
                Step::Failed(_)
            ));
            assert!(s.vibe.sample_request.is_null());
        });
        update(&view, ui, |state| state.error.clear());
        view.read_with(ui, |s, _| {
            assert_eq!(
                s.vibe.import_notice(s.vibe.import.as_ref().unwrap()),
                if error.is_empty() {
                    t("vibe.uncertain")
                } else {
                    error
                }
            );
        });
        click(ui, "v-setup-back");
    }
}
