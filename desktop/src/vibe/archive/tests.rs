use super::*;
use crate::{
    ui_tests::{ordered_host, redraw, setup, setup_with_runtime},
    vibe::tests::click,
};
use gpui::{Bounds, TestAppContext, VisualTestContext, size};
// The glob above also brings in the attribute of the same name from gpui.
use std::prelude::v1::test;

const HOST: &str = "Mac Studio";

fn bounds(ui: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    ui.debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
}
/// Whether this frame has the button. The bounds of an earlier frame stay in the debug map.
fn shown(view: &Entity<Desktop>, ui: &mut VisualTestContext, id: &str) -> bool {
    view.read_with(ui, |s, _| {
        let id = id.to_owned().into();
        s.vibe.navigation.rendered_button(&id).is_some()
    })
}
fn preview<'a>(
    cx: &'a mut TestAppContext,
    screen: &str,
    width: f32,
    height: f32,
) -> (Entity<Desktop>, &'a mut VisualTestContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(width), px(height)));
    view.update(ui, |s, cx| s.preview_vibe(screen, cx));
    redraw(ui);
    (view, ui)
}
fn place(at: &Place) -> (String, String, String, bool) {
    (
        at.host.clone(),
        at.project.clone(),
        at.conversation.clone(),
        at.screen == Files,
    )
}
/// Replaces the sample's state the way a host answer would.
fn answer(
    view: &Entity<Desktop>,
    ui: &mut VisualTestContext,
    change: impl FnOnce(&mut VibeHostOverview),
) {
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.version += 1;
        change(&mut state);
        s.vibe.accept(HOST, state, cx);
    });
    redraw(ui);
}

#[test]
fn completed_times_follow_the_device_clock_and_stay_empty_without_one() {
    let zone = |hours| jiff::tz::TimeZone::fixed(jiff::tz::offset(hours));
    let at = |text: &str| text.parse::<jiff::Timestamp>().unwrap();
    let time = |text: &str| Some(at(text).as_second() as f64 + 0.75);
    let seoul = at("2026-12-30T03:00:00Z").to_zoned_datetime(zone(9));
    let shown = |t, now: &jiff::ZonedDateTime| completed(t, now).unzip();
    let text = |s: &str| Some(s.to_owned());
    assert_eq!(
        shown(time("2026-03-04T05:06:07Z"), &seoul),
        (text("03.04 14:06"), text("2026-03-04 14:06:07"))
    );
    assert_eq!(
        shown(time("2025-03-04T05:06:07Z"), &seoul).0,
        text("25.03.04 14:06")
    );
    // The year is that of the device's zone, not of UTC.
    let turn = time("2025-12-31T15:30:00Z");
    assert_eq!(shown(turn, &seoul).0, text("01.01 00:30"));
    let london = seoul.with_time_zone(zone(0));
    assert_eq!(shown(turn, &london).0, text("25.12.31 15:30"));
    for none in [
        None,
        Some(0.),
        Some(-1.),
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(1e300),
    ] {
        assert!(completed(none, &seoul).is_none(), "{none:?}");
    }
}

#[gpui::test]
fn every_project_list_leaves_out_archived_chats_and_has_a_menu_per_project(
    cx: &mut TestAppContext,
) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| s.vibe.docks.left = Some(Explorer::Projects));
    for (panel, prefix) in [
        (None, "v"),
        (Some(Projects), "v-setup"),
        (Some(Switcher), "v-setup"),
    ] {
        view.update(ui, |s, _| match panel {
            Some(panel) => s.vibe.open_setup(panel),
            None => s.vibe.close_setup(),
        });
        redraw(ui);
        for chat in ["0", "1", "2"] {
            assert!(shown(&view, ui, &format!("{prefix}-c-{chat}")), "{chat}");
        }
        for chat in ["a0", "a1", "a2"] {
            assert!(
                !shown(&view, ui, &format!("{prefix}-c-{chat}")),
                "{panel:?} {chat}"
            );
        }
        for project in 0..4 {
            let row = bounds(ui, format!("{prefix}-project-{HOST}-{project}").leak());
            let menu = bounds(ui, format!("{prefix}-actions-{HOST}-{project}").leak());
            assert!(menu.left() >= row.right(), "{panel:?} {project}");
            assert!(row.top() <= menu.top() && menu.bottom() <= row.bottom());
        }
    }
}

#[gpui::test]
fn the_menu_opens_at_its_button_and_returns_to_the_list_it_came_from(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "projects", 1080., 840.);
    let button = |n| SharedString::from(format!("v-setup-actions-{HOST}-{n}"));
    let at = bounds(ui, button(0).to_string().leak());
    click(ui, button(0).to_string().leak());
    let popup = bounds(ui, "v-setup-panel");
    // It is measured from inside the border of the button.
    assert!((px(3.)..=px(4.)).contains(&(popup.top() - at.bottom())));
    assert!(popup.right() <= px(1080.));
    for id in ["v-archived-open", "v-auto-archive-open"] {
        let item = bounds(ui, id);
        assert!(popup.contains(&item.origin) && popup.contains(&item.bottom_right()));
    }
    let focused = |ui: &mut VisualTestContext, n| {
        let focus = view.read_with(ui, |s, _| s.vibe.navigation.rendered_button(&button(n)));
        ui.update(|w, _| focus.unwrap().is_focused(w))
    };
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(focused(ui, 0));
    // The keyboard reaches a project further down as well.
    let focus = view.read_with(ui, |s, _| s.vibe.navigation.rendered_button(&button(2)));
    ui.update(|w, _| w.focus(&focus.unwrap()));
    ui.simulate_keystrokes("enter");
    redraw(ui);
    click(ui, "v-archived-open");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(ArchivedChats));
        assert_eq!(
            s.project_heading("x"),
            format!("x  ·  {} / API Server", s.host_label(HOST))
        );
    });
    // Nothing is archived there.
    bounds(ui, "v-archived-empty");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(Projects));
        assert!(s.vibe.menu.is_none());
        assert_eq!(s.vibe.here.project, "0");
    });
    assert!(focused(ui, 2));
}

