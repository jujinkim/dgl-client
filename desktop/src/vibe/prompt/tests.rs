use super::*;
use crate::{
    ui_tests::{ordered_host, redraw, setup, setup_with_runtime},
    vibe::tests::click,
};
use gpui::{EntityInputHandler, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext};
use std::prelude::v1::test;

fn plan(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext, Entity<TextInput>) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("plan", cx);
        s.local.preferences.vibe_enter_sends = true;
    });
    redraw(ui);
    click(ui, "v-revise-proposal");
    let input = view.read_with(ui, |s, _| s.vibe.prompt.as_ref().unwrap().input.clone());
    (view, ui, input)
}

#[gpui::test]
fn revision_editor_wraps_scrolls_and_keeps_the_buttons_in_view(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.simulate_input("첫 줄");
    ui.simulate_keystrokes("enter");
    ui.simulate_input("둘째 줄");
    ui.simulate_keystrokes("shift-enter");
    let long = "계획 변경 • 日本語 ".repeat(500);
    ui.update(|w, cx| input.update(cx, |i, cx| i.replace_text_in_range(None, &long, w, cx)));
    redraw(ui);
    let written = format!("첫 줄\n둘째 줄\n{long}");
    for (width, height) in [(1440., 900.), (400., 300.), (840., 560.)] {
        ui.simulate_resize(size(px(width), px(height)));
        redraw(ui);
        let frame = ui.debug_bounds("v-prompt").unwrap();
        let button = ui.debug_bounds("v-yes").unwrap();
        let (bounds, bottom) = input.read_with(ui, |i, _| {
            assert_eq!(i.content.as_ref(), written);
            (i.text_bounds(), i.scroll_position())
        });
        assert!(
            frame.left() >= px(10.) && frame.right() <= px(width - 10.),
            "{frame:?}"
        );
        assert!(
            frame.top() >= px(10.) && frame.bottom() <= px(height - 10.),
            "{frame:?}"
        );
        assert!(bounds.bottom() < button.top() && button.bottom() < frame.bottom());
        assert!(bounds.size.width >= px(width.min(900.) - 80.), "{bounds:?}");
        assert!(
            bounds.size.height >= px(height.min(600.) - 155.),
            "{bounds:?}"
        );
        assert!(bottom > px(200.));
        ui.simulate_event(ScrollWheelEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(120.))),
            ..Default::default()
        });
        redraw(ui);
        assert_eq!(
            input.read_with(ui, |i, _| i.scroll_position()),
            bottom - px(120.)
        );
        assert_eq!(ui.debug_bounds("v-yes").unwrap(), button);
    }
    ui.simulate_keystrokes("cmd-enter");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.sample_request["op"], "revise");
        assert_eq!(s.vibe.sample_request["text"], written);
    });
}

#[gpui::test]
fn revision_survives_ime_focus_navigation_and_mode_changes_until_cancel(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.update(|w, cx| {
        assert!(input.focus_handle(cx).is_focused(w));
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "한", Some(1..1), w, cx)
        });
    });
    ui.simulate_keystrokes("enter ctrl-enter escape");
    ui.update(|w, cx| {
        input.update(cx, |i, cx| {
            assert!(i.is_composing());
            i.replace_text_in_range(None, "한글", w, cx);
        });
        w.focus(&view.read(cx).focus);
    });
    redraw(ui);
    ui.simulate_input("!");
    ui.simulate_keystrokes("shift-left");
    ui.simulate_resize(size(px(400.), px(300.)));
    redraw(ui);
    view.update(ui, |s, cx| s.switch_vibe(false, cx));
    redraw(ui);
    view.update(ui, |s, cx| s.switch_vibe(true, cx));
    redraw(ui);
    ui.update(|w, cx| {
        assert!(input.focus_handle(cx).is_focused(w));
        assert_eq!(input.read(cx).selection_range(), 6..7);
    });
    ui.simulate_input(" 수정");
    ui.simulate_resize(size(px(1440.), px(900.)));
    redraw(ui);
    view.update(ui, |s, cx| {
        s.vibe.go(Home);
        assert!(s.vibe.prompt.is_none());
        s.history_vibe(false, cx);
    });
    redraw(ui);
    ui.simulate_input(" 요청");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.prompt.as_ref().unwrap().input, input);
        assert_eq!(input.read(cx).content.as_ref(), "한글 수정 요청");
        assert_ne!(s.vibe.sample_request["op"], "revise");
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    click(ui, "v-revise-proposal");
    view.read_with(ui, |s, cx| {
        let next = &s.vibe.prompt.as_ref().unwrap().input;
        assert_ne!(*next, input);
        assert!(next.read(cx).content.is_empty());
    });
    click(ui, "v-no");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none() && s.vibe.hidden_prompts.is_empty())
    });
}

