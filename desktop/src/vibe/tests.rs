use super::{AuthKind, Credential, Desktop, HostProfile, Panel, Projects, platform};
use crate::ui_tests::{redraw, setup};
use gpui::{EntityInputHandler, Focusable, Modifiers, TestAppContext, VisualTestContext, px, size};
use std::{
    fs,
    time::{Duration, Instant},
};

pub(super) fn click(ui: &mut VisualTestContext, id: &'static str) {
    let center = ui
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    ui.simulate_click(center, Modifiers::default());
    redraw(ui);
}

#[gpui::test]
fn closing_the_last_file_keeps_the_editor_space_and_docked_draft(cx: &mut TestAppContext) {
    use super::{Chat, Files, Inspector};
    use gpui::{MouseButton, point};
    let (view, ui) = setup(cx);
    for theme in ["light", "dark"] {
        ui.simulate_resize(size(px(1440.), px(900.)));
        view.update(ui, |s, cx| {
            s.local.preferences.theme = theme.into();
            s.preview_vibe("chat", cx);
            s.vibe.docs.clear();
            s.vibe.files.clear();
            s.vibe.docks = Default::default();
            s.vibe.hide_left = false;
        });
        redraw(ui);
        let key = view.update(ui, |s, cx| {
            assert_eq!(s.vibe.tool, 0);
            assert!(!s.vibe.right_visible(1440.));
            assert!(s.vibe.left_visible(1440.));
            let key = s.vibe.key();
            s.vibe.drafts[&key].update(cx, |i, cx| i.set_content("draft", cx));
            key
        });
        let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
        // The chat takes all the room between the explorer and the tool rail.
        let chat = bounds(ui, "v-chat-body");
        assert_eq!(chat.left(), bounds(ui, "v-divider-0").right());
        assert_eq!(chat.right(), px(1440. - super::RAIL));
        let expanded = chat.size.width;
        click(ui, "v-entry-0");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.here.screen, Files);
            assert!(s.vibe.right_visible(1440.));
            assert_eq!(s.vibe.inspector(), Some(Inspector::Chat));
        });
        assert!(bounds(ui, "v-chat-body").size.width < expanded);
        let origin = bounds(ui, "v-divider-1").center();
        let dest = point(origin.x - px(42.), origin.y);
        ui.simulate_mouse_down(origin, MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_move(dest, MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_up(dest, MouseButton::Left, Modifiers::default());
        redraw(ui);
        let resized = bounds(ui, "v-chat-body").size.width;
        assert!(resized > px(340.));
        click(ui, "v-nav-Tasks");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.inspector(), Some(Inspector::Tasks))
        });
        assert!(ui.debug_bounds("v-max-0").is_none());
        assert!(ui.debug_bounds("v-max-1").is_none());
        click(ui, "v-nav-Tasks");
        view.read_with(ui, |s, _| assert!(!s.vibe.right_visible(1440.)));
        click(ui, "v-nav-Chat");
        click(ui, "v-tray-2");
        for (w, h, left, right) in [
            (840., 600., false, true),
            (400., 300., false, false),
            (1440., 900., true, true),
        ] {
            ui.simulate_resize(size(px(w), px(h)));
            redraw(ui);
            view.read_with(ui, |s, _| {
                assert_eq!(s.vibe.left_visible(w), left);
                assert_eq!(s.vibe.right_visible(w), right);
                assert_eq!(s.vibe.here.screen, Files);
                assert_eq!(s.vibe.tool, if h < 420. { 0 } else { 2 });
            });
            assert!(bounds(ui, "v-doc-edit").right() <= px(w));
            if right {
                assert!(bounds(ui, "v-stop").right() <= px(w));
            }
            if w == 840. {
                click(ui, "v-nav-Files");
                view.read_with(ui, |s, _| {
                    assert!(s.vibe.left_visible(w));
                    assert!(!s.vibe.right_visible(w));
                });
                click(ui, "v-nav-Chat");
                view.read_with(ui, |s, _| {
                    assert!(!s.vibe.left_visible(w));
                    assert!(s.vibe.right_visible(w));
                });
            }
        }
        assert_eq!(bounds(ui, "v-chat-body").size.width, resized);
        click(ui, "v-tray-2");
        let center = bounds(ui, "v-page-1");
        click(ui, "v-close-doc-src/connection.rs");
        view.read_with(ui, |s, cx| {
            assert_eq!(s.vibe.here.screen, Files);
            assert!(s.vibe.docs.is_empty());
            assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "draft");
        });
        assert_eq!(bounds(ui, "v-empty-files"), center);
        assert_eq!(bounds(ui, "v-chat-body").size.width, resized);
        click(ui, "v-empty-chat");
        view.read_with(ui, |s, _| assert_eq!(s.vibe.here.screen, Chat));
        assert_eq!(bounds(ui, "v-chat-body").size.width, expanded);
    }
}

#[test]
fn connection_status_distinguishes_deferred_hooks_and_intentional_removal() {
    for name in ["Codex", "Agy", "Claude", "Grok"] {
        let mut agent = super::VibeAgent {
            agent: name.into(),
            active: true,
            installed: true,
            ..Default::default()
        };
        let expected = if matches!(name, "Codex" | "Agy") {
            "vibe.turn_ready"
        } else {
            "vibe.ready"
        };
        assert_eq!(super::cli_status(&agent), super::t(expected));
        agent.active = false;
        agent.installed = false;
        agent.can_install = true;
        agent.error = Some(String::new());
        assert_eq!(super::cli_status(&agent), super::t("vibe.hook_removed"));
        agent.error = Some("check failed".into());
        assert_eq!(super::cli_status(&agent), "check failed");
    }
}

#[gpui::test]
fn agent_connection_review_keeps_changes_local_and_controls_visible(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(480.), px(480.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("settings", cx);
        let mut state = s.vibe.state().clone();
        state.agents[0] = super::VibeAgent {
            agent: "Codex".into(), token: Some("inspected".into()), can_install: true,
            version: "codex-cli 0.180.0".into(), path: "/home/test/.codex/hooks.json".into(),
            error: Some(super::t("vibe.hook_missing").into()),
            config: serde_json::json!({"agent":"Codex", "supported":true, "installed":false,
                "hook_status":super::t("agent.not_installed"), "path":"/home/test/.codex/hooks.json",
                "detail_notice":super::t("agent.changes.quota"),
                "status_collection":{"supported":true,"installed":false},
                "events":["SessionStart","UserPromptSubmit","PreToolUse","PostToolUse","PermissionRequest","Stop","SubagentStart","SubagentStop","SessionEnd","Interrupt"]}),
            ..Default::default()
        };
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    let panel = ui.debug_bounds("v-setup-panel").unwrap();
    click(ui, "v-category-0");
    assert!(panel.contains(&ui.debug_bounds("v-hook-Codex-true").unwrap().center()));
    assert!(panel.contains(&ui.debug_bounds("agent-hint-Codex").unwrap().center()));
    click(ui, "agent-more-Codex");
    assert_eq!(ui.debug_bounds("v-setup-panel").unwrap(), panel);
    for id in ["v-probe-Codex", "v-hook-Codex-true", "agent-more-Codex"] {
        let rect = ui.debug_bounds(id).unwrap();
        assert!(
            panel.contains(&rect.center()) && rect.right() <= panel.right(),
            "{id}: {rect:?}"
        );
    }
    assert!(ui.debug_bounds("v-hook-Codex-false").is_none());
    click(ui, "v-hook-Codex-true");
    let value = |s: &Desktop, _: &gpui::App| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.command["token"], "inspected");
        prompt.hooks.as_ref().unwrap().detail_choice()
    };
    assert_eq!(view.read_with(ui, value), Some(false));
    let check = ui.debug_bounds("agent-status-collect-Codex").unwrap();
    let confirm = ui.debug_bounds("v-yes").unwrap();
    assert!(
        check.size.height >= px(28.) && check.bottom() <= confirm.top(),
        "{check:?} and {confirm:?}"
    );
    click(ui, "agent-status-collect-Codex");
    assert_eq!(view.read_with(ui, value), Some(true));
    ui.simulate_resize(size(px(540.), px(680.)));
    redraw(ui);
    click(ui, "agent-events-Codex");
    view.read_with(ui, |s, _| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.label, super::t("agent.save_hooks"));
        assert_eq!(
            prompt.hooks.as_ref().unwrap().events,
            Some(dgl_core::agent::Agent::Codex)
        );
    });
    assert_eq!(view.read_with(ui, value), Some(true));
    assert!(ui.debug_bounds("v-yes").unwrap().bottom() <= px(680.));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(s.vibe.state().version, 1);
    });
    click(ui, "v-hook-Codex-true");
    assert_eq!(view.read_with(ui, value), Some(false));
    ui.simulate_resize(size(px(380.), px(300.)));
    redraw(ui);
    for id in ["v-no", "v-yes"] {
        let rect = ui.debug_bounds(id).unwrap();
        assert!(rect.bottom() <= px(300.) && rect.right() <= px(380.));
    }
    click(ui, "v-no");
    // The device permission comes first, so a short window scrolls to the agents.
    ui.update(|w, cx| {
        let nav = &view.read(cx).vibe.navigation;
        w.focus(&nav.button(&"agent-more-Codex".into(), cx));
        nav.reveal(w.focused(cx));
    });
    redraw(ui);
    let more = ui.debug_bounds("agent-more-Codex").unwrap();
    assert!(more.bottom() <= px(300.), "{more:?}");
    click(ui, "agent-more-Codex");
    view.read_with(ui, |s, _| assert!(s.vibe.expanded_agent.is_none()));
    click(ui, "agent-more-Codex");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.expanded_agent, Some(dgl_core::agent::Agent::Codex))
    });
}

#[gpui::test]
fn image_files_and_full_paths_open_in_the_preview_and_text_in_the_editor(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(680.)));
    let dir = tempfile::tempdir().unwrap();
    let image = include_bytes!("../../../assets/app-icon/linux-48.png");
    std::fs::write(dir.path().join("shot.png"), image).unwrap();
    std::fs::write(dir.path().join("fake.png"), "text").unwrap();
    std::fs::write(dir.path().join("note.md"), "# Title").unwrap();
    let note = format!("{}/note.md:1", dir.path().display());
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.hosts.remove("Mac Studio").unwrap();
        state.projects[0].path = dir.path().to_str().unwrap().into();
        s.vibe.hosts.insert(crate::local_host::ID.into(), state);
        s.vibe.here.host = crate::local_host::ID.into();
    });
    redraw(ui);
    let screen = view.read_with(ui, |s, _| s.vibe.here.screen);
    for (name, image, failed) in [
        ("shot.png", true, false),
        ("fake.png", false, true),
        ("gone.png", false, true),
        (note.as_str(), false, false),
    ] {
        view.update(ui, |s, cx| s.open_document(name, cx));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            redraw(ui);
            let state = view.read_with(ui, |s, _| match &s.dialog {
                Some(crate::Dialog::Preview(p)) => p.shown(),
                _ => panic!("no preview for {name}"),
            });
            if let Some(state) = state {
                assert_eq!(state, (image, failed), "{name}");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{name}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        view.read_with(ui, |s, _| assert_eq!(s.vibe.here.screen, screen));
        click(ui, "cancel-dialog");
        view.read_with(ui, |s, _| assert!(s.dialog.is_none()));
    }
    view.update(ui, |s, cx| s.open_document("src/test.rs", cx));
    view.read_with(ui, |s, _| {
        assert!(s.dialog.is_none());
        assert_eq!(s.vibe.here.screen, super::Files);
    });
}

#[gpui::test]
fn the_yolo_cap_is_set_with_the_project_and_hides_its_count_when_off(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(680.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-nav-Settings");
    click(ui, "v-category-2");
    // The choices follow the levels, so they are reached by scrolling the panel.
    let panel = ui.debug_bounds("v-setup-panel").unwrap();
    ui.simulate_event(gpui::ScrollWheelEvent {
        position: panel.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-2000.))),
        ..Default::default()
    });
    redraw(ui);
    let last = ui.debug_bounds("v-cap-tasks-384").unwrap();
    assert!(last.bottom() <= panel.bottom(), "{last:?} in {panel:?}");
    for (id, mode, tasks) in [
        ("v-cap-block", "block", 48),
        ("v-cap-tasks-96", "block", 96),
        ("v-cap-off", "off", 96),
        ("v-cap-warn", "warn", 96),
    ] {
        click(ui, id);
        view.read_with(ui, |s, _| {
            let state = s.vibe.state();
            assert_eq!(state.selected().unwrap().yolo_cap(), Some((mode, tasks)));
        });
    }
    // Bounds outlive their frame, so what is absent needs a window that never had it.
    for known in [true, false] {
        let (view, ui) = setup(cx);
        view.update(ui, |s, cx| {
            s.preview_vibe("chat", cx);
            let host = s.vibe.here.host.clone();
            for project in &mut s.vibe.hosts.get_mut(&host).unwrap().projects {
                let settings = project.settings.as_object_mut().unwrap();
                settings.remove("yoloCap");
                if known {
                    settings.insert(
                        "yoloCap".into(),
                        serde_json::json!({"mode":"off","tasks":48}),
                    );
                }
            }
        });
        redraw(ui);
        click(ui, "v-nav-Settings");
        click(ui, "v-category-2");
        assert!(ui.debug_bounds("v-toggle-autoPlan").is_some());
        // A runner from before the cap would refuse the change.
        assert_eq!(ui.debug_bounds("v-cap-off").is_some(), known);
        assert!(ui.debug_bounds("v-cap-tasks-48").is_none());
    }
}

#[gpui::test]
fn project_checkboxes_apply_immediately_but_role_removal_still_prompts(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(680.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-nav-Settings");
    let panel = ui.debug_bounds("v-setup-panel").unwrap();
    for (category, options) in [
        ("v-category-2", vec![("v-toggle-autoPlan", "autoPlan")]),
        (
            "v-category-3",
            vec![
                ("v-toggle-isolate", "isolate"),
                ("v-toggle-autoApply", "autoApply"),
            ],
        ),
    ] {
        click(ui, category);
        for (id, field) in options {
            let row = ui.debug_bounds(id).unwrap();
            assert!(
                row.top() >= panel.top() && row.bottom() <= panel.bottom(),
                "{id}: {row:?} in {panel:?}"
            );
            let (mut version, initial) = view.read_with(ui, |s, _| {
                let state = s.vibe.state();
                (
                    state.version,
                    state.selected().unwrap().settings[field] == true,
                )
            });
            for expected in [!initial, initial] {
                click(ui, id);
                version += 1;
                assert_eq!(ui.debug_bounds(id).unwrap(), row);
                view.read_with(ui, |s, _| {
                    assert!(s.vibe.prompt.is_none());
                    assert_eq!(s.vibe.setup, Some(super::Settings));
                    let state = s.vibe.state();
                    assert!(!state.busy);
                    assert_eq!(state.version, version, "{id}");
                    assert_eq!(state.selected().unwrap().settings[field], expected);
                });
            }
        }
    }
    click(ui, "v-category-1");
    click(ui, "v-drop-UX");
    view.read_with(ui, |s, _| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.command["op"], "removeRole");
        assert_eq!(prompt.command["role"], "UX");
    });
}

#[gpui::test]
fn usage_of_every_agent_stays_in_view_and_opens_beside_the_work(cx: &mut TestAppContext) {
    const CARDS: [&str; 4] = [
        "v-usage-Codex",
        "v-usage-Claude",
        "v-usage-AGY",
        "v-usage-Grok",
    ];
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(760.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let strip = ui.debug_bounds("v-usage-strip").unwrap();
    assert!(strip.right() <= px(1280.) && strip.bottom() <= px(760.));
    assert!(ui.debug_bounds(CARDS[0]).is_none());
    click(ui, "v-usage-strip");
    let cards: Vec<_> = CARDS.map(|id| ui.debug_bounds(id).unwrap()).into();
    assert!(cards.windows(2).all(|c| c[0].bottom() <= c[1].top()));
    assert!(ui.debug_bounds("v-usage-strip").is_some());
    let version = view.read_with(ui, |s, _| s.vibe.state().version);
    click(ui, "v-usage-refresh-Mac Studio");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.sample_request["op"], "usage");
        assert_eq!(s.vibe.here.screen, super::Chat);
        assert!(!s.vibe.state().busy && s.vibe.state().version == version);
    });
    // GPUI can retain old debug bounds, so ask for the visible tool.
    let shown = |ui: &mut VisualTestContext, width| {
        view.read_with(ui, |s, _| {
            s.vibe.inspector().filter(|_| s.vibe.right_visible(width))
        })
    };
    assert_eq!(shown(ui, 1280.), Some(super::Inspector::Usage));
    click(ui, "v-nav-Usage");
    assert_eq!(shown(ui, 1280.), None);
    // In a small window the same button leaves the chat alongside the inspector.
    ui.simulate_resize(size(px(700.), px(620.)));
    redraw(ui);
    let strip = ui.debug_bounds("v-usage-strip").unwrap();
    assert!(strip.left() >= px(0.) && strip.right() <= px(700.));
    click(ui, "v-usage-strip");
    assert_eq!(shown(ui, 700.), Some(super::Inspector::Usage));
    let page = ui.debug_bounds("v-page-1").unwrap();
    let dock = ui.debug_bounds("v-right-dock").unwrap();
    assert!(page.size.width >= px(crate::workspace::MIN_WIDTH) && page.right() < dock.left());
    click(ui, "v-close-1");
    assert_eq!(shown(ui, 700.), None);
    // Home shows every agent of the host at once, without choosing a project.
    ui.simulate_resize(size(px(1280.), px(760.)));
    view.update(ui, |s, cx| s.preview_vibe("home", cx));
    redraw(ui);
    let cards = CARDS.map(|id| ui.debug_bounds(id).unwrap());
    assert!(cards.iter().all(|c| c.bottom() <= px(760.)));
}

#[gpui::test]
fn opening_side_tools_preserves_the_center_in_small_and_split_windows(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-new");
    let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
    // Both tabs stay in the layout beside the inspector.
    click(ui, "v-nav-Usage");
    let panel = bounds(ui, "v-right-dock");
    assert!(bounds(ui, "v-group-1").right() < bounds(ui, "v-group-2").left());
    assert!(bounds(ui, "v-group-2").right() < panel.left());
    view.read_with(ui, |s, _| assert!(s.vibe.tabs.tiled));
    // When both groups wouldn't fit beside it, the inspector floats above the layout.
    ui.simulate_resize(size(px(880.), px(620.)));
    redraw(ui);
    let group = bounds(ui, "v-group-2");
    assert!(bounds(ui, "v-right-dock").left() < group.right());
    assert!(bounds(ui, "v-right-dock").left() > group.left());
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert_eq!(bounds(ui, "v-group-2"), group);
    view.read_with(ui, |s, _| assert!(!s.vibe.right_visible(880.)));
    // At the first width with a tab strip even the narrower explorer needs
    // to float. Closing it must not fold either group or move the divider.
    ui.simulate_resize(size(px(840.), px(620.)));
    redraw(ui);
    let groups = |ui: &mut VisualTestContext| [bounds(ui, "v-group-1"), bounds(ui, "v-group-2")];
    let before = groups(ui);
    click(ui, "v-nav-List");
    assert!(bounds(ui, "v-left-dock").right() < before[0].right());
    assert_eq!(groups(ui), before);
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert_eq!(groups(ui), before);
    view.read_with(ui, |s, _| assert!(!s.vibe.left_visible(840.)));
    ui.simulate_resize(size(px(400.), px(520.)));
    redraw(ui);
    let page = bounds(ui, "v-page-2");
    for (id, dock) in [
        ("v-nav-List", "v-left-dock"),
        ("v-nav-Usage", "v-right-dock"),
    ] {
        click(ui, id);
        let panel = bounds(ui, dock);
        assert!(panel.size.width > px(150.) && panel.size.width < page.size.width);
        assert!(panel.left() >= page.left() && panel.right() <= page.right());
        assert_eq!(bounds(ui, "v-page-2"), page);
        view.read_with(ui, |s, _| {
            assert!(s.vibe.chats_on_screen(400.).is_empty());
            assert_eq!(s.vibe.tabs.workspace.selected(), Some(2));
        });
        click(ui, id);
        view.read_with(ui, |s, _| assert_eq!(s.vibe.raised, None));
    }
}

#[gpui::test]
fn usage_figures_keep_limits_and_blocks_readable(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(760.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.version += 1;
        state.usage.clear();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    // Nothing is claimed before an agent of this account was checked.
    view.update(ui, |s, cx| {
        assert!(s.usage_strip(1280., cx).is_none());
    });
    click(ui, "v-nav-Usage");
    assert_eq!(super::usage::percent(0.), "0");
    assert_eq!(super::usage::percent(0.4), "1");
    assert_eq!(super::usage::percent(99.6), "100");
    let now = 1_800_000_000_000;
    let mut usage = super::VibeUsage {
        blocked: (now / 1000 + 7260) as f64,
        ..Default::default()
    };
    let whole = super::usage::retry(&usage, now).unwrap();
    assert!(whole.contains("2h"), "{whole}");
    let time = jiff::Timestamp::from_second(usage.blocked as i64).unwrap();
    assert!(whole.ends_with(&crate::i18n::local_time(time, "%H:%M")));
    usage.blocked_models = vec!["gemini-pro".into()];
    assert!(
        super::usage::retry(&usage, now)
            .unwrap()
            .starts_with("gemini-pro")
    );
    usage.blocked = 1.;
    assert!(super::usage::retry(&usage, now).is_none());
}

#[gpui::test]
fn role_name_precedes_model_and_each_edit_returns_to_the_list(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(760.)));
    view.update(ui, |s, cx| s.preview_vibe("roles", cx));
    redraw(ui);
    let fill = |ui: &mut VisualTestContext, value: &str| {
        view.update(ui, |s, cx| {
            s.vibe
                .prompt
                .as_ref()
                .unwrap()
                .input
                .update(cx, |i, cx| i.set_content(value, cx));
        });
        redraw(ui);
        click(ui, "v-yes");
    };
    click(ui, "v-picker-add");
    fill(ui, " UX ");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_some());
        assert_eq!(s.vibe.setup, Some(super::Settings));
    });
    fill(ui, " QA ");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.setup, Some(super::Models));
        assert!(
            s.vibe.state().selected().unwrap().settings["roles"]
                .get("QA")
                .is_none()
        );
    });
    click(ui, "v-setup-back");
    click(ui, "v-picker-add");
    view.read_with(ui, |s, cx| {
        assert!(
            s.vibe
                .prompt
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .content
                .is_empty()
        )
    });
    fill(ui, "QA");
    click(ui, "v-model-Codex-gpt-5-");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(s.vibe.category, Some(1));
        assert_eq!(
            s.vibe.state().selected().unwrap().settings["roles"]["QA"]["agent"],
            "Codex"
        );
    });
    click(ui, "v-role-prompt-QA");
    // Streaming chat progress does not discard an edit of unchanged settings.
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.version += 1;
        state.seq += 1;
        s.vibe.accept("Mac Studio", state, cx);
    });
    fill(ui, "Check reconnects");
    click(ui, "v-role-rename-QA");
    view.read_with(ui, |s, cx| {
        assert_eq!(
            s.vibe
                .prompt
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .content
                .as_ref(),
            "QA"
        )
    });
    fill(ui, "Review");
    click(ui, "v-picker-role:Review");
    click(ui, "v-model-Claude-Sonnet-low");
    view.read_with(ui, |s, _| {
        let roles = &s.vibe.state().selected().unwrap().settings["roles"];
        assert!(roles.get("QA").is_none());
        assert_eq!(roles["Review"]["prompt"], "Check reconnects");
        assert_eq!(roles["Review"]["effort"], "low");
    });
    click(ui, "v-role-prompt-Review");
    fill(ui, "");
    view.read_with(ui, |s, _| {
        assert!(
            s.vibe.state().selected().unwrap().settings["roles"]["Review"]
                .get("prompt")
                .is_none()
        );
    });
}

#[gpui::test]
fn fallbacks_are_ordered_in_settings_and_a_change_of_agent_shows_in_chat(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(720.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.version += 1;
        state.events.push(super::VibeEvent {
            seq: 900,
            kind: "fallback".into(),
            agent: "Claude".into(),
            body: "Codex → Claude".into(),
            ..Default::default()
        });
        state.build_messages();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-fallback-900").is_some());
    let order = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            s.vibe
                .state()
                .fallbacks()
                .iter()
                .map(|p| p["agent"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
    };
    click(ui, "v-nav-Settings");
    click(ui, "v-category-1");
    assert_eq!(order(ui), ["Claude", "AGY"]);
    assert!(ui.debug_bounds("v-fallback-row-1").is_some());
    assert!(ui.debug_bounds("v-fallback-up-0").is_none());
    click(ui, "v-fallback-up-1");
    assert_eq!(order(ui), ["AGY", "Claude"]);
    click(ui, "v-fallback-drop-0");
    assert_eq!(order(ui), ["Claude"]);
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_none()));
    click(ui, "v-picker-fallback");
    click(ui, "v-model-Codex-gpt-5-");
    assert_eq!(order(ui), ["Claude", "Codex"]);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.sample_request["picker"], "fallback");
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(s.vibe.category, Some(1));
    });
}