#[gpui::test]
fn reading_another_projects_archive_changes_nothing_in_the_workspace(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "edit", 1440., 900.);
    let workspace = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, cx| {
            let v = &s.vibe;
            let state = v.state();
            let docs: Vec<_> = v
                .docs
                .iter()
                .map(|(key, doc)| (key.clone(), doc.input.read(cx).content.to_string()))
                .collect();
            (
                (place(&v.here), v.tool, v.back.len(), docs),
                (
                    state.project.clone(),
                    state.conversation.clone(),
                    state.ack.clone(),
                    state.busy,
                    state.messages.clone(),
                ),
                (v.terminals.clone(), s.workspace.selected()),
                v.drafts[&v.key()].read(cx).content.to_string(),
                (v.requested.clone(), v.selecting.is_some(), v.sent.len()),
            )
        })
    };
    view.update(ui, |s, cx| {
        s.vibe.docks.left = Some(Explorer::Projects);
        let key = s.vibe.key();
        s.draft(key, cx)
            .update(cx, |i, cx| i.set_content("미전송 초안", cx));
    });
    redraw(ui);
    let before = workspace(ui);
    click(ui, format!("v-actions-{HOST}-1").leak());
    click(ui, "v-archived-open");
    view.read_with(ui, |s, _| {
        assert_eq!(
            s.vibe.sample_request,
            json!({"op":"archivedChats","project":"1"})
        );
    });
    assert!(shown(&view, ui, "v-archived-a3") && !shown(&view, ui, "v-archived-a0"));
    assert_eq!(workspace(ui), before);
    click(ui, "v-setup-close");
    assert_eq!(workspace(ui), before);
    // Only choosing a chat opens it, and the way back is kept.
    click(ui, format!("v-actions-{HOST}-1").leak());
    click(ui, "v-archived-open");
    click(ui, "v-archived-a3");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.key(), format!("{HOST}:1:a3"));
        assert!(s.vibe.archived() && s.vibe.setup.is_none() && s.vibe.menu.is_none());
        assert_eq!(place(s.vibe.back.last().unwrap()), before.0.0);
        let draft = s.vibe.drafts[&format!("{HOST}:0:0")].read(cx);
        assert_eq!(draft.content, "미전송 초안");
        assert!(s.vibe.dirty(cx));
    });
}

