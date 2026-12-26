use super::{AuthKind, Credential, HostProfile, Panel, Projects, platform};
use crate::ui_tests::{redraw, setup};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use std::{
    fs,
    time::{Duration, Instant},
};

fn click(ui: &mut VisualTestContext, id: &'static str) {
    let center = ui
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    ui.simulate_click(center, Modifiers::default());
    redraw(ui);
}

#[gpui::test]
fn first_message_choices_follow_the_draft_not_the_project(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1440.), px(900.)));
    view.update(ui, |s, cx| s.preview_vibe("chat", cx));
    redraw(ui);
    click(ui, "v-new");
    let (key, version) = view.update(ui, |s, cx| {
        let v = &s.vibe;
        assert!(v.state().conversation.is_empty());
        assert!(v.orchestrating());
        v.drafts[&v.key()].update(cx, |i, cx| i.set_content("첫 요청", cx));
        (v.key(), v.state().version)
    });
    click(ui, "v-model");
    click(ui, "v-model-Codex-gpt-5-low");
    click(ui, "v-orch");
    view.read_with(ui, |s, _| {
        let v = &s.vibe;
        assert_eq!(v.state().version, version);
        assert_eq!(v.composer_profile()["effort"], "low");
        assert!(!v.orchestrating());
        assert_eq!(v.state().profile()["effort"], "high");
        assert_eq!(v.state().selected().unwrap().settings["orchestrate"], true);
    });
    click(ui, "v-project-Mac Studio-1");
    click(ui, "v-new");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.state().project, "1");
        assert!(s.vibe.initial_options().is_none());
        assert!(s.vibe.orchestrating());
    });
    click(ui, "v-back");
    click(ui, "v-back");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.key(), key);
        assert_eq!(v.drafts[&key].read(cx).content.as_ref(), "첫 요청");
        assert_eq!(v.composer_profile()["effort"], "low");
        assert!(!v.orchestrating());
    });
    click(ui, "v-send");
    view.read_with(ui, |s, cx| {
        let v = &s.vibe;
        assert_eq!(v.state().chat().unwrap().profile["effort"], "low");
        assert!(!v.orchestrating());
        assert!(v.drafts[&key].read(cx).content.is_empty());
        assert!(!v.initial.contains_key(&key));
    });
    click(ui, "v-orch");
    view.read_with(ui, |s, _| {
        assert_eq!(s.vibe.state().chat().unwrap().orchestrate, 1)
    });
    click(ui, "v-new");
    view.read_with(ui, |s, _| {
        assert!(s.vibe.orchestrating());
        assert_eq!(s.vibe.composer_profile()["effort"], "high");
    });
}

#[gpui::test]
#[ignore = "requires scripts/integration.py --agent-home on a disposable SSH host"]
fn project_editor_round_trip(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1240.), px(800.)));
    let env = |k| std::env::var(k).unwrap();
    let root = std::path::PathBuf::from(env("DGL_TEST_ROOT"));
    let home = root.join("home");
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dgl-integration-")
    );
    assert!(home.is_dir() && !home.is_symlink());
    let project = tempfile::tempdir_in(home).unwrap();
    let file = project.path().join("draft.txt");
    fs::write(&file, b"\xef\xbb\xbforiginal\r\n").unwrap();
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
        last_session: None,
        last_pane: None,
    };
    let credential = Credential {
        private_key: fs::read_to_string(env("DGL_TEST_KEY_FILE")).unwrap(),
        password: String::new(),
        passphrase: String::new(),
    };
    view.update(ui, |s, cx| {
        s.local.preferences.vibe_mode = true;
        s.local.hosts.push(host.clone());
        s.vibe.here.host = host.id.clone();
        s.vibe.here.screen = Projects;
        s.create_tab(host, credential, Some(env("DGL_TEST_FINGERPRINT")), cx);
    });
    let wait = |ui: &mut VisualTestContext, ready: fn(&Panel) -> bool| {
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
                state.connected && !state.busy && ready(&s.vibe)
            }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    wait(ui, |_| true);
    click(ui, "v-install");
    click(ui, "v-yes");
    wait(ui, |v| v.state().installed);
    click(ui, "v-register");
    ui.simulate_input(project.path().to_str().unwrap());
    click(ui, "v-yes");
    wait(ui, |v| v.state().selected().is_some());
    view.update(ui, |s, cx| s.open_document("draft.txt", cx));
    wait(ui, |v| !v.docs.is_empty());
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
        wait(ui, |v| !v.saving());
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