#[gpui::test]
fn model_picker_searches_every_agent_and_narrows_to_one(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    for (width, height) in [(1240., 800.), (400., 300.)] {
        ui.simulate_resize(size(px(width), px(height)));
        view.update(ui, |s, cx| {
            s.preview_vibe("chat", cx);
            let mut state = s.vibe.state().clone();
            state.version += 1;
            for agent in &mut state.agents {
                agent.active = agent.agent != "Claude";
                agent.models = match agent.agent.as_str() {
                    "Codex" => vec![("gpt-5", vec!["high".into()]), ("gpt-5-mini", vec![])],
                    "Claude" => vec![("Sonnet", vec![])],
                    _ => vec![("claude-sonnet", vec![]), ("gemini-pro", vec![])],
                }
                .into_iter()
                .map(|(name, levels)| (name.to_owned(), levels))
                .collect();
            }
            s.vibe.accept("Mac Studio", state, cx);
        });
        redraw(ui);
        // Debug bounds outlive a removed row, so ask the focus ring what is on screen.
        let built = |ui: &mut VisualTestContext, id: &'static str| {
            view.update(ui, |s, cx| {
                let focus = s.vibe.navigation.button(&id.into(), cx);
                s.vibe.setup_modal.contains(&focus)
            })
        };
        let search = |ui: &mut VisualTestContext, text: &str| {
            view.update(ui, |s, cx| {
                let input = s.vibe.model_query.clone().unwrap();
                input.update(cx, |i, cx| i.set_content(text, cx));
                cx.notify();
            });
            redraw(ui);
        };
        const ROWS: [&str; 4] = [
            "v-model-Codex-gpt-5-high",
            "v-model-Codex-gpt-5-mini-",
            "v-model-AGY-claude-sonnet-",
            "v-model-AGY-gemini-pro-",
        ];
        let shown = |ui: &mut VisualTestContext| ROWS.map(|id| built(ui, id));

        click(ui, "v-model");
        // The search is ready to type in, and an agent that is not connected offers nothing.
        let input = view.read_with(ui, |s, _| s.vibe.model_query.clone().unwrap());
        assert!(ui.update(|w, cx| input.focus_handle(cx).is_focused(w)));
        assert_eq!(shown(ui), [true; 4]);
        assert!(!built(ui, "v-model-Claude-Sonnet-"));
        assert!(!built(ui, "v-models-Claude"));

        click(ui, "v-models-Codex");
        assert_eq!(shown(ui), [true, true, false, false]);
        search(ui, "MINI  gpt");
        assert_eq!(shown(ui), [false, true, false, false]);
        // Nothing of this agent matches, but another one does.
        search(ui, "sonnet");
        assert_eq!(shown(ui), [false; 4]);
        assert!(ui.debug_bounds("v-models-none").is_some());
        click(ui, "v-models-");
        assert_eq!(shown(ui), [false, false, true, false]);
        let frame = ui.debug_bounds("v-setup-panel").unwrap();
        for id in [
            "v-model-search",
            "v-models-AGY",
            "v-model-AGY-claude-sonnet-",
        ] {
            let item = ui.debug_bounds(id).unwrap();
            assert!(
                item.left() >= frame.left()
                    && item.right() <= frame.right()
                    && item.bottom() <= frame.bottom(),
                "{width}: {id} {item:?} in {frame:?}"
            );
        }
        click(ui, "v-model-AGY-claude-sonnet-");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.sample_request["profile"]["model"], "claude-sonnet");
        });
        // The next choice starts with the whole list again.
        view.update(ui, |s, cx| {
            s.vibe.picker = "chat".into();
            s.vibe.open_setup(super::Models);
            cx.notify();
        });
        redraw(ui);
        assert_eq!(shown(ui), [true; 4]);
        ui.simulate_keystrokes("escape");
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none()));
    }
}

#[gpui::test]
fn collaboration_levels_explain_their_cost_and_need_roles(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1020.), px(720.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    let configure = |ui: &mut VisualTestContext, change: fn(&mut serde_json::Value)| {
        view.update(ui, |s, cx| {
            let mut state = s.vibe.state().clone();
            state.version += 1;
            let project = state.project.clone();
            let found = state.projects.iter_mut().find(|p| p.id == project);
            change(&mut found.unwrap().settings);
            s.vibe.accept("Mac Studio", state, cx);
        });
        redraw(ui);
    };
    let saved = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            assert!(s.vibe.prompt.is_none());
            super::collaboration_level(&s.vibe.state().selected().unwrap().settings)
        })
    };
    // Bounds outlive the element that they belong to, so check what is absent first.
    configure(ui, |settings| {
        settings["orchestrate"] = false.into();
        settings["roles"] = serde_json::json!({});
        settings["main"]["agent"] = "Grok".into();
    });
    click(ui, "v-nav-Settings");
    click(ui, "v-category-2");
    assert_eq!(saved(ui), 0);
    assert!(ui.debug_bounds("v-team-note").is_none());
    // Only a main agent with agents of its own offers the last level, which needs no roles.
    assert!(ui.debug_bounds("v-level-2").is_some());
    assert!(ui.debug_bounds("v-level-3").is_none());
    configure(ui, |settings| settings["main"]["agent"] = "Claude".into());
    click(ui, "v-level-3");
    assert_eq!(saved(ui), 3);
    assert!(ui.debug_bounds("v-team-note").is_some());
    assert!(ui.debug_bounds("v-team-roles").is_none());
    assert!(ui.debug_bounds("v-team-members").is_none());
    click(ui, "v-level-1");
    assert_eq!(saved(ui), 1);
    // The level stays chosen, but the note says that it does nothing yet.
    assert!(ui.debug_bounds("v-team-note").is_some());
    assert!(ui.debug_bounds("v-team-members").is_none());
    click(ui, "v-team-roles");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(s.vibe.category, Some(1));
    });
    configure(ui, |settings| {
        settings["roles"] = serde_json::json!({"UX":{"agent":"Claude"},"Core":{"agent":"Codex"}});
    });
    click(ui, "v-category-2");
    assert!(ui.debug_bounds("v-team-members").is_some());
    for (id, level) in [("v-level-2", 2), ("v-level-0", 0), ("v-level-1", 1)] {
        click(ui, id);
        assert_eq!(saved(ui), level);
    }
}

#[gpui::test]
fn compact_windows_keep_the_levels_and_exchanges_inside_their_panel(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    for (width, height) in [(1240., 800.), (640., 480.), (400., 300.)] {
        ui.simulate_resize(size(px(width), px(height)));
        view.update(ui, |s, cx| s.preview_vibe("levels", cx));
        redraw(ui);
        let panel = ui.debug_bounds("v-setup-panel").unwrap();
        assert!(
            panel.left() >= px(0.) && panel.right() <= px(width),
            "{width}"
        );
        assert!(
            panel.top() >= px(0.) && panel.bottom() <= px(height),
            "{width}"
        );
        // Whatever doesn't fit below scrolls, but nothing may be cut off at the side.
        for id in [
            "v-chat-level-0",
            "v-chat-level-2",
            "v-chat-level-3",
            "v-team-note",
            "v-team-members",
        ] {
            let item = ui.debug_bounds(id).unwrap();
            assert!(
                item.left() >= panel.left() && item.right() <= panel.right(),
                "{id} at {width}: {item:?} in {panel:?}"
            );
        }
        ui.simulate_keystrokes("escape");
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none(), "{width}"));
        let card = ui.debug_bounds("v-exchange-card-9").unwrap();
        assert!(
            card.left() >= px(0.) && card.right() <= px(width),
            "{width}: {card:?}"
        );
    }
}

#[gpui::test]
fn agents_exchanges_show_as_cards_that_expand_and_open_their_task(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(1800.)));
    view.update(ui, |s, cx| s.preview_vibe("team", cx));
    redraw(ui);
    for card in [
        "v-exchange-card-2",
        "v-exchange-card-3",
        "v-exchange-card-6",
        "v-exchange-card-8",
        "v-exchange-card-9",
    ] {
        assert!(ui.debug_bounds(card).is_some(), "{card}");
    }
    // Answers are indented below the topic.
    let left = |ui: &mut VisualTestContext, id| ui.debug_bounds(id).unwrap().left();
    assert!(left(ui, "v-exchange-card-3") > left(ui, "v-exchange-card-2"));
    // Only a long statement needs to be expanded.
    assert!(ui.debug_bounds("v-exchange-4").is_none());
    let height =
        |ui: &mut VisualTestContext| ui.debug_bounds("v-exchange-card-3").unwrap().size.height;
    let short = height(ui);
    click(ui, "v-exchange-3");
    assert!(height(ui) > short);
    click(ui, "v-exchange-3");
    assert_eq!(height(ui), short);
    click(ui, "v-exchange-task-9");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Tasks);
        assert_eq!(s.vibe.task(), "1");
    });
}

#[gpui::test]
fn project_toggle_rejects_duplicate_and_stale_requests(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| s.preview_vibe("settings", cx));
    redraw(ui);
    let toggle = serde_json::json!({"op":"collaborate","level":0});
    let version = view.update(ui, |s, cx| {
        let version = s.vibe.state().version;
        assert!(s.dispatch(version, toggle.clone(), cx).is_some());
        assert!(s.vibe.state().busy);
        assert!(s.dispatch(version, toggle.clone(), cx).is_none());
        version
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.state().version, version + 1);
        assert!(!s.vibe.state().busy);
        assert!(s.dispatch(version, toggle, cx).is_none());
        assert_eq!(
            s.vibe.state().selected().unwrap().settings["orchestrate"],
            false
        );
    });
}

#[gpui::test]
fn setup_panels_keep_the_editor_layout_and_restore_focus(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("edit", cx));
    redraw(ui);
    let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
    let save = bounds(ui, "v-doc-save");
    let focus = |ui: &mut VisualTestContext, id: &'static str| {
        ui.update(|_, cx| view.read(cx).vibe.navigation.button(&id.into(), cx))
    };
    let settings = focus(ui, "v-nav-Settings");
    ui.update(|w, _| w.focus(&settings));
    ui.simulate_keystrokes("enter");
    redraw(ui);
    let popup = bounds(ui, "v-setup-panel");
    assert_eq!(popup.center(), gpui::point(px(720.), px(450.)));
    assert_eq!(popup.size, size(px(920.), px(680.)));
    assert_eq!(bounds(ui, "v-doc-save"), save);
    assert!(popup.contains(&bounds(ui, "v-probe-Grok").center()));
    let close = focus(ui, "v-setup-close");
    assert!(ui.update(|w, _| close.is_focused(w)));
    ui.simulate_keystrokes("shift-tab tab");
    assert!(ui.update(|w, _| close.is_focused(w)));
    click(ui, "v-nav-Home");
    ui.simulate_keystrokes(&format!("{}-s", platform::EDIT_MODIFIER));
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(s.vibe.here.screen, super::Files);
        assert!(s.vibe.dirty(cx) && !s.vibe.saving());
        assert_eq!(s.vibe.state().version, 1);
    });
    // The four categories precede the detail controls in the focus ring.
    ui.simulate_keystrokes("tab tab tab tab tab");
    redraw(ui);
    assert!(popup.contains(&bounds(ui, "v-project-name").center()));
    ui.simulate_keystrokes("enter");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.prompt.is_some()));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.setup, Some(super::Settings));
    });
    click(ui, "v-category-1");
    assert_eq!(bounds(ui, "v-setup-panel"), popup);
    click(ui, "v-picker-main");
    assert_eq!(bounds(ui, "v-setup-panel"), popup);
    assert!(popup.contains(&bounds(ui, "v-category-3").center()));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, Some(super::Settings)));
    let picker = focus(ui, "v-picker-main");
    assert!(ui.update(|w, _| picker.is_focused(w)));
    click(ui, "v-picker-main");
    click(ui, "v-model-Claude-Sonnet-low");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.setup, Some(super::Settings));
        assert_eq!(
            s.vibe.state().selected().unwrap().settings["main"]["effort"],
            "low"
        );
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, _| settings.is_focused(w)));
    view.read_with(ui, |s, cx| {
        assert!(s.vibe.setup.is_none() && s.vibe.back.is_empty());
        assert_eq!(s.vibe.here.screen, super::Files);
        assert!(s.vibe.dirty(cx));
    });
}

#[gpui::test]
fn settings_geometry_survives_agent_results_and_model_selection(cx: &mut TestAppContext) {
    for (width, height) in [
        (400., 300.),
        (640., 480.),
        (680., 520.),
        (920., 680.),
        (1440., 900.),
    ] {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(width), px(height)));
        let mut state = view.update(ui, |s, cx| {
            s.preview_vibe("settings", cx);
            s.vibe.category = Some(1);
            let mut state = s.vibe.state().clone();
            state.agents.clear();
            state.checking_agents = vec!["Codex".into(), "Claude".into()];
            s.vibe.accept("Mac Studio", state.clone(), cx);
            state
        });
        redraw(ui);
        let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
        let frame = bounds(ui, "v-setup-panel");
        assert!(frame.left() >= px(12.) && frame.top() >= px(12.));
        assert!(frame.right() <= px(width - 12.) && frame.bottom() <= px(height - 12.));
        click(ui, "v-picker-main");
        assert_eq!(bounds(ui, "v-setup-panel"), frame);
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.setup, Some(super::Models), "{width}")
        });
        assert!(ui.debug_bounds("v-probe-Codex").is_none(), "{width}");
        state.version += 1;
        state.checking_agents.remove(0);
        state.agents.push(super::VibeAgent {
            agent: "Codex".into(), installed: true, can_install: true, version: "test".into(),
            token: Some("pinned".into()), error: Some(super::t("vibe.helper_repair").into()),
            config: serde_json::json!({"agent":"Codex","supported":true,"installed":true,"path":"/config",
                "events":["SessionStart", "Stop"], "status_collection":{"supported":true}}),
            ..Default::default()
        });
        view.update(ui, |s, cx| s.vibe.accept("Mac Studio", state.clone(), cx));
        redraw(ui);
        assert_eq!(bounds(ui, "v-setup-panel"), frame);
        let probe = bounds(ui, "v-probe-Codex");
        let repair = bounds(ui, "v-hook-Codex-true");
        let more = bounds(ui, "agent-more-Codex");
        for rect in [probe, repair, more] {
            assert!(
                rect.left() >= frame.left()
                    && rect.right() <= frame.right()
                    && rect.bottom() <= frame.bottom(),
                "{width}: {rect:?} in {frame:?}"
            );
        }
        assert!(probe.right() <= repair.left() || probe.bottom() <= repair.top());
        assert!(repair.right() <= more.left() || repair.bottom() <= more.top());
        click(ui, "v-hook-Codex-true");
        let review = bounds(ui, "v-hook-review");
        let apply = bounds(ui, "v-yes");
        assert!(review.bottom() <= apply.top() && apply.bottom() <= px(height - 12.));
        if height >= 680. {
            click(ui, "agent-events-Codex");
            assert_eq!(bounds(ui, "v-hook-review"), review);
            assert_eq!(bounds(ui, "v-yes"), apply);
        }
        state.version += 1;
        state.checking_agents.clear();
        state.agents.push(super::VibeAgent {
            agent: "Claude".into(),
            active: true,
            models: [(
                "Sonnet".into(),
                vec!["low".into(), "medium".into(), "high".into(), "max".into()],
            )]
            .into(),
            ..Default::default()
        });
        view.update(ui, |s, cx| s.vibe.accept("Mac Studio", state.clone(), cx));
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.prompt.as_ref().unwrap().version, state.version)
        });
        assert_eq!(bounds(ui, "v-hook-review"), review);
        click(ui, "v-no");
        assert_eq!(bounds(ui, "v-setup-panel"), frame);
        let choice = bounds(ui, "v-model-Claude-Sonnet-max");
        assert!(
            choice.right() <= frame.right() && choice.bottom() <= frame.bottom(),
            "{width}: {choice:?} in {frame:?}"
        );
        click(ui, "v-model-Claude-Sonnet-max");
        assert_eq!(bounds(ui, "v-setup-panel"), frame);
        view.read_with(ui, |s, _| {
            assert_eq!(
                s.vibe.state().selected().unwrap().settings["main"]["effort"],
                "max"
            );
        });
        for i in [2, 3, 0] {
            if width < 680. {
                click(ui, "v-category-back");
            }
            click(
                ui,
                [
                    "v-category-0",
                    "v-category-1",
                    "v-category-2",
                    "v-category-3",
                ][i],
            );
            assert_eq!(bounds(ui, "v-setup-panel"), frame);
        }
        click(ui, "v-setup-close");
    }
}

#[gpui::test]
fn browsing_another_host_keeps_the_selected_terminal(cx: &mut TestAppContext) {
    use crate::ui_tests::ordered_host;
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        let work = ordered_host("work", None);
        let lab = ordered_host("lab", None);
        s.local.hosts = vec![work.clone(), lab.clone()];
        s.create_tab(lab, Credential::default(), None, cx);
        let selected = s.create_tab(work, Credential::default(), None, cx);
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.vibe.here.host = "work".into();
        s.vibe.here.screen = super::Chat;
        s.vibe.open_setup(Projects);
        s.vibe.project_host = Some("lab".into());
        s.connect_vibe_host("lab".into(), cx);
        assert_eq!(s.workspace.selected(), Some(selected));
        assert_eq!(s.vibe.target_host(), "lab");
        assert!(s.vibe.connections.contains_key("work"));
        s.vibe.close_setup();
        assert_eq!(s.vibe.target_host(), "work");
        assert_eq!(s.workspace.selected(), Some(selected));
    });
}

#[gpui::test]
fn project_popup_switches_hosts_only_after_a_confirmed_registration(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(800.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut local = s.vibe.state().clone();
        local.version = 19;
        s.vibe.accept(super::local_host::ID, local, cx);
    });
    redraw(ui);
    let key = view.update(ui, |s, cx| {
        let key = s.vibe.key();
        s.vibe.drafts[&key].update(cx, |i, cx| i.set_content("unsent", cx));
        key
    });
    click(ui, "v-switch");
    click(ui, "v-manage");
    let panel = ui.debug_bounds("v-setup-panel").unwrap();
    assert!(panel.size.width <= px(520.) && panel.size.height <= px(500.));
    click(ui, "v-host-:local");
    click(ui, "v-register");
    view.read_with(ui, |s, _| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.host, super::local_host::ID);
        assert_eq!(prompt.version, 19);
        assert_eq!(s.vibe.key(), key);
    });
    click(ui, "v-no");
    click(ui, "v-setup-close");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.key(), key);
        assert!(s.vibe.setup.is_none() && s.vibe.back.is_empty());
        assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "unsent");
    });
    click(ui, "v-nav-Projects");
    click(ui, "v-host-:local");
    click(ui, "v-register");
    ui.simulate_input("/new/project");
    click(ui, "v-yes");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.setup.is_none() && s.vibe.prompt.is_none());
        assert_eq!(s.vibe.here.screen, super::Chat);
        assert_eq!(s.vibe.here.host, super::local_host::ID);
        assert_eq!(s.vibe.state().selected().unwrap().path, "/new/project");
    });
    click(ui, "v-back");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.key(), key);
        assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "unsent");
    });
}

#[gpui::test]
fn chat_progress_stays_visible_and_links_to_the_current_request_or_tasks(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(480.), px(640.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
    let progress = bounds(ui, "v-chat-progress");
    assert!(progress.top() >= bounds(ui, "v-chat-body").bottom());
    assert!(progress.bottom() < bounds(ui, "v-stop").top());
    assert!(bounds(ui, "v-progress-track").size.width > px(0.));
    view.read_with(ui, |s, _| assert!(s.vibe.progress_due.is_some()));
    click(ui, "v-progress-details");
    assert!(ui.debug_bounds("v-popup-approve-qa").is_some());
    ui.simulate_keystrokes("escape");
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.tasks.truncate(2);
        state.summaries[0].started = Some(dgl_core::agent::now_ms() as f64 / 1000. - 65.);
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    // GPUI retains previously painted debug bounds. Inspect the live state
    // when an indicator is removed, and use bounds for visible elements.
    view.read_with(ui, |s, _| {
        let progress = s.vibe.state().progress.as_ref().unwrap();
        assert_eq!(progress.phase, "vibe.wait_permission");
        assert!(!progress.animated);
    });
    assert!(ui.debug_bounds("v-progress-details").is_some());
    click(ui, "v-approve-qa");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.state().progress.as_ref().unwrap().animated)
    });
    assert!(ui.debug_bounds("v-progress-track").is_some());
    click(ui, "v-progress-details");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.here.screen, super::Tasks));
    click(ui, "v-back");
    ui.simulate_resize(size(px(400.), px(300.)));
    redraw(ui);
    assert!(bounds(ui, "v-chat-progress").right() <= bounds(ui, "v-chat-menu").left());
    assert!(bounds(ui, "v-chat-progress").bottom() <= bounds(ui, "v-chat-body").top());
    click(ui, "v-stop");
    view.read_with(ui, |s, _| assert!(s.vibe.state().progress.is_none()));
    assert!(ui.debug_bounds("v-chat-finished").is_some());
    assert!(ui.debug_bounds("v-send").is_some());
    view.read_with(ui, |s, _| assert!(s.vibe.progress_due.is_none()));
}

#[gpui::test]
fn vibe_controls_share_baselines_and_reserve_space_for_send_and_stop(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
    let baseline = bounds(ui, "v-chat-menu").center().y;
    for id in ["v-reload-tree", "v-close-0", "v-review", "v-tasks"] {
        let button = bounds(ui, id);
        assert_eq!(button.center().y, baseline, "{id}");
        assert!(
            button.size.height >= px(28.) && button.size.width >= px(28.),
            "{id}"
        );
    }
    assert!(bounds(ui, "v-chat-body").size.width > px(840.));
    click(ui, "v-nav-List");
    assert!(bounds(ui, "v-project-Mac Studio-0").size.height >= px(44.));
    assert!(bounds(ui, "v-deny-qa").right() + px(8.) <= bounds(ui, "v-approve-qa").left());
    click(ui, "v-request-qa");
    assert!(bounds(ui, "v-setup-panel").size.height <= px(720.));
    assert!(ui.debug_bounds("v-popup-approve-qa").is_some());
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none()));

    for (w, h) in [(1440., 900.), (1020., 680.), (700., 520.), (400., 300.)] {
        ui.simulate_resize(size(px(w), px(h)));
        redraw(ui);
        let stop = bounds(ui, "v-stop");
        assert!(stop.size.width >= px(64.) && stop.size.height >= px(30.));
        let send = bounds(ui, "v-send");
        assert!(stop.right() < send.left() && send.right() <= px(w));
        assert!(send.size.width >= px(64.) && send.center().y == stop.center().y);
        assert!(stop.bottom() <= bounds(ui, "v-tray-1").top());
        assert!(bounds(ui, "v-model").right() < stop.left());
        assert_eq!(bounds(ui, "v-attach").center().y, stop.center().y);
    }
    // Send stays where it is, so a second click on Stop never sends anything.
    let send = bounds(ui, "v-send");
    click(ui, "v-stop");
    assert_eq!(bounds(ui, "v-send"), send);
}

#[gpui::test]
fn messages_during_a_request_join_it_and_side_questions_stay_apart(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let draft = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    let submit = |ui: &mut VisualTestContext, value: &str| {
        draft.update(ui, |i, cx| i.set_content(value, cx));
        redraw(ui);
        view.update(ui, |s, _| s.vibe.sample_request = serde_json::Value::Null);
        click(ui, "v-send");
        let (request, role) = view.read_with(ui, |s, _| {
            let last = s.vibe.state().messages.last().unwrap();
            (s.vibe.sample_request.clone(), last.role.clone())
        });
        let left = draft.read_with(ui, |i, _| i.content.to_string());
        (request, role, left)
    };
    let (q, role, left) = submit(ui, "use tabs");
    assert_eq!((role.as_str(), left.as_str()), ("note", ""));
    // Streaming moves the version, so the message names its chat.
    assert_eq!(
        (&q["project"], &q["conversation"]),
        (&"0".into(), &"0".into())
    );
    assert!(q.get("plan").is_none() && q["yolo"].is_boolean());
    let (q, role, left) = submit(ui, "/btw why?");
    assert_eq!(
        (q["text"].as_str(), role.as_str(), left.as_str()),
        (Some("/btw why?"), "aside", "")
    );
    assert!(ui.debug_bounds("v-aside-hint").is_some());
    let (q, _, left) = submit(ui, "/btw ");
    assert!(q.is_null() && left == "/btw ");
    view.update(ui, |s, cx| {
        assert!(s.vibe.state().running());
        let mut state = s.vibe.state().clone();
        state.status = "stopping".into();
        s.vibe.accept("Mac Studio", state, cx);
    });
    assert!(submit(ui, "too late").0.is_null());
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.status = "done".into();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    // The switch waits for a request it can apply to, and is off again after that.
    click(ui, "v-plan");
    let (q, role, _) = submit(ui, "/btw and now?");
    assert!(q.get("plan").is_none() && role == "aside");
    let (q, role, _) = submit(ui, "rename it");
    assert_eq!((&q["plan"], role.as_str()), (&true.into(), "user"));
    assert!(q.get("conversation").is_none());
    let (q, _, _) = submit(ui, "and this");
    assert!(q.get("plan").is_none());
    // A new chat has nobody to ask yet.
    click(ui, "v-nav-List");
    click(ui, "v-new");
    let draft = view.read_with(ui, |s, _| {
        assert!(s.vibe.state().conversation.is_empty());
        s.vibe.drafts[&s.vibe.key()].clone()
    });
    draft.update(ui, |i, cx| i.set_content("/btw hello?", cx));
    redraw(ui);
    view.update(ui, |s, _| s.vibe.sample_request = serde_json::Value::Null);
    click(ui, "v-send");
    view.read_with(ui, |s, _| assert!(s.vibe.sample_request.is_null()));
}