#[gpui::test]
fn the_archive_of_a_real_connection_has_its_own_receipt(cx: &mut TestAppContext) {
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
    let settings = json!({"main":{},"roles":{},"fallback":[]});
    let page = json!({"installed":true,"project":"p","conversation":"c",
        "projects":[{"id":"p","name":"P","revision":7,"settings":settings},
            {"id":"other","name":"Other","revision":3,"settings":settings}],
        "conversations":[{"id":"c","name":"C","revision":5},{"id":"old","name":"Old","archived":1}],
        "events":[{"seq":1,"kind":"user","body":"start"}],"seq":1,"status":"done"});
    let poll = |ui: &mut VisualTestContext| {
        view.update(ui, |s, cx| {
            s.vibe.tick = 0;
            s.poll_vibe(cx);
        });
        redraw(ui);
    };
    runner.reply(page.clone());
    view.update(ui, |s, cx| {
        s.local.hosts.push(host.clone());
        s.install_tab(host, conn.clone(), Default::default(), cx);
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.vibe.here = Place {
            host: "lab".into(),
            project: "p".into(),
            conversation: "c".into(),
            screen: Chat,
        };
        s.vibe.docks.left = Some(Explorer::Projects);
    });
    poll(ui);
    runner.reply(page.clone());
    poll(ui);
    view.update(ui, |s, cx| {
        s.draft("lab:p:c".into(), cx)
            .update(cx, |i, cx| i.set_content("draft", cx));
    });
    let same = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, cx| {
            let v = &s.vibe;
            assert_eq!(v.key(), "lab:p:c");
            assert_eq!(v.drafts["lab:p:c"].read(cx).content, "draft");
            assert!(v.requested.is_none() && v.selecting.is_none() && v.sent.is_empty());
            assert_eq!(v.state().messages.len(), 1);
            assert!(!v.state().busy);
            v.state().ack.clone()
        })
    };
    let ack = same(ui);
    let list = |chat: &str| {
        json!({"installed":true,"project":"other",
            "conversations":[{"id":chat,"name":"Past","archived":1,"lastCompletedAt":1.0}]})
    };
    click(ui, "v-actions-lab-other");
    click(ui, "v-archived-open");
    poll(ui);
    let read = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| s.vibe.menu.as_ref().unwrap().read.clone())
    };
    let first = read(ui).unwrap();
    assert!(!shown(&view, ui, "v-archived-past"));
    let request = runner.reply(list("past"));
    assert_eq!(
        request,
        json!({"op":"archivedChats","project":"other","id":first})
    );
    poll(ui);
    assert!(shown(&view, ui, "v-archived-past"));
    assert_eq!(same(ui), ack);

    // An action of the workspace goes ahead of a read that still waits. The list is then
    // read again with a new receipt.
    click(ui, "v-setup-close");
    click(ui, "v-actions-lab-other");
    click(ui, "v-archived-open");
    poll(ui);
    let waiting = read(ui).unwrap();
    assert!(waiting != first && !shown(&view, ui, "v-archived-past"));
    view.update(ui, |s, cx| {
        s.dispatch(
            s.vibe.state().version,
            json!({"op":"rename","text":"D"}),
            cx,
        )
        .unwrap();
    });
    poll(ui);
    assert!(read(ui).is_none());
    assert_eq!(runner.reply(page.clone())["op"], "rename");
    poll(ui);
    poll(ui);
    let second = read(ui).unwrap();
    assert!(second != waiting && !second.is_empty());
    // A reply for another project never fills this list.
    let mut foreign = list("foreign");
    foreign["project"] = "p".into();
    runner.reply(foreign);
    poll(ui);
    assert!(!shown(&view, ui, "v-archived-foreign"));
    click(ui, "v-archived-retry");
    poll(ui);
    assert_eq!(runner.reply(list("again"))["op"], "archivedChats");
    poll(ui);
    assert!(shown(&view, ui, "v-archived-again"));
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.project, "p");
        assert_eq!(s.vibe.state().project, "p");
        assert!(s.vibe.selecting.is_none());
    });

    // The same menu can edit an interval. Only Save selects the other project and only the
    // selection receipt authorizes the settings request carrying the original revision.
    click(ui, "v-setup-close");
    click(ui, "v-actions-lab-other");
    click(ui, "v-auto-archive-open");
    click(ui, "v-auto-archive-toggle");
    poll(ui);
    same(ui);
    click(ui, "v-auto-archive-save");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.selecting.is_some() && s.vibe.archive_changes.is_empty());
        assert_eq!(s.vibe.setup, Some(AutoArchive));
    });
    let mut other = page;
    other["project"] = "other".into();
    other["conversation"] = "d".into();
    other["conversations"] = json!([{"id":"d","name":"D"}]);
    let select = runner.reply(other.clone());
    assert_eq!(select["op"], "snapshot");
    assert_eq!(select["project"], "other");
    assert_eq!(select["latest"], true);
    poll(ui);
    assert!(!shown(&view, ui, "v-auto-archive-cancel"));
    assert!(!shown(&view, ui, "v-setup-close"));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.interval_saving()));
    other["projects"][1]["revision"] = 4.into();
    other["projects"][1]["settings"]["autoArchiveDays"] = 7.into();
    let save = runner.reply(other);
    assert_eq!(save["op"], "settings");
    assert_eq!(save["project"], "other");
    assert_eq!(save["projectRevision"], 3);
    assert_eq!(save["settings"]["autoArchiveDays"], 7);
    assert_ne!(save["id"], select["id"]);
    poll(ui);
    view.read_with(ui, |s, cx| {
        assert!(s.vibe.setup.is_none() && s.vibe.archive_changes.is_empty());
        assert_eq!(s.vibe.key(), "lab:other:d");
        assert_eq!(s.vibe.state().selected().unwrap().auto_archive_days(), 7);
        assert_eq!(s.vibe.drafts["lab:p:c"].read(cx).content, "draft");
    });
}