#[gpui::test]
fn stale_approval_or_unavailable_host_cannot_take_the_edit(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.simulate_input("keep");
    ui.simulate_keystrokes("shift-left");
    view.update(ui, |s, cx| {
        let original = s.vibe.state().clone();
        for case in [
            "busy", "offline", "run", "approval", "revision", "chat", "project",
        ] {
            let mut state = original.clone();
            state.version = s.vibe.state().version + 1;
            match case {
                "busy" => state.busy = true,
                "offline" => state.connected = false,
                "run" => state.run = "other".into(),
                "approval" => state.approvals[0].id = "other".into(),
                "revision" => state.approvals[0].revision += 1,
                "chat" => state.conversation = "different".into(),
                "project" => state.project = "1".into(),
                _ => unreachable!(),
            }
            s.vibe.accept("Mac Studio", state, cx);
            s.confirm_vibe(cx);
            let f = s.vibe.prompt.as_ref().unwrap();
            assert_eq!(f.input, input, "{case}");
            assert_eq!(input.read(cx).selection_range(), 3..4);
            assert!(f.notice(&s.vibe).is_some(), "{case}");
            assert!(s.vibe.sample_request.is_null(), "{case}");
        }
        s.vibe.accept("Mac Studio", original, cx);
    });
    redraw(ui);
    ui.simulate_input("ping");
    ui.simulate_keystrokes("ctrl-enter");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.sample_request["text"], "keeping");
        assert!(s.vibe.prompt.is_none());
    });
}

fn poll(view: &Entity<Desktop>, ui: &mut VisualTestContext) {
    view.update(ui, |s, cx| {
        s.vibe.tick = 0;
        s.poll_vibe(cx);
    });
    redraw(ui);
}

struct Live {
    runtime: Arc<tokio::runtime::Runtime>,
    conn: Arc<Connection>,
    runner: TestRunner,
    page: Value,
}

fn live(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext, Live) {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let (view, ui) = setup_with_runtime(cx, runtime.clone());
    ui.simulate_resize(size(px(1440.), px(900.)));
    let host = ordered_host("lab", None);
    let (conn, runner) = Connection::vibe_fixture(host.clone(), &runtime);
    let page = json!({"installed":true,"project":"p","conversation":"c",
        "projects":[{"id":"p","name":"P","revision":7}],
        "conversations":[{"id":"c","name":"C","revision":5}],
        "run":"r","status":"waiting","seq":1,
        "approvals":[{"id":"proposal","kind":"proposal","revision":4,"body":"Plan"}]});
    runner.reply(page.clone());
    view.update(ui, |s, cx| {
        s.local.hosts.push(host.clone());
        s.install_tab(host.clone(), conn.clone(), Default::default(), cx);
        // Keep the file explorer's initial read out of the receipt sequence.
        s.vibe.hide_left = true;
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.vibe.here = Place {
            host: "lab".into(),
            project: "p".into(),
            conversation: "c".into(),
            screen: Chat,
        };
    });
    poll(&view, ui);
    runner.reply(page.clone());
    poll(&view, ui);
    click(ui, "v-revise-proposal");
    (
        view,
        ui,
        Live {
            runtime,
            conn,
            runner,
            page,
        },
    )
}