#[gpui::test]
fn a_plan_can_be_started_answered_or_dropped(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    for (button, op, answer) in [
        ("v-approve-proposal", "decide", Some(true)),
        ("v-deny-proposal", "decide", Some(false)),
        ("v-revise-proposal", "revise", None),
    ] {
        view.update(ui, |s, cx| s.preview_vibe("plan", cx));
        redraw(ui);
        view.read_with(ui, |s, _| {
            let state = s.vibe.state();
            assert_eq!(state.progress.as_ref().unwrap().phase, "vibe.wait_plan");
            let roles: Vec<_> = state.messages.iter().map(|m| m.role.as_str()).collect();
            assert_eq!(roles, ["user", "note", "aside", "reply", "assistant"]);
        });
        click(ui, button);
        if op == "revise" {
            view.read_with(ui, |s, _| {
                assert_eq!(s.vibe.prompt.as_ref().unwrap().command["op"], op)
            });
        } else {
            view.read_with(ui, |s, _| {
                assert_eq!(s.vibe.sample_request["op"], op);
                assert_eq!(s.vibe.sample_request["approval"], "proposal");
                assert_eq!(s.vibe.sample_request["answer"].as_bool(), answer);
            });
        }
    }
}

#[gpui::test]
fn composer_send_stays_visible_in_a_short_window_and_narrow_right_panel(cx: &mut TestAppContext) {
    for (screen, width, height) in [("chat", 400., 300.), ("edit", 840., 600.)] {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(width), px(height)));
        view.update(ui, |s, cx| {
            s.preview_vibe(screen, cx);
            s.vibe.sizes = [224., 240., 180.];
        });
        redraw(ui);
        click(ui, "v-stop");
        let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
        let chat = bounds(ui, "v-chat-body");
        let send = bounds(ui, "v-send");
        if screen == "edit" {
            assert_eq!(chat.size.width, px(240.));
            assert!(chat.left() >= bounds(ui, "v-divider-1").right());
        }
        assert!(send.size.width >= px(64.) && send.size.height >= px(30.));
        assert!(send.left() >= chat.left() && send.right() <= chat.right());
        assert!(send.bottom() <= bounds(ui, "v-tray-1").top());
        assert!(bounds(ui, "v-model").right() < send.left());
        // Tabbing reveals the YOLO switch and the checkbox inside the strip without moving Send.
        ui.update(|w, cx| {
            w.focus(&view.read(cx).vibe.navigation.button(&"v-orch".into(), cx));
        });
        ui.simulate_keystrokes("tab");
        redraw(ui);
        let yolo = bounds(ui, "v-yolo");
        assert!(yolo.left() >= chat.left() && yolo.right() < send.left());
        assert_eq!(yolo.center().y, send.center().y);
        ui.simulate_keystrokes("enter");
        redraw(ui);
        assert_eq!(
            view.read_with(ui, |s, _| s.local.preferences.vibe_yolo),
            Some(false)
        );
        assert_eq!(bounds(ui, "v-send"), send);
        ui.simulate_keystrokes("tab");
        redraw(ui);
        let plan = bounds(ui, "v-plan");
        assert!(plan.left() >= chat.left() && plan.right() < send.left());
        ui.simulate_keystrokes("tab");
        redraw(ui);
        let check = bounds(ui, "v-enter-send");
        assert!(check.left() >= chat.left() && check.right() < send.left());
        assert_eq!(check.center().y, send.center().y);
        click(ui, "v-enter-send");
        assert_eq!(bounds(ui, "v-send"), send);
        view.update(ui, |s, cx| {
            assert!(s.local.preferences.vibe_enter_sends);
            s.vibe.drafts[&s.vibe.key()].update(cx, |i, cx| i.set_content("submit", cx));
        });
        click(ui, "v-send");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.state().events.last().unwrap().body, "submit");
        });
    }
}

#[gpui::test]
fn compact_tray_and_confirmation_restore_keyboard_focus(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(400.), px(300.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let button = |ui: &mut VisualTestContext, id: &'static str| {
        ui.update(|_, cx| view.read(cx).vibe.navigation.button(&id.into(), cx))
    };
    let tray = button(ui, "v-tray-1");
    ui.update(|w, _| w.focus(&tray));
    ui.simulate_keystrokes("enter");
    redraw(ui);
    assert!(ui.debug_bounds("v-shell").unwrap().bottom() < px(135.));
    assert!(ui.debug_bounds("v-hide-tray").unwrap().right() < px(100.));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, _| tray.is_focused(w)));
    assert!(
        ui.debug_bounds("v-stop").unwrap().bottom() <= ui.debug_bounds("v-tray-1").unwrap().top()
    );

    click(ui, "v-chat-menu");
    let rename = button(ui, "v-rename");
    let delete = button(ui, "v-delete");
    ui.update(|w, _| w.focus(&rename));
    ui.simulate_keystrokes("tab tab");
    redraw(ui);
    assert!(ui.update(|w, _| delete.is_focused(w)));
    assert!(ui.debug_bounds("v-delete").unwrap().right() <= px(400.));
    ui.simulate_keystrokes("enter");
    redraw(ui);
    let cancel = button(ui, "v-no");
    let confirm = button(ui, "v-yes");
    assert!(ui.update(|w, _| cancel.is_focused(w)));
    ui.simulate_keystrokes("shift-tab");
    assert!(ui.update(|w, _| confirm.is_focused(w)));
    ui.simulate_keystrokes("tab enter");
    redraw(ui);
    assert!(ui.update(|w, _| delete.is_focused(w)));
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.state().version, 1);
    });
    ui.simulate_keystrokes("shift-tab shift-tab");
    redraw(ui);
    assert!(ui.update(|w, _| rename.is_focused(w)));
    assert!(ui.debug_bounds("v-rename").unwrap().left() >= px(40.));

    view.update(ui, |s, cx| s.preview_vibe("edit", cx));
    redraw(ui);
    let wrap = button(ui, "v-doc-wrap");
    let refresh = button(ui, "v-doc-refresh");
    let save = button(ui, "v-doc-save");
    assert!(ui.debug_bounds("v-doc-refresh").unwrap().right() > px(400.));
    ui.update(|w, _| w.focus(&wrap));
    ui.simulate_keystrokes("tab");
    redraw(ui);
    assert!(ui.update(|w, _| refresh.is_focused(w)));
    assert!(ui.debug_bounds("v-doc-refresh").unwrap().right() <= px(400.));
    for _ in 0..10 {
        ui.simulate_keystrokes("shift-tab");
        if ui.update(|w, _| save.is_focused(w)) {
            break;
        }
    }
    redraw(ui);
    assert!(ui.update(|w, _| save.is_focused(w)));
    assert!(ui.debug_bounds("v-doc-save").unwrap().left() >= px(super::RAIL));
}

#[gpui::test]
fn local_folder_reply_only_fills_the_original_registration_form(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.preview_vibe("projects", cx);
        let sample = s.vibe.state().clone();
        s.vibe.here.host = super::local_host::ID.into();
        s.vibe.accept(super::local_host::ID, sample, cx);
    });
    redraw(ui);
    click(ui, "v-register");
    let input = view.read_with(ui, |s, _| s.vibe.prompt.as_ref().unwrap().input.clone());
    view.update(ui, |s, cx| {
        s.apply_local_folder(&input, Some("/work/한 글"), cx);
        assert_eq!(input.read(cx).content.as_ref(), "/work/한 글");
    });
    click(ui, "v-no");
    click(ui, "v-register");
    ui.simulate_input("/manual");
    view.update(ui, |s, cx| {
        s.apply_local_folder(&input, Some("/late"), cx);
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), "/manual");
    });
}

#[gpui::test]
fn session_picker_cancel_keeps_the_edited_project_folder(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| s.preview_vibe("projects", cx));
    redraw(ui);
    click(ui, "v-register");
    ui.simulate_resize(size(px(400.), px(300.)));
    ui.simulate_input("/draft");
    click(ui, "v-session-open");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.as_ref().unwrap().sessions.is_some())
    });
    assert!(ui.debug_bounds("v-session-cancel").unwrap().bottom() < px(300.));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, cx| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert!(prompt.sessions.is_none());
        assert_eq!(prompt.input.read(cx).content.as_ref(), "/draft");
    });
}

#[gpui::test]
fn project_folder_picker_preserves_manual_input_until_the_folder_is_confirmed(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| s.preview_vibe("projects", cx));
    redraw(ui);
    click(ui, "v-register");
    ui.simulate_resize(size(px(400.), px(300.)));
    ui.simulate_input("/manual");
    ui.simulate_keystrokes("tab enter");
    redraw(ui);
    let folder = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| {
            s.vibe.state().folders.as_ref().unwrap().path.clone()
        })
    };
    assert_eq!(folder(ui), "/home");
    click(ui, "v-folder-up");
    assert_eq!(folder(ui), "/");
    click(ui, "v-folder-home");
    click(ui, "v-folder-entry-0");
    assert_eq!(folder(ui), "/home/한 글 日本語");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    let input = view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), "/manual");
        assert!(f.folder_request.is_none());
        f.input.focus_handle(cx)
    });
    assert!(ui.update(|w, _| input.is_focused(w)));
    click(ui, "v-folder-open");
    click(ui, "v-folder-entry-0");
    assert!(ui.debug_bounds("v-folder-use").unwrap().bottom() < px(300.));
    click(ui, "v-folder-use");
    let count = view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), "/home/한 글 日本語");
        assert_eq!(f.version, s.vibe.state().version);
        s.vibe.state().projects.len()
    });
    click(ui, "v-yes");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert_eq!(s.vibe.state().projects.len(), count + 1);
        assert_eq!(
            s.vibe.state().projects.last().unwrap().name,
            "/home/한 글 日本語"
        );
    });
}

#[gpui::test]
fn question_cards_choose_by_index_across_chat_and_details(cx: &mut TestAppContext) {
    use serde_json::json;
    for multiple in [false, true] {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1080.), px(840.)));
        view.update(ui, |s, cx| {
            s.preview_vibe("chat", cx);
            let mut state = s.vibe.state().clone();
            state.messages.clear();
            let ticket = &mut state.approvals[0];
            ticket.kind = "question".into();
            ticket.body = "Pick parts".into();
            ticket.form = Some(serde_json::from_value(json!({
                "question":ticket.body,"index":1,"total":2,"custom":true,"multiple":multiple,
                "options":[{"label":"UI","description":"Mobile","recommended":true},{"label":"Core"}]
            })).unwrap());
            s.vibe.accept("Mac Studio",state,cx);
        });
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.vibe.choices.is_empty()));
        assert!(
            ui.debug_bounds("v-answer-qa").is_none(),
            "multiple={multiple}"
        );
        click(ui, "v-choice-qa-0");
        click(ui, "v-custom-qa");
        view.update(ui, |s, cx| {
            assert_eq!(s.vibe.prompt.as_ref().unwrap().context, "Pick parts");
            let mut state = s.vibe.state().clone();
            state.approvals[0].revision += 1;
            state.version += 1;
            s.vibe.accept("Mac Studio", state, cx);
            assert!(s.vibe.prompt.is_none());
            assert!(s.vibe.choices.is_empty());
        });
        redraw(ui);
        click(ui, "v-choice-qa-0");
        click(ui, "v-request-qa");
        click(ui, "v-popup-choice-qa-1");
        click(ui, "v-popup-answer-qa");
        view.read_with(ui, |s, _| {
            let q = &s.vibe.sample_request;
            assert_eq!(q["op"], "decide");
            assert_eq!(q["approval"], "qa");
            assert_eq!(
                q["answer"]["selected"],
                if multiple { json!([0, 1]) } else { json!([1]) }
            );
            assert!(s.vibe.choices.is_empty());
        });
    }
}

#[gpui::test]
fn compact_project_registration_and_question_keep_their_input(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(400.), px(300.)));
    view.update(ui, |s, cx| s.preview_vibe("projects", cx));
    redraw(ui);
    let add_host = ui.update(|_, cx| {
        view.read(cx)
            .vibe
            .navigation
            .button(&"v-new-host".into(), cx)
    });
    ui.update(|w, _| w.focus(&add_host));
    ui.simulate_keystrokes("tab");
    redraw(ui);
    let register = ui.debug_bounds("v-register").unwrap();
    let popup = ui.debug_bounds("v-setup-panel").unwrap();
    let close = ui.debug_bounds("v-setup-close").unwrap();
    assert!(popup.left() > px(0.) && popup.right() < px(400.));
    assert!(popup.top() > px(0.) && popup.bottom() < px(300.));
    assert!(
        register.top() > close.bottom() && register.bottom() < popup.bottom(),
        "{register:?}"
    );
    ui.simulate_keystrokes("enter");
    redraw(ui);
    ui.simulate_input("/work/日本語");
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), "/work/日本語");
    });
    ui.simulate_keystrokes("escape");
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.approvals[0].kind = "question".into();
        state.approvals[0].body = "Which file?".into();
        s.vibe.go(super::Chat);
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    click(ui, "v-answer-qa");
    view.read_with(ui, |s, _| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.context, "Which file?");
        assert!(prompt.command.get("context").is_none());
    });
    ui.simulate_input("한글 日本語");
    ui.simulate_keystrokes("tab shift-tab enter");
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none());
        assert!(s.vibe.state().approvals.is_empty());
        assert_eq!(s.vibe.state().version, 2);
    });
}

#[gpui::test]
fn failed_provider_shows_recovery_and_pins_the_retry_confirmation(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(880.), px(740.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.approvals.clear();
        state.run = "interrupted-run".into();
        state.status = "failed".into();
        state.messages = vec![super::VibeMessage {
            seq: 41,
            agent: "Grok".into(),
            role: "failed".into(),
            body: super::t("vibe.interrupted").into(),
            ..Default::default()
        }];
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-failed-41").is_some());
    assert!(ui.debug_bounds("v-failure-setup").is_some());
    let retry = ui.debug_bounds("v-restart").unwrap().center();
    click(ui, "v-restart");
    view.read_with(ui, |s, _| {
        let prompt = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(prompt.command["run"], "interrupted-run");
        assert_eq!(prompt.command["context"], super::t("vibe.restart_hint"));
        assert_eq!(s.vibe.state().status, "failed");
    });
    click(ui, "v-no");
    view.update(ui, |s, cx| {
        s.vibe.disconnect_host("Mac Studio", cx);
        assert!(!s.vibe.state().connected && s.vibe.prompt.is_none());
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-offline").is_some());
    // GPUI can retain old debug bounds. The former target must no longer be interactive.
    ui.simulate_click(retry, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.prompt.is_none() && s.vibe.requested.is_none());
        assert_eq!(s.vibe.state().messages[0].role, "failed");
    });
}

#[gpui::test]
fn chat_and_selected_result_share_table_scrolling_copy_and_file_actions(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(450.), px(920.)));
    let sample: super::VibeMessage = serde_json::from_str(include_str!(
        "../../../androidApp/src/androidTest/assets/vibe-message.json"
    ))
    .unwrap();
    let output = "read src/foo.rs\n[raw](hidden.rs)\n**실행**\n";
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.approvals.clear();
        state.events = vec![
            super::VibeEvent {
                seq: 699,
                kind: "tool".into(),
                body: output.into(),
                ..Default::default()
            },
            super::VibeEvent {
                seq: 700,
                kind: "assistant".into(),
                body: sample.body,
                ..Default::default()
            },
        ];
        state.tasks[0].result = state.events[1].body.clone();
        state.build_messages();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    let table = ui.debug_bounds("v-msg-700-table-1").unwrap();
    let header = ui.debug_bounds("v-msg-700-table-1-0-0").unwrap();
    let cell = ui.debug_bounds("v-msg-700-table-1-1-0").unwrap();
    assert_eq!(header.left(), cell.left());
    assert_eq!(header.size.width, cell.size.width);
    ui.simulate_event(gpui::ScrollWheelEvent {
        position: table.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(-135.), px(0.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    redraw(ui);
    let scrolled = ui.debug_bounds("v-msg-700-table-1-0-0").unwrap().left();
    assert!(
        scrolled < header.left(),
        "{table:?} {header:?} {scrolled:?}"
    );
    assert_eq!(
        ui.debug_bounds("v-msg-700-table-1-1-0").unwrap().left(),
        scrolled
    );
    assert!(ui.debug_bounds("v-msg-700-link-1").is_none());
    click(ui, "v-msg-700-code-2-copy");
    let code = "let x = \"[skip](ignore.rs)\";\n";
    assert_eq!(
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        code
    );
    assert!(ui.debug_bounds("v-tool-699-copy").is_none());
    click(ui, "v-tool-699");
    click(ui, "v-tool-699-copy");
    assert_eq!(
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        output
    );
    let expanded_top = ui.debug_bounds("v-tool-699").unwrap().top();
    click(ui, "v-tool-699");
    assert!(ui.debug_bounds("v-tool-699").unwrap().top() > expanded_top);
    click(ui, "v-msg-700-link-0");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Files);
        assert_eq!(s.vibe.files[&s.vibe.scope()], "src/test.rs");
    });
    click(ui, "v-back");
    ui.simulate_resize(size(px(1440.), px(1100.)));
    redraw(ui);
    click(ui, "v-tasks");
    click(ui, "v-job-0");
    assert!(ui.debug_bounds("v-result-0-table-1").is_some());
    click(ui, "v-result-0-code-2-copy");
    assert_eq!(
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        code
    );
    click(ui, "v-result-0-link-0");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Files);
        assert_eq!(s.vibe.task(), "0");
    });
}

#[gpui::test]
fn tool_rows_stay_low_and_show_their_state_agent_and_model(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let bounds = |ui: &mut VisualTestContext, id: &'static str| ui.debug_bounds(id).unwrap();
    let tool = |seq, agent: &str, model: &str, state: &str| super::VibeEvent {
        seq,
        kind: "tool".into(),
        body: "cargo test --workspace ".repeat(20),
        agent: agent.into(),
        model: model.into(),
        state: state.into(),
        task: "2".into(),
        ..Default::default()
    };
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        state.approvals.clear();
        state.events = vec![
            tool(701, "Claude", "Sonnet", "running"),
            tool(702, "Codex", &"long-model".repeat(30), "done"),
            tool(703, "", "", ""),
        ];
        state.build_messages();
        state.connected = false;
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    bounds(ui, "v-tool-701-author");
    // Without a connection nobody knows whether it still runs. Bounds outlive
    // their frame, so this must come before the row shows its state.
    assert!(ui.debug_bounds("v-tool-701-status").is_none());
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.connected = true;
        s.vibe.accept("Mac Studio", state, cx);
    });
    for width in [420., 1240.] {
        ui.simulate_resize(size(px(width), px(920.)));
        redraw(ui);
        for (row, author) in [
            ("v-tool-701", "v-tool-701-author"),
            ("v-tool-702", "v-tool-702-author"),
        ] {
            let (row, author) = (bounds(ui, row), bounds(ui, author));
            assert!(author.size.width > px(40.), "{width}");
            // The command keeps more than half.
            assert!(
                author.left() >= row.left() + row.size.width * 0.55,
                "{width}"
            );
            assert!(row.size.height <= px(24.), "{width}");
            assert!(author.right() <= row.right(), "{width}");
        }
        assert!(ui.debug_bounds("v-tool-703-author").is_none());
        // Only an unfinished tool spells its state out.
        assert!(bounds(ui, "v-tool-701-status").right() <= bounds(ui, "v-tool-701-author").left());
        assert!(ui.debug_bounds("v-tool-702-status").is_none());
        assert!(ui.debug_bounds("v-tool-703-status").is_none());
    }
}

#[gpui::test]
fn paging_streaming_and_approvals_keep_the_same_chat_line_and_composer(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(420.), px(720.)));
    let event = |seq| super::VibeEvent {
        seq,
        kind: "tool".into(),
        body: format!("행 {seq} 日本語 😀\n{}", "src/長い/".repeat(80)),
        ..Default::default()
    };
    let approval = view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        let mut state = s.vibe.state().clone();
        let ticket = state.approvals.pop().unwrap();
        state.conversations[0].profile = serde_json::json!({"model": "long-model".repeat(200)});
        state.events = (101..=1600).map(event).collect();
        state.tasks = vec![super::VibeTask {
            kind: "main".into(),
            status: "running".into(),
            result: "**未完".into(),
            ..Default::default()
        }];
        state.build_messages();
        s.vibe.accept("Mac Studio", state, cx);
        ticket
    });
    redraw(ui);
    let (scroll, field) = view.read_with(ui, |s, _| {
        let key = s.vibe.key();
        (
            s.vibe.chats[&key].scroll.clone(),
            s.vibe.drafts[&key].clone(),
        )
    });
    // Header, five recent tools and a streaming response.
    assert_eq!(scroll.item_count(), 7);
    assert!(ui.debug_bounds("v-tool-1595").is_none());
    assert!(ui.debug_bounds("v-tool-1596").is_some());
    assert!(ui.debug_bounds("v-tool-1600").is_some());
    click(ui, "v-tools-101");
    assert_eq!(scroll.item_count(), 1502);
    assert!(ui.debug_bounds("v-tool-101").is_some());
    click(ui, "v-tools-101");
    assert_eq!(scroll.item_count(), 7);
    click(ui, "v-tools-101");
    assert!(ui.debug_bounds("v-tool-501").is_none());
    assert!(
        ui.debug_bounds("v-model").unwrap().right() <= ui.debug_bounds("v-stop").unwrap().left()
    );
    scroll.scroll_to(gpui::ListOffset {
        item_ix: 401,
        offset_in_item: px(7.),
    });
    redraw(ui);
    click(ui, "v-tool-502");
    ui.update(|w, cx| w.focus(&field.focus_handle(cx)));
    ui.simulate_input("이어 쓰기 · 続ける");
    redraw(ui);
    let y = ui.debug_bounds("v-tool-502").unwrap().top();
    for (i, body) in [
        "`[hidden](private.rs)",
        "```rs\n[skip](inside)",
        "완료 [file](src/test.rs)",
    ]
    .iter()
    .enumerate()
    {
        view.update(ui, |s, cx| {
            let mut state = s.vibe.state().clone();
            if i == 0 {
                state.approvals.push(approval.clone());
                state.events.push(event(1601));
            } else if i == 1 {
                state.events.splice(0..0, (1..=100).map(event));
            } else {
                state.approvals.clear();
            }
            state.tasks[0].result = body.to_string();
            state.build_messages();
            s.vibe.accept("Mac Studio", state, cx);
            cx.notify();
        });
        redraw(ui);
        assert!(ui.update(|w, cx| field.focus_handle(cx).is_focused(w)));
        assert_eq!(
            field.read_with(ui, |i, _| i.content.to_string()),
            "이어 쓰기 · 続ける"
        );
        assert_eq!(scroll.logical_scroll_top().offset_in_item, px(7.));
        assert_eq!(
            scroll.logical_scroll_top().item_ix,
            if i == 0 { 401 } else { 501 }
        );
        assert_eq!(ui.debug_bounds("v-tool-502").unwrap().top(), y);
        assert!(ui.debug_bounds("v-tool-502-copy").is_some());
    }
}

#[gpui::test]
fn selected_task_keeps_the_reading_offset_when_a_permission_arrives(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(880.)));
    let (scroll, ticket) = view.update(ui, |s, cx| {
        s.preview_vibe("tasks", cx);
        let mut state = s.vibe.state().clone();
        let ticket = state.approvals.pop().unwrap();
        state.tasks[0].result = "처리 중 · 処理中\n".repeat(180);
        state.build_messages();
        s.vibe.accept("Mac Studio", state, cx);
        (s.vibe.task_scroll(), ticket)
    });
    redraw(ui);
    click(ui, "v-job-0");
    scroll.set_offset(gpui::point(px(0.), px(-930.)));
    redraw(ui);
    let before = scroll.logical_scroll_top();
    assert_eq!(before.0, 1);
    for approvals in [vec![ticket], Vec::new()] {
        view.update(ui, |s, cx| {
            let mut state = s.vibe.state().clone();
            state.approvals = approvals;
            state.tasks[0].result.push_str("追加\n");
            state.build_messages();
            s.vibe.accept("Mac Studio", state, cx);
            cx.notify();
        });
        redraw(ui);
        assert_eq!(scroll.logical_scroll_top(), before);
        view.read_with(ui, |s, _| assert_eq!(s.vibe.task(), "0"));
    }
}