#[gpui::test]
fn an_archived_chat_runs_nothing_until_it_is_resumed(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| {
        s.vibe.docks.left = Some(Explorer::Projects);
        s.local.preferences.vibe_enter_sends = true;
    });
    redraw(ui);
    click(ui, format!("v-actions-{HOST}-0").leak());
    click(ui, "v-archived-open");
    click(ui, "v-archived-a1");
    const TEXT: &str = "이어서 할 일";
    let input = view.update(ui, |s, cx| {
        assert_eq!(s.vibe.key(), format!("{HOST}:0:a1"));
        assert!(s.vibe.archived() && !s.vibe.can_send());
        let input = s.draft(s.vibe.key(), cx);
        input.update(cx, |i, cx| i.set_content(TEXT, cx));
        input
    });
    redraw(ui);
    // Stopped, but it offers neither a message nor a restart.
    for id in ["v-send", "v-restart", "v-model", "v-draft-send"] {
        assert!(!shown(&view, ui, id), "{id}");
    }
    bounds(ui, "v-archived-note");
    let request = view.read_with(ui, |s, _| s.vibe.sample_request.clone());
    let focus = input.read_with(ui, |i, cx| i.focus_handle(cx));
    ui.update(|w, _| w.focus(&focus));
    for keys in [
        "enter".to_owned(),
        format!("{}-enter", platform::EDIT_MODIFIER),
    ] {
        ui.simulate_keystrokes(&keys);
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.vibe.sent.is_empty(), "{keys}"));
    }
    view.update(ui, |s, cx| {
        s.send_vibe(cx);
        for q in [
            json!({"op":"send","text":TEXT}),
            json!({"op":"restart"}),
            json!({"op":"send","text":"/btw test"}),
            json!({"op":"aside","text":TEXT}),
            json!({"op":"assign","task":"1"}),
            json!({"op":"decide","approval":"qa","revision":0,"approved":true}),
            json!({"op":"revise","text":TEXT}),
            json!({"op":"model","picker":"task:1"}),
        ] {
            assert!(s.dispatch(s.vibe.state().version, q, cx).is_none());
        }
        assert_eq!(s.vibe.sample_request, request);
        assert!(s.vibe.sent.is_empty());
        input.update(cx, |i, cx| i.set_content(TEXT, cx));
    });
    redraw(ui);
    // A page that was drawn before another device resumed the chat can't archive it again.
    let stale = view.read_with(ui, |s, _| s.archive_action(s.vibe.state().chat().unwrap()));
    click(ui, "v-resume-chat");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.sample_request, json!({"op":"archive"}));
        assert!(!s.vibe.archived() && s.vibe.can_send());
        assert_eq!(s.vibe.key(), format!("{HOST}:0:a1"));
        assert_eq!(input.read(cx).content, TEXT);
    });
    assert!(shown(&view, ui, "v-c-a1") && shown(&view, ui, "v-send"));
    ui.update(|w, cx| view.update(cx, |s, cx| stale(s, w, cx)));
    redraw(ui);
    view.read_with(ui, |s, _| assert!(!s.vibe.archived()));
    ui.update(|w, _| w.focus(&focus));
    ui.simulate_keystrokes(&format!("{}-enter", platform::EDIT_MODIFIER));
    redraw(ui);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.sample_request["op"], "send");
        assert_eq!(s.vibe.sample_request["text"], TEXT);
        assert!(input.read(cx).content.is_empty());
    });
}

#[gpui::test]
fn archiving_the_open_chat_keeps_its_draft_and_the_expanded_editor_offers_to_resume(
    cx: &mut TestAppContext,
) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, cx| {
        s.vibe.docks.left = Some(Explorer::Projects);
        let key = s.vibe.key();
        s.draft(key, cx)
            .update(cx, |i, cx| i.set_content("later", cx));
    });
    redraw(ui);
    assert!(shown(&view, ui, "v-c-0") && shown(&view, ui, "v-approve-qa"));
    click(ui, "v-chat-menu");
    click(ui, "v-archive");
    // The approval of the archived chat can be read but not answered.
    assert!(!shown(&view, ui, "v-c-0") && !shown(&view, ui, "v-approve-qa"));
    view.update(ui, |s, _| {
        assert!(s.vibe.archived());
        s.vibe.expanded_draft = Some(s.vibe.key());
        s.vibe.open_setup(EditDraft);
    });
    redraw(ui);
    assert!(!shown(&view, ui, "v-draft-send"));
    click(ui, "v-draft-resume");
    view.read_with(ui, |s, cx| {
        assert!(!s.vibe.archived());
        assert_eq!(s.vibe.drafts[&s.vibe.key()].read(cx).content, "later");
    });
    assert!(shown(&view, ui, "v-c-0"));
}

#[gpui::test]
fn automatic_archiving_starts_off_and_saves_one_to_fifteen_days(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| s.vibe.docks.left = Some(Explorer::Projects));
    redraw(ui);
    let open = |ui: &mut VisualTestContext| {
        click(ui, format!("v-actions-{HOST}-0").leak());
        click(ui, "v-auto-archive-open");
    };
    let days = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            s.vibe.state().selected().unwrap().auto_archive_days()
        })
    };
    let choice = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            s.vibe
                .menu
                .as_ref()
                .unwrap()
                .interval
                .as_ref()
                .unwrap()
                .days
        })
    };
    open(ui);
    assert_eq!(days(ui), 0);
    assert!(!shown(&view, ui, "v-auto-archive-7"));
    click(ui, "v-auto-archive-toggle");
    assert_eq!((choice(ui), days(ui)), (7, 0));
    let panel = bounds(ui, "v-setup-panel");
    for n in 1..=15 {
        let choice = bounds(ui, format!("v-auto-archive-{n}").leak());
        assert!(panel.contains(&choice.origin) && panel.contains(&choice.bottom_right()));
    }
    for n in [0, 16] {
        assert!(!shown(&view, ui, &format!("v-auto-archive-{n}")));
    }
    click(ui, "v-auto-archive-cancel");
    assert_eq!(days(ui), 0);
    view.read_with(ui, |s, _| assert!(s.vibe.sample_request.is_null()));
    for (before, after) in [(0, 15), (15, 1), (1, 0)] {
        open(ui);
        assert_eq!(choice(ui), before);
        if before == 0 || after == 0 {
            click(ui, "v-auto-archive-toggle");
        }
        if after > 0 {
            click(ui, format!("v-auto-archive-{after}").leak());
        }
        assert_eq!((choice(ui), days(ui)), (after, before));
        click(ui, "v-auto-archive-save");
        assert_eq!(days(ui), after);
        view.read_with(ui, |s, _| {
            assert_eq!(
                s.vibe.sample_request,
                json!({"op":"autoArchive","days":after})
            );
            assert!(s.vibe.setup.is_none() && s.vibe.archive_changes.is_empty());
        });
    }
}