#[gpui::test]
fn runner_rejection_keeps_the_same_editor_and_only_manual_retry_can_finish(
    cx: &mut TestAppContext,
) {
    let (
        view,
        ui,
        Live {
            runtime,
            conn,
            runner,
            mut page,
        },
    ) = live(cx);
    let input = view.read_with(ui, |s, _| s.vibe.prompt.as_ref().unwrap().input.clone());
    ui.simulate_input("one\ntwo");
    // The board has already advanced, but the desktop has not polled yet.
    page["seq"] = 2.into();
    runner.reply(page.clone());
    view.update(ui, |s, cx| {
        s.confirm_vibe(cx);
        assert!(s.vibe.pending_prompt(Some("lab")));
        s.confirm_vibe(cx);
        assert!(s.vibe.prompt.as_ref().unwrap().sending());
    });
    let request = runner.reply(json!({"installed":true,"error":"busy"}));
    assert_eq!(request["op"], "revise");
    assert_eq!(request["text"], "one\ntwo");
    assert_eq!(request["revision"], 4);
    poll(&view, ui);
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input, input);
        assert_eq!(f.notice(&s.vibe), Some(t("vibe.busy")));
        assert_eq!(input.read(cx).content.as_ref(), "one\ntwo");
    });
    assert_eq!(runner.reply(page.clone())["op"], "snapshot");
    poll(&view, ui);
    ui.simulate_input("!");
    click(ui, "v-yes");
    view.update(ui, |s, cx| s.switch_vibe(false, cx));
    page["approvals"] = json!([]);
    let retry = runner.reply(page.clone());
    assert_eq!(retry["text"], "one\ntwo!");
    assert_ne!(request["id"], retry["id"]);
    poll(&view, ui);
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.pending_prompt(None));
        assert!(s.vibe.hidden_prompts.is_empty());
        assert_eq!(s.vibe.state().ack, retry["id"]);
    });

    page["approvals"] = json!([{"id":"proposal","kind":"plan","revision":5}]);
    runner.reply(page.clone());
    view.update(ui, |s, cx| s.switch_vibe(true, cx));
    poll(&view, ui);
    click(ui, "v-revise-proposal");
    ui.simulate_input("held");
    conn.action(Action::CheckConnection).unwrap();
    assert!(conn.state().checking);
    click(ui, "v-yes");
    assert_eq!(runner.reply(page)["op"], "snapshot");
    let (replacement, _) = Connection::vibe_fixture(ordered_host("lab", None), &runtime);
    view.update(ui, |s, cx| {
        let state = s.vibe.state().clone();
        s.vibe.disconnect_host("lab", cx);
        s.vibe.connections.insert("lab".into(), replacement.clone());
        s.vibe.accept("lab", state, cx);
        let f = s.vibe.prompt.as_ref().unwrap();
        assert!(!f.current(&s.vibe));
        assert_eq!(f.input.read(cx).content.as_ref(), "held");
    });
    replacement.close();
}

#[gpui::test]
fn late_success_cannot_clear_edits_or_another_prompt(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.simulate_input("original");
    view.update(ui, |s, cx| {
        s.confirm_vibe(cx);
        // Even putting back exactly the text submitted is a new edit.
        input.update(cx, |i, cx| {
            i.set_content("newer", cx);
            i.set_content("original", cx);
        });
        s.switch_vibe(false, cx);
    });
    redraw(ui);
    view.update(ui, |s, cx| s.switch_vibe(true, cx));
    redraw(ui);
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input, input);
        assert!(!f.sending() && !f.current(&s.vibe));
        assert_eq!(input.read(cx).content.as_ref(), "original");
    });
    click(ui, "v-prompt-copy");
    ui.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "original"
        )
    });
    click(ui, "v-no");
    view.update(ui, |s, cx| s.preview_vibe("plan", cx));
    redraw(ui);
    click(ui, "v-revise-proposal");
    ui.simulate_input("submitted");
    let next = view.update(ui, |s, cx| {
        s.confirm_vibe(cx);
        let old = s.vibe.prompt.take().unwrap();
        s.form("revise", "message", old.command.clone(), cx);
        let next = s.vibe.prompt.as_ref().unwrap().input.clone();
        next.update(cx, |i, cx| i.set_content("submitted", cx));
        next
    });
    redraw(ui);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.prompt.as_ref().unwrap().input, next);
        assert_eq!(next.read(cx).content.as_ref(), "submitted");
    });
}