#[gpui::test]
fn timings_expand_locally_and_follow_only_the_current_task_in_logs(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1520.), px(1080.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("tasks", cx);
        let mut state = s.vibe.state().clone();
        state.run = "measured".into();
        state.timing = Some(
            serde_json::from_value(serde_json::json!({
                "run":"measured", "summary":{"text":"max 3  ·  12.34 s"},
                "steps":[{"text":"probe  12 ms"}],
                "tasks":{"1":[{"text":"Git worktree  ✓"}]}
            }))
            .unwrap(),
        );
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-timing-steps").is_none());
    click(ui, "v-timing-toggle");
    assert!(ui.debug_bounds("v-timing-steps").is_some());
    view.read_with(ui, |s, _| {
        assert!(s.vibe.sample_request.is_null());
        assert!(s.vibe.progress_due.is_none());
    });
    click(ui, "v-node-1");
    click(ui, "v-side-log-full-Mac Studio-5");
    assert!(ui.debug_bounds("v-log-timing").is_some());
    let expanded = ui.debug_bounds("v-graph-toggle").unwrap().top();
    view.update(ui, |s, cx| {
        let mut next = s.vibe.state().clone();
        next.run = "replacement".into();
        s.vibe.accept("Mac Studio", next, cx);
        let state = s.vibe.state();
        assert!(state.run_timing().is_none());
        assert!(state.events.iter().all(|e| state.log_timing(e).is_none()));
        cx.notify();
    });
    redraw(ui);
    // GPUI retains debug bounds for previously painted elements. Check the
    // still-visible graph's position after the old run header is gone.
    assert!(ui.debug_bounds("v-graph-toggle").unwrap().top() < expanded);
}

#[gpui::test]
fn task_graph_list_tree_and_both_logs_select_the_same_job(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1520.), px(1160.)));
    view.update(ui, |s, cx| s.preview_vibe("tasks", cx));
    redraw(ui);
    let [root, left, right, join] = ["v-node-0", "v-node-1", "v-node-2", "v-node-3"]
        .map(|id| ui.debug_bounds(id).unwrap().center());
    assert!(root.x < left.x && left.x == right.x && left.x < join.x);
    assert!(left.y < root.y && root.y == join.y && root.y < right.y);
    click(ui, "v-node-1");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.task(), "1"); // plan name "2"
        for name in [s.vibe.key(), format!("tasks:{}", s.vibe.key())] {
            let rows = s.log_rows(&s.vibe.logs[&name], "");
            assert_eq!(rows.iter().map(|e| e.seq).collect::<Vec<_>>(), [5, 2]);
        }
    });
    assert!(ui.debug_bounds("v-job-logs-1").is_some());
    assert!(ui.debug_bounds("v-job-logs-2").is_none());
    assert!(ui.debug_bounds("v-side-log-Mac Studio-5").is_some());
    click(ui, "v-tray-2");
    click(ui, "v-log-full-Mac Studio-5");
    click(ui, "v-job-2");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.task(), "2");
        let rows = s.log_rows(&s.vibe.logs[&format!("tasks:{}", s.vibe.key())], "");
        assert_eq!(rows.iter().map(|e| e.seq).collect::<Vec<_>>(), [6, 3]);
    });
    assert!(ui.debug_bounds("v-log-Mac Studio-3").is_some());
    click(ui, "v-job-3");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.task(), "3"));
    assert!(ui.debug_bounds("v-logs-empty").is_some());
    click(ui, "v-job-0");
    click(ui, "v-job-logs-0");
    assert!(ui.debug_bounds("v-log-Mac Studio-4").is_some());
    ui.simulate_resize(size(px(400.), px(600.)));
    redraw(ui);
    let header = view.read_with(ui, |s, _| {
        s.vibe.task_scroll().bounds_for_item(0).unwrap().size.height
    });
    assert!(ui.debug_bounds("v-job-logs-0").is_some());
    click(ui, "v-graph-toggle");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.task_scroll().bounds_for_item(0).unwrap().size.height > header + px(100.));
    });
}

#[gpui::test]
fn reassignment_tracks_the_selected_job_and_rejects_a_superseded_plan(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(1120.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("tasks", cx);
        let mut state = s.vibe.state().clone();
        state.status = "waiting".into();
        state.approvals[0].kind = "limit".into();
        state.tasks[1].status = "proposed".into();
        s.vibe.accept("Mac Studio", state, cx);
    });
    redraw(ui);
    click(ui, "v-node-1");
    click(ui, "v-assign-1");
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.approvals[0].revision += 1;
        s.vibe.accept("Mac Studio", state, cx);
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.assignment.as_ref().unwrap().revision, 1);
        assert_eq!(s.vibe.state().approvals[0].revision, 2);
    });
    click(ui, "v-recheck-tasks");
    click(ui, "v-assign-1");
    click(ui, "v-model-Claude-Sonnet-low");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Tasks);
        assert_eq!(s.vibe.task(), "1");
        assert_eq!(s.vibe.state().tasks[1].profile["effort"], "low");
        assert_eq!(s.vibe.state().profile()["effort"], "high");
        assert_eq!(s.vibe.state().approvals[0].revision, 3);
    });
    click(ui, "v-approve-qa");
    view.update(ui, |s, cx| {
        assert!(s.vibe.state().approvals.is_empty());
        let mut state = s.vibe.state().clone();
        let mut other = state.clone();
        other.conversation = "other".into();
        other.tasks.clear();
        s.vibe.accept("Mac Studio", other, cx);
        assert!(s.vibe.task().is_empty());
        s.vibe.accept("Mac Studio", state.clone(), cx);
        assert_eq!(s.vibe.task(), "1");
        state.run = "replacement".into();
        state.tasks[1].id = "replanned".into();
        s.vibe.accept("Mac Studio", state, cx);
        assert!(s.vibe.task().is_empty());
        assert_eq!(s.log_rows(&s.vibe.logs[&s.vibe.key()], "").len(), 6);
    });
}

#[gpui::test]
fn home_log_rows_open_the_exact_conversation_on_each_host(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("home", cx);
        let mut other = s.vibe.state().clone();
        let mut event = other.home_events.pop().unwrap();
        event.project = "2".into();
        event.conversation = "4".into();
        event.conversation_name = "Connection test".into();
        other.home_events = vec![event.clone(), event];
        s.vibe.accept("Lab", other.clone(), cx);
        s.vibe.accept("Lab", other.clone(), cx);
        let rows = s.home_log_rows(2, "");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].source, "Lab · API Server · Connection test");
        assert_eq!(rows[1].source, "Mac Studio · Dashboard · Release checks");
        assert_eq!(rows[2].source, "Mac Studio · DGL · Reconnect after sleep");
        assert_eq!(s.home_log_rows(3, "").len(), 2);
        other.connected = false;
        s.vibe.accept("Lab", other.clone(), cx);
        assert_eq!(s.home_log_rows(2, "").len(), 2);
        other.connected = true;
        s.vibe.accept("Lab", other, cx);
    });
    redraw(ui);
    click(ui, "v-tray-2");
    click(ui, "v-home-log-Lab-7");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Chat);
        assert_eq!(s.vibe.key(), "Lab:2:4");
        assert_eq!(s.vibe.state().chat().unwrap().name, "Connection test");
        assert!(s.vibe.state().events.is_empty());
    });
    click(ui, "v-back");
    click(ui, "v-home-log-Mac Studio-7");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.key(), "Mac Studio:1:3");
        assert_eq!(s.vibe.state().chat().unwrap().name, "Release checks");
    });
    click(ui, "v-back");
    let old_row = ui.debug_bounds("v-home-log-Mac Studio-7").unwrap().center();
    view.update(ui, |s, cx| {
        for host in s.vibe.hosts.values_mut() {
            host.home_events.clear();
            host.events.push(super::VibeEvent {
                seq: 7,
                body: "Only in the selected chat".into(),
                ..Default::default()
            });
        }
        assert!(!s.vibe.state().events.is_empty());
        assert!(s.home_log_rows(2, "").is_empty());
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-home-logs-empty").is_some());
    ui.simulate_click(old_row, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| assert_eq!(s.vibe.here.screen, super::Home));
}

#[gpui::test]
fn log_filters_full_copy_and_live_scroll_are_scoped(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1600.), px(920.)));
    let body = format!("First line\n{}\nHidden result", "한".repeat(300));
    view.update(ui, |s, cx| {
        s.preview_vibe("home", cx);
        let mut other = s.vibe.state().clone();
        let mut event = other.home_events.pop().unwrap();
        event.body = body.clone();
        other.home_events = vec![event];
        s.vibe.accept("Lab", other, cx);
    });
    redraw(ui);
    click(ui, "v-tray-3");
    view.update(ui, |s, cx| {
        for st in s.vibe.hosts.values_mut() {
            st.home_events.last_mut().unwrap().truncated = true;
        }
        assert!(s.vibe.body_requests(cx).is_empty());
        s.vibe
            .log_mut(false)
            .query
            .as_ref()
            .unwrap()
            .update(cx, |i, cx| i.set_content("needle", cx));
        let q = s.vibe.body_requests(cx);
        assert_eq!(q.len(), 2);
        assert_ne!(q[0].0, q[1].0);
        for (_, req) in q {
            assert_eq!(req, serde_json::json!({"op":"homeBody","seqs":[7]}));
        }
        s.vibe
            .log_mut(false)
            .query
            .as_ref()
            .unwrap()
            .update(cx, |i, cx| i.set_content("", cx));
        for st in s.vibe.hosts.values_mut() {
            st.home_events.last_mut().unwrap().truncated = false;
        }
    });
    click(ui, "v-log-filter-0");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, cx| {
        view.read(cx)
            .vibe
            .navigation
            .button(&"v-log-filter-0".into(), cx)
            .is_focused(w)
    }));
    for (index, choice) in [
        ("v-log-filter-0", "v-log-choose-0-Lab:1"),
        ("v-log-filter-1", "v-log-choose-1-Codex"),
        ("v-log-filter-2", "v-log-choose-2-Lab:7"),
        ("v-log-filter-3", "v-log-choose-3-failed"),
    ] {
        click(ui, index);
        click(ui, choice);
    }
    for query in ["FIRST", "hidden result"] {
        view.update(ui, |s, cx| {
            s.vibe
                .log_mut(false)
                .query
                .as_ref()
                .unwrap()
                .update(cx, |i, cx| i.set_content(query, cx));
        });
        redraw(ui);
        assert!(ui.debug_bounds("v-home-log-Lab-7").is_some());
        view.read_with(ui, |s, cx| {
            let log = &s.vibe.logs["home"];
            let rows = s.log_rows(log, &log.search(cx));
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].source, "Lab · Dashboard · Release checks");
        });
    }
    click(ui, "v-log-full-Lab-7");
    click(ui, "v-log-copy");
    assert_eq!(
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        body
    );
    click(ui, "v-log-close");
    click(ui, "v-home-log-Lab-7");
    let chat_body = format!("Chat line\n{}\nChat only", "日".repeat(270));
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.tool, 2);
        let chat = s.vibe.hosts.get_mut("Lab").unwrap();
        chat.events = vec![super::VibeEvent {
            seq: 7,
            kind: "assistant".into(),
            body: chat_body.clone(),
            ..Default::default()
        }];
        let input = s.vibe.log_mut(false).query.as_ref().unwrap();
        assert!(input.read(cx).content.is_empty());
        input.update(cx, |i, cx| i.set_content("chat only", cx));
    });
    redraw(ui);
    click(ui, "v-log-full-Lab-7");
    click(ui, "v-log-copy");
    assert_eq!(
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        chat_body
    );
    click(ui, "v-log-close");
    click(ui, "v-back");
    view.read_with(ui, |s, cx| {
        let log = &s.vibe.logs["home"];
        let rows = s.log_rows(log, &log.search(cx));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "Lab · Dashboard · Release checks");
    });
    click(ui, "v-log-reset");
    assert!(ui.debug_bounds("v-home-log-Mac Studio-7").is_some());
    view.read_with(ui, |s, cx| {
        let log = &s.vibe.logs["home"];
        assert!(log.search(cx).is_empty());
        assert_eq!(s.log_rows(log, "").len(), 2);
    });
    let scroll = view.update(ui, |s, cx| {
        assert_eq!(s.vibe.tool, 3);
        let events = &mut s.vibe.hosts.get_mut("Lab").unwrap().home_events;
        let event = events[0].clone();
        events.extend((8..38).map(|seq| super::VibeEvent {
            seq,
            time: Some(event.time.unwrap() + seq as f64),
            ..event.clone()
        }));
        cx.notify();
        s.vibe.log_mut(false).scroll.0.borrow().base_handle.clone()
    });
    redraw(ui);
    scroll.set_offset(gpui::point(px(0.), px(-137.)));
    redraw(ui);
    view.update(ui, |s, cx| {
        let events = &mut s.vibe.hosts.get_mut("Lab").unwrap().home_events;
        events.push(super::VibeEvent {
            seq: 38,
            time: Some(events.last().unwrap().time.unwrap() + 1.),
            ..events[0].clone()
        });
        cx.notify();
    });
    redraw(ui);
    assert_eq!(scroll.offset().y, px(-181.));
    click(ui, "v-log-latest");
    assert_eq!(scroll.offset().y, px(0.));
}

#[gpui::test]
fn auto_probe_yields_to_a_tab_and_does_not_replay_a_draft(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        use crate::host_tree::{PROBE_IDLE, Probe, expand_key};
        use std::sync::Arc;
        let host = crate::ui_tests::ordered_host("lab", None);
        s.local.hosts.push(host.clone());
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.local.preferences.vibe_auto.push(host.id.clone());
        let probe = s.connect(&host, Credential::default(), None);
        s.expanded.insert(expand_key(&host.id));
        s.probes.insert(
            host.id.clone(),
            Probe::new(host.clone(), probe.clone(), Instant::now() - PROBE_IDLE),
        );
        s.poll_vibe(cx);
        s.tick_probes(&mut Vec::new(), cx);
        assert!(Arc::ptr_eq(&s.vibe.connections["lab"], &probe));
        assert!(s.probes["lab"].connection.is_some());

        s.vibe.here.host = host.id.clone();
        s.vibe.here.screen = super::Chat;
        let mut live = super::VibeHostOverview {
            connected: true,
            installed: true,
            version: 10,
            project: "p".into(),
            conversation: "chat".into(),
            ..Default::default()
        };
        s.vibe.accept("lab", live.clone(), cx);
        let key = s.vibe.key();
        let input = super::field("", cx);
        input.update(cx, |i, cx| i.set_content("mine", cx));
        s.vibe.drafts.insert(key.clone(), input);
        s.vibe
            .remember_send("old".into(), Some("mine".into()), false, cx);
        s.vibe.hosts.get_mut("lab").unwrap().busy = true;
        let tab = s.create_tab(host, Credential::default(), None, cx);
        let replacement = s
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .unwrap()
            .connection
            .clone();
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        assert!(Arc::ptr_eq(&s.vibe.connections["lab"], &replacement));
        assert!(s.vibe.sent.is_empty());
        let request = &s.vibe.requested.as_ref().unwrap().1;
        assert_eq!(request["op"], "snapshot");
        assert_eq!(request["conversation"], "chat");
        assert!(request.get("text").is_none());
        live.ack = "old".into();
        s.vibe.accept("lab", live, cx);
        assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "mine");
        s.close_probe("lab");
        s.close_tab(tab);
        assert_eq!(
            replacement.vibe_request(10, serde_json::json!({"op":"send","text":"late"})),
            Err(dgl_core::Error::Closed)
        );
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        assert!(!s.vibe.state().connected && s.vibe.connections.is_empty());
    });
}

#[gpui::test]
fn manual_mode_expires_an_idle_probe_and_keeps_an_unconfirmed_edit(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        use crate::host_tree::{PROBE_IDLE, Probe, expand_key};
        let host = crate::ui_tests::ordered_host("lab", None);
        s.local.hosts.push(host.clone());
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        let probe = s.connect(&host, Credential::default(), None);
        s.expanded.insert(expand_key(&host.id));
        s.probes
            .insert(host.id.clone(), Probe::new(host, probe, Instant::now()));
        s.poll_vibe(cx);
        s.vibe.here.host = "lab".into();
        s.vibe.here.screen = super::Files;
        let doc = super::VibeDocument {
            file: "file".into(),
            text: "base".into(),
            revision: "one".into(),
            ..Default::default()
        };
        let mut state = super::VibeHostOverview {
            connected: true,
            installed: true,
            project: "p".into(),
            detail: Some(super::VibeDetail {
                document: Some(doc.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        s.vibe.accept("lab", state.clone(), cx);
        let buf = s.vibe.docs.values_mut().next().unwrap();
        buf.editing = true;
        buf.input.update(cx, |i, cx| i.set_content("mine", cx));
        buf.saving = Some("save".into());
        s.vibe.hosts.get_mut("lab").unwrap().busy = true;
        s.local.preferences.vibe_mode = false;
        let last = Instant::now() - PROBE_IDLE;
        s.probes.get_mut("lab").unwrap().used = last;
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        assert_eq!(s.probes["lab"].used, last);
        s.tick_probes(&mut Vec::new(), cx);
        assert!(s.probes["lab"].connection.is_none());
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        assert!(!s.vibe.saving() && s.vibe.dirty(cx));
        state.ack = "save".into();
        let external = super::VibeDocument {
            text: "external".into(),
            revision: "two".into(),
            ..doc.clone()
        };
        state.detail.as_mut().unwrap().document = Some(external.clone());
        s.vibe.accept("lab", state, cx);
        let buf = s.vibe.docs.values().next().unwrap();
        assert_eq!(buf.base, doc);
        assert_eq!(buf.input.read(cx).content.as_ref(), "mine");
        assert_eq!(buf.latest.as_ref(), Some(&external));
    });
}

#[gpui::test]
fn home_logs_do_not_connect_to_unselected_hosts(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1240.), px(800.)));
    view.update(ui, |s, cx| {
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.local.hosts.push(HostProfile {
            id: "saved".into(),
            alias: "Saved".into(),
            hostname: "example.test".into(),
            credential_ref: "fixture".into(),
            ..s.local_host()
        });
        assert!(s.local.preferences.vibe_auto.is_empty());
        s.poll_vibe(cx);
    });
    redraw(ui);
    click(ui, "v-tray-3");
    view.read_with(ui, |s, _| {
        assert_ne!(s.vibe.home_tick, 0);
        assert!(s.vibe.auto.is_empty());
        assert!(s.probes.is_empty() && s.tabs.is_empty());
        assert!(s.home_log_rows(3, "").is_empty());
    });
}

#[gpui::test]
fn first_message_choices_follow_the_draft_not_the_project(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-nav-List");
    click(ui, "v-new");
    let (key, version) = view.update(ui, |s, cx| {
        let v = &s.vibe;
        assert!(v.state().conversation.is_empty());
        assert_eq!(v.level(), 1);
        v.drafts[&v.key()].update(cx, |i, cx| i.set_content("첫 요청", cx));
        (v.key(), v.state().version)
    });
    click(ui, "v-model");
    click(ui, "v-model-Codex-gpt-5-low");
    click(ui, "v-orch");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, Some(super::Team)));
    click(ui, "v-chat-level-2");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| {
        let v = &s.vibe;
        assert!(v.setup.is_none());
        assert_eq!(v.state().version, version);
        assert_eq!(v.composer_profile()["effort"], "low");
        assert_eq!(v.level(), 2);
        assert_eq!(v.state().profile()["effort"], "high");
        assert_eq!(v.state().selected().unwrap().settings["orchestrate"], true);
    });
    click(ui, "v-project-Mac Studio-1");
    click(ui, "v-new");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.state().project, "1");
        assert!(s.vibe.initial_options().is_none());
        assert_eq!(s.vibe.level(), 1);
    });
    click(ui, "v-back");
    click(ui, "v-back");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.key(), key);
        assert_eq!(v.drafts[&key].read(cx).content.as_ref(), "첫 요청");
        assert_eq!(v.composer_profile()["effort"], "low");
        assert_eq!(v.level(), 2);
    });
    click(ui, "v-send");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.state().chat().unwrap().profile["effort"], "low");
        assert_eq!(v.state().chat().unwrap().orchestrate, 2);
        assert!(v.drafts[&key].read(cx).content.is_empty());
        assert!(!v.initial.contains_key(&key));
    });
    click(ui, "v-orch");
    click(ui, "v-chat-level-0");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.state().chat().unwrap().orchestrate, 0)
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    click(ui, "v-new");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.level(), 1);
        assert_eq!(s.vibe.composer_profile()["effort"], "high");
    });
}

#[gpui::test]
fn new_chat_drafts_stay_whole_until_the_unchanged_request_is_confirmed(cx: &mut TestAppContext) {
    const TEXT: &str = "😀 @\"src/한글 日本語.rs\" 확인";
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let open = |ui: &mut VisualTestContext, project: &str| {
        view.update(ui, |s, cx| {
            s.open_vibe("Mac Studio".into(), project.into(), Some("".into()), cx)
        });
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.key(), format!("Mac Studio:{project}:"));
            s.vibe.drafts[&s.vibe.key()].clone()
        })
    };
    let options = serde_json::json!({
        "profile":{"agent":"Codex","model":"gpt-5","effort":"low"}, "orchestrate":2});
    let selected = "😀 ".len().."😀 @\"src/한글 日本語.rs\"".len();
    let fill = |ui: &mut VisualTestContext| {
        view.update(ui, |s, cx| {
            let key = "Mac Studio:0:".to_owned();
            s.vibe.drafts[&key].update(cx, |i, cx| {
                i.set_content(TEXT, cx);
                i.restore_selection(selected.clone(), true, cx);
            });
            s.vibe.initial.insert(key.clone(), options.clone());
            s.vibe.plans.insert(key);
        });
    };
    let whole = |ui: &mut VisualTestContext, text: &str| {
        view.read_with(ui, |s, cx| {
            let v = &s.vibe;
            assert_eq!(v.drafts["Mac Studio:0:"].read(cx).content.as_ref(), text);
            assert_eq!(v.initial["Mac Studio:0:"], options);
            assert!(v.plans.contains("Mac Studio:0:"));
        });
    };
    let first = open(ui, "0");
    fill(ui);
    let second = open(ui, "1");
    second.update(ui, |i, cx| i.set_content("other project", cx));
    view.read_with(ui, |s, _| assert!(s.vibe.initial_options().is_none()));
    assert_eq!(open(ui, "0"), first);
    whole(ui, TEXT);
    first.read_with(ui, |i, _| {
        assert_eq!(i.selection_range(), selected);
        assert_eq!(i.cursor_offset(), selected.start);
    });

    let send = |ui: &mut VisualTestContext| {
        view.update(ui, |s, cx| {
            s.vibe
                .remember_send("sent".into(), Some(TEXT.into()), true, cx);
            s.vibe.hosts.get_mut("Mac Studio").unwrap().busy = true;
        });
    };
    let reply = |ui: &mut VisualTestContext, ack: &str, error: &str| {
        view.update(ui, |s, cx| {
            let mut state = s.vibe.state().clone();
            state.version += 1;
            state.busy = false;
            state.ack = ack.into();
            if ack == "sent" && error.is_empty() {
                state.conversation = "created".into();
            }
            state.error = error.into();
            s.vibe.accept("Mac Studio", state, cx);
            assert!(s.vibe.sent.is_empty());
        });
        redraw(ui);
    };
    // Neither an error, another receipt nor a lost connection confirms the request.
    for (ack, error) in [("", "stale"), ("older", "")] {
        send(ui);
        reply(ui, ack, error);
        whole(ui, TEXT);
    }
    send(ui);
    let connected = view.update(ui, |s, cx| {
        let connected = s.vibe.state().clone();
        s.vibe.disconnect_host("Mac Studio", cx);
        assert!(s.vibe.sent.is_empty());
        connected
    });
    whole(ui, TEXT);
    view.update(ui, |s, cx| s.vibe.accept("Mac Studio", connected, cx));
    // What was typed after sending is a new draft with all of its choices.
    send(ui);
    let more = format!("{TEXT} 더");
    first.update(ui, |i, cx| i.set_content(&more, cx));
    reply(ui, "sent", "");
    whole(ui, &more);
    open(ui, "0");
    fill(ui);
    send(ui);
    reply(ui, "sent", "");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert!(v.drafts["Mac Studio:0:"].read(cx).content.is_empty());
        assert!(!v.initial.contains_key("Mac Studio:0:"));
        assert!(!v.plans.contains("Mac Studio:0:"));
        let other = v.drafts["Mac Studio:1:"].read(cx);
        assert_eq!(other.content.as_ref(), "other project");
    });
}