#[gpui::test]
fn the_interval_of_another_project_is_changed_only_after_it_is_open(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "edit", 1440., 900.);
    view.update(ui, |s, cx| {
        s.vibe.docks.left = Some(Explorer::Projects);
        for key in [s.vibe.key(), format!("{HOST}:1:")] {
            s.draft(key, cx)
                .update(cx, |i, cx| i.set_content("kept", cx));
        }
    });
    redraw(ui);
    let workspace = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, cx| {
            let v = &s.vibe;
            (
                place(&v.here),
                v.back.len(),
                v.tool,
                v.terminal(),
                s.workspace.selected(),
                v.drafts[&v.key()].read(cx).content.to_string(),
                v.dirty(cx),
                v.state().clone(),
                v.sample_request.clone(),
            )
        })
    };
    let before = workspace(ui);
    let open = |ui: &mut VisualTestContext| {
        click(ui, format!("v-actions-{HOST}-1").leak());
        click(ui, "v-auto-archive-open");
    };
    for button in [
        "v-auto-archive-cancel",
        "v-setup-close",
        "v-auto-archive-save",
    ] {
        open(ui);
        if button != "v-auto-archive-save" {
            click(ui, "v-auto-archive-toggle");
        }
        assert_eq!(workspace(ui), before);
        click(ui, button);
        assert_eq!(workspace(ui), before);
    }
    open(ui);
    click(ui, "v-auto-archive-toggle");
    click(ui, "v-auto-archive-save");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.state().projects[0].auto_archive_days(), 0);
        assert_eq!(v.state().selected().unwrap().auto_archive_days(), 7);
        assert_eq!(v.here.project, "1");
        assert!(!v.here.conversation.is_empty());
        assert!(v.setup.is_none() && v.dirty(cx));
        assert_eq!(place(v.back.last().unwrap()), before.0);
        for key in [format!("{HOST}:0:0"), format!("{HOST}:1:")] {
            assert_eq!(v.drafts[&key].read(cx).content, "kept");
        }
    });
}

#[gpui::test]
fn identical_project_ids_on_two_hosts_do_not_share_an_interval(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, cx| {
        let mut other = s.vibe.state().clone();
        other.projects[0].settings["autoArchiveDays"] = 9.into();
        s.vibe.accept("Lab", other, cx);
        s.vibe.docks.left = Some(Explorer::Projects);
    });
    redraw(ui);
    let before = view.read_with(ui, |s, _| s.vibe.state().clone());
    for save in [false, true] {
        click(ui, "v-actions-Lab-0");
        click(ui, "v-auto-archive-open");
        click(ui, "v-auto-archive-11");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.here.host, HOST);
            assert_eq!(s.vibe.state(), &before);
            assert_eq!(
                s.vibe
                    .target_state()
                    .selected()
                    .unwrap()
                    .auto_archive_days(),
                9
            );
            assert!(s.vibe.sample_request.is_null());
        });
        if save {
            click(ui, "v-auto-archive-save");
        } else {
            ui.simulate_keystrokes("escape");
            redraw(ui);
            view.read_with(ui, |s, _| {
                assert!(s.vibe.setup.is_none());
                assert_eq!(s.vibe.target_host(), HOST);
            });
        }
    }
    view.read_with(ui, |s, _| {
        assert!(s.vibe.setup.is_none());
        assert_eq!(s.vibe.here.host, "Lab");
        assert_eq!(s.vibe.state().selected().unwrap().auto_archive_days(), 11);
        assert_eq!(s.vibe.host_state(HOST), &before);
    });
}