#[gpui::test]
fn prompt_success_requires_the_original_connection_receipt_and_chat(cx: &mut TestAppContext) {
    let (view, ui, _) = plan(cx);
    ui.simulate_input("plan");
    view.update(ui, |s, cx| {
        s.confirm_vibe(cx);
        let f = s.vibe.prompt.clone().unwrap();
        let Status::Sending { id, .. } = &f.status else {
            panic!("expected receipt")
        };
        let mut reply = s.vibe.state().clone();
        reply.ack = id.clone();
        reply.approvals.clear();
        assert!(!f.clone().finished("other host", f.connection, &reply, cx));
        assert!(!f.clone().finished(&f.host, Some((1, 2)), &reply, cx));
        for case in ["id", "run", "chat", "project", "busy", "offline", "error"] {
            let mut bad = reply.clone();
            match case {
                "id" => bad.ack = "another request".into(),
                "run" => bad.run = "other".into(),
                "chat" => bad.conversation = "other".into(),
                "project" => bad.project = "other".into(),
                "busy" => bad.busy = true,
                "offline" => bad.connected = false,
                "error" => bad.error = "rejected".into(),
                _ => unreachable!(),
            }
            assert!(
                !f.clone().finished(&f.host, f.connection, &bad, cx),
                "{case}"
            );
        }
        assert!(f.clone().finished(&f.host, f.connection, &reply, cx));
    });
}

#[gpui::test]
fn typed_question_and_project_name_survive_a_refused_submission(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.approvals[0].kind = "question".into();
        state.approvals[0].body = "Which file?".into();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    click(ui, "v-answer-qa");
    ui.simulate_input("answer");
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.connected = false;
        s.vibe.accept("Mac Studio", state.clone(), cx);
        s.confirm_vibe(cx);
        state.connected = true;
        state.approvals[0].revision += 1;
        s.vibe.accept("Mac Studio", state, cx);
        s.confirm_vibe(cx);
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), "answer");
        assert!(s.vibe.sample_request.is_null());
    });
    redraw(ui);
    click(ui, "v-no");
    view.update(ui, |s, cx| {
        s.form("rename", "name", json!({"op":"renameProject"}), cx);
        s.vibe.hosts.get_mut("Mac Studio").unwrap().busy = true;
    });
    redraw(ui);
    ui.simulate_input("project");
    ui.simulate_keystrokes("enter");
    view.update(ui, |s, cx| {
        let input = &s.vibe.prompt.as_ref().unwrap().input;
        assert_eq!(input.read(cx).content.as_ref(), "project");
        let state = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        state.busy = false;
        state.version += 1;
    });
    ui.simulate_keystrokes("enter");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.sample_request["text"], "project");
        assert!(s.vibe.prompt.is_none());
    });
}

#[gpui::test]
fn matching_approval_ids_on_two_hosts_keep_separate_inputs(cx: &mut TestAppContext) {
    let (view, ui, first) = plan(cx);
    ui.simulate_input("first");
    view.update(ui, |s, cx| {
        let state = s.vibe.state().clone();
        s.vibe.accept("Lab", state.clone(), cx);
        s.open_vibe("Lab".into(), state.project, Some(state.conversation), cx);
    });
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_none()));
    click(ui, "v-revise-proposal");
    ui.simulate_input("second");
    let second = view.update(ui, |s, cx| {
        let input = s.vibe.prompt.as_ref().unwrap().input.clone();
        s.history_vibe(false, cx);
        input
    });
    redraw(ui);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.prompt.as_ref().unwrap().input, first);
        assert_eq!(first.read(cx).content.as_ref(), "first");
    });
    click(ui, "v-yes");
    view.update(ui, |s, cx| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.sample_request["text"], "first");
        s.history_vibe(true, cx);
    });
    redraw(ui);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.prompt.as_ref().unwrap().input, second);
        assert_eq!(second.read(cx).content.as_ref(), "second");
    });
}