#[gpui::test]
fn first_setup_starts_with_yolo_and_saves_only_the_confirmed_choice(cx: &mut TestAppContext) {
    let saved = |s: &super::Desktop| {
        let bytes = fs::read(&s.path).unwrap();
        let saved = dgl_core::model::LocalState::decode(&bytes).unwrap();
        (saved.preferences.vibe_mode, saved.preferences.vibe_yolo)
    };
    for (width, height) in [(1440., 900.), (520., 320.)] {
        for expected in [true, false] {
            let (view, ui) = setup(cx);
            ui.simulate_resize(size(px(width), px(height)));
            view.update(ui, |s, _| s.local.preferences.vibe_yolo = None);
            ui.update(|w, cx| view.update(cx, |s, cx| s.set_vibe(true, w, cx)));
            redraw(ui);
            // Leaving without Start keeps the question open and connects to nothing.
            click(ui, "v-intro-yolo");
            ui.simulate_keystrokes("escape");
            redraw(ui);
            view.read_with(ui, |s, _| {
                assert_eq!(saved(s), (false, None));
                assert!(s.vibe.connections.is_empty());
            });
            ui.update(|w, cx| view.update(cx, |s, cx| s.set_vibe(true, w, cx)));
            redraw(ui);
            // Bounds outlive their frame, so the workspace must not have been drawn before Start.
            assert!(ui.debug_bounds("v-tray-1").is_none());
            // Manual mode, the option, then Start.
            ui.simulate_keystrokes(if expected {
                "tab tab tab enter"
            } else {
                "tab tab enter tab enter"
            });
            redraw(ui);
            view.read_with(ui, |s, _| assert_eq!(saved(s), (true, Some(expected))));
            assert!(ui.debug_bounds("v-tray-1").is_some());
        }
    }
}

#[gpui::test]
fn buttons_in_panels_are_as_wide_as_their_labels(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    for (screen, buttons) in [
        ("files", vec!["v-sftp"]),
        ("changes", vec!["v-original", "v-recheck"]),
        ("home", vec!["v-add-host", "v-start"]),
        ("projects", vec!["v-new-host", "v-register"]),
        ("settings", vec!["v-toggle-yolo"]),
        ("roles", vec!["v-picker-main", "v-picker-fallback"]),
        ("collaboration", vec!["v-toggle-autoPlan"]),
    ] {
        view.update(ui, |s, cx| {
            s.preview_vibe(screen, cx);
            cx.notify();
        });
        redraw(ui);
        for id in buttons {
            let button = ui
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            // One line high and far from filling the panel it sits in.
            assert!(
                button.size.width > px(40.) && button.size.width < px(300.),
                "{id}: {button:?}"
            );
            assert!(button.size.height <= px(34.), "{id}: {button:?}");
        }
    }
}

#[gpui::test]
fn yolo_toggles_share_one_choice_that_is_sent_with_every_new_run(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-stop");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.sample_request["op"], "stop");
        assert!(s.vibe.sample_request.get("yolo").is_none());
    });
    let draft = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    for expected in [false, true] {
        click(ui, "v-yolo");
        view.read_with(ui, |s, _| {
            let saved = dgl_core::model::LocalState::decode(&fs::read(&s.path).unwrap()).unwrap();
            assert_eq!(saved.preferences.vibe_yolo, Some(expected));
        });
        draft.update(ui, |i, cx| i.set_content("work", cx));
        click(ui, "v-send");
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.sample_request["op"], "send");
            assert_eq!(s.vibe.sample_request["yolo"], expected);
        });
        click(ui, "v-stop");
    }
    view.update(ui, |s, _| s.vibe.open_setup(super::Settings));
    redraw(ui);
    click(ui, "v-toggle-yolo");
    view.read_with(ui, |s, _| {
        assert_eq!(s.local.preferences.vibe_yolo, Some(false));
        // The toggle is a device choice. The host's project settings stay as they were.
        assert_ne!(s.vibe.sample_request["op"], "toggle");
        for (q, carried) in [("restart", true), ("revise", false), ("decide", false)] {
            let q = s.with_permissions(serde_json::json!({ "op": q }));
            assert_eq!(q.get("yolo").is_some(), carried);
        }
    });
}

#[gpui::test]
fn composer_resizes_within_its_chat_and_shares_the_dialog_draft(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point};
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1280.), px(800.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let draft = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    let bounds = |ui: &mut VisualTestContext| draft.read_with(ui, |i, _| i.text_bounds());
    let resize = |ui: &mut VisualTestContext, dy: f32| {
        let at = ui.debug_bounds("v-draft-resize").unwrap().center();
        let to = point(at.x, at.y + px(dy));
        ui.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        redraw(ui);
    };
    let base = bounds(ui);
    assert!(base.size.height >= px(52.), "{base:?}");
    resize(ui, -115.);
    let grown = bounds(ui);
    assert_eq!(grown.size.height, base.size.height + px(115.));
    resize(ui, 150.);
    assert_eq!(bounds(ui).size.height, px(24.));
    resize(ui, -600.);
    assert!(ui.debug_bounds("v-chat-body").unwrap().size.height >= px(40.));
    ui.simulate_resize(size(px(400.), px(300.)));
    redraw(ui);
    let small = bounds(ui);
    assert!(
        small.size.height >= px(24.) && small.size.height < grown.size.height,
        "{small:?}"
    );
    assert!(small.bottom() <= ui.debug_bounds("v-send").unwrap().top());
    assert!(
        ui.debug_bounds("v-send").unwrap().bottom() <= ui.debug_bounds("v-tray-1").unwrap().top()
    );
    draft.update(ui, |i, cx| {
        i.set_content("기록\nnext", cx);
        i.restore_selection(7..11, false, cx);
    });
    click(ui, "v-expand-draft");
    assert!(bounds(ui).size.height > small.size.height);
    ui.update(|w, cx| assert!(draft.focus_handle(cx).is_focused(w)));
    assert_eq!(draft.read_with(ui, |i, _| i.selection_range()), 7..11);
    ui.simulate_input("다음");
    ui.simulate_keystrokes("shift-enter");
    ui.simulate_input("줄");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert_eq!(bounds(ui).size, small.size);
    ui.update(|w, cx| assert!(draft.focus_handle(cx).is_focused(w)));
    let written = "기록\n다음\n줄";
    assert_eq!(
        draft.read_with(ui, |i, _| i.content.clone()).as_ref(),
        written
    );
    click(ui, "v-expand-draft");
    click(ui, "v-draft-attach");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.debug_bounds("v-draft-send").is_some());
    assert_eq!(
        draft.read_with(ui, |i, _| i.content.clone()).as_ref(),
        written
    );
    ui.update(|w, cx| assert!(view.read(cx).composer_accepts_key(w, cx)));
    ui.simulate_keystrokes("ctrl-enter");
    redraw(ui);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.state().events.last().unwrap().body, written);
        assert_eq!(s.vibe.setup, None);
        assert!(draft.read(cx).content.is_empty());
    });
}

#[gpui::test]
fn composer_enter_setting_persists_and_keeps_both_send_shortcuts(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-stop");
    let draft = view.read_with(ui, |s, _| {
        assert!(!s.local.preferences.vibe_enter_sends);
        s.vibe.drafts[&s.vibe.key()].clone()
    });
    for enabled in [true, false] {
        click(ui, "v-enter-send");
        view.read_with(ui, |s, _| {
            assert_eq!(s.local.preferences.vibe_enter_sends, enabled);
            let saved = dgl_core::model::LocalState::decode(&fs::read(&s.path).unwrap()).unwrap();
            assert_eq!(saved.preferences.vibe_enter_sends, enabled);
        });
        ui.update(|w, cx| w.focus(&draft.focus_handle(cx)));
        ui.simulate_input("첫 줄");
        ui.simulate_keystrokes("shift-enter");
        ui.simulate_input("둘째 줄");
        let text = "첫 줄\n둘째 줄";
        draft.read_with(ui, |i, _| assert_eq!(i.content.as_ref(), text));
        let before = view.read_with(ui, |s, _| s.vibe.state().events.len());
        ui.simulate_keystrokes("enter");
        redraw(ui);
        view.read_with(ui, |s, cx| {
            let events = &s.vibe.state().events;
            assert_eq!(events.len(), before + usize::from(enabled));
            if enabled {
                assert_eq!(events.last().unwrap().body, text);
                assert!(draft.read(cx).content.is_empty());
            } else {
                assert_eq!(draft.read(cx).content.as_ref(), format!("{text}\n"));
            }
        });
        for shortcut in ["ctrl-enter", "cmd-enter"] {
            draft.update(ui, |i, cx| i.set_content(shortcut, cx));
            ui.simulate_keystrokes(shortcut);
            redraw(ui);
            view.read_with(ui, |s, cx| {
                assert_eq!(s.vibe.state().events.last().unwrap().body, shortcut);
                assert!(draft.read(cx).content.is_empty());
            });
        }
    }
}

#[gpui::test]
fn composer_enter_respects_ime_and_selects_references_before_sending(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        s.local.preferences.vibe_enter_sends = true;
    });
    redraw(ui);
    click(ui, "v-stop");
    let (draft, before) = view.read_with(ui, |s, _| {
        (
            s.vibe.drafts[&s.vibe.key()].clone(),
            s.vibe.state().events.len(),
        )
    });
    ui.update(|w, cx| {
        w.focus(&draft.focus_handle(cx));
        draft.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "한", Some(1..1), w, cx);
        });
    });
    redraw(ui);
    ui.simulate_keystrokes("enter");
    ui.update(|w, cx| {
        draft.update(cx, |i, cx| {
            assert!(i.is_composing());
            assert_eq!(i.content.as_ref(), "한");
            i.replace_text_in_range(None, "한", w, cx);
        });
    });
    ui.simulate_input(" @input");
    redraw(ui);
    assert!(ui.debug_bounds("v-ref-pick").is_some());
    ui.simulate_keystrokes("shift-enter");
    draft.read_with(ui, |i, _| assert_eq!(i.content.as_ref(), "한 @input\n"));
    ui.simulate_input("@input");
    redraw(ui);
    ui.simulate_keystrokes("enter");
    redraw(ui);
    let expected = "한 @input\n@src/input.rs ";
    view.read_with(ui, |s, cx| {
        assert!(s.vibe.reference.is_none());
        assert_eq!(draft.read(cx).content.as_ref(), expected);
        assert_eq!(s.vibe.state().events.len(), before);
    });
    ui.simulate_keystrokes("enter");
    redraw(ui);
    view.read_with(ui, |s, cx| {
        let events = &s.vibe.state().events;
        assert_eq!(events.len(), before + 1);
        assert_eq!(events.last().unwrap().body, expected);
        assert!(draft.read(cx).content.is_empty());
    });
}

#[gpui::test]
fn composer_enter_preserves_the_draft_while_stopping_busy_or_offline(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let draft = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    for (status, busy, connected) in [
        ("stopping", false, true),
        ("", true, true),
        ("", false, false),
    ] {
        for enabled in [true, false] {
            let version = view.update(ui, |s, cx| {
                s.local.preferences.vibe_enter_sends = enabled;
                let mut state = s.vibe.state().clone();
                state.status = status.into();
                state.busy = busy;
                state.connected = connected;
                s.vibe.accept("Mac Studio", state, cx);
                s.vibe.state().version
            });
            redraw(ui);
            ui.update(|w, cx| w.focus(&draft.focus_handle(cx)));
            for (key, newline) in [
                ("enter", !enabled),
                ("shift-enter", true),
                ("ctrl-enter", false),
                ("cmd-enter", false),
            ] {
                draft.update(ui, |i, cx| i.set_content("draft", cx));
                ui.simulate_keystrokes("shift-left");
                ui.simulate_keystrokes(key);
                redraw(ui);
                view.read_with(ui, |s, cx| {
                    assert_eq!(s.vibe.state().version, version);
                    assert!(s.vibe.sent.is_empty());
                    let input = draft.read(cx);
                    let expected = if newline {
                        ("draf\n", 5..5)
                    } else {
                        ("draft", 4..5)
                    };
                    assert_eq!(
                        (input.content.as_ref(), input.selection_range()),
                        expected,
                        "{key}, enabled={enabled}, status={status:?}, busy={busy}, connected={connected}"
                    );
                });
            }
        }
    }
}

#[gpui::test]
fn reference_picker_edits_the_selection_and_ignores_stale_results(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1240.), px(800.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("chat", cx);
        s.vibe
            .hosts
            .get_mut("Mac Studio")
            .unwrap()
            .detail
            .as_mut()
            .unwrap()
            .entries = ["src/한글.rs", "src/한글 日本語.rs", "src/other.rs"]
            .map(|name| super::VibeEntry {
                name: name.into(),
                directory: false,
            })
            .into();
    });
    redraw(ui);
    let field = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    ui.update(|w, cx| w.focus(&field.focus_handle(cx)));
    ui.simulate_input("😀 old 끝");
    ui.simulate_keystrokes("home right right right right right shift-left shift-left shift-left");
    redraw(ui);
    assert_eq!(
        field.read_with(ui, |i, _| i.selection().0.to_owned()),
        "old"
    );
    click(ui, "v-attach");
    assert!(ui.debug_bounds("v-ref-pick").is_some());
    ui.simulate_keystrokes("escape");
    redraw(ui);
    field.read_with(ui, |i, _| {
        assert_eq!(i.content.as_ref(), "😀 old 끝");
        assert_eq!(i.selection().0, "old");
        assert_eq!(i.cursor_offset(), "😀 ".len());
    });
    ui.simulate_input("@src/한글");
    redraw(ui);
    ui.simulate_keystrokes("down enter");
    redraw(ui);
    field.read_with(ui, |i, _| {
        assert_eq!(i.content.as_ref(), "😀 @\"src/한글 日本語.rs\" 끝");
        assert_eq!(i.cursor_offset(), "😀 @\"src/한글 日本語.rs\" ".len());
    });
    view.read_with(ui, |s, _| assert!(s.vibe.reference.is_none()));
    ui.simulate_input("@other");
    redraw(ui);
    ui.simulate_keystrokes("tab");
    redraw(ui);
    assert_eq!(
        field.read_with(ui, |i, _| i.content.to_string()),
        "😀 @\"src/한글 日本語.rs\" @src/other.rs 끝"
    );
    ui.simulate_input("review");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.reference.is_none()));
    ui.simulate_input(" @\"한글 日");
    redraw(ui);
    ui.simulate_keystrokes("enter");
    redraw(ui);
    field.read_with(ui, |i, _| {
        assert!(i.content.ends_with("review @\"src/한글 日本語.rs\" 끝"))
    });
    ui.simulate_input("@한");
    redraw(ui);
    let old = view.read_with(ui, |s, _| s.vibe.state().references.clone());
    assert!(old.is_some());
    view.update(ui, |s, cx| {
        s.open_vibe("Mac Studio".into(), "1".into(), Some("3".into()), cx)
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        let mut state = s.vibe.state().clone();
        state.references = old;
        s.vibe.accept("Mac Studio", state, cx);
        assert!(s.vibe.reference.is_none());
        assert_eq!(s.vibe.key(), "Mac Studio:1:3");
        assert!(s.vibe.drafts[&s.vibe.key()].read(cx).content.is_empty());
    });
    redraw(ui);
    ui.update(|w, cx| view.update(cx, |s, cx| assert!(!s.reference_key("enter", w, cx))));
}

#[gpui::test]
fn reference_ime_and_line_attachments_preserve_the_draft(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let field = view.read_with(ui, |s, _| s.vibe.drafts[&s.vibe.key()].clone());
    ui.update(|w, cx| w.focus(&field.focus_handle(cx)));
    ui.simulate_input("memo @");
    redraw(ui);
    for word in ["한글", "にほん"] {
        ui.update(|w, cx| {
            field.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, word, None, w, cx);
            })
        });
        redraw(ui);
        ui.update(|w, cx| view.update(cx, |s, cx| assert!(!s.reference_key("enter", w, cx))));
        click(ui, "v-attach");
        ui.update(|w, cx| {
            field.update(cx, |i, cx| {
                assert_eq!(
                    i.marked_text_range(w, cx),
                    Some(6..6 + word.encode_utf16().count())
                );
                assert_eq!(i.content.as_ref(), format!("memo @{word}"));
            })
        });
    }
    ui.update(|w, cx| field.update(cx, |i, cx| i.replace_text_in_range(None, "input", w, cx)));
    redraw(ui);
    click(ui, "v-ref-pick");
    assert_eq!(
        field.read_with(ui, |i, _| i.content.to_string()),
        "memo @src/input.rs "
    );
    ui.simulate_keystrokes("home shift-right shift-right shift-right shift-right");
    view.update(ui, |s, cx| {
        s.vibe.go(super::Files);
        s.vibe
            .docs
            .values()
            .next()
            .unwrap()
            .input
            .update(cx, |i, cx| i.go_to_line(3, cx));
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-reference-lines");
    field.read_with(ui, |i, _| {
        assert_eq!(i.content.as_ref(), "@src/connection.rs#L3 @src/input.rs ")
    });
    view.update(ui, |s, cx| {
        s.vibe.go(super::Files);
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-attach-code");
    field.read_with(ui, |i, _| {
        assert!(
            i.content
                .contains("#L3\n// Restore only the current generation.\n")
        )
    });
    assert_eq!(
        super::references::lines("my file.rs", 2, "one\ntwo\n", false),
        "@\"my file.rs\"#L2-L3 "
    );
    assert_eq!(
        super::references::lines("my file.rs", 2, "one\ntwo\n", true),
        "@\"my file.rs\"#L2-L3\none\ntwo\n"
    );
    view.read_with(ui, |s, _| assert!(s.vibe.sent.is_empty()));
}

fn disposable_home() -> std::path::PathBuf {
    let root = std::path::PathBuf::from(std::env::var("DGL_TEST_ROOT").unwrap());
    let home = root.join("home");
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dgl-integration-")
    );
    assert!(home.is_dir() && !home.is_symlink());
    home
}

fn wait_for_host(
    view: &gpui::Entity<Desktop>,
    ui: &mut VisualTestContext,
    ready: fn(&Panel) -> bool,
) {
    let start = Instant::now();
    loop {
        redraw(ui);
        if view.read_with(ui, |s, _| {
            let state = s.vibe.state();
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "timed out on {:?} {}",
                s.vibe.here.screen,
                state.error
            );
            state.connected && !state.busy && s.vibe.requested.is_none() && ready(&s.vibe)
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn connect_ssh<'a>(
    cx: &'a mut TestAppContext,
    session: Option<&str>,
) -> (gpui::Entity<Desktop>, &'a mut VisualTestContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1240.), px(800.)));
    let env = |k| std::env::var(k).unwrap();
    let host = HostProfile {
        id: "vibe-host".into(),
        alias: "SSH".into(),
        hostname: "127.0.0.1".into(),
        port: env("DGL_TEST_PORT").parse().unwrap(),
        username: env("DGL_TEST_USER"),
        auth: AuthKind::PrivateKey,
        credential_ref: "fixture".into(),
        favorite: false,
        last_connected: 0,
        last_session: session.map(str::to_owned),
        last_pane: None,
    };
    let credential = Credential {
        private_key: fs::read_to_string(env("DGL_TEST_KEY_FILE")).unwrap(),
        password: String::new(),
        passphrase: String::new(),
    };
    view.update(ui, |s, cx| {
        s.local.preferences.vibe_mode = session.is_none();
        s.local.preferences.vibe_yolo = Some(false); // The first setup is done.
        s.local.hosts.push(host.clone());
        s.vibe.here.host = host.id.clone();
        s.vibe.open_setup(Projects);
        s.create_tab(host, credential, Some(env("DGL_TEST_FINGERPRINT")), cx);
    });
    (view, ui)
}

fn register_ssh_project<'a>(
    cx: &'a mut TestAppContext,
    project: &std::path::Path,
) -> (gpui::Entity<Desktop>, &'a mut VisualTestContext) {
    let (view, ui) = connect_ssh(cx, None);
    wait_for_host(&view, ui, |_| true);
    click(ui, "v-install");
    click(ui, "v-yes");
    wait_for_host(&view, ui, |v| v.state().installed);
    click(ui, "v-register");
    let listed = |v: &Panel| {
        v.state().folders.as_ref().is_some_and(|r| {
            !r.loading && Some(&r.id) == v.prompt.as_ref().and_then(|f| f.folder_request.as_ref())
        })
    };
    click(ui, "v-folder-open");
    wait_for_host(&view, ui, listed);
    let project = project.canonicalize().unwrap();
    let index = view.read_with(ui, |s, _| {
        let page = s.vibe.state().folders.as_ref().unwrap();
        page.entries
            .iter()
            .position(|e| std::path::Path::new(&e.path) == project)
            .unwrap()
    });
    click(ui, format!("v-folder-entry-{index}").leak());
    wait_for_host(&view, ui, listed);
    click(ui, "v-folder-use");
    view.read_with(ui, |s, cx| {
        let f = s.vibe.prompt.as_ref().unwrap();
        assert_eq!(f.input.read(cx).content.as_ref(), project.to_str().unwrap());
        assert!(s.vibe.state().projects.is_empty());
    });
    click(ui, "v-yes");
    wait_for_host(&view, ui, |v| v.state().selected().is_some());
    (view, ui)
}

#[gpui::test]
#[ignore = "requires scripts/integration.py --agent-home on a disposable SSH host"]
fn import_live_ssh_session(cx: &mut TestAppContext) {
    let home = disposable_home();
    let project = home.join("한 글 project");
    let child = project.join("src");
    fs::create_dir_all(&child).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&project)
            .status()
            .unwrap()
            .success()
    );
    let wrapper = std::env::var("DGL_TEST_TMUX_WRAPPER").unwrap();
    let mux = |args: &[&str]| {
        let out = std::process::Command::new(&wrapper)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        String::from_utf8(out.stdout).unwrap()
    };
    let sid = mux(&[
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{session_id}",
        "-s",
        "work",
        "-c",
        child.to_str().unwrap(),
        "sleep 120",
    ]);
    assert_eq!(sid.trim(), "$0");
    let pane = [
        "display-message",
        "-p",
        "-t",
        "$0",
        "#{pane_id} #{pane_pid} #{pane_current_path}",
    ];
    let before = mux(&pane);
    let (view, ui) = connect_ssh(cx, Some("$0"));
    let start = Instant::now();
    loop {
        redraw(ui);
        if view.read_with(ui, |s, _| s.tabs[0].connection.state().browses_sessions()) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(50));
    }
    click(ui, "vibe-host/$0/menu");
    click(ui, "vibe-session-$0");
    wait_for_host(&view, ui, |_| true);
    click(ui, "v-session-install");
    let preview = |v: &Panel| v.state().folders.as_ref().is_some_and(|f| !f.loading);
    wait_for_host(&view, ui, preview);
    view.read_with(ui, |s, _| {
        let f = s.vibe.state().folders.as_ref().unwrap();
        assert_eq!(f.path, child.canonicalize().unwrap().to_str().unwrap());
        assert_eq!(
            f.tmux.as_ref().unwrap().root,
            project.canonicalize().unwrap().to_str().unwrap()
        );
        assert!(s.vibe.state().projects.is_empty());
    });
    click(ui, "v-session-use-root");
    wait_for_host(&view, ui, |v| v.prompt.is_none() && v.terminal().is_some());
    view.read_with(ui, |s, _| assert!(s.vibe.terminal_visible(s.tabs[0].id)));
    // The explorer switches from Projects to Files on import. Its previous
    // header button is now Refresh. Use the persistent project action.
    click(ui, "v-nav-Projects");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, Some(Projects)));
    click(ui, "v-register");
    click(ui, "v-session-open");
    click(ui, "v-session-$0");
    wait_for_host(&view, ui, preview);
    ui.simulate_resize(size(px(840.), px(400.)));
    redraw(ui);
    click(ui, "v-session-use-root");
    wait_for_host(&view, ui, |v| v.prompt.is_none());
    view.read_with(ui, |s, _| {
        assert!(s.showing_vibe());
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.vibe.state().projects.len(), 1);
        assert_eq!(
            s.vibe.state().selected().unwrap().path,
            project.canonicalize().unwrap().to_str().unwrap()
        );
        assert_eq!(s.vibe.terminals[&s.vibe.scope()], [s.tabs[0].id]);
        assert_eq!(s.vibe.raised, Some(super::Raised::Tray));
        assert!(s.vibe.terminal_visible(s.tabs[0].id));
    });
    assert_eq!(mux(&pane), before);
}

#[gpui::test]
#[ignore = "requires scripts/vibe_android_smoke.py --handoff with disposable CLI fixtures"]
fn leave_question_for_android(cx: &mut TestAppContext) {
    let home = disposable_home();
    assert_eq!(
        fs::read_to_string(home.join("scenario")).unwrap(),
        "contract"
    );
    let (view, ui) = register_ssh_project(cx, &home.join("reconnect"));
    click(ui, "v-check");
    wait_for_host(&view, ui, |v| {
        v.state().agents.iter().any(|a| a.agent == "Codex")
    });
    view.read_with(ui, |s, _| {
        let agent = s
            .vibe
            .state()
            .agents
            .iter()
            .find(|a| a.agent == "Codex")
            .unwrap();
        assert!(agent.version.starts_with("dgl-fixture "));
        assert_eq!(
            std::path::Path::new(&agent.path),
            home.join(".codex/hooks.json")
        );
        assert!(!agent.installed && !agent.active);
    });
    click(ui, "v-hook-Codex-true");
    click(ui, "v-yes");
    wait_for_host(&view, ui, |v| v.state().agents.iter().any(|a| a.active));
    click(ui, "v-setup-close");
    wait_for_host(&view, ui, |v| v.state().selected().is_some());
    click(ui, "v-model");
    click(ui, "v-model-Codex-gpt-test-high");
    view.update(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.composer_profile()["model"], "gpt-test");
        assert_eq!(v.composer_profile()["effort"], "high");
        v.drafts[&v.key()].update(cx, |i, cx| i.set_content("Review reconnection", cx));
    });
    click(ui, "v-send");
    wait_for_host(&view, ui, |v| !v.state().approvals.is_empty());
    view.read_with(ui, |s, _| {
        let state = s.vibe.state();
        assert_eq!(state.approvals.len(), 1);
        let question = &state.approvals[0];
        assert_eq!(question.kind, "question");
        assert!(question.body.contains("Which file?"));
        assert_eq!(question.task, state.tasks[0].id);
        assert_eq!(state.tasks[0].wait, "question");
    });
    // The test process exits here. Only the disposable host owns the live task.
}