#[gpui::test]
fn stale_interval_controls_and_an_unconfirmed_selection_never_submit(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| s.vibe.docks.left = Some(Explorer::Projects));
    redraw(ui);
    click(ui, format!("v-actions-{HOST}-1").leak());
    click(ui, "v-auto-archive-open");
    let old = view.read_with(ui, |s, _| s.vibe.menu.clone().unwrap());
    click(ui, "v-auto-archive-toggle");
    view.update(ui, |s, cx| {
        s.save_auto_archive(&old, cx);
        let shown = s.vibe.menu.clone().unwrap();
        for field in ["host", "project", "generation", "handle", "days"] {
            let mut stale = shown.clone();
            let edit = stale.interval.as_mut().unwrap();
            match field {
                "host" => stale.host = "other".into(),
                "project" => stale.project = "0".into(),
                "generation" => edit.connection.1 += 1,
                "handle" => edit.connection.0 += 1,
                "days" => edit.days = 16,
                _ => unreachable!(),
            }
            s.save_auto_archive(&stale, cx);
        }
        assert!(s.vibe.sample_request.is_null());
        assert_eq!(s.vibe.here.project, "0");
    });
    answer(&view, ui, |state| state.projects[1].revision += 1);
    click(ui, "v-auto-archive-save");
    assert!(!shown(&view, ui, "v-auto-archive-save"));
    view.read_with(ui, |s, _| {
        assert!(s.vibe.sample_request.is_null());
        assert_eq!(s.vibe.here.project, "0");
    });
    click(ui, "v-auto-archive-cancel");
    for mismatch in [
        "receipt",
        "revision",
        "generation",
        "error",
        "project",
        "cancel",
    ] {
        view.update(ui, |s, cx| {
            s.preview_project_menu("auto-archive", cx);
            let edit = s.vibe.menu.as_mut().unwrap().interval.as_mut().unwrap();
            edit.days = 7;
            edit.step = Step::Selecting("select".into());
            if mismatch == "generation" {
                edit.connection.1 += 1;
            }
            s.vibe.selecting = Some(PageSelection {
                latest: true,
                receipt: Some("select".into()),
            });
            if mismatch == "cancel" {
                s.vibe.back_setup();
            }
        });
        answer(&view, ui, |state| {
            state.ack = "select".into();
            state.error.clear();
            match mismatch {
                "receipt" => state.ack = "other".into(),
                "revision" => state.projects[0].revision += 1,
                "error" => state.error = "conflict".into(),
                "project" => state.project = "1".into(),
                _ => (),
            }
        });
        view.update(ui, |s, _| {
            assert!(s.vibe.sample_request.is_null(), "{mismatch}");
            assert!(s.vibe.archive_changes.is_empty());
            if mismatch != "cancel" {
                assert!(matches!(
                    s.vibe
                        .menu
                        .as_ref()
                        .unwrap()
                        .interval
                        .as_ref()
                        .unwrap()
                        .step,
                    Step::Failed(_)
                ));
            }
            s.vibe.selecting = None;
            s.vibe.close_setup();
        });
    }
}

#[gpui::test]
fn uncertain_interval_saves_cannot_close_the_dialog_or_retry(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    for mismatch in [
        "ack",
        "generation",
        "days",
        "revision",
        "error",
        "disconnect",
    ] {
        view.update(ui, |s, cx| {
            s.preview_project_menu("auto-archive", cx);
            let edit = s.vibe.menu.as_mut().unwrap().interval.as_mut().unwrap();
            edit.days = 7;
            edit.step = Step::Saving("save".into());
            s.vibe.archive_changes.insert(
                HOST.into(),
                Change {
                    id: "save".into(),
                    project: "0".into(),
                    connection: (0, u64::from(mismatch == "generation")),
                    expected: Expected::Days {
                        days: 7,
                        revision: edit.revision,
                    },
                },
            );
            let mut older = s.vibe.state().clone();
            let mut busy = older.clone();
            busy.version += 1;
            busy.busy = true;
            s.vibe.accept(HOST, busy, cx);
            older.ack = "save".into();
            s.vibe.accept(HOST, older, cx);
            assert!(s.vibe.state().busy && s.vibe.interval_saving());
        });
        answer(&view, ui, |state| {
            state.busy = false;
            state.ack = "save".into();
            state.projects[0].settings["autoArchiveDays"] = 7.into();
            if mismatch != "revision" {
                state.projects[0].revision += 1;
            }
            match mismatch {
                "ack" => state.ack = "other".into(),
                "days" => state.projects[0].settings["autoArchiveDays"] = 15.into(),
                "error" => state.error = "conflict".into(),
                "disconnect" => state.connected = false,
                _ => (),
            }
        });
        answer(&view, ui, |state| {
            state.connected = true;
            state.error.clear();
            state.ack = "save".into();
            state.projects[0].settings["autoArchiveDays"] = 0.into();
        });
        view.read_with(ui, |s, _| {
            let expected = if mismatch == "error" {
                "conflict"
            } else {
                t("vibe.uncertain")
            };
            let edit = s.vibe.menu.as_ref().unwrap().interval.as_ref().unwrap();
            assert!(
                matches!(&edit.step, Step::Failed(reason) if reason == expected),
                "{mismatch}"
            );
            assert!(s.vibe.archive_changes.is_empty() && s.vibe.sample_request.is_null());
        });
        assert!(!shown(&view, ui, "v-auto-archive-save"));
        click(ui, "v-auto-archive-refresh");
        assert!(!shown(&view, ui, "v-auto-archive-7"));
        click(ui, "v-auto-archive-cancel");
    }
}

#[gpui::test]
fn state_marks_share_one_outline_and_one_centered_column(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| s.vibe.docks.left = Some(Explorer::Projects));
    let states = ["running", "done", "waiting", "failed", "stopped"];
    answer(&view, ui, |state| {
        state
            .conversations
            .extend(states.map(|name| VibeConversation {
                id: format!("mark-{name}"),
                name: name.into(),
                status: Some(name.into()),
                ..Default::default()
            }));
    });
    for theme in ["light", "dark"] {
        view.update(ui, |s, _| s.local.preferences.theme = theme.into());
        redraw(ui);
        let p = view.read_with(ui, |s, _| s.palette);
        assert_eq!(
            states.map(|state| status_mark_color(p, state)),
            [p.accent, p.muted, p.caution, p.danger, p.muted]
        );
        let mut centers = Vec::new();
        for state in states {
            let mark = bounds(ui, format!("v-c-mark-{state}-mark").leak());
            assert_eq!(mark.size, size(px(MARK), px(MARK)), "{state}");
            let name = bounds(ui, format!("v-c-mark-{state}-name").leak());
            assert_eq!(mark.center().y, name.center().y, "{state}");
            centers.push((mark.center().x, name.left()));
        }
        assert!(centers.windows(2).all(|c| c[0] == c[1]), "{centers:?}");
    }
    // The words behind the shapes differ, and so do their colors where the shape is alike.
    let p = view.read_with(ui, |s, _| s.palette);
    let mut words: Vec<_> = states.map(|s| status_style(p, s).1).into();
    words.sort();
    words.dedup();
    assert_eq!(words.len(), states.len());
}