fn close_before_rejection(cx: &mut TestAppContext, escape: bool) {
    let (view, ui, Live { runner, page, .. }) = live(cx);
    let input = view.read_with(ui, |s, _| s.vibe.prompt.as_ref().unwrap().input.clone());
    ui.simulate_input("원문");
    ui.simulate_keystrokes("cmd-enter ctrl-enter");
    redraw(ui);
    if escape {
        ui.simulate_input(" 추가");
        ui.simulate_keystrokes("escape");
    } else {
        click(ui, "v-no");
    }
    redraw(ui);
    let id = view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert!(s.vibe.pending_prompt(Some("lab")));
        let f = &s.vibe.hidden_prompts[0];
        let Status::Sending { id, text, .. } = &f.status else {
            panic!()
        };
        assert_eq!(text.as_ref(), "원문");
        id.clone()
    });
    let request = runner.reply(json!({"installed":true,"error":"busy"}));
    assert_eq!(request["id"], id);
    assert_eq!(request["text"], "원문");
    poll(&view, ui);
    assert_eq!(runner.reply(page.clone())["op"], "snapshot");
    poll(&view, ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none() && !s.vibe.pending_prompt(None));
    });
    click(ui, "v-revise-proposal");
    let expected = if escape { "원문 추가" } else { "원문" };
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(input, f.input);
        assert_eq!(input.read(cx).content.as_ref(), expected);
        assert_eq!(f.notice(&s.vibe), Some(t("vibe.busy")));
    });
    assert_eq!(runner.reply(page.clone())["op"], "snapshot");
    poll(&view, ui);
    ui.simulate_input("!");
    click(ui, "v-yes");
    let retry = runner.reply(page);
    assert_eq!(retry["text"], format!("{expected}!"));
    assert_ne!(retry["id"], id);
    poll(&view, ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none() && s.vibe.hidden_prompts.is_empty());
    });
}

#[gpui::test]
fn close_during_send_keeps_the_rejected_draft(cx: &mut TestAppContext) {
    close_before_rejection(cx, false);
}

#[gpui::test]
fn escape_during_send_keeps_edits_made_before_rejection(cx: &mut TestAppContext) {
    close_before_rejection(cx, true);
}

#[gpui::test]
fn hidden_newer_edit_survives_success_even_when_the_approval_disappears(cx: &mut TestAppContext) {
    let (
        view,
        ui,
        Live {
            runner, mut page, ..
        },
    ) = live(cx);
    ui.simulate_input("sent");
    click(ui, "v-yes");
    ui.simulate_input(" later");
    click(ui, "v-no");
    click(ui, "v-revise-proposal");
    ui.simulate_keystrokes("ctrl-enter escape");
    redraw(ui);
    page["approvals"] = json!([]);
    assert_eq!(runner.reply(page.clone())["text"], "sent");
    poll(&view, ui);
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_none()));
    click(ui, "v-prompt-resume");
    ui.simulate_keystrokes("cmd-enter");
    redraw(ui);
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert!(!f.current(&s.vibe) && !f.sending());
        assert_eq!(f.input.read(cx).content.as_ref(), "sent later");
    });
    assert_eq!(runner.reply(page)["op"], "snapshot");
    click(ui, "v-prompt-copy");
    ui.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "sent later"
        )
    });
    click(ui, "v-no");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.hidden_prompts.is_empty() && s.vibe.prompt.is_none())
    });
}

#[gpui::test]
fn navigation_restores_expired_approvals_only_to_the_original_chat(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.simulate_input("draft");
    let original = view.update(ui, |s, cx| {
        let original = s.vibe.state().clone();
        s.open_vibe(
            "Mac Studio".into(),
            original.project.clone(),
            Some("other".into()),
            cx,
        );
        original
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        assert!(s.vibe.prompt.is_none() && s.vibe.hidden_approval().is_none());
        s.history_vibe(false, cx);
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input, input);
        assert!(!f.current(&s.vibe));
        s.vibe.accept("Mac Studio", original.clone(), cx);
    });
    for revision in [true, false] {
        view.update(ui, |s, cx| {
            s.switch_vibe(false, cx);
            let mut next = original.clone();
            if revision {
                next.approvals[0].revision += 1;
            } else {
                next.run = "replacement".into();
            }
            s.vibe.accept("Mac Studio", next, cx);
        });
        redraw(ui);
        view.update(ui, |s, cx| s.switch_vibe(true, cx));
        redraw(ui);
        ui.simulate_keystrokes("cmd-enter");
        redraw(ui);
        view.read_with(ui, |s, cx| {
            let f = s.vibe.prompt.as_ref().unwrap();
            assert_eq!(f.input, input);
            assert_eq!(input.read(cx).content.as_ref(), "draft");
            assert!(!f.current(&s.vibe));
            assert_ne!(s.vibe.sample_request["op"], "revise");
        });
    }
    click(ui, "v-no");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.hidden_prompts.is_empty() && s.vibe.prompt.is_none())
    });
}