#[gpui::test]
#[ignore = "requires scripts/integration.py --agent-home on a disposable SSH host"]
fn project_editor_round_trip(cx: &mut TestAppContext) {
    let project = tempfile::tempdir_in(disposable_home()).unwrap();
    let file = project.path().join("draft.txt");
    fs::write(&file, b"\xef\xbb\xbforiginal\r\n").unwrap();
    let (view, ui) = register_ssh_project(cx, project.path());
    let receipt = view.read_with(ui, |s, _| s.vibe.state().ack.clone());
    click(ui, "v-attach");
    ui.simulate_input("dra");
    wait_for_host(&view, ui, |v| {
        v.state().references.as_ref().is_some_and(|r| !r.loading)
    });
    click(ui, "v-ref-pick");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.state().ack, receipt);
        assert_eq!(
            s.vibe.drafts[&s.vibe.key()].read(cx).content.as_ref(),
            "@draft.txt "
        );
    });
    view.update(ui, |s, cx| s.open_document("draft.txt", cx));
    wait_for_host(&view, ui, |v| !v.docs.is_empty());
    let key = platform::EDIT_MODIFIER;
    for (value, external) in [("한글 日本語", false), ("unsaved", true)] {
        click(ui, "v-doc-edit");
        ui.simulate_keystrokes(&format!("{key}-a"));
        ui.simulate_input(value);
        if external {
            fs::write(&file, b"external").unwrap();
        } else {
            assert_eq!(fs::read(&file).unwrap(), b"\xef\xbb\xbforiginal\r\n");
        }
        click(ui, "v-doc-save");
        wait_for_host(&view, ui, |v| !v.saving());
        if !external {
            assert_eq!(fs::read_to_string(&file).unwrap(), "\u{feff}한글 日本語");
        }
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "external");
    click(ui, "v-compare");
    view.read_with(ui, |s, cx| {
        let doc = s.vibe.docs.values().next().unwrap();
        assert_eq!(doc.latest.as_ref().unwrap().text, "external");
        assert_eq!(doc.input.read(cx).content.as_ref(), "unsaved");
        assert_eq!(doc.base.text, "한글 日本語");
        assert!(doc.dirty(cx));
        assert!(!fs::read_to_string(&s.path).unwrap().contains("draft.txt"));
    });
}

#[gpui::test]
fn split_chat_tabs_keep_their_own_target_and_restore_only_geometry(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    let key = view.update(ui, |s, cx| {
        let key = s.vibe.key();
        s.vibe.drafts[&key].update(cx, |i, cx| i.set_content("first draft", cx));
        key
    });
    click(ui, "v-split-1-Horizontal");
    ui.simulate_resize(size(px(600.), px(500.)));
    redraw(ui);
    ui.simulate_resize(size(px(1440.), px(900.)));
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.tabs.workspace.active, 2);
        assert!(s.vibe.tabs.workspace.selected().is_none());
        assert!(!s.vibe.home_summary());
    });
    click(ui, "v-new");
    view.update(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.tabs.workspace.visible_tabs(), vec![1, 2]);
        assert_eq!(v.tabs.workspace.active, 2);
        assert_eq!(v.here.conversation, "");
        assert_eq!(s.workspace.groups.len(), 1);
        v.drafts[&v.key()].update(cx, |i, cx| i.set_content("second draft", cx));
        let path = s.path.with_file_name("vibe-layout.json");
        assert_eq!(super::Layout::load(&path), v.tabs.workspace.layout);
        assert!(!fs::read_to_string(path).unwrap().contains("draft"));
    });
    assert!(
        ui.debug_bounds("v-group-1").unwrap().right()
            < ui.debug_bounds("v-group-2").unwrap().left()
    );
    click(ui, "v-page-1");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.key(), key);
        assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "first draft");
        assert_eq!(s.vibe.tabs.workspace.active, 1);
    });
    click(ui, "v-new");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.tabs.workspace.active, 2);
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), vec![1, 2]);
        assert_eq!(
            s.vibe.drafts[&s.vibe.key()].read(cx).content.as_ref(),
            "second draft"
        );
    });
    ui.simulate_resize(size(px(600.), px(500.)));
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.tabs.tiled);
        assert_eq!(s.vibe.tabs.workspace.active, 2);
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [1, 2]);
    });
    // The active group occupies the viewport between the two narrow toolbars.
    assert_eq!(
        ui.debug_bounds("v-group-2").unwrap().size.width,
        px(600. - 2. * super::RAIL)
    );
    assert!(ui.debug_bounds("v-send").is_some());
    ui.simulate_resize(size(px(1440.), px(900.)));
    redraw(ui);
    click(ui, "v-merge-2");
    click(ui, "v-close-tab-2");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), vec![1]);
        assert_eq!(s.vibe.key(), key);
        assert_eq!(s.vibe.drafts.len(), 2);
        assert_eq!(s.vibe.drafts[&key].read(cx).content.as_ref(), "first draft");
    });
}

fn split_chat(cx: &mut TestAppContext) -> (gpui::Entity<Desktop>, &mut VisualTestContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-split-1-Horizontal");
    (view, ui)
}

#[gpui::test]
fn vibe_tabs_open_their_menu_on_right_click_and_close_on_middle_click(cx: &mut TestAppContext) {
    use crate::tab_menu::tests::{enter, press};
    use gpui::MouseButton::{Middle, Right};
    let mut closed = vec![];
    for middle in [false, true] {
        let (view, ui) = setup(cx);
        ui.simulate_resize(size(px(1440.), px(900.)));
        ui.update(|w, _| w.activate_window());
        view.update(ui, |s, cx| s.preview_vibe("chat", cx));
        redraw(ui);
        let menu_open = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, _| {
                matches!(s.dialog, Some(crate::Dialog::TabMenu(_)))
            })
        };
        let groups = |ui: &mut VisualTestContext| {
            view.read_with(ui, |s, _| {
                let w = &s.vibe.tabs.workspace;
                [1, 2].map(|g| (w.groups[&g].tabs.clone(), w.groups[&g].selected))
            })
        };
        // The only tab of the only group has nowhere to move.
        press(ui, "v-tab-1", Right);
        assert!(!menu_open(ui));
        click(ui, "v-split-1-Horizontal");
        click(ui, "v-new");
        assert!(ui.debug_bounds("v-tab-menu-1").is_none());

        // The first group is in the background; its menu offers only the other group.
        press(ui, "v-tab-1", Right);
        assert!(menu_open(ui));
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.tabs.workspace.active, 2);
            assert!(s.modal.built("v-move-2") && !s.modal.built("v-move-1"));
            for id in ["earlier", "later"] {
                assert!(!s.modal.built(&format!("v-workspace.move_tab_{id}")));
            }
        });
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert!(!menu_open(ui));
        assert_eq!(groups(ui), [(vec![1], Some(1)), (vec![2], Some(2))]);
        press(ui, "v-tab-1", Right);
        click(ui, "v-move-2");
        assert!(!menu_open(ui));
        assert_eq!(groups(ui), [(vec![], None), (vec![2, 1], Some(1))]);

        press(ui, "v-tab-2", Right);
        view.read_with(ui, |s, _| {
            assert!(s.modal.built("v-workspace.move_tab_later") && s.modal.built("v-move-1"));
            assert!(!s.modal.built("v-workspace.move_tab_earlier"));
        });
        // Two items, so the second Tab returns to the first one.
        ui.simulate_keystrokes("tab tab");
        enter(ui);
        assert_eq!(groups(ui)[1], (vec![1, 2], Some(2)));
        assert!(ui.update(|w, cx| view.read(cx).focus.is_focused(w)));

        if middle {
            press(ui, "v-tab-1", Middle);
        } else {
            click(ui, "v-close-tab-1");
        }
        let background = groups(ui);
        if middle {
            press(ui, "v-tab-2", Middle);
        } else {
            click(ui, "v-close-tab-2");
        }
        closed.push((
            background,
            groups(ui),
            view.read_with(ui, |s, _| s.vibe.here.screen),
        ));
    }
    assert_eq!(closed[0].0[1], (vec![2], Some(2)));
    assert!(closed[0] == closed[1]);
}

#[gpui::test]
fn focused_vibe_tabs_open_their_menu_from_the_keyboard(cx: &mut TestAppContext) {
    use crate::tab_menu::tests::enter;
    let (view, ui) = split_chat(cx);
    ui.update(|w, _| w.activate_window());
    click(ui, "v-new");
    let target = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| match &s.dialog {
            Some(crate::Dialog::TabMenu(menu)) => Some(menu.tab()),
            Some(_) => panic!("another dialog is open"),
            None => None,
        })
    };
    let focused = |ui: &mut VisualTestContext| {
        ui.update(|w, cx| {
            let s = view.read(cx);
            ["v-tab-1", "v-close-tab-1", "v-tab-2"]
                .into_iter()
                .find(|id| {
                    let button = s.vibe.navigation.rendered_button(&(*id).into());
                    button.is_some_and(|focus| focus.is_focused(w))
                })
        })
    };
    let tab_to = |ui: &mut VisualTestContext, id: &str| {
        for _ in 0..200 {
            if focused(ui) == Some(id) {
                return;
            }
            ui.simulate_keystrokes("tab");
            redraw(ui);
        }
        panic!("Tab does not reach {id}");
    };
    // The page of tab 2 is active, and tab 1 is reached without going to its page.
    for (id, key) in [
        ("v-tab-1", "shift-f10"),
        ("v-tab-1", "menu"),
        ("v-close-tab-1", "shift-f10"),
    ] {
        tab_to(ui, id);
        for other in ["f10", "ctrl-shift-f10", "shift-menu"] {
            ui.simulate_keystrokes(other);
            redraw(ui);
            assert_eq!(target(ui), None, "{other}");
        }
        ui.simulate_keystrokes(key);
        redraw(ui);
        assert_eq!(target(ui), Some(1), "{key} on {id}");
        let tab = ui.debug_bounds("v-tab-1").unwrap();
        let menu = ui.debug_bounds("tab-context-menu").unwrap();
        assert!(menu.top() >= tab.bottom() && menu.left() <= tab.left() + px(1.));
        ui.simulate_keystrokes("escape");
        redraw(ui);
        assert_eq!(target(ui), None);
        assert_eq!(focused(ui), Some(id), "the focus returns to the tab");
        view.read_with(ui, |s, _| assert_eq!(s.vibe.tabs.workspace.active, 2));
    }
    // A tab that goes away behind its own menu does not keep the focus.
    ui.simulate_keystrokes("shift-f10");
    redraw(ui);
    assert_eq!(target(ui), Some(1));
    enter(ui);
    view.read_with(ui, |s, _| {
        assert!(s.dialog.is_none());
        assert_eq!(s.vibe.tabs.workspace.groups[&2].tabs, vec![2, 1]);
    });
    tab_to(ui, "v-tab-1");
    ui.simulate_keystrokes("shift-f10");
    redraw(ui);
    ui.update(|w, cx| view.update(cx, |s, cx| s.close_vibe_tab(1, w, cx)));
    redraw(ui);
    assert_eq!(target(ui), None);
    assert!(ui.update(|w, cx| view.read(cx).focus.is_focused(w)));
}

#[gpui::test]
fn vibe_tab_clicks_leave_the_draft_focused(cx: &mut TestAppContext) {
    use crate::tab_menu::tests::press;
    use gpui::MouseButton::{Middle, Right};
    let (view, ui) = split_chat(cx);
    ui.update(|w, _| w.activate_window());
    click(ui, "v-new");
    let draft = view.read_with(ui, |s, cx| s.vibe.drafts[&s.vibe.key()].focus_handle(cx));
    ui.update(|w, _| w.focus(&draft));
    redraw(ui);
    press(ui, "v-tab-1", Right);
    assert!(view.read_with(ui, |s, _| matches!(
        s.dialog,
        Some(crate::Dialog::TabMenu(_))
    )));
    ui.simulate_input("x");
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(ui.update(|w, _| draft.is_focused(w)));
    press(ui, "v-tab-1", Middle);
    assert!(ui.update(|w, _| draft.is_focused(w)));
    ui.simulate_input("k");
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [2]);
        assert_eq!(s.vibe.drafts[&s.vibe.key()].read(cx).content.as_ref(), "k");
    });
}

#[gpui::test]
fn window_title_follows_the_focused_vibe_page_even_without_a_tab_strip(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    let check = |ui: &mut VisualTestContext, label: &str| {
        view.read_with(ui, |s, _| {
            assert_eq!(
                s.window_title,
                format!("{} - {label}", crate::app_info::base_title())
            );
        });
    };
    check(ui, super::t("vibe.title"));
    click(ui, "v-new");
    check(ui, &format!("{} · DGL · Mac Studio", super::t("vibe.new")));
    click(ui, "v-tab-1");
    check(ui, "Reconnect after sleep · DGL · Mac Studio");
    view.update(ui, |s, cx| {
        s.vibe.hosts.get_mut("Mac Studio").unwrap().conversations[0].name = "Updated\nname".into();
        cx.notify();
    });
    redraw(ui);
    check(ui, "Updated name · DGL · Mac Studio");
    ui.simulate_resize(size(px(600.), px(500.)));
    redraw(ui);
    view.update(ui, |s, cx| s.navigate(super::Tasks, cx));
    redraw(ui);
    check(
        ui,
        &format!("{} · DGL · Mac Studio", super::t("vibe.tasks")),
    );
    view.update(ui, |s, cx| s.navigate(super::Home, cx));
    redraw(ui);
    check(ui, super::t("vibe.home"));
}

// Queue a selection without letting the in-memory provider resolve it yet.
fn queue_chat(s: &mut Desktop, project: &str, chat: Option<&str>, cx: &mut gpui::Context<Desktop>) {
    s.vibe.sample = false;
    s.open_vibe(
        "Mac Studio".into(),
        project.into(),
        chat.map(str::to_owned),
        cx,
    );
    s.vibe.sample = true;
    assert!(s.vibe.requested.is_some());
}

#[gpui::test]
fn split_preview_keeps_new_chat_and_activates_without_editing(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| queue_chat(s, "0", Some(""), cx));
    redraw(ui);
    click(ui, "v-tab-1");
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.tabs.snapshots.contains_key("Mac Studio:0:"));
    });
    let page = ui.debug_bounds("v-page-2").unwrap();
    for id in ["v-chat-menu@2", "v-check@2", "v-model@2", "v-send@2"] {
        let bounds = ui
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
        assert!(page.contains(&bounds.center()), "{id} outside its page");
    }
    click(ui, "v-model@2");
    view.read_with(ui, |s, _| assert!(s.vibe.setup.is_none()));
    click(ui, "v-model");
    click(ui, "v-model-Claude-Sonnet-low");
    let (draft, new_chat) = view.update(ui, |s, cx| {
        let draft = s.vibe.drafts[&s.vibe.key()].clone();
        draft.update(cx, |i, cx| i.set_content("unsent second draft", cx));
        (draft, s.vibe.here.clone())
    });
    click(ui, "v-tab-1");
    view.update(ui, |s, _| {
        assert_eq!(s.vibe.composer_profile()["model"], "gpt-5");
        s.with_page(2, |s| {
            assert_eq!(s.vibe.key(), new_chat.key());
            assert_eq!(s.vibe.composer_profile()["model"], "Sonnet");
            assert_eq!(s.vibe.composer_profile()["effort"], "low");
        });
        assert_eq!(s.vibe.composer_profile()["model"], "gpt-5");
        assert_eq!(s.vibe.tabs.workspace.active, 1);
    });
    // Neither a click nor Tab reaches the controls of a page without focus.
    for _ in 0..80 {
        ui.simulate_keystrokes("tab");
        ui.update(|w, cx| assert!(!draft.focus_handle(cx).is_focused(w)));
    }
    click(ui, "v-model@2");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.tabs.workspace.active, 2);
        assert_eq!(v.tabs.workspace.visible_tabs(), [1, 2]);
        assert!(v.here.conversation.is_empty());
        assert!(v.setup.is_none() && v.sent.is_empty());
        assert_eq!(v.drafts[&v.key()], draft);
        assert_eq!(draft.read(cx).content.as_ref(), "unsent second draft");
        assert_eq!(v.composer_profile()["model"], "Sonnet");
        assert_eq!(v.composer_profile()["effort"], "low");
    });
    ui.update(|w, cx| assert!(!draft.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn split_preview_snapshots_follow_open_tabs_across_maximize_and_resize(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-new");
    let key = "Mac Studio:0:0";
    let check_transcript = |s: &Desktop, _: &gpui::App| {
        let snapshot = &s.vibe.tabs.snapshots[key];
        assert_eq!(snapshot.messages.last().unwrap().seq, 6);
        assert_eq!(snapshot.approvals[0].id, "qa");
    };
    view.read_with(ui, check_transcript);
    click(ui, "v-tray-2");
    click(ui, "v-max-2");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.raised, Some(super::Raised::Tray))
    });
    click(ui, "v-max-2");
    view.read_with(ui, check_transcript);
    click(ui, "v-tray-2");
    for width in [600., 1440.] {
        ui.simulate_resize(size(px(width), px(900.)));
        redraw(ui);
        view.read_with(ui, check_transcript);
    }
    assert!(ui.debug_bounds("v-approve-qa@1").is_some());
    click(ui, "v-tab-1");
    for width in [600., 1440.] {
        ui.simulate_resize(size(px(width), px(900.)));
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert!(s.vibe.tabs.snapshots.contains_key("Mac Studio:0:"))
        });
    }
    assert!(ui.debug_bounds("v-check@2").is_some());
    click(ui, "v-close-tab-2");
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.tabs.snapshots.contains_key("Mac Studio:0:"))
    });
}

#[gpui::test]
fn split_preview_waits_for_latest_and_unloaded_conversations(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let draft = super::field("", cx);
        draft.update(cx, |i, cx| i.set_content("unrelated new chat", cx));
        s.vibe.drafts.insert("Mac Studio:1:".into(), draft);
        queue_chat(s, "1", None, cx);
        assert_eq!(s.vibe.requested.as_ref().unwrap().1["latest"], true);
    });
    redraw(ui);
    click(ui, "v-tab-1");
    assert!(ui.debug_bounds("v-send@2").is_none());
    click(ui, "v-loading-2");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.key(), "Mac Studio:1:3");
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [1, 2]);
    });
    view.update(ui, |s, cx| queue_chat(s, "0", Some("1"), cx));
    redraw(ui);
    click(ui, "v-tab-1");
    view.read_with(ui, |s, _| assert!(!s.vibe.can_show(3, false)));
}

#[gpui::test]
fn split_preview_rejected_selection_cannot_merge_the_new_chat(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        queue_chat(s, "0", Some(""), cx);
        // A version change between overview and dispatch rejects the request
        // before there is a receipt. The next overview still describes tab 1.
        let (_, request) = s.vibe.requested.take().unwrap();
        let mut previous = s.vibe.state().clone();
        s.dispatch_selection(previous.version + 1, request, cx);
        previous.version += 1;
        s.vibe.accept("Mac Studio", previous, cx);
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [1, 2]);
        assert_eq!(s.vibe.tabs.workspace.active, 2);
        assert!(s.vibe.here.conversation.is_empty());
        assert!(s.vibe.switching_page());
    });
    redraw(ui);
    click(ui, "v-tab-1");
    click(ui, "v-tab-2");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.key(), "Mac Studio:0:");
        assert!(!s.vibe.switching_page());
    });
}

#[gpui::test]
fn split_preview_failed_shortcut_ignores_a_late_receipt(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        queue_chat(s, "0", None, cx);
        let v = &mut s.vibe;
        v.requested = None;
        v.selecting = Some(super::PageSelection {
            latest: true,
            receipt: Some("shortcut".into()),
        });
        let mut reply = v.state().clone();
        // A runner error completes the operation without acknowledging it.
        reply.error = "stale".into();
        v.accept("Mac Studio", reply.clone(), cx);
        assert!(v.selecting.as_ref().unwrap().receipt.is_none());
        reply.error.clear();
        reply.ack = "shortcut".into();
        v.accept("Mac Studio", reply, cx);
        assert!(v.switching_page());
        assert_eq!(v.tabs.workspace.visible_tabs(), [1, 2]);
    });
}

#[gpui::test]
fn split_preview_missing_chat_reply_cannot_replace_the_tab_with_new_chat(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-new");
    view.update(ui, |s, cx| {
        let v = &mut s.vibe;
        v.tabs.workspace.select(1, 1);
        v.here.conversation = "0".into();
        v.selecting = Some(super::PageSelection {
            latest: false,
            receipt: Some("lookup".into()),
        });
        // The runner returns an empty conversation if the requested ID has disappeared.
        let mut missing = v.state().clone();
        missing.ack = "lookup".into();
        v.accept("Mac Studio", missing.clone(), cx);
        v.accept("Mac Studio", missing, cx);
        assert_eq!(v.tabs.workspace.visible_tabs(), [1, 2]);
        assert_eq!(v.tabs.workspace.active, 1);
        assert_eq!(v.here.conversation, "0");
        assert!(v.switching_page());
    });
}

#[gpui::test]
fn split_preview_approval_and_code_only_activate_their_host(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        let last = first.messages.last_mut().unwrap();
        last.blocks = vec![super::VibeBlock::Code {
            language: "rust".into(),
            text: "resume();".into(),
        }];
        let mut other = first.clone();
        other.approvals.clear();
        other.messages.clear();
        s.vibe.accept("Lab", other, cx);
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
    });
    redraw(ui);
    ui.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    for selector in ["v-msg-6-code-0-copy@1", "v-approve-qa@1"] {
        view.read_with(ui, |s, _| assert_eq!(s.vibe.here.host, "Lab"));
        click(ui, selector);
        view.read_with(ui, |s, _| {
            assert_eq!(s.vibe.here.host, "Mac Studio");
            assert_eq!(s.vibe.state().approvals[0].id, "qa");
            assert!(s.vibe.setup.is_none() && s.vibe.prompt.is_none());
            assert!(s.vibe.sent.is_empty());
        });
        assert_eq!(ui.read_from_clipboard().unwrap().text().unwrap(), "before");
        click(ui, "v-tab-2");
    }
}

#[gpui::test]
fn split_preview_keeps_the_chat_model_until_its_host_is_removed(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    let chat = view.update(ui, |s, cx| {
        let mut chat = s.vibe.here.clone();
        chat.screen = super::Chat;
        s.vibe.hosts.get_mut("Mac Studio").unwrap().conversations[0].profile =
            serde_json::json!({"agent":"Claude","model":"Sonnet","effort":"low"});
        s.open_vibe("Mac Studio".into(), "1".into(), Some("3".into()), cx);
        chat
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.composer_profile()["model"], "gpt-5");
        let shown = s.with_page(1, |s| s.vibe.composer_profile()["model"].clone());
        assert_eq!(shown, "Sonnet");
        s.vibe.disconnect_host("Mac Studio", cx);
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        assert!(s.vibe.tabs.snapshots.contains_key(&chat.key()));
        // The fixture host is absent from the saved list on the next real poll.
        s.vibe.sample = false;
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        s.vibe.sample = true;
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.hosts.contains_key("Mac Studio"));
        assert!(s.vibe.tabs.snapshots.is_empty());
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [1, 2]);
    });
}

#[gpui::test]
fn split_preview_resolves_latest_while_the_strip_is_hidden(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| queue_chat(s, "1", None, cx));
    ui.simulate_resize(size(px(600.), px(500.)));
    redraw(ui);
    view.update(ui, |s, cx| {
        let (_, q) = s.vibe.requested.take().unwrap();
        s.dispatch_selection(s.vibe.state().version, q, cx);
    });
    redraw(ui);
    ui.simulate_resize(size(px(1440.), px(900.)));
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.key(), "Mac Studio:1:3");
        assert_eq!(s.vibe.tabs.workspace.groups[&2].tabs, [2]);
    });
    click(ui, "v-tab-1");
    view.read_with(ui, |s, _| {
        let other = s.vibe.tabs.background().next().unwrap();
        assert_eq!(other.key(), "Mac Studio:1:3");
    });
}