#[gpui::test]
fn long_names_never_reach_the_time_and_a_missing_time_gives_its_room_back(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, _| s.vibe.docks.left = Some(Explorer::Projects));
    let now = dgl_core::agent::now_ms() as f64 / 1000.;
    let long = "아주 긴 대화 제목 with a long title ".repeat(12);
    let chats = [
        ("this", Some(now)),
        ("other", Some(now - 800. * 86_400.)),
        ("none", None),
    ];
    let add = |state: &mut VibeHostOverview, archived: u8| {
        state
            .conversations
            .extend(chats.map(|(id, time)| VibeConversation {
                id: format!("{id}{archived}"),
                name: long.clone(),
                status: Some("done".into()),
                last_completed_at: time,
                archived,
                ..Default::default()
            }));
    };
    answer(&view, ui, |state| {
        add(state, 0);
        add(state, 1);
    });
    let check = |ui: &mut VisualTestContext, prefix: &str, suffix: &str| {
        let mut ends = Vec::new();
        for (id, time) in chats {
            let id = format!("{prefix}{id}{suffix}");
            let row = bounds(ui, id.clone().leak());
            let name = bounds(ui, format!("{id}-name").leak());
            assert!(name.size.width > px(20.), "{id}");
            assert!(name.right() <= row.right(), "{id}");
            let date = ui.debug_bounds(format!("{id}-time").leak());
            assert_eq!(date.is_some(), time.is_some(), "{id}");
            if let Some(date) = date {
                assert!(name.right() <= date.left(), "{id}");
                assert!(date.right() <= row.right(), "{id}");
                // One line, not cut.
                assert!(date.size.height < row.size.height, "{id}");
                ends.push(date.right());
            } else {
                assert!(name.right() >= ends[0], "{id}");
            }
        }
        assert_eq!(ends[0], ends[1]);
    };
    for width in [1440., 680., 400.] {
        ui.simulate_resize(size(px(width), px(900.)));
        if width >= 1440. {
            view.update(ui, |s, _| s.vibe.close_setup());
            redraw(ui);
            check(ui, "v-c-", "0");
        }
        view.update(ui, |s, _| s.vibe.open_setup(Projects));
        redraw(ui);
        check(ui, "v-setup-c-", "0");
        view.update(ui, |s, cx| {
            s.vibe.close_setup();
            s.preview_project_menu("archived", cx);
        });
        redraw(ui);
        check(ui, "v-archived-", "1");
    }
    // Running again or failing keeps the time of the last answer.
    for status in ["running", "failed"] {
        ui.simulate_resize(size(px(1440.), px(900.)));
        answer(&view, ui, |state| {
            for chat in &mut state.conversations {
                chat.status = Some(status.into());
            }
        });
        view.update(ui, |s, _| s.vibe.close_setup());
        redraw(ui);
        check(ui, "v-c-", "0");
    }
}

#[gpui::test]
fn only_a_project_name_prefers_its_own_nonblank_first_message(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "chat", 1440., 900.);
    view.update(ui, |s, cx| {
        s.vibe.docks.left = Some(Explorer::Projects);
        for (key, text) in [
            ("Mac Studio:0:", "unfinished"),
            ("Mac Studio:1:3", "reply"),
            ("Mac Studio:1:", " \n\t"),
            ("another:1:", "foreign"),
        ] {
            s.draft(key.into(), cx)
                .update(cx, |i, cx| i.set_content(text, cx));
        }
        s.vibe.plans.insert("Mac Studio:1:".into());
        s.vibe
            .initial
            .insert("Mac Studio:1:".into(), json!({"orchestrate":2}));
    });
    for panel in [None, Some(Projects), Some(Switcher)] {
        let prefix = if panel.is_some() { "v-setup" } else { "v" };
        for (project, chat) in [("1", "3"), ("0", "")] {
            if let Some(panel) = panel {
                view.update(ui, |s, _| s.vibe.open_setup(panel));
            }
            redraw(ui);
            let id = format!("{prefix}-project-{HOST}-{project}");
            if panel.is_some() {
                // The manager can scroll the second project below its viewport.
                let focus = view.read_with(ui, |s, _| {
                    s.vibe.navigation.rendered_button(&id.into()).unwrap()
                });
                ui.update(|w, _| w.focus(&focus));
                ui.simulate_keystrokes("enter");
                redraw(ui);
            } else {
                click(ui, id.leak());
            }
            view.read_with(ui, |s, cx| {
                let v = &s.vibe;
                assert_eq!(v.key(), format!("{HOST}:{project}:{chat}"), "{panel:?}");
                assert_eq!(v.sample_request["latest"], !chat.is_empty());
                assert_eq!(v.drafts["Mac Studio:0:"].read(cx).content, "unfinished");
            });
        }
        click(ui, "v-c-1");
        view.read_with(ui, |s, _| assert_eq!(s.vibe.key(), "Mac Studio:0:1"));
    }
    click(ui, "v-actions-Mac Studio-0");
    click(ui, "v-archived-open");
    click(ui, "v-archived-a1");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.key(), "Mac Studio:0:a1"));
}