#[gpui::test]
fn hidden_receipt_cannot_be_replayed_on_a_replacement_connection(cx: &mut TestAppContext) {
    let (
        view,
        ui,
        Live {
            runner,
            page,
            runtime,
            ..
        },
    ) = live(cx);
    ui.simulate_input("held");
    ui.simulate_keystrokes("cmd-enter escape");
    redraw(ui);
    let (replacement, next) = Connection::vibe_fixture(ordered_host("lab", None), &runtime);
    view.update(ui, |s, _| {
        s.tabs[0].connection = replacement.clone();
    });
    poll(&view, ui);
    for _ in 0..2 {
        assert_eq!(next.reply(page.clone())["op"], "snapshot");
        poll(&view, ui);
    }
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_none()));
    click(ui, "v-revise-proposal");
    ui.simulate_keystrokes("cmd-enter");
    redraw(ui);
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert!(!f.current(&s.vibe) && !f.sending());
        assert_eq!(f.input.read(cx).content.as_ref(), "held");
    });
    assert_eq!(next.reply(page.clone())["op"], "snapshot");
    assert_eq!(runner.reply(page.clone())["op"], "revise");
    assert_eq!(runner.reply(page)["op"], "snapshot");
    click(ui, "v-no");
    replacement.close();
}

#[gpui::test]
fn edited_registration_never_replaces_the_working_tab_or_its_history(cx: &mut TestAppContext) {
    let (view, ui, Live { runner, page, .. }) = live(cx);
    click(ui, "v-no");
    let tab = view.update(ui, |s, _| {
        s.vibe.open_setup(Projects);
        s.vibe.forward.push(Place::default());
        s.vibe.tabs.workspace.selected().unwrap()
    });
    redraw(ui);
    click(ui, "v-register");
    ui.simulate_input("/new");
    click(ui, "v-yes");
    ui.simulate_input("-edited");
    let reply = json!({"installed":true,"project":"new","conversation":"",
        "projects":[{"id":"p","name":"P","revision":7},{"id":"new","name":"New","path":"/new"}]});
    assert_eq!(runner.reply(reply)["op"], "register");
    poll(&view, ui);
    let check = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, cx| {
            let v = &s.vibe;
            assert_eq!(v.key(), "lab:p:c");
            assert_eq!(v.tabs.workspace.selected(), Some(tab));
            assert_eq!(v.tabs.pages[&tab].place.key(), "lab:p:c");
            assert!(v.back.is_empty() && v.forward.len() == 1);
            assert_eq!(v.setup, Some(Projects));
            assert_eq!(
                v.prompt.as_ref().unwrap().input.read(cx).content.as_ref(),
                "/new-edited"
            );
            assert_eq!(s.local.preferences.vibe_recent["lab"][0].id, "p");
        });
    };
    check(ui);
    let restore = runner.reply(page.clone());
    assert_eq!(restore["op"], "snapshot");
    assert_eq!(restore["project"], "p");
    assert_eq!(restore["conversation"], "c");
    poll(&view, ui);
    check(ui);
    click(ui, "v-no");
    click(ui, "v-setup-close");
    assert_eq!(runner.reply(page)["op"], "snapshot");
    poll(&view, ui);
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.switching_page() && s.vibe.key() == "lab:p:c")
    });
}

#[gpui::test]
fn first_character_after_blur_mode_or_window_switch_preserves_marked_korean(
    cx: &mut TestAppContext,
) {
    let (view, ui, input) = plan(cx);
    ui.update(|w, _| w.activate_window());
    let mut expected = String::new();
    for change in ["focus", "tab", "mode", "home", "window"] {
        ui.update(|w, cx| {
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "한", Some(0..1), w, cx);
                assert!(i.is_composing());
            });
        });
        match change {
            "focus" => ui.update(|w, cx| w.focus(&view.read(cx).focus)),
            "tab" => ui.simulate_keystrokes("tab shift-tab"),
            "mode" => {
                view.update(ui, |s, cx| s.switch_vibe(false, cx));
                redraw(ui);
                view.update(ui, |s, cx| s.switch_vibe(true, cx));
            }
            "home" => {
                view.update(ui, |s, _| s.vibe.go(Home));
                redraw(ui);
                view.update(ui, |s, cx| s.history_vibe(false, cx));
            }
            "window" => {
                ui.deactivate_window();
                ui.update(|w, _| w.activate_window());
            }
            _ => unreachable!(),
        }
        if change != "window" {
            redraw(ui);
        }
        ui.simulate_input("!");
        expected.push_str("한!");
        ui.update(|w, cx| {
            assert!(input.focus_handle(cx).is_focused(w), "{change}");
            assert_eq!(input.read(cx).content.as_ref(), expected, "{change}");
            assert_ne!(view.read(cx).vibe.sample_request["op"], "revise");
        });
    }
}