#[gpui::test]
fn split_pages_wait_only_for_what_belongs_to_their_chat(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-tab-1");
    for (tab, screen, shown) in [
        (2, super::Files, true),
        (3, super::Changes, true),
        (4, super::Tasks, false),
    ] {
        view.update(ui, |s, _| {
            let tabs = &mut s.vibe.tabs;
            tabs.workspace.active = 2;
            tabs.open(
                &super::Place {
                    host: "Mac Studio".into(),
                    project: "1".into(),
                    conversation: "3".into(),
                    screen,
                },
                false,
            );
            tabs.workspace.select(1, 1);
        });
        redraw(ui);
        view.read_with(ui, |s, _| assert_eq!(s.vibe.can_show(tab, false), shown));
    }
    let page = ui.debug_bounds("v-page-2").unwrap();
    assert!(page.contains(&ui.debug_bounds("v-loading-2").unwrap().center()));
}

fn asks(chat: &str, id: &str) -> std::sync::Arc<dgl_core::vibe::VibeQuestions> {
    use dgl_core::vibe::{VibeAsk, VibeChat, VibeQuestions};
    let chat = VibeChat {
        project: "0".into(),
        conversation: chat.into(),
        project_name: "DGL".into(),
        name: "Improve login errors".into(),
    };
    let ask = VibeAsk {
        id: id.into(),
        kind: "permission".into(),
        agent: "Claude".into(),
    };
    std::sync::Arc::new(VibeQuestions {
        running: true,
        open: (!id.is_empty())
            .then_some((chat, ask))
            .into_iter()
            .collect(),
    })
}

#[gpui::test]
fn only_a_chat_whose_question_can_be_read_counts_as_seen(cx: &mut TestAppContext) {
    use super::{Changes, Chat, Files, Home, Inspector, Models, Requests, Tasks};
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    view.update(ui, |s, _| {
        let v = &mut s.vibe;
        for (screen, setup, right, seen) in [
            (Chat, None, None, true),
            (Tasks, None, None, true),
            (Chat, Some(Requests), None, true),
            (Chat, Some(Models), None, false),
            (Home, None, None, false),
            (Changes, None, Some(Inspector::Chat), true),
            (Files, None, Some(Inspector::Logs), false),
        ] {
            v.here.screen = screen;
            v.setup = setup;
            v.docks.right = right;
            v.hide_right = false;
            let chats = v.chats_on_screen(1440.);
            assert_eq!(chats.contains(&"0"), seen, "{screen:?} {setup:?} {right:?}");
        }
        v.here.screen = Changes;
        v.docks.right = Some(Inspector::Chat);
        assert!(v.chats_on_screen(500.).is_empty());
        v.here.screen = Chat;
        v.docks.right = None;
        v.raised = Some(super::Raised::Left);
        assert!(v.chats_on_screen(500.).is_empty());
    });
}

#[gpui::test]
fn a_question_notice_opens_its_chat_from_manual_mode_and_ends_with_the_answer(
    cx: &mut TestAppContext,
) {
    use crate::Dialog;
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| {
        s.preview_vibe("home", cx);
        s.local.hosts.push(HostProfile {
            id: "Mac Studio".into(),
            alias: "My Mac".into(),
            ..s.local_host()
        });
        s.local.preferences.vibe_mode = false;
        let settings = Default::default();
        let inbox = &mut s.agents.inbox;
        inbox.ingest_vibe("Mac Studio", asks("1", ""), &settings, 1);
        inbox.ingest_vibe("Mac Studio", asks("1", "first"), &settings, 2);
        inbox.ingest_vibe("Gone", asks("9", ""), &settings, 3);
        inbox.ingest_vibe("Gone", asks("9", "second"), &settings, 4);
        s.dialog = Some(Dialog::Notifications);
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("notice-Mac Studio:first").is_some());
    click(ui, "notice-Gone:second");
    view.read_with(ui, |s, _| {
        assert!(!s.local.preferences.vibe_mode && s.dialog.is_none());
        assert!(s.snackbar.current.is_some());
        assert_eq!(s.vibe_host_name("Mac Studio"), "My Mac");
    });
    view.update(ui, |s, cx| {
        s.dialog = Some(Dialog::Notifications);
        cx.notify();
    });
    redraw(ui);
    click(ui, "notice-Mac Studio:first");
    let focus = view.read_with(ui, |s, _| s.focus.clone());
    ui.update(|w, _| assert!(focus.is_focused(w)));
    view.update(ui, |s, _| {
        assert!(s.local.preferences.vibe_mode && s.dialog.is_none());
        assert_eq!(s.vibe.here.screen, super::Chat);
        assert_eq!(s.vibe.here.conversation, "1");
        assert_eq!(s.vibe.chats_on_screen(1440.), ["1"]);
        assert!(s.agents.inbox.recent.iter().all(|n| n.read));
    });
    // A second notice of the open chat stays there and adds no step to go back through.
    view.update(ui, |s, cx| {
        let steps = s.vibe.back.len();
        let settings = Default::default();
        s.agents
            .inbox
            .ingest_vibe("Mac Studio", asks("1", "third"), &settings, 5);
        let id = s.agents.inbox.recent[0].id();
        s.open_agent_notice(&id, cx);
        assert_eq!(s.vibe.back.len(), steps);
        assert_eq!(s.vibe.here.conversation, "1");
    });
}

#[gpui::test]
fn split_preview_fits_in_a_short_vertical_group(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-split-1-Vertical");
    click(ui, "v-new");
    click(ui, "v-tab-1");
    ui.simulate_resize(size(px(1440.), px(480.)));
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.vibe.tabs.tiled));
    let page = ui.debug_bounds("v-page-2").unwrap();
    let menu = ui.debug_bounds("v-chat-menu@2").unwrap();
    let model = ui.debug_bounds("v-model@2").unwrap();
    let send = ui.debug_bounds("v-send@2").unwrap();
    let input = view.read_with(ui, |s, cx| {
        s.vibe.drafts["Mac Studio:0:"].read(cx).text_bounds()
    });
    assert!(page.top() <= menu.top() && menu.bottom() < model.top());
    assert!(
        model.bottom() <= page.bottom(),
        "{page:?} {model:?} {input:?} {menu:?}"
    );
    assert!(send.bottom() <= page.bottom() && send.right() <= page.right());
    let start = ui.debug_bounds("v-check@2").unwrap();
    assert!(start.top() >= menu.bottom(), "{menu:?} {start:?}");
    assert!(start.bottom() <= input.top() && input.bottom() <= model.top());
    assert!(input.size.height >= px(24.));
    // Focus moves nothing, however little room there is.
    click(ui, "v-page-2");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.tabs.workspace.active, 2));
    for (id, bounds) in [
        ("v-page-2", page),
        ("v-chat-menu", menu),
        ("v-check", start),
        ("v-model", model),
        ("v-send", send),
    ] {
        assert_eq!(ui.debug_bounds(id).unwrap(), bounds, "{id}");
    }
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.drafts[&s.vibe.key()].read(cx).text_bounds(), input)
    });
    // A ratio saved in a taller window must also respect the minimum after resize.
    view.update(ui, |s, _| {
        // The sample provider clears the run when switching conversations.
        s.vibe
            .tabs
            .snapshots
            .get_mut("Mac Studio:0:0")
            .unwrap()
            .status = "running".into();
        let super::Layout::Split { ratio, .. } = &mut s.vibe.tabs.workspace.layout else {
            unreachable!()
        };
        *ratio = 0.72;
    });
    redraw(ui);
    let small = ui.debug_bounds("v-page-2").unwrap();
    assert!(small.size.height >= px(crate::workspace::MIN_HEIGHT - super::TOOLBAR_HEIGHT - 2.));
    assert!(ui.debug_bounds("v-model").unwrap().bottom() <= small.bottom());
    assert!(ui.debug_bounds("v-send").unwrap().bottom() <= small.bottom());
    assert!(
        ui.debug_bounds("v-stop@1").unwrap().bottom()
            <= ui.debug_bounds("v-page-1").unwrap().bottom()
    );
}

#[gpui::test]
fn vibe_drag_to_edge_and_resize_keeps_the_chat_and_tasks(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point};
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1080.), px(1000.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-tasks");
    let from = ui.debug_bounds("v-tab-1").unwrap().center();
    let rect = ui.debug_bounds("v-group-1").unwrap();
    let to = point(rect.center().x, rect.bottom() - px(10.));
    ui.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(
        point(from.x + px(25.), from.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    redraw(ui);
    // Horizontal splitting is also possible here: it reclaims the automatic sidebar.
    assert!(rect.size.width < px(560.));
    ui.simulate_mouse_move(
        point(rect.right() - px(8.), rect.center().y),
        MouseButton::Left,
        Modifiers::default(),
    );
    redraw(ui);
    assert!(ui.debug_bounds("tab-drop-preview-1").unwrap().left() >= rect.center().x);
    ui.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("tab-drop-preview-1").is_some());
    ui.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.screen, super::Chat);
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [2, 1]);
    });
    let top = ui.debug_bounds("v-group-1").unwrap();
    let bottom = ui.debug_bounds("v-group-2").unwrap();
    assert!(top.bottom() < bottom.top());
    assert!(ui.debug_bounds("v-stop").unwrap().bottom() <= bottom.bottom());
    let boundary = point(top.center().x, top.bottom() + px(2.));
    let moved = point(boundary.x, boundary.y - px(40.));
    ui.simulate_mouse_down(boundary, MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(moved, MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_up(moved, MouseButton::Left, Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("v-group-1").unwrap().bottom() < top.bottom() - px(30.));
    click(ui, "v-tab-2");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.here.screen, super::Tasks));
}

#[gpui::test]
fn only_the_selected_conversation_receipt_can_resolve_a_tab(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1360.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    view.update(ui, |s, cx| {
        let v = &mut s.vibe;
        let previous = v.state().clone();
        v.here.conversation = "next".into();
        v.tabs.open(&v.here, false);
        v.selecting = Some(super::PageSelection {
            latest: false,
            receipt: Some("selected".into()),
        });
        v.accept("Mac Studio", previous.clone(), cx);
        assert_eq!(v.here.conversation, "next");
        assert!(v.switching_page());
        let mut arriving = previous;
        arriving.conversation = "next".into();
        arriving.ack = "selected".into();
        v.accept("Mac Studio", arriving, cx);
        assert!(!v.switching_page());
        assert_eq!(v.tabs.workspace.groups[&1].tabs, [1, 2]);
        assert_eq!(v.tabs.workspace.selected(), Some(2));
    });
}

/// The tool rows drawn in the first group, as number and vertical position. Only the chat view
/// has these marks. Bounds outlive their frame, so every call moves the group and skips the
/// rows that stayed behind.
fn tool_rows(view: &gpui::Entity<Desktop>, ui: &mut VisualTestContext) -> Vec<(u64, gpui::Pixels)> {
    view.update(ui, |s, _| s.vibe.sizes[0] += 24.);
    redraw(ui);
    let left = ui.debug_bounds("v-group-1").unwrap().left();
    (1..=60)
        .filter_map(|seq| {
            let mark: &'static str = Box::leak(format!("v-tool-{seq}-mark").into_boxed_str());
            Some((seq, ui.debug_bounds(mark)?))
        })
        .filter(|(_, bounds)| bounds.left() - left == px(44.))
        .map(|(seq, bounds)| (seq, bounds.top()))
        .collect()
}

fn long_chat(state: &mut super::VibeHostOverview) {
    state.events = (1..=60)
        .map(|seq| super::VibeEvent {
            seq,
            // Work updates separate short runs so the list stays long enough to scroll.
            kind: if seq % 5 == 1 { "assistant" } else { "tool" }.into(),
            body: format!("cargo test step {seq}"),
            state: "done".into(),
            ..Default::default()
        })
        .collect();
    state.seq = 60;
    state.build_messages();
}

fn wheel(ui: &mut VisualTestContext, id: &'static str, by: f32) {
    let position = ui.debug_bounds(id).unwrap().center();
    ui.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
        ..Default::default()
    });
    redraw(ui);
}

#[gpui::test]
fn split_offline_focus_keeps_only_the_requested_chat_read_only(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, _| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        first.approvals.clear();
        long_chat(first);
    });
    click(ui, "v-new");
    view.update(ui, |s, cx| s.vibe.disconnect_host("Mac Studio", cx));
    redraw(ui);
    wheel(ui, "v-page-1", 300.);
    let rows = tool_rows(&view, ui);
    assert!(rows.len() > 5 && rows.last().unwrap().0 < 60);
    click(ui, "v-tab-1");
    assert_eq!(tool_rows(&view, ui), rows);
    assert!(ui.debug_bounds("v-offline").is_some());
    view.update(ui, |s, cx| {
        // A real reconnect keeps the selection queued until the host is ready.
        queue_chat(s, "0", Some("0"), cx);
        assert!(s.vibe.can_show(1, true));
        assert!(s.vibe.switching_page() && !s.vibe.can_send());
        assert!(s.vibe.state().conversation.is_empty());
        assert_eq!(s.vibe.requested.as_ref().unwrap().1["conversation"], "0");
    });
    assert_eq!(tool_rows(&view, ui), rows);
    click(ui, "v-chat-menu@1");
    view.update(ui, |s, cx| {
        assert!(s.vibe.setup.is_none() && s.vibe.sent.is_empty());
        queue_chat(s, "1", Some("0"), cx);
        assert!(
            !s.vibe
                .can_show(s.vibe.tabs.workspace.selected().unwrap(), true)
        );
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-select-project").is_some());
}

#[gpui::test]
fn split_offline_files_keep_the_editor(cx: &mut TestAppContext) {
    check_offline_page(cx, super::Files, "v-doc-save@2");
}

#[gpui::test]
fn split_offline_changes_keep_the_diff(cx: &mut TestAppContext) {
    check_offline_page(cx, super::Changes, "v-line-1@2");
}

#[gpui::test]
fn split_offline_new_chat_keeps_the_draft(cx: &mut TestAppContext) {
    check_offline_page(cx, super::Chat, "v-chat-menu@2");
}

fn check_offline_page(cx: &mut TestAppContext, screen: super::Screen, marker: &'static str) {
    use gpui::AppContext;

    let (view, ui) = split_chat(cx);
    let place = view.update(ui, |s, cx| {
        let v = &mut s.vibe;
        let place = super::Place {
            screen,
            conversation: if screen == super::Chat { "" } else { "1" }.into(),
            ..v.here.clone()
        };
        match screen {
            super::Files => {
                let doc = v.docs.get_mut(&v.document()).unwrap();
                doc.editing = true;
                doc.input.update(cx, |i, cx| i.set_content("unsaved", cx));
            }
            super::Changes => {
                v.changes.insert(place.key(), v.changes[&v.key()].clone());
                v.diff.insert(place.key(), v.diff[&v.key()].clone());
            }
            super::Chat => {
                let draft = cx.new(super::TextInput::vibe);
                draft.update(cx, |i, cx| i.set_content("unsent", cx));
                v.drafts.insert(place.key(), draft);
            }
            _ => unreachable!(),
        }
        v.tabs.open(&place, false);
        v.disconnect_host("Mac Studio", cx);
        place
    });
    redraw(ui);
    click(ui, "v-tab-1");
    let before = ui.debug_bounds(marker).unwrap();
    click(ui, "v-tab-2");
    view.update(ui, |s, cx| {
        // Hold the real reconnect request until the host is available.
        s.vibe.sample = false;
        s.select_vibe(
            place.host.clone(),
            place.project.clone(),
            Some(place.conversation.clone()),
            cx,
        );
        s.vibe.sample = true;
        assert!(!s.vibe.tabs.snapshots.contains_key(&place.key()));
        assert!(s.vibe.switching_page() && !s.vibe.can_send());
        assert!(s.vibe.can_show(2, true));
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-offline").is_some());
    assert_eq!(ui.debug_bounds(marker), Some(before));
    assert!(ui.debug_bounds("v-select-project").is_none());
    click(ui, marker);
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(
            v.requested.as_ref().unwrap().1["conversation"],
            place.conversation
        );
        assert!(v.sent.is_empty() && v.setup.is_none() && v.start.is_none());
        if screen == super::Files {
            let doc = &v.docs[&v.document()];
            assert!(doc.dirty(cx) && doc.saving.is_none());
            assert_eq!(doc.input.read(cx).content.as_ref(), "unsaved");
        } else if screen == super::Chat {
            assert_eq!(v.drafts[&place.key()].read(cx).content.as_ref(), "unsent");
        }
    });
    view.update(ui, |s, cx| {
        s.vibe.accept("Mac Studio", Default::default(), cx);
        assert!(s.vibe.can_show(2, true) && !s.vibe.can_send());
        // Identical project and chat IDs on another host can't use this cache.
        s.vibe.here.host = "Lab".into();
        s.vibe.tabs.pages.get_mut(&2).unwrap().place.host = "Lab".into();
        assert!(!s.vibe.can_show(2, true));
    });
}

#[gpui::test]
fn split_offline_host_keeps_its_open_chat_across_a_blank_reconnect(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        let mut other = first.clone();
        first.approvals.clear();
        long_chat(first);
        other.messages.clear();
        other.approvals.clear();
        s.vibe.accept("Lab", other, cx);
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
        s.vibe.disconnect_host("Mac Studio", cx);
        assert!(!s.vibe.tabs.snapshots.contains_key("Mac Studio:0:0"));
    });
    redraw(ui);
    wheel(ui, "v-page-1", 240.);
    let rows = tool_rows(&view, ui);
    assert!(rows.len() > 5 && rows.last().unwrap().0 < 60);
    let height = ui.debug_bounds("v-page-1").unwrap().size.height;
    click(ui, "v-page-1");
    assert_eq!(ui.debug_bounds("v-page-1").unwrap().size.height, height);
    assert_eq!(tool_rows(&view, ui), rows);
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.key(), "Mac Studio:0:0");
        assert!(!s.vibe.can_send());
        s.vibe.accept("Mac Studio", Default::default(), cx);
        assert!(!s.vibe.state().connected && !s.vibe.can_send());
        assert_eq!(s.vibe.tabs.snapshots["Mac Studio:0:0"].messages.len(), 60);
    });
    assert_eq!(tool_rows(&view, ui), rows);
    click(ui, "v-offline");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.setup, Some(Projects)));
}

#[gpui::test]
fn split_home_keeps_loaded_rows_and_the_reading_position(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, _| s.vibe.go(super::Home));
    redraw(ui);
    click(ui, "v-tab-1");
    let mut detail = view.update(ui, |s, cx| {
        let mut detail = s.vibe.state().clone();
        detail.approvals.clear();
        long_chat(&mut detail);
        // Paging the focused chat does not advance the host's event number.
        let mut tail = detail.clone();
        tail.messages.drain(..50);
        tail.older = true;
        s.vibe.tabs.remember("Mac Studio", tail);
        s.vibe.accept("Mac Studio", detail.clone(), cx);
        detail
    });
    redraw(ui);
    wheel(ui, "v-page-1", 360.);
    let rows = tool_rows(&view, ui);
    assert!(rows.len() > 5 && rows[0].0 > 1 && rows.last().unwrap().0 < 51);
    click(ui, "v-tab-2");
    view.read_with(ui, |s, _| assert!(s.vibe.home_summary()));
    assert_eq!(tool_rows(&view, ui), rows);

    // A same-sequence preview can contain an edited message.
    view.update(ui, |s, _| {
        detail.events[59].body = "updated".into();
        detail.build_messages();
        s.vibe.tabs.remember("Mac Studio", detail.clone());
        s.with_page(1, |s| {
            assert_eq!(s.vibe.state().messages[59].body, "updated")
        });
    });
    // Only the preview received the new output.
    view.update(ui, |s, cx| {
        let mut home = s.vibe.state().clone();
        home.cached_detail_seq = Some(home.seq);
        home.seq = 61;
        s.vibe.accept("Mac Studio", home, cx);
        detail.seq = 61;
        detail.events.push(super::VibeEvent {
            seq: 61,
            kind: "tool".into(),
            body: "new".into(),
            ..Default::default()
        });
        detail.build_messages();
        s.vibe.tabs.remember("Mac Studio", detail.clone());
        s.with_page(1, |s| {
            let chat = s.vibe.state();
            assert_eq!(chat.messages[59].body, "updated");
            assert_eq!(chat.messages[60].body, "new");
            assert!(!chat.older);
        });
    });
    assert_eq!(tool_rows(&view, ui), rows);
    // The next host-wide summary can arrive ahead of this chat's next poll.
    view.update(ui, |s, cx| {
        let mut home = s.vibe.state().clone();
        home.seq = 62;
        s.vibe.accept("Mac Studio", home, cx);
        s.with_page(1, |s| {
            assert_eq!(s.vibe.state().messages.last().unwrap().body, "new")
        });
    });
    view.update(ui, |s, cx| queue_chat(s, "0", Some("0"), cx));
    assert_eq!(tool_rows(&view, ui), rows);
    view.update(ui, |s, cx| {
        s.with_page(1, |s| assert_eq!(s.vibe.state().messages[60].body, "new"));
        s.vibe.requested = None;
        detail.seq = 62;
        s.vibe.accept("Mac Studio", detail, cx);
    });
    assert_eq!(tool_rows(&view, ui), rows);
}

#[gpui::test]
fn split_home_ahead_of_preview_refocuses_the_same_chat(cx: &mut TestAppContext) {
    focus_after_home_summary(cx, "a");
}

#[gpui::test]
fn split_home_ahead_of_preview_selects_another_chat(cx: &mut TestAppContext) {
    focus_after_home_summary(cx, "b");
}

fn focus_after_home_summary(cx: &mut TestAppContext, target: &str) {
    use serde_json::json;
    let runtime = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let (view, ui) = crate::ui_tests::setup_with_runtime(cx, runtime.clone());
    ui.simulate_resize(size(px(1900.), px(900.)));
    let host = crate::ui_tests::ordered_host("lab", None);
    let (conn, runner) = super::Connection::vibe_fixture(host.clone(), &runtime);
    let page = |chat: &str, seq: u64, ids: std::ops::RangeInclusive<u64>, older: bool| {
        let events = ids
            .map(|n| {
                let body = format!("{chat} step {n}");
                json!({"seq":n,"kind":"tool","state":"done","body":body})
            })
            .collect::<Vec<_>>();
        json!({"installed":true,"projects":[{"id":"p","name":"P"}],"project":"p",
            "conversation":chat,"conversations":[{"id":"a","name":"A"},{"id":"b","name":"B"}],
            "seq":seq,"events":events,"older":older})
    };
    let home = |seq| {
        json!({"installed":true,"projects":[{"id":"p","name":"P"}],
        "project":"p","conversation":"a","seq":seq,"events":[]})
    };
    let poll = |ui: &mut VisualTestContext| {
        view.update(ui, |s, cx| {
            s.vibe.tick = 0;
            s.poll_vibe(cx);
        });
        redraw(ui);
    };
    runner.reply(json!({"installed":true,"projects":[{"id":"p","name":"P"}]}));
    view.update(ui, |s, cx| {
        s.local.hosts.push(host.clone());
        s.install_tab(host, conn, Default::default(), cx);
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(true);
        s.vibe.here = super::Place {
            host: "lab".into(),
            project: "p".into(),
            conversation: "a".into(),
            screen: super::Chat,
        };
        s.vibe.hide_left = true;
    });
    poll(ui);
    assert_eq!(
        runner.reply(page("a", 60, 21..=60, true))["conversation"],
        "a"
    );
    poll(ui);
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.state().messages.len(), 40);
        s.dispatch(s.vibe.state().version, json!({"op":"older"}), cx)
            .unwrap();
    });
    assert_eq!(runner.reply(page("a", 60, 1..=20, false))["before"], 21);
    poll(ui);
    assert_eq!(view.read_with(ui, |s, _| s.vibe.state().messages.len()), 60);

    click(ui, "v-tools-1");
    click(ui, "v-split-1-Horizontal");
    if target == "b" {
        view.update(ui, |s, _| {
            let mut other = s.vibe.tabs.pages[&1].place.clone();
            other.conversation = "b".into();
            s.vibe.tabs.open(&other, false);
        });
        redraw(ui);
        click(ui, "v-split-2-Horizontal");
    }
    view.update(ui, |s, _| s.vibe.go(super::Home));
    poll(ui);
    assert_eq!(runner.reply(home(90))["summary"], true);
    runner.preview(page("a", 90, 51..=90, true));
    poll(ui);
    let scroll = view.read_with(ui, |s, _| s.vibe.chats["lab:p:a"].scroll.clone());
    assert_eq!(scroll.item_count(), 91); // Group heading and 90 tools
    let reading = gpui::ListOffset {
        item_ix: 52,
        offset_in_item: px(7.),
    };
    scroll.scroll_to(reading);
    redraw(ui);
    let top = scroll.bounds_for_item(reading.item_ix).unwrap().top();

    // New work elsewhere advances only the host. A's next read is still outstanding.
    if target == "b" {
        assert_eq!(runner.reply(home(91))["summary"], true);
        runner.preview(page("b", 91, 91..=91, false));
        poll(ui);
    }
    assert_eq!(runner.reply(home(93))["summary"], true);
    poll(ui);
    let check = |ui: &mut VisualTestContext, step: &str, status: &str| {
        let expected = (1..=90)
            .chain((!status.is_empty()).then_some(94))
            .collect::<Vec<_>>();
        let rows = 1 + expected.len() + usize::from(status == "done"); // Heading and finished row
        let pos = scroll.logical_scroll_top();
        assert_eq!(
            (scroll.item_count(), pos.item_ix, pos.offset_in_item),
            (rows, reading.item_ix, reading.offset_in_item),
            "{step}"
        );
        assert_eq!(
            scroll.bounds_for_item(reading.item_ix).unwrap().top(),
            top,
            "{step}"
        );
        view.update(ui, |s, _| {
            assert!(s.vibe.tabs.tiled && s.vibe.tabs.workspace.visible_tabs().contains(&1));
            s.with_page(1, |s| {
                let a = s.vibe.state();
                assert!(!a.older);
                let ids = a.messages.iter().map(|m| m.seq).collect::<Vec<_>>();
                assert_eq!(a.status, status, "{step}");
                assert_eq!(ids, expected, "{step}");
                assert!(
                    a.messages
                        .iter()
                        .all(|m| m.body == format!("a step {}", m.seq))
                );
            });
        });
    };
    check(ui, "Home", "");
    click(ui, if target == "a" { "v-tab-1" } else { "v-tab-2" });
    check(ui, "click", "");
    poll(ui);
    view.read_with(ui, |s, _| {
        assert!(s.vibe.switching_page() && !s.vibe.can_send() && s.vibe.state().busy);
        assert_eq!(s.vibe.here.conversation, target);
        let host = s.vibe.state();
        assert_eq!((host.seq, host.detail_seq()), (93, 60));
    });
    check(ui, "before receipt", "");
    let reply = if target == "a" {
        page("a", 93, 51..=90, true)
    } else {
        page("b", 93, 91..=93, false)
    };
    let request = runner.reply(reply);
    assert_eq!(request["conversation"], target);
    assert!(request["id"].is_string());
    poll(ui);
    check(ui, "after receipt, before next preview", "");
    view.read_with(ui, |s, _| {
        assert!(!s.vibe.switching_page() && s.vibe.can_send());
        if target == "b" {
            assert_eq!(s.vibe.tabs.snapshots["lab:p:a"].detail_seq(), 90);
            assert_eq!(s.vibe.state().messages.len(), 3);
            assert!(
                s.vibe
                    .state()
                    .messages
                    .iter()
                    .all(|m| m.body.starts_with("b "))
            );
        }
    });
    let mut last = page("a", 94, 51..=90, true);
    last["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"seq":94,"kind":"tool","state":"done","body":"a step 94"}));
    // Completion can follow the new output without another sequence increment.
    last["run"] = "run-a".into();
    for status in ["running", "done"] {
        last["status"] = status.into();
        if target == "a" {
            runner.reply(last.clone());
        } else {
            runner.preview(last.clone());
        }
        poll(ui);
        check(ui, "new output and completion", status);
    }
}