#[gpui::test]
fn a_first_message_marks_its_project_even_when_folded(cx: &mut TestAppContext) {
    let (view, ui) = preview(cx, "projects", 1080., 840.);
    let write = |ui: &mut VisualTestContext, chat: &str, text: &str| {
        view.update(ui, |s, cx| {
            s.draft(format!("{HOST}:{chat}"), cx)
                .update(cx, |i, cx| i.set_content(text, cx));
        });
        redraw(ui);
    };
    let marks = |ui: &mut VisualTestContext| {
        (0..4)
            .filter(|n| {
                ui.debug_bounds(format!("v-setup-draft-{HOST}-{n}").leak())
                    .is_some()
            })
            .collect::<Vec<_>>()
    };
    // A chat that exists already has its own draft, and blank text is none.
    write(ui, "1:3", "reply");
    write(ui, "2:", " \n");
    assert!(marks(ui).is_empty());
    // Project 0 is unfolded, project 2 is not.
    write(ui, "0:", "first");
    write(ui, "2:", "second");
    assert_eq!(marks(ui), [0, 2]);
    view.update(ui, |s, cx| {
        assert!(s.vibe.has_new_draft(HOST, "2", cx));
        s.vibe.drafts[&format!("{HOST}:2:")].update(cx, |i, cx| i.set_content("", cx));
        assert!(!s.vibe.has_new_draft(HOST, "2", cx) && s.vibe.has_new_draft(HOST, "0", cx));
    });
    for width in [680., 400.] {
        ui.simulate_resize(size(px(width), px(600.)));
        redraw(ui);
        let row = bounds(ui, format!("v-setup-project-{HOST}-0").leak());
        let mark = bounds(ui, format!("v-setup-draft-{HOST}-0").leak());
        let menu = bounds(ui, format!("v-setup-actions-{HOST}-0").leak());
        assert!(row.contains(&mark.origin) && mark.right() <= menu.left());
    }
}

#[gpui::test]
fn the_debug_sample_shows_every_new_page(cx: &mut TestAppContext) {
    for (screen, panel, ids) in [
        (
            "project-menu",
            Some(ProjectMenu),
            ["v-archived-open", "v-auto-archive-open"],
        ),
        (
            "archived",
            Some(ArchivedChats),
            ["v-archived-a0", "v-archived-a1"],
        ),
        (
            "auto-archive",
            Some(AutoArchive),
            ["v-auto-archive-toggle", "v-setup-close"],
        ),
        ("archived-chat", None, ["v-resume-chat", "v-chat-menu"]),
        ("drafts", Some(Projects), ["v-setup-c-0", "v-setup-new"]),
    ] {
        for (width, height) in [(1240., 800.), (400., 300.)] {
            let (view, ui) = preview(cx, screen, width, height);
            view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, panel, "{screen}"));
            for id in ids {
                assert!(shown(&view, ui, id), "{screen} {id} at {width}");
            }
            if panel.is_some() {
                let popup = bounds(ui, "v-setup-panel");
                if panel == Some(AutoArchive) {
                    click(ui, "v-auto-archive-toggle");
                    assert!(shown(&view, ui, "v-auto-archive-15"));
                    for button in ["v-auto-archive-cancel", "v-auto-archive-save"] {
                        let rect = bounds(ui, button);
                        assert!(
                            popup.contains(&rect.origin) && popup.contains(&rect.bottom_right())
                        );
                    }
                }
                assert!(
                    popup.left() >= px(0.) && popup.right() <= px(width),
                    "{screen}"
                );
                assert!(
                    popup.top() >= px(0.) && popup.bottom() <= px(height),
                    "{screen}"
                );
            }
        }
    }
}

#[test]
fn archive_changes_require_their_receipt_and_confirmed_value() {
    let mut state: VibeHostOverview = serde_json::from_value(json!({
        "installed":true,"project":"p","conversation":"c",
        "projects":[{"id":"p","settings":{"autoArchiveDays":7}}],
        "conversations":[{"id":"c","archived":0}]
    }))
    .unwrap();
    state.connected = true;
    let mut change = Change {
        id: "requested".into(),
        project: "p".into(),
        connection: (0, 0),
        expected: Expected::Chat {
            conversation: "c".into(),
            archived: 0,
        },
    };
    assert!(!change.confirmed(&state));
    state.ack = "requested".into();
    assert!(change.confirmed(&state));
    state.conversations[0].archived = 1;
    assert!(!change.confirmed(&state));
    change.expected = Expected::Days {
        days: 7,
        revision: 0,
    };
    assert!(!change.confirmed(&state));
    state.projects[0].revision += 1;
    assert!(change.confirmed(&state));
    state.projects[0].settings["autoArchiveDays"] = 0.into();
    assert!(!change.confirmed(&state));
}