#[gpui::test]
fn small_revision_editor_keeps_error_text_and_actions_separate(cx: &mut TestAppContext) {
    let (view, ui, input) = plan(cx);
    ui.simulate_input("수정 사항");
    view.update(ui, |s, _| {
        s.vibe.prompt.as_mut().unwrap().status = Status::Failed(t("vibe.uncertain").repeat(6));
    });
    for (width, height) in [(400., 300.), (320., 220.), (280., 180.)] {
        ui.simulate_resize(size(px(width), px(height)));
        redraw(ui);
        let frame = ui.debug_bounds("v-prompt").unwrap();
        let field = input.read_with(ui, |i, _| i.text_bounds());
        let error = ui.debug_bounds("v-prompt-error").unwrap();
        assert!(
            field.size.height >= px(22.) && field.bottom() <= error.top(),
            "{field:?} {error:?}"
        );
        assert!(error.size.height >= px(16.), "{error:?}");
        for id in ["v-no", "v-yes"] {
            let b = ui.debug_bounds(id).unwrap();
            assert!(
                b.top() >= error.bottom() && b.bottom() < frame.bottom(),
                "{b:?} {frame:?}"
            );
            assert!(b.left() >= frame.left() && b.right() <= frame.right());
        }
    }
}

#[gpui::test]
fn registration_only_visits_a_matching_visible_form_once(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(800.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("plan", cx);
        s.vibe.open_setup(Projects);
    });
    redraw(ui);
    let original = view.read_with(ui, |s, _| s.vibe.key());
    for close in [true, false] {
        click(ui, "v-register");
        ui.simulate_input("/work");
        view.update(ui, |s, cx| {
            s.confirm_vibe(cx);
            if close {
                s.vibe.close_prompt(false);
            }
        });
        redraw(ui);
        view.read_with(ui, |s, _| {
            let v = &s.vibe;
            assert!(v.prompt.is_none() && v.hidden_prompts.is_empty());
            assert!(!v.switching_page());
            if close {
                assert_eq!(v.key(), original);
                assert!(v.back.is_empty() && v.setup == Some(Projects));
                assert!(v.state().approvals.iter().any(|a| a.id == "proposal"));
            } else {
                assert_eq!(v.state().selected().unwrap().path, "/work");
                assert_eq!(v.back.len(), 1);
                assert_eq!(v.back[0].key(), original);
                assert_eq!(v.setup, None);
            }
        });
    }
    click(ui, "v-back");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.key(), original));
}

#[gpui::test]
fn short_window_shows_the_question_error_and_both_actions(cx: &mut TestAppContext) {
    let (view, ui, _) = plan(cx);
    click(ui, "v-no");
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.approvals[0].kind = "question".into();
        state.approvals[0].body = "Which file?\n".repeat(40);
        s.vibe.accept("Mac Studio", state, cx);
        s.form(
            "Answer",
            "Answer",
            json!({"op":"decide","approval":"proposal","revision":0,"answer":true}),
            cx,
        );
        s.vibe.prompt.as_mut().unwrap().status = Status::Failed(t("vibe.uncertain").repeat(6));
    });
    for (width, height) in [(400., 300.), (320., 220.)] {
        ui.simulate_resize(size(px(width), px(height)));
        redraw(ui);
        let frame = ui.debug_bounds("v-prompt").unwrap();
        let error = ui.debug_bounds("v-prompt-error").unwrap();
        assert!(
            frame.top() >= px(10.) && frame.bottom() < px(height - 10.),
            "{frame:?}"
        );
        assert!(error.size.height >= px(16.), "{error:?}");
        for id in ["v-no", "v-yes"] {
            let b = ui.debug_bounds(id).unwrap();
            assert!(
                b.top() >= error.bottom() && b.bottom() < frame.bottom(),
                "{b:?} {frame:?}"
            );
        }
    }
}