#[gpui::test]
fn split_offline_chat_keeps_the_newer_preview_when_leaving_home(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let v = &mut s.vibe;
        v.tabs.open(&v.here, false);
        assert!(v.home_summary());
        let mut preview = v.state().clone();
        preview.approvals.clear();
        long_chat(&mut preview);
        assert!(preview.seq > v.state().seq);
        v.tabs.remember("Mac Studio", preview);
        v.disconnect_host("Mac Studio", cx);
    });
    let rows = tool_rows(&view, ui);
    assert_eq!(rows.last().unwrap().0, 60);
    click(ui, "v-tab-1");
    assert_eq!(tool_rows(&view, ui), rows);
}

#[gpui::test]
fn split_running_chat_only_schedules_animation_while_focused(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-new");
    assert!(ui.debug_bounds("v-progress-details@1").is_some());
    view.update(ui, |s, _| {
        assert!(
            s.vibe.tabs.snapshots["Mac Studio:0:0"]
                .progress
                .as_ref()
                .unwrap()
                .animated
        );
        assert!(s.vibe.state().progress.is_none());
        assert!(s.vibe.progress_due.is_none());
        let first = s.vibe.tabs.snapshots.get_mut("Mac Studio:0:0").unwrap();
        first.approvals.clear();
        long_chat(first);
    });
    assert_eq!(tool_rows(&view, ui).last().unwrap().0, 60);
    view.update(ui, |s, _| {
        let first = s.vibe.tabs.snapshots.get_mut("Mac Studio:0:0").unwrap();
        first.status = "done".into();
        first.progress = None;
    });
    redraw(ui);
    assert!(ui.debug_bounds("v-chat-finished").is_some());
    view.read_with(ui, |s, _| assert!(s.vibe.progress_due.is_none()));
}

#[gpui::test]
fn split_reference_picker_cannot_edit_a_waiting_page(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    click(ui, "v-new");
    click(ui, "v-attach");
    ui.simulate_input("input");
    redraw(ui);
    assert!(ui.debug_bounds("v-ref-pick").is_some());
    let draft = view.update(ui, |s, _| {
        s.vibe.selecting = Some(super::PageSelection {
            latest: false,
            receipt: Some("waiting".into()),
        });
        s.vibe.drafts[&s.vibe.key()].clone()
    });
    ui.update(|w, cx| w.focus(&view.read(cx).focus));
    redraw(ui);
    click(ui, "v-ref-pick@2");
    let position = draft.read_with(ui, |i, _| i.text_bounds().center());
    ui.simulate_click(position, Modifiers::default());
    redraw(ui);
    ui.update(|w, cx| {
        assert!(!draft.focus_handle(cx).is_focused(w));
        assert_eq!(draft.read(cx).content.as_ref(), "@input");
    });
    view.read_with(ui, |s, _| {
        assert!(s.vibe.sent.is_empty() && s.vibe.reference.is_some())
    });
}

#[gpui::test]
fn losing_focus_keeps_the_rows_and_scroll_position_of_a_split_chat(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        let mut other = first.clone();
        long_chat(first);
        other.approvals.clear();
        other.messages.clear();
        s.vibe.accept("Lab", other, cx);
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
    });
    redraw(ui);
    click(ui, "v-tab-1");
    for _ in 0..7 {
        wheel(ui, "v-group-1", 100.);
    }
    let before = view.read_with(ui, |s, _| {
        let chat = &s.vibe.chats["Mac Studio:0:0"];
        chat.scroll.logical_scroll_top().item_ix
    });
    assert!(before > 1 && before < 40);
    click(ui, "v-tab-2");
    view.read_with(ui, |s, _| assert_eq!(s.vibe.here.host, "Lab"));
    let unfocused = tool_rows(&view, ui);
    assert!(unfocused.len() > 5, "the group no longer shows its chat");
    for _ in 0..3 {
        click(ui, "v-tab-1");
        view.read_with(ui, |s, _| assert_eq!(s.vibe.here.host, "Mac Studio"));
        assert_eq!(tool_rows(&view, ui), unfocused);
        click(ui, "v-tab-2");
        view.read_with(ui, |s, _| assert_eq!(s.vibe.here.host, "Lab"));
        assert_eq!(tool_rows(&view, ui), unfocused);
    }
    view.read_with(ui, |s, _| {
        let chat = &s.vibe.chats["Mac Studio:0:0"];
        assert_eq!(chat.scroll.logical_scroll_top().item_ix, before);
    });
}

// The subscription of one host follows the focused chat, so the other chat is drawn from its
// snapshot, and the one that gets focus from its own until the host answers.
#[gpui::test]
fn chats_of_one_host_keep_their_rows_until_and_after_the_host_answers(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    let first = view.update(ui, |s, _| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        first.approvals.clear();
        long_chat(first);
        first.clone()
    });
    click(ui, "v-tab-1");
    for _ in 0..4 {
        wheel(ui, "v-group-1", 100.);
    }
    view.update(ui, |s, cx| {
        s.open_vibe("Mac Studio".into(), "0".into(), Some(String::new()), cx);
        // This new chat belongs to the second group.
        let tab = s.vibe.tabs.workspace.selected().unwrap();
        s.vibe.tabs.workspace.move_tab(tab, 2, None);
        let mut next = first.clone();
        next.conversation.clear();
        next.messages.clear();
        s.vibe.accept("Mac Studio", next, cx);
        assert_eq!(s.vibe.tabs.snapshots["Mac Studio:0:0"].messages.len(), 60);
    });
    redraw(ui);
    let rows = tool_rows(&view, ui);
    assert!(rows.len() > 5 && rows.last().unwrap().0 < 60);
    view.read_with(ui, |s, _| assert!(s.vibe.here.conversation.is_empty()));

    // Focus returns while the host still describes the new chat.
    view.update(ui, |s, cx| queue_chat(s, "0", Some("0"), cx));
    assert_eq!(tool_rows(&view, ui), rows);
    view.update(ui, |s, cx| {
        assert_eq!(s.vibe.tabs.workspace.active, 1);
        assert!(s.vibe.switching_page() && !s.vibe.can_send());
        // Nothing on the page can act before that.
        assert!(s.vibe.state().conversation.is_empty());
        s.vibe.requested = None;
        s.vibe.selecting = None;
        s.vibe.accept("Mac Studio", first, cx);
        assert!(!s.vibe.switching_page());
    });
    assert_eq!(tool_rows(&view, ui), rows);
}

#[gpui::test]
fn a_page_without_focus_scrolls_and_shows_new_output(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let first = s.vibe.hosts.get_mut("Mac Studio").unwrap();
        let mut other = first.clone();
        first.approvals.clear();
        long_chat(first);
        // Its tail is followed until somebody scrolls.
        first.events.truncate(50);
        first.build_messages();
        other.approvals.clear();
        other.messages.clear();
        s.vibe.accept("Lab", other, cx);
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
    });
    redraw(ui);
    let last = tool_rows(&view, ui).last().unwrap().1;
    view.update(ui, |s, _| {
        long_chat(s.vibe.hosts.get_mut("Mac Studio").unwrap())
    });
    let rows = tool_rows(&view, ui);
    assert_eq!(*rows.last().unwrap(), (60, last));
    // The wheel moves the page under the pointer, but never the focus.
    wheel(ui, "v-page-1", 300.);
    let scrolled = tool_rows(&view, ui);
    assert!(scrolled[0].0 < rows[0].0);
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.here.host, "Lab");
        assert_eq!(s.vibe.tabs.workspace.active, 2);
    });
}

#[gpui::test]
fn files_changes_and_tasks_keep_their_own_scroll_beside_another_page(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    let input = view.update(ui, |s, cx| {
        s.preview_vibe("files", cx);
        let state = s.vibe.state().clone();
        let doc = s.vibe.document();
        let input = s.vibe.docs[&doc].input.clone();
        input.update(cx, |i, cx| {
            i.set_content(&"let resume = true;\n".repeat(200), cx);
            i.go_to_line(90, cx);
        });
        let mut other = state.clone();
        other.approvals.clear();
        s.vibe.accept("Lab", other, cx);
        s.vibe.tabs.workspace.select(1, 1);
        s.vibe.tabs.pages.get_mut(&1).unwrap().place.screen = super::Files;
        input
    });
    redraw(ui);
    let position = |ui: &mut VisualTestContext| input.read_with(ui, |i, _| i.scroll_position());
    let left = position(ui);
    assert!(left > px(500.));
    view.update(ui, |s, cx| {
        s.vibe.tabs.workspace.active = 2;
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
    });
    redraw(ui);
    assert_eq!(position(ui), left);
    click(ui, "v-page-1");
    assert_eq!(position(ui), left);

    // Lists of the same kind side by side, and the task list of a chat that is selected again.
    let list = |s: &Desktop, tab: super::TabId| {
        let nav = &s.vibe.navigation;
        nav.page.replace(s.vibe.tabs.pages[&tab].place.page());
        let scroll = nav.scroll("v-diff-lines");
        nav.page.replace(String::new());
        scroll
    };
    view.update(ui, |s, cx| {
        list(s, 1).set_offset(gpui::point(px(0.), px(-40.)));
        assert_eq!(list(s, 2).offset().y, px(0.));
        s.vibe
            .task_scroll()
            .set_offset(gpui::point(px(0.), px(-70.)));
        let here = s.vibe.here.clone();
        s.open_vibe("Lab".into(), "0".into(), Some("0".into()), cx);
        assert_eq!(s.vibe.task_scroll().offset().y, px(0.));
        s.open_vibe(here.host, here.project, Some(here.conversation), cx);
        assert_eq!(s.vibe.task_scroll().offset().y, px(-70.));
        assert_eq!(list(s, 1).offset().y, px(-40.));
    });
}

fn shared_editor(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<Desktop>,
    gpui::Entity<super::TextInput>,
    &mut VisualTestContext,
) {
    let (view, ui) = split_chat(cx);
    let input = view.update(ui, |s, cx| {
        s.preview_vibe("edit", cx);
        let input = s.vibe.docs[&s.vibe.document()].input.clone();
        for (tab, conversation) in [(1, "0"), (2, "1")] {
            s.vibe.tabs.workspace.active = tab;
            let mut place = s.vibe.here.clone();
            place.screen = super::Files;
            place.conversation = conversation.into();
            if tab == 1 {
                s.vibe.tabs.pages.get_mut(&1).unwrap().place = place;
            } else {
                s.vibe.tabs.open(&place, false);
            }
        }
        s.vibe.tabs.workspace.select(1, 1);
        input
    });
    (view, input, ui)
}

#[gpui::test]
fn split_inactive_editor_keeps_its_position_across_resize_and_refocus(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    let input = view.update(ui, |s, cx| {
        s.vibe.go(super::Home);
        s.vibe.tabs.workspace.select(1, 1);
        s.vibe.tabs.pages.get_mut(&1).unwrap().place.screen = super::Files;
        s.preview_vibe("edit", cx);
        let input = s.vibe.docs[&s.vibe.document()].input.clone();
        input.update(cx, |i, cx| {
            i.set_content(&"line\n".repeat(180), cx);
            i.go_to_line(90, cx);
        });
        input
    });
    redraw(ui);
    let position = |ui: &mut VisualTestContext| {
        input.read_with(ui, |i, _| {
            (i.scroll_position(), i.text_bounds().size.height)
        })
    };
    let cursor = position(ui).0;
    wheel(ui, "v-page-1", 300.);
    let (reading, tall) = position(ui);
    assert_eq!(reading, cursor - px(300.));
    click(ui, "v-tab-2");
    assert_eq!(position(ui).0, reading);
    ui.simulate_resize(size(px(1440.), px(730.)));
    redraw(ui);
    let (after, short) = position(ui);
    assert!(short < tall);
    assert_eq!(after, reading);
    click(ui, "v-tab-1");
    assert_eq!(position(ui).0, reading);
    ui.update(|w, cx| w.focus(&input.focus_handle(cx)));
    ui.simulate_input("edited");
    redraw(ui);
    assert_eq!(position(ui).0 + short, cursor + tall);

    click(ui, "v-tab-2");
    wheel(ui, "v-page-1", -10000.);
    let bottom = position(ui).0 + short;
    ui.simulate_resize(size(px(1440.), px(900.)));
    redraw(ui);
    assert_eq!(position(ui).0 + tall, bottom);
    click(ui, "v-tab-1");
    assert_eq!(position(ui).0 + tall, bottom);
}

#[gpui::test]
fn split_same_file_scrolls_each_size_independently_and_reveals_edits(cx: &mut TestAppContext) {
    let (view, input, ui) = shared_editor(cx);
    view.update(ui, |s, cx| {
        let super::Layout::Split { ratio, .. } = &mut s.vibe.tabs.workspace.layout else {
            unreachable!()
        };
        *ratio = 0.35;
        input.update(cx, |i, cx| {
            i.set_content(&"let resume = true;\n".repeat(220), cx);
            i.go_to_line(90, cx);
        });
    });
    redraw(ui);
    let position = |ui: &mut VisualTestContext| input.read_with(ui, |i, _| i.scroll_position());
    let left_bounds = input.read_with(ui, |i, _| i.text_bounds());
    let cursor = position(ui);
    wheel(ui, "v-page-1", 330.);
    let left = position(ui);
    assert_eq!(left, cursor - px(330.));
    click(ui, "v-tab-2");
    let initial_right = position(ui);
    click(ui, "v-tab-1");
    assert_eq!(position(ui), left);
    wheel(ui, "v-page-2", -125.);
    assert_eq!(position(ui), left);
    click(ui, "v-tab-2");
    let right = position(ui);
    let right_bounds = input.read_with(ui, |i, _| i.text_bounds());
    assert!(right_bounds.size.width > left_bounds.size.width);
    assert_eq!(right, initial_right + px(125.));
    assert_ne!(right, left);
    wheel(ui, "v-page-1", 100.);
    assert_eq!(position(ui), right);
    click(ui, "v-tab-1");
    assert_eq!(position(ui), left - px(100.));
    assert_eq!(input.read_with(ui, |i, _| i.text_bounds()), left_bounds);
    ui.update(|w, cx| w.focus(&input.focus_handle(cx)));
    ui.simulate_input("shared edit");
    redraw(ui);
    assert_eq!(position(ui), cursor);
    // The first click on Save in the other group only activates that group.
    click(ui, "v-doc-save@2");
    assert_eq!(position(ui), right);
    view.read_with(ui, |s, cx| {
        assert_eq!(s.vibe.tabs.workspace.active, 2);
        let doc = &s.vibe.docs[&s.vibe.document()];
        assert!(doc.dirty(cx) && doc.saving.is_none());
        assert_eq!(doc.input, input);
        assert_eq!(
            doc.input.read(cx).content.lines().nth(89),
            Some("shared edit")
        );
    });
}

#[gpui::test]
fn split_same_file_clamps_each_wheel_to_its_own_height(cx: &mut TestAppContext) {
    let (view, input, ui) = shared_editor(cx);
    view.update(ui, |s, cx| {
        let super::Layout::Split { axis, ratio, .. } = &mut s.vibe.tabs.workspace.layout else {
            unreachable!()
        };
        *axis = super::Axis::Vertical;
        *ratio = 0.38;
        input.update(cx, |i, cx| {
            i.set_content(&"same file\n".repeat(180), cx);
            i.go_to_line(1, cx);
        });
    });
    redraw(ui);
    let end = |ui: &mut VisualTestContext| {
        input.read_with(ui, |i, _| {
            (i.scroll_position(), i.text_bounds().size.height)
        })
    };
    wheel(ui, "v-page-1", -10000.);
    let (top, short) = end(ui);
    wheel(ui, "v-page-2", -10000.);
    assert_eq!(end(ui), (top, short));
    click(ui, "v-tab-2");
    let (bottom, tall) = end(ui);
    assert!(tall > short && bottom > px(0.));
    assert_eq!(top + short, bottom + tall);
    click(ui, "v-tab-1");
    assert_eq!(end(ui), (top, short));
}

#[gpui::test]
fn one_file_in_two_groups_keeps_the_editor_of_the_focused_one(cx: &mut TestAppContext) {
    let (view, input, ui) = shared_editor(cx);
    redraw(ui);
    let group = ui.debug_bounds("v-group-1").unwrap();
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.tabs.workspace.visible_tabs(), [1, 2]);
        assert!(s.vibe.tabs.repeats_file(&s.vibe.here));
    });
    // The other group is drawn later. The mouse and the caret still use this editor.
    let bounds = input.read_with(ui, |i, _| i.text_bounds());
    assert!(group.contains(&bounds.center()));
    ui.simulate_click(
        bounds.origin + gpui::point(px(4.), px(30.)),
        Modifiers::default(),
    );
    redraw(ui);
    ui.update(|w, cx| assert!(input.focus_handle(cx).is_focused(w)));
    input.read_with(ui, |i, _| assert_eq!(i.selection().1, 2));
}

#[gpui::test]
fn focus_keeps_the_chosen_terminal_and_the_size_of_the_groups(cx: &mut TestAppContext) {
    let (view, ui) = split_chat(cx);
    view.update(ui, |s, cx| {
        let scope = s.vibe.scope();
        s.vibe.attached(scope.clone(), 41);
        s.vibe.attached(scope.clone(), 42);
        assert_eq!(s.vibe.terminal(), Some(42));
        s.vibe.terminal.insert(scope.clone(), 41);
        // Another chat of the project, another project and back.
        s.open_vibe("Mac Studio".into(), "0".into(), Some(String::new()), cx);
        assert_eq!(s.vibe.terminal(), Some(41));
        s.open_vibe("Mac Studio".into(), "1".into(), Some("3".into()), cx);
        assert_eq!(s.vibe.terminal(), None);
        s.open_vibe("Mac Studio".into(), "0".into(), Some("0".into()), cx);
        assert_eq!(s.vibe.terminal(), Some(41));
        s.vibe
            .terminals
            .get_mut(&scope)
            .unwrap()
            .retain(|id| *id != 41);
        assert_eq!(s.vibe.terminal(), Some(42));

        // An inspector that split tabs can't show must not fold the left panel.
        assert!(s.vibe.tabs.multiple());
        s.vibe.docks.opened_left = true;
        s.vibe.docks.prefer_inspector = true;
        for screen in [super::Chat, super::Files, super::Tasks, super::Changes] {
            s.vibe.here.screen = screen;
            assert!(s.vibe.left_visible(900.));
        }
    });
}

#[gpui::test]
fn runner_updates_need_a_selected_host_and_manual_retry_after_a_failed_attempt(
    cx: &mut TestAppContext,
) {
    use serde_json::json;
    let runtime = std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let (view, ui) = crate::ui_tests::setup_with_runtime(cx, runtime.clone());
    ui.simulate_resize(size(px(1280.), px(900.)));
    let host = crate::ui_tests::ordered_host("lab", None);
    let (conn, runner) = super::Connection::vibe_fixture(host.clone(), &runtime);
    runner.runner_offer("0.0.0.1");
    view.update(ui, |s, cx| {
        s.local.hosts.push(host.clone());
        s.install_tab(host, conn.clone(), Default::default(), cx);
        s.local.preferences.vibe_mode = true;
        s.local.preferences.vibe_yolo = Some(false);
        s.local.preferences.vibe_runner_auto_update = true;
        s.vibe.here.host = "lab".into();
        s.poll_vibe(cx);
        assert!(!s.vibe.state().busy);
        s.local.preferences.vibe_runner_auto_update = false;
        s.vibe.open_setup(Projects);
        s.poll_vibe(cx);
        assert!(!s.vibe.state().busy);
        assert!(s.vibe.state().runner_notice().contains("0.0.0.1"));
    });
    redraw(ui);
    click(ui, "v-install");
    view.update(ui, |s, cx| {
        let f = s.vibe.prompt.take().unwrap();
        assert_eq!(f.label, super::t("vibe.runner_reinstall"));
        assert!(f.context.contains("0.0.0.1") && f.context.contains(super::t("vibe.consent")));
        assert!(!s.vibe.state().busy);
        cx.notify();
    });
    // A newer runner asks for an app update. The downgrade is never automatic.
    runner.runner_offer("991231.1");
    view.update(ui, |s, cx| {
        s.local.preferences.vibe_runner_auto_update = true;
        s.vibe.tick = 0;
        s.poll_vibe(cx);
        assert!(!s.vibe.state().busy);
        s.local.preferences.vibe_runner_auto_update = false;
        cx.notify();
    });
    redraw(ui);
    click(ui, "v-install");
    view.update(ui, |s, cx| {
        let f = s.vibe.prompt.take().unwrap();
        assert_eq!(f.label, super::t("vibe.runner_downgrade"));
        assert!(f.context.contains("991231.1"));
        assert!(!s.vibe.state().busy);
        cx.notify();
    });
    runner.runner_offer("0.0.0.1");
    view.update(ui, |s, cx| {
        s.vibe.tick = 0;
        s.poll_vibe(cx);
    });
    redraw(ui);
    click(ui, "v-runner-auto");
    let poll = |ui: &mut VisualTestContext| {
        view.update(ui, |s, cx| {
            s.vibe.tick = 0;
            s.poll_vibe(cx);
        });
        redraw(ui);
    };
    poll(ui);
    poll(ui);
    assert!(view.read_with(ui, |s, _| s.vibe.state().busy));
    assert!(view.read_with(ui, |s, _| {
        s.vibe
            .navigation
            .rendered_button(&"v-install".into())
            .is_none()
    }));
    let busy = conn.vibe().overview(0, false).unwrap();
    assert!(
        conn.vibe_request(busy.version, json!({"op":"install","confirmed":true}))
            .is_err()
    );
    let first = runner.runner_offer("0.0.0.1");
    assert_eq!(first["op"], "install");
    poll(ui);
    poll(ui);
    assert!(!view.read_with(ui, |s, _| s.vibe.state().busy));
    click(ui, "v-install");
    click(ui, "v-yes");
    let retry = runner.reply(json!({"installed":true}));
    assert_eq!(retry["op"], "install");
    assert_ne!(first["id"], retry["id"]);
    poll(ui);
    assert!(view.read_with(ui, |s, _| s.vibe.state().installed));
    assert!(view.read_with(ui, |s, _| {
        s.vibe
            .navigation
            .rendered_button(&"v-install".into())
            .is_none()
    }));
    assert!(ui.debug_bounds("v-register").is_some());
}
