use super::{
    AuthKind, Connection, Credential, Desktop, Dialog, HostProfile, PromptOp, Tab, Terminal,
    TextInput,
    settings::SettingsCategory,
    snackbar::{Severity, SnackbarDuration},
    text_input,
};
use gpui::{
    AppContext, Entity, EntityInputHandler, Focusable, Modifiers, ScrollDelta, ScrollWheelEvent,
    TestAppContext, TouchPhase, VisualTestContext, point, px,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn setup(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext) {
    setup_with_runtime(cx, Arc::new(tokio::runtime::Runtime::new().unwrap()))
}

// Test windows have no main() to own the runtime. Keep it alive until the
// fixture is released, including for tests driving a current-thread runtime.
pub(super) fn test_runtime(
    runtime: Arc<tokio::runtime::Runtime>,
    _cx: &mut gpui::Context<Desktop>,
) -> super::DesktopRuntime {
    #[cfg(windows)]
    {
        let handle = runtime.handle().clone();
        _cx.on_release(move |_, _| drop(runtime)).detach();
        handle
    }
    #[cfg(not(windows))]
    runtime
}

pub(super) fn setup_with_runtime(
    cx: &mut TestAppContext,
    runtime: Arc<tokio::runtime::Runtime>,
) -> (Entity<Desktop>, &mut VisualTestContext) {
    cx.update(text_input::bind_keys);
    // Parallel windows can read the same timestamp and share a rail-order.json.
    static NEXT_WINDOW: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir()
        .join(format!(
            "dgl-ui-{}-{}-{}",
            std::process::id(),
            NEXT_WINDOW.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
        .join("settings.json");
    cx.add_window_view(|_, cx| {
        Desktop::new(test_runtime(runtime, cx), path, Ok(Default::default()), cx)
    })
}
pub(super) fn redraw(cx: &mut VisualTestContext) {
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn vibe_starts_without_a_terminal_and_keeps_dirty_code_across_mode_switches(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    redraw(ui);
    click_id(ui, "vibe-toggle");
    view.read_with(ui, |app, _| {
        assert!(app.showing_vibe());
        assert!(app.active_tab().is_none());
    });
    view.update(ui, |app, cx| app.preview_vibe("edit", cx));
    redraw(ui);
    click_id(ui, "v-doc-cancel");
    click_id(ui, "v-no");
    click_id(ui, "vibe-toggle");
    view.read_with(ui, |app, cx| {
        assert!(!app.showing_vibe());
        assert!(app.vibe.dirty(cx));
        let saved = std::fs::read_to_string(&app.path).unwrap();
        assert!(!saved.contains("connection.rs") && !saved.contains("restore();"));
    });
    click_id(ui, "vibe-toggle");
    view.read_with(ui, |app, cx| assert!(app.vibe.dirty(cx)));
}

#[gpui::test]
fn vibe_keyboard_navigation_activates_the_focused_button(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    redraw(ui);
    click_id(ui, "vibe-toggle");
    view.read_with(ui, |s, _| assert!(s.showing_vibe()));
    ui.simulate_keystrokes("tab tab shift-tab enter");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(!s.showing_vibe()));
}

#[gpui::test]
fn vibe_toggle_keeps_terminal_identity_and_device_preference(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let terminal = add_terminal(&view, ui);
    redraw(ui);
    let manual_title = view.read_with(ui, |s, _| s.window_title.clone());
    for expected in [true, false] {
        click_id(ui, "vibe-toggle");
        view.read_with(ui, |app, _| {
            assert_eq!(app.active_tab().unwrap().terminal, terminal);
            if expected {
                assert_eq!(
                    app.window_title,
                    format!(
                        "{} - {}",
                        super::app_info::base_title(),
                        super::t("vibe.title")
                    )
                );
            } else {
                assert_eq!(app.window_title, manual_title);
            }
            assert_eq!(app.local.preferences.vibe_mode, expected);
            let bytes = std::fs::read(&app.path).unwrap();
            let saved = dgl_core::model::LocalState::decode(&bytes).unwrap();
            assert_eq!(saved.preferences.vibe_mode, expected);
        });
    }
}

#[gpui::test]
fn mode_button_keeps_its_place_at_the_top_left_in_every_mode(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    for (width, height) in [(1440., 900.), (400., 300.)] {
        ui.simulate_resize(gpui::size(px(width), px(height)));
        let mut places = vec![];
        // The first-use question, the Vibe workspace, then a terminal and a split one.
        for (vibe, yolo) in [(false, None), (true, None), (true, Some(true))] {
            view.update(ui, |s, cx| {
                s.local.preferences.vibe_yolo = yolo;
                s.local.preferences.vibe_mode = vibe;
                cx.notify();
            });
            redraw(ui);
            places.push(ui.debug_bounds("vibe-toggle").unwrap());
        }
        view.update(ui, |s, cx| {
            s.local.preferences.vibe_mode = false;
            cx.notify();
        });
        add_terminal(&view, ui);
        redraw(ui);
        places.push(ui.debug_bounds("vibe-toggle").unwrap());
        view.update(ui, |s, cx| {
            let group = s.workspace.active;
            let split = super::workspace::Axis::Horizontal;
            assert!(s.workspace.split(group, split, 1440., 900.));
            cx.notify();
        });
        redraw(ui);
        places.push(ui.debug_bounds("vibe-toggle").unwrap());
        let first = places[0];
        assert_eq!(first.size, gpui::size(px(30.), px(30.)), "an icon button");
        assert!(first.left() <= px(8.) && first.top() <= px(8.), "{first:?}");
        assert!(places.iter().all(|place| *place == first), "{places:?}");
    }
}

#[gpui::test]
fn explorer_folds_into_its_rail_and_gives_its_width_to_the_terminals(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1200.), px(800.)));
    add_terminal(&view, ui);
    redraw(ui);
    let left = |ui: &mut VisualTestContext| ui.debug_bounds("terminal").unwrap().left();
    let explorer = ui.debug_bounds("session-sidebar").unwrap();
    let rail = ui.debug_bounds("manual-rail").unwrap();
    assert_eq!((rail.left(), rail.right()), (px(0.), explorer.left()));
    assert_eq!(left(ui), explorer.right());
    click_id(ui, "hide-explorer");
    assert_eq!(left(ui), rail.right());
    click_id(ui, "nav-explorer");
    assert_eq!(left(ui), explorer.right());
    // This computer's files need no SFTP.
    view.update(ui, |s, cx| {
        s.tabs[0].host.id = super::local_host::ID.into();
        cx.notify();
    });
    click_id(ui, "nav-sftp");
    view.read_with(ui, |s, _| {
        assert!(s.files.is_empty());
        assert_eq!(s.tabs.len(), 1);
    });
}

#[gpui::test]
fn app_title_tracks_selected_tab_group_remote_metadata_and_last_close(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    redraw(ui);
    let base = super::app_info::base_title();
    let version = env!("CARGO_PKG_VERSION").replace('+', ".");
    assert_eq!(version.split('.').count(), 4);
    assert_eq!(base, format!("DaGaLi v{version}"));
    view.read_with(ui, |s, _| assert_eq!(s.window_title, base));
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.tabs[0].session = Some("$1".into());
        s.tabs[0].set_session_parts(("첫 세션".into(), "전체 제목".into()));
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.window_title, format!("{base} - 첫 세션 · 전체 제목"))
    });
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.tabs[1].session = Some("$2".into());
        s.tabs[1].set_session_parts(("두 번째 세션".into(), String::new()));
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.window_title, format!("{base} - 두 번째 세션"))
    });
    view.update(ui, |s, cx| {
        s.workspace.select(s.workspace.active, s.tabs[0].id);
        // The same metadata path used by tick must retain the full title before tab ellipsis.
        let mut metadata = (*s.tabs[0].connection.state()).clone();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/migration/hierarchy-v2.json"))
                .unwrap();
        metadata.remote = serde_json::from_value(fixture[0]["remote"].clone()).unwrap();
        metadata.remote.panes[0].title = "한".repeat(80) + " remote title";
        s.tabs[0].update_session(&metadata);
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.window_title, format!("{base} - {}", s.tabs[0].title()));
        assert!(s.window_title.ends_with("remote title"));
    });
    view.update(ui, |s, cx| {
        let first = s.workspace.active;
        assert!(
            s.workspace
                .split(first, super::workspace::Axis::Horizontal, 1600., 1000.)
        );
        let second = s.workspace.active;
        s.workspace.move_tab(s.tabs[1].id, second, None);
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.window_title, format!("{base} - 두 번째 세션"))
    });
    view.update(ui, |s, cx| {
        let tab = s.tabs[0].id;
        s.workspace.select(s.workspace.group_for(tab).unwrap(), tab);
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.window_title.ends_with("remote title")));
    view.update(ui, |s, cx| {
        for id in s.tabs.iter().map(|t| t.id).collect::<Vec<_>>() {
            s.close_tab(id);
        }
        cx.notify();
    });
    redraw(ui);
    view.read_with(ui, |s, _| assert_eq!(s.window_title, base));
}

fn click_id(cx: &mut VisualTestContext, id: &'static str) {
    let center = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id}"))
        .center();
    cx.simulate_click(center, Modifiers::default());
    redraw(cx);
}
fn is_focused(view: &Entity<Desktop>, cx: &mut VisualTestContext, id: &str) -> bool {
    cx.update(|w, cx| view.update(cx, |s, cx| s.modal.button(id, cx).is_focused(w)))
}
/// Scrolls the settings detail so `id` ends inside it and returns the offset.
pub(super) fn scroll_detail_to(
    view: &Entity<Desktop>,
    cx: &mut VisualTestContext,
    id: &'static str,
) -> gpui::Point<gpui::Pixels> {
    let entry = cx.debug_bounds(id).unwrap();
    view.update(cx, |s, cx| {
        let body = s.modal.scroll.bounds();
        let offset = s.modal.scroll.offset();
        s.modal.scroll.set_offset(point(
            px(0.),
            offset.y - (entry.bottom() - body.bottom() + px(16.)).max(px(0.)),
        ));
        cx.notify();
    });
    redraw(cx);
    view.read_with(cx, |s, _| s.modal.scroll.offset())
}

#[gpui::test]
fn export_sync_category_runs_pickers_keeps_nav_focus_and_closes(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let terminal = add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.open_settings(SettingsCategory::General);
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("export-settings").is_none());
    click_id(ui, "settings-nav-sync");
    view.read_with(ui, |s, _| {
        assert!(matches!(s.dialog, Some(Dialog::Settings)));
        assert_eq!(s.settings.category, SettingsCategory::Sync);
    });
    assert!(is_focused(&view, ui, "settings-nav-sync"));
    terminal.read_with(ui, |t, _| assert!(!t.enabled));
    for control in ["export-settings", "import-settings", "sync-folder"] {
        assert!(ui.debug_bounds(control).is_some(), "{control}");
    }
    assert!(ui.debug_bounds("sync-GoogleDrive").is_none());
    assert!(ui.debug_bounds("sync-ICloudDrive").is_none());
    let export = ui.debug_bounds("export-settings").unwrap().center();
    ui.simulate_click(export, Modifiers::default());
    redraw(ui);
    assert!(ui.did_prompt_for_new_path());
    ui.simulate_new_path_selection(|_| None);
    redraw(ui);
    assert!(ui.debug_bounds("export-settings").is_some());
    view.read_with(ui, |s, _| {
        assert_eq!(s.settings.category, SettingsCategory::Sync)
    });
    ui.simulate_keystrokes("escape");
    redraw(ui);
    view.read_with(ui, |s, _| assert!(s.dialog.is_none()));
    terminal.read_with(ui, |t, _| assert!(t.enabled));
}

#[gpui::test]
fn snackbar_gauge_tracks_remaining_time_and_close_preserves_focus(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};
    let (view, ui) = setup(cx);
    redraw(ui);
    let focus = ui.update(|w, cx| w.focused(cx));
    view.update(ui, |s, cx| {
        s.snackbar.show_snackbar("timed");
        cx.notify();
    });
    redraw(ui);
    let track = ui.debug_bounds("snackbar-gauge-track").unwrap();
    let gauge = ui.debug_bounds("snackbar-gauge").unwrap();
    let bar = ui.debug_bounds("snackbar").unwrap();
    assert_eq!(track.size.height, px(3.));
    assert_eq!(track.bottom(), bar.bottom() - px(1.));
    let bell = ui.debug_bounds("general-notifications").unwrap();
    assert_eq!(bar.right(), bell.right());
    assert_eq!(bar.bottom(), bell.top() - px(8.));
    assert!(bar.size.width < px(240.) && bar.size.height < px(48.));
    assert!(
        gauge.size.width > track.size.width * 0.95,
        "{gauge:?} {track:?} {bar:?}"
    );
    view.update(ui, |s, cx| {
        s.snackbar.current.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_millis(2_500);
        cx.notify();
    });
    redraw(ui);
    let half = ui.debug_bounds("snackbar-gauge").unwrap().size.width;
    assert!(half > track.size.width * 0.45 && half < track.size.width * 0.55);
    let close = ui.debug_bounds("dismiss-error").unwrap();
    ui.simulate_click(close.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.snackbar.is_none()));
    assert_eq!(ui.update(|w, cx| w.focused(cx)), focus);
    view.update(ui, |s, cx| {
        s.snackbar
            .show_snackbar_with_duration("expires", SnackbarDuration::Short);
        s.snackbar.current.as_mut().unwrap().started_at = Instant::now() - Duration::from_secs(3);
        s.tick(cx);
    });
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.snackbar.is_none()));
}

#[gpui::test]
fn general_bell_reads_only_issues_and_long_banner_fits_narrow_window(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(320.), px(400.)));
    view.update(ui, |s, cx| {
        s.snackbar
            .caution("input cancelled ".repeat(100), SnackbarDuration::Short);
        cx.notify();
    });
    redraw(ui);
    let bar = ui.debug_bounds("snackbar").unwrap();
    assert!(bar.left() >= px(8.) && bar.right() <= px(312.));
    assert!(bar.size.height < px(80.));
    click_id(ui, "agent-notifications");
    assert!(ui.debug_bounds("notifications-empty").is_some());
    assert_eq!(view.read_with(ui, |s, _| s.snackbar.unread_count()), 1);
    click_id(ui, "close-notifications");
    click_id(ui, "general-notifications");
    view.read_with(ui, |s, _| {
        assert!(matches!(s.dialog, Some(Dialog::GeneralNotifications)));
        assert_eq!(s.snackbar.unread_count(), 0);
        assert_eq!(s.snackbar.recent[0].severity, Severity::Caution);
        assert!(s.agents.inbox.recent.is_empty());
    });
}

#[gpui::test]
fn indefinite_snackbar_renders_without_gauge_and_can_be_closed(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.snackbar.show_snackbar_with_duration(
            "permanent",
            crate::snackbar::SnackbarDuration::Indefinite,
        );
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("snackbar").is_some());
    assert!(ui.debug_bounds("snackbar-gauge-track").is_none());
    assert!(ui.debug_bounds("snackbar-gauge").is_none());
    let close = ui.debug_bounds("dismiss-error").unwrap();
    ui.simulate_click(close.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.snackbar.is_none()));
}

pub(super) fn ordered_host(id: &str, session: Option<&str>) -> HostProfile {
    serde_json::from_value(serde_json::json!({
        "id":id, "alias":id, "hostname":"127.0.0.1", "port":1,
        "username":"fixture", "credentialRef":"fixture", "lastSession":session
    }))
    .unwrap()
}

#[gpui::test]
fn host_drag_commits_order_and_cancel_preserves_it_across_reload(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.local.hosts = vec![
            ordered_host("a", None),
            ordered_host("b", None),
            ordered_host("c", None),
        ];
        s.reconcile_hosts();
        cx.notify();
    });
    redraw(ui);
    let from = ui.debug_bounds("host-c").unwrap().center();
    let row = ui.debug_bounds("host-row-a").unwrap();
    let to = point(row.center().x, row.top() + px(3.));
    ui.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(
        point(from.x + px(20.), from.y),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    ui.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("host-drop-indicator").is_some());
    // Preview has not changed or persisted the order.
    view.read_with(ui, |s, _| assert_eq!(s.host_order.ids(), ["a", "b", "c"]));
    ui.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    view.update(ui, |s, _| {
        assert_eq!(s.host_order.ids(), ["c", "a", "b"]);
        s.local.hosts.reverse();
        s.local.hosts[0].favorite = true;
        s.local.hosts[0].last_connected = i64::MAX;
        s.reconcile_hosts();
        assert!(!s.host_order.connection_started("a"));
        assert_eq!(
            super::host_order::HostOrder::load(
                &s.path.with_file_name("host-order.json"),
                &s.local.hosts
            ),
            s.host_order
        );
    });
    redraw(ui);
    assert!(
        ui.debug_bounds("host-row-c").unwrap().top() < ui.debug_bounds("host-row-a").unwrap().top()
    );
    let focus = view.read_with(ui, |s, _| s.focus.clone());
    ui.update(|w, _| w.focus(&focus));
    let from = ui.debug_bounds("host-b").unwrap().center();
    let row = ui.debug_bounds("host-row-c").unwrap();
    let to = point(row.left() + px(40.), row.top() + px(3.));
    ui.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(
        point(from.x + px(20.), from.y),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    ui.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    ui.simulate_keystrokes("escape");
    ui.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| assert_eq!(s.host_order.ids(), ["c", "a", "b"]));
    // An outside drop also leaves both memory and disk unchanged.
    let from = ui.debug_bounds("host-b").unwrap().center();
    ui.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(
        point(from.x + px(20.), from.y),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    let outside = point(px(600.), px(200.));
    ui.simulate_mouse_move(outside, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_up(outside, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.host_order.ids(), ["c", "a", "b"]);
        assert_eq!(
            super::host_order::HostOrder::load(
                &s.path.with_file_name("host-order.json"),
                &s.local.hosts
            ),
            s.host_order
        );
    });
}

#[gpui::test]
fn newer_host_listing_closes_missing_tabs_and_clears_their_resume_target(cx: &mut TestAppContext) {
    use dgl_core::connection::Phase;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (view, ui) = setup_with_runtime(cx, Arc::new(runtime));
    view.update(ui, |s, cx| {
        let host = ordered_host("a", Some("$1"));
        s.local.hosts.push(host.clone());
        let other = s.create_tab(
            ordered_host("b", Some("$1")),
            Credential::default(),
            None,
            cx,
        );
        let picker = s.create_tab(ordered_host("a", None), Credential::default(), None, cx);
        let live = s.create_tab(
            ordered_host("a", Some("$2")),
            Credential::default(),
            None,
            cx,
        );
        let gone = s.create_tab(host.clone(), Credential::default(), None, cx);
        let mut list = (*s.active_tab().unwrap().connection.state()).clone();
        // Inventories started before a tab was bound cannot close it.
        list.phase = Phase::Selecting;
        assert!(!s.reconcile_session_tabs(&[(host.clone(), Arc::new(list.clone()))], cx));
        list.session_list_revision = dgl_core::connection::session_list_revision() + 1;
        list.remote.sessions = dgl_core::model::sessions(&[b"$2|renamed|0".to_vec()]).unwrap();
        let mut older = list.clone();
        list.session_list_revision += 1;
        older.remote.sessions.clear();
        assert!(s.reconcile_session_tabs(
            &[
                (host.clone(), Arc::new(list.clone())),
                (host.clone(), Arc::new(older))
            ],
            cx
        ));
        assert_eq!(s.workspace.selected(), Some(live));
        assert_eq!(s.workspace.group_for(gone), None);
        assert_eq!(s.host_tab("a"), Some(live));
        assert_eq!(
            super::LocalState::read(&s.path).unwrap().hosts[0].last_session,
            None
        );
        list.session_list_revision += 1;
        list.remote.sessions.clear();
        assert!(s.reconcile_session_tabs(&[(host, Arc::new(list))], cx));
        assert_eq!(
            s.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
            [other, picker]
        );
    });
}

#[gpui::test]
fn manual_reconnect_replaces_connection_in_place(cx: &mut TestAppContext) {
    // Hold the real actors in Connecting.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (view, ui) = setup_with_runtime(cx, Arc::new(runtime));
    view.update(ui, |s, cx| {
        let a = ordered_host("a", Some("$1"));
        let b = ordered_host("b", Some("$2"));
        s.local.hosts = vec![a.clone(), b.clone()];
        s.reconcile_hosts();
        let a1 = s.create_tab(a.clone(), Credential::default(), None, cx);
        let middle = s.create_tab(b.clone(), Credential::default(), None, cx);
        let a2 = s.create_tab(a.clone(), Credential::default(), None, cx);
        assert!(
            s.workspace
                .split(1, super::workspace::Axis::Horizontal, 1200., 800.)
        );
        s.workspace.move_tab(a2, s.workspace.active, None);
        let group = s.workspace.group_for(a1).unwrap();
        let order = s.workspace.groups[&group].tabs.clone();
        let ids: Vec<_> = s.tabs.iter().map(|t| t.id).collect();
        s.tabs
            .iter_mut()
            .find(|t| t.id == a1)
            .unwrap()
            .session_title = Some("title".into());
        let old = s
            .tabs
            .iter()
            .find(|t| t.id == a1)
            .unwrap()
            .connection
            .clone();
        let old_terminal = s.tabs.iter().find(|t| t.id == a1).unwrap().terminal.clone();
        s.replace_connection(a1, a.clone(), Credential::default(), None, cx);
        let tab = s.tabs.iter().find(|t| t.id == a1).unwrap();
        assert!(!Arc::ptr_eq(&tab.connection, &old));
        assert_ne!(tab.terminal.entity_id(), old_terminal.entity_id());
        // Released: the old connection refuses new requests.
        assert_eq!(
            old.action(dgl_core::connection::Action::Refresh),
            Err(dgl_core::Error::Closed)
        );
        // Same ID, slot, order, session and title; no other tab or history is touched.
        assert_eq!(s.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), ids);
        assert_eq!(s.workspace.groups[&group].tabs, order);
        assert_eq!(s.workspace.selected(), Some(a1));
        assert_eq!(tab.session.as_deref(), Some("$1"));
        assert_eq!(tab.session_title.as_deref(), Some("title"));
        assert_eq!(s.last_host_tab["b"], [middle]);
        assert_eq!(s.last_host_tab["a"].last(), Some(&a1));
    });
}

#[gpui::test]
fn session_clicks_reuse_tabs_across_groups_keep_entities_and_host_history(cx: &mut TestAppContext) {
    // Hold the real actors in Connecting; identity must exist before any async work.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (view, ui) = setup_with_runtime(cx, Arc::new(runtime));
    let (a1, a2, b1, terminal, connection) = view.update(ui, |s, cx| {
        let a = ordered_host("a", Some("$1"));
        let a_other = ordered_host("a", Some("$2"));
        let b = ordered_host("b", Some("$1"));
        s.local.hosts = vec![a.clone(), b.clone()];
        s.reconcile_hosts();
        let a1 = s.create_tab(a, Credential::default(), None, cx);
        let terminal = s.active_tab().unwrap().terminal.clone();
        let connection = s.active_tab().unwrap().connection.clone();
        let a2 = s.create_tab(a_other, Credential::default(), None, cx);
        let b1 = s.create_tab(b, Credential::default(), None, cx);
        assert!(
            s.workspace
                .split(1, super::workspace::Axis::Horizontal, 1200., 800.)
        );
        s.workspace.move_tab(a1, s.workspace.active, None);
        s.activate_tab(a2);
        (a1, a2, b1, terminal, connection)
    });
    let mut state = view.read_with(ui, |s, _| {
        (*s.active_tab().unwrap().connection.state()).clone()
    });
    state.remote = serde_json::from_value(serde_json::json!({
        "sessions":[{"id":"$1","name":"one","attached":0},{"id":"$2","name":"two","attached":0}],
        "windows":[],"panes":[]
    }))
    .unwrap();
    let owner = view.clone();
    let (preview, ui) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: owner,
        state,
        width: 272.,
        scroll: None,
    });
    for _ in 0..4 {
        for (selector, expected) in [("session-$1", a1), ("session-$2", a2)] {
            redraw(ui);
            let bounds = ui.debug_bounds(selector).unwrap();
            ui.simulate_click(bounds.center(), Modifiers::default());
            view.read_with(ui, |s, _| {
                assert_eq!(s.workspace.selected(), Some(expected));
                assert_eq!(s.workspace.active, s.workspace.group_for(expected).unwrap());
                assert_eq!(s.tabs.len(), 3);
            });
        }
    }
    view.update(ui, |s, cx| {
        s.open(ordered_host("a", None), cx);
        assert_eq!(s.workspace.selected(), Some(a2));
        s.activate_tab(a1);
        s.open(ordered_host("a", None), cx);
        assert_eq!(s.workspace.selected(), Some(a1));
        assert!(Arc::ptr_eq(
            &s.active_tab().unwrap().connection,
            &connection
        ));
        assert_eq!(
            s.active_tab().unwrap().terminal.entity_id(),
            terminal.entity_id()
        );
        let generation = connection.state().generation.connection;
        assert_eq!(
            s.select_session_tab(&connection, generation + 1, "$2", None, None, cx),
            None
        );
        s.activate_tab(b1);
    });
    redraw(ui);
    let bounds = ui.debug_bounds("session-$1").unwrap();
    ui.simulate_click(bounds.center(), Modifiers::default());
    view.read_with(ui, |s, _| assert_eq!(s.workspace.selected(), Some(b1)));
    preview.update(ui, |p, cx| {
        p.state.remote.sessions[0].name = "renamed".into();
        p.state.phase = dgl_core::connection::Phase::Failed;
        cx.notify();
    });
    redraw(ui);
    let bounds = ui.debug_bounds("session-$1").unwrap();
    ui.simulate_click(bounds.center(), Modifiers::default());
    let renamed = preview.read_with(ui, |p, _| p.state.clone());
    view.update(ui, |s, cx| {
        s.tabs
            .iter_mut()
            .find(|t| t.id == b1)
            .unwrap()
            .update_session(&renamed);
        assert_eq!(s.session_tab("a", "$1"), Some(a1));
        assert_eq!(s.session_tab("b", "$1"), Some(b1));
        assert_eq!(s.active_tab().unwrap().label(), "b · renamed");
        assert_eq!(s.tabs.len(), 3);
        let mut metadata = renamed.clone();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/migration/hierarchy-v2.json"))
                .unwrap();
        metadata.remote = serde_json::from_value(fixture[0]["remote"].clone()).unwrap();
        metadata.remote.sessions[0].name = "renamed".into();
        let tab = s.tabs.iter_mut().find(|t| t.id == b1).unwrap();
        let terminal_id = tab.terminal.entity_id();
        let connection = tab.connection.clone();
        tab.update_session(&metadata);
        assert_eq!(tab.label(), "b · renamed · 편집 · 작업");
        metadata.remote.windows[0].name = "Editor".into();
        metadata.remote.panes[0].title = "Building 😀\u{202e}\n".into();
        tab.update_session(&metadata);
        assert_eq!(tab.label(), "b · renamed · Editor · Building 😀");
        assert_eq!(tab.terminal.entity_id(), terminal_id);
        assert!(Arc::ptr_eq(&tab.connection, &connection));
        let mut recovering = metadata.clone();
        recovering.phase = dgl_core::connection::Phase::Reconnecting;
        recovering.remote = Default::default();
        tab.update_session(&recovering);
        assert_eq!(tab.label(), "b · renamed · Editor · Building 😀");
        let notice: dgl_core::agent::Notice = serde_json::from_value(serde_json::json!({
            "endpoint":"fixture@127.0.0.1:1", "read":false,
            "event":{"id":"reuse", "seq":1, "server":"old", "run":"old", "actor":"parent",
                "session":"$1", "window":"@1", "pane":"%1", "agent":"Codex", "kind":"Approval",
                "event":"test", "at":0}
        }))
        .unwrap();
        let notice_id = notice.id();
        s.agents.inbox.recent.push_back(notice);
        s.open_agent_notice(&notice_id, cx);
        assert_eq!(s.workspace.selected(), Some(a1));
        assert_eq!(s.tabs.len(), 3);
        assert!(s.agents.inbox.recent.back().unwrap().read);
        s.close_tab(a1);
        s.open(ordered_host("a", None), cx);
        assert_eq!(s.workspace.selected(), Some(a2));
        assert_eq!(s.session_tab("a", "$1"), None);
        let reopened = s.create_tab(
            ordered_host("a", Some("$1")),
            Credential::default(),
            None,
            cx,
        );
        assert_ne!(reopened, a1);
        assert_ne!(
            s.active_tab().unwrap().terminal.entity_id(),
            terminal.entity_id()
        );
        assert_eq!(s.tabs.len(), 3);
    });
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

struct HierarchyPreview {
    desktop: Entity<Desktop>,
    state: dgl_core::connection::State,
    width: f32,
    scroll: Option<gpui::ScrollHandle>,
}
impl gpui::Render for HierarchyPreview {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{
            InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
            prelude::FluentBuilder,
        };
        let state = std::sync::Arc::new(self.state.clone());
        let tree = self.desktop.update(cx, |s, cx| {
            let tab = s.active_tab().unwrap();
            let host = tab.host.clone();
            let source = super::host_tree::TreeSource {
                connection: Some(tab.connection.clone()),
                state,
                refreshing: false,
            };
            s.render_tree_state(&host, &source, cx)
        });
        gpui::div()
            .id("hierarchy-preview")
            .w(px(self.width))
            .when_some(self.scroll.as_ref(), |d, scroll| {
                d.h(px(240.)).overflow_y_scroll().track_scroll(scroll)
            })
            .child(tree)
    }
}

#[gpui::test]
fn sidebar_selects_open_sessions_while_the_listing_connection_is_busy_or_replaced(
    cx: &mut TestAppContext,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (desktop, ui) = setup_with_runtime(cx, Arc::new(runtime));
    let (starred, plain, mut state) = desktop.update(ui, |s, cx| {
        let starred = s.create_tab(
            ordered_host("a", Some("$1")),
            Credential::default(),
            None,
            cx,
        );
        let plain = s.create_tab(
            ordered_host("a", Some("$2")),
            Credential::default(),
            None,
            cx,
        );
        s.local.session_presets.insert(
            "a".into(),
            [
                ("work".into(), String::new()),
                ("other".into(), String::new()),
            ]
            .into(),
        );
        (
            starred,
            plain,
            (*s.active_tab().unwrap().connection.state()).clone(),
        )
    });
    state.phase = dgl_core::connection::Phase::Ready;
    state.remote.sessions = dgl_core::model::sessions(&[
        b"$1|work|0".to_vec(),
        b"$2|shell|0".to_vec(),
        b"$3|other|0".to_vec(),
    ])
    .unwrap();
    let owner = desktop.clone();
    let (preview, ui) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: owner,
        state,
        width: 272.,
        scroll: None,
    });
    redraw(ui);
    click_id(ui, "session-$1");
    desktop.read_with(ui, |s, _| {
        assert_eq!(s.workspace.selected(), Some(starred));
        assert!(s.tabs.iter().all(|tab| tab.preset.is_none()));
    });
    // A named session without a tab still needs to resolve its preset.
    click_id(ui, "session-$3");
    assert!(ui.debug_bounds("session-$3-connecting").is_some());
    assert!(ui.debug_bounds("session-$1-connecting").is_none());
    // A row from an older listing can still focus an open tab locally.
    preview.update(ui, |p, cx| {
        p.state.generation.connection -= 1;
        cx.notify();
    });
    redraw(ui);
    click_id(ui, "session-$2");
    click_id(ui, "session-$3");
    desktop.read_with(ui, |s, _| {
        assert_eq!(s.workspace.selected(), Some(plain));
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.tabs.iter().filter(|tab| tab.preset.is_some()).count(), 1);
    });
}

#[gpui::test]
fn hierarchy_wraps_and_preserves_focus_expansion_and_menus(cx: &mut TestAppContext) {
    let (desktop, ui) = setup(cx);
    let terminal = add_terminal(&desktop, ui);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../fixtures/migration/hierarchy-v1.json")).unwrap();
    let mut state = desktop.read_with(ui, |s, _| (*s.tabs[0].connection.state()).clone());
    state.remote = serde_json::from_value(fixture["remote"].clone()).unwrap();
    state.phase = dgl_core::connection::Phase::Ready;
    state.session = Some("$1".into());
    state.pane = Some("%2".into());
    state.agents = agent_status_snapshot();
    state.agents.observations[0].window = "@2".into();
    desktop.update(ui, |s, _| {
        s.local.preferences.show_all_hierarchy = true;
        s.local
            .session_presets
            .entry("fixture".into())
            .or_default()
            .insert("d".into(), String::new());
        s.expanded.extend([
            "fixture/$1".into(),
            "fixture/$1/@1".into(),
            "fixture/$1/@2".into(),
        ]);
    });
    let owner = desktop.clone();
    let (preview, ui) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: owner,
        state,
        width: 280.,
        scroll: None,
    });
    for dark in [false, true] {
        desktop.update(ui, |s, _| s.palette = super::theme::Palette::new(dark));
        redraw(ui);
        for width in [240., 272., 360.] {
            preview.update(ui, |p, cx| {
                p.width = width;
                cx.notify();
            });
            redraw(ui);
            for (id, max_height) in [("window-$1-@2-title", 44.), ("window-$1-@2-detail", 17.)] {
                let bounds = ui.debug_bounds(id).unwrap();
                assert!(
                    bounds.size.height > px(0.) && bounds.size.height <= px(max_height + 1.),
                    "{id}: {bounds:?}"
                );
                assert!(bounds.right() <= px(width), "{id} overflows: {bounds:?}");
            }
            let session_x = ui.debug_bounds("session-$1").unwrap().left();
            let window_x = ui.debug_bounds("window-$1-@1").unwrap().left();
            assert_eq!(session_x, px(0.));
            assert_eq!(window_x - session_x, px(20.));
            assert!(ui.debug_bounds("pane-$1-@1-%1").is_none());
            let session_title = ui.debug_bounds("session-$1-title").unwrap();
            let star = ui.debug_bounds("session-$1-preset-star").unwrap();
            assert_eq!(star.left(), session_title.left());
            assert!(star.right() < session_title.right());
            assert!(ui.debug_bounds("session-$2-preset-star").is_none());
            assert!(ui.debug_bounds("window-$1-@2-preset-star").is_none());
            let window = ui.debug_bounds("window-$1-@2").unwrap();
            let menu = ui.debug_bounds("fixture/$1/@2/menu").unwrap();
            let badge_id = preview.read_with(ui, |p, _| format!("agent-{}-@2", p.state.handle));
            let badge = ui
                .debug_bounds(Box::leak(badge_id.into_boxed_str()))
                .unwrap();
            assert!(window.right() <= badge.left());
            assert_eq!(menu.right(), px(width));
            assert_eq!(badge.right(), menu.right());
            assert!(menu.top() <= window.top());
            assert!(menu.bottom() <= badge.top());
            assert!(badge.bottom() >= window.bottom());
            let session = ui.debug_bounds("session-$2").unwrap();
            let session_menu = ui.debug_bounds("fixture/$2/menu").unwrap();
            assert_eq!(session_menu.top(), session.top());
            assert_eq!(session_menu.right(), menu.right());
        }
    }
    let focus = ui.update(|_, cx| cx.focus_handle());
    ui.update(|w, _| w.focus(&focus));
    let expanded = desktop.read_with(ui, |s, _| s.expanded.clone());
    preview.update(ui, |p, cx| {
        p.state.remote.panes[1].title = "메타데이터 갱신 🚀".into();
        cx.notify();
    });
    redraw(ui);
    preview.read_with(ui, |p, _| {
        assert!(
            super::hierarchy::session_label(&p.state.remote, &p.state.remote.sessions[0])
                .subtitle
                .contains("메타데이터 갱신 🚀")
        );
        assert!(
            super::hierarchy::window_label(&p.state.remote, &p.state.remote.windows[0])
                .subtitle
                .contains("메타데이터 갱신 🚀")
        );
    });
    assert!(ui.update(|w, _| focus.is_focused(w)));
    assert_eq!(desktop.read_with(ui, |s, _| s.expanded.clone()), expanded);
    let title = ui.debug_bounds("window-$1-@1").unwrap();
    ui.simulate_click(title.center(), Modifiers::default());
    assert_eq!(
        desktop.read_with(ui, |s, _| s.expanded.clone()),
        expanded,
        "title selects without toggling"
    );
    assert!(ui.debug_bounds("expand-fixture/$1/@1").is_none());
    redraw(ui);
    let menu = ui.debug_bounds("fixture/$1/@1/menu").unwrap();
    ui.simulate_click(menu.center(), Modifiers::default());
    redraw(ui);
    assert_eq!(
        desktop.read_with(ui, |s, _| s.menu.clone()),
        Some("fixture/$1/@1/menu".into())
    );
    assert!(ui.debug_bounds("rename-@1").is_some());
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn compact_hierarchy_keeps_the_target_menus_and_panel_details(cx: &mut TestAppContext) {
    let (desktop, ui) = setup(cx);
    let terminal = add_terminal(&desktop, ui);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../fixtures/migration/hierarchy-v2.json")).unwrap();
    let mut state = desktop.read_with(ui, |s, _| (*s.tabs[0].connection.state()).clone());
    state.remote = serde_json::from_value(fixture[0]["remote"].clone()).unwrap();
    state.phase = dgl_core::connection::Phase::Ready;
    state.session = Some("$1".into());
    state.pane = Some("%1".into());
    state.agents = agent_status_snapshot();
    let badge_id: &'static str = Box::leak(format!("agent-{}-@1", state.handle).into_boxed_str());
    let owner = desktop.clone();
    let (preview, ui) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: owner,
        state,
        width: 240.,
        scroll: None,
    });
    let focus = ui.update(|_, cx| cx.focus_handle());
    ui.update(|w, _| w.focus(&focus));
    redraw(ui);
    let row = ui.debug_bounds("session-$1").unwrap();
    let menu = ui.debug_bounds("fixture/$1/menu").unwrap();
    let badge = ui.debug_bounds(badge_id).unwrap();
    assert!(row.right() <= badge.left());
    assert_eq!(menu.right(), px(240.));
    assert_eq!(badge.right(), menu.right());
    assert!(menu.top() <= row.top() && menu.bottom() <= badge.top());
    assert!(badge.bottom() >= row.bottom());
    ui.simulate_click(menu.center(), Modifiers::default());
    redraw(ui);
    for width in [240., 272., 360.] {
        preview.update(ui, |p, cx| {
            p.width = width;
            cx.notify();
        });
        redraw(ui);
        let mut bounds = |id| {
            let bounds = ui
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing action {id}"));
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{id}: {bounds:?}"
            );
            assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
            bounds
        };
        let delete_session = bounds("kill-session-$1");
        let create = bounds("new-window-$1");
        let rename = bounds("rename-session-$1");
        let files = bounds(r#"open-files-fixture-Some("$1")"#);
        let delete_window = bounds("kill-@1");
        let rename_window = bounds("rename-@1");
        let delete_pane = bounds("kill-%1");
        let left_right = bounds("split-%1-true");
        let top_bottom = bounds("split-%1-false");
        let title = bounds("rename-pane-%1");
        assert!(delete_session.bottom() <= create.top());
        assert_eq!(create.top(), rename.top());
        assert!(create.right() <= rename.left() && rename.bottom() <= files.top());
        assert!(
            files.bottom() <= delete_window.top() && delete_window.bottom() <= rename_window.top()
        );
        assert!(
            rename_window.bottom() <= delete_pane.top() && delete_pane.bottom() <= left_right.top()
        );
        assert_eq!(left_right.top(), top_bottom.top());
        assert!(left_right.right() <= top_bottom.left() && top_bottom.bottom() <= title.top());
    }
    for (id, label_id) in [
        ("new-window-$1", "new-window-$1-label"),
        ("rename-session-$1", "rename-session-$1-label"),
        ("rename-@1", "rename-@1-label"),
        ("rename-pane-%1", "rename-pane-%1-label"),
    ] {
        let button = ui.debug_bounds(id).unwrap();
        let label = ui.debug_bounds(label_id).unwrap();
        assert!(label.size.width < button.size.width);
        assert!(
            (label.center().x - button.center().x).abs() <= px(1.),
            "{id}"
        );
        ui.simulate_mouse_move(button.center(), None, Modifiers::default());
        redraw(ui);
        assert_eq!(ui.debug_bounds(label_id), Some(label), "hovering {id}");
        ui.simulate_mouse_move(row.center(), None, Modifiers::default());
        redraw(ui);
        assert_eq!(ui.debug_bounds(label_id), Some(label), "leaving {id}");
    }
    assert!(ui.update(|w, _| focus.is_focused(w)));
    let delete_pane = ui.debug_bounds("kill-%1").unwrap();
    ui.simulate_click(delete_pane.center(), Modifiers::default());
    desktop.update(ui, |s, _| {
        let Some(Dialog::Delete {
            title,
            operation: super::DeleteOp::Remote(_, super::Operation::KillPane { target }),
        }) = &s.dialog
        else {
            panic!("expected a pane deletion confirmation");
        };
        assert_eq!(target, "%1");
        assert!(title.contains("작업"));
        assert!(s.menu.is_none());
        s.dialog = None;
    });
    let badge = ui.debug_bounds(badge_id).unwrap();
    ui.simulate_click(badge.center(), Modifiers::default());
    assert!(desktop.read_with(
        ui,
        |s, _| matches!(&s.dialog, Some(super::Dialog::Agents(_, _, Some(pane))) if pane == "@1")
    ));
    let before = preview.read_with(ui, |p, _| (p.state.session.clone(), p.state.pane.clone()));
    desktop.update(ui, |s, _| {
        s.dialog = None;
        s.local.preferences.show_all_hierarchy = true;
        s.expanded
            .extend(["fixture/$1".into(), "fixture/$1/@1".into()]);
    });
    redraw(ui);
    assert!(ui.debug_bounds("window-$1-@1").is_some());
    assert!(ui.debug_bounds("pane-$1-@1-%1").is_none());
    desktop.update(ui, |s, _| s.local.preferences.show_all_hierarchy = false);
    redraw(ui);
    assert_eq!(
        before,
        preview.read_with(ui, |p, _| (p.state.session.clone(), p.state.pane.clone()))
    );
    assert!(desktop.read_with(ui, |s, _| s.expanded.contains("fixture/$1/@1")));
    assert!(ui.update(|w, _| focus.is_focused(w)));
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn hierarchy_recovery_preserves_row_positions_expansion_and_scroll(cx: &mut TestAppContext) {
    use dgl_core::connection::Phase;
    let (desktop, ui) = setup(cx);
    let terminal = add_terminal(&desktop, ui);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../fixtures/migration/hierarchy-v1.json")).unwrap();
    let mut state = desktop.read_with(ui, |s, _| (*s.tabs[0].connection.state()).clone());
    state.remote = serde_json::from_value(fixture["remote"].clone()).unwrap();
    // Enough cached sessions to exercise a real, nonzero scroll offset.
    for i in 3..20 {
        let mut session = state.remote.sessions[0].clone();
        session.id = format!("${i}");
        state.remote.sessions.push(session);
    }
    state.phase = Phase::Ready;
    state.session = Some("$1".into());
    state.pane = Some("%2".into());
    desktop.update(ui, |s, _| {
        s.local.preferences.show_all_hierarchy = true;
        s.expanded.insert("fixture/$1".into());
    });
    let scroll = gpui::ScrollHandle::default();
    let owner = desktop.clone();
    let (preview, ui) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: owner,
        state,
        width: 272.,
        scroll: Some(scroll.clone()),
    });
    let focus = ui.update(|_, cx| cx.focus_handle());
    ui.update(|w, _| w.focus(&focus));
    for show_all in [true, false] {
        desktop.update(ui, |s, _| s.local.preferences.show_all_hierarchy = show_all);
        redraw(ui);
        scroll.set_offset(point(px(0.), px(-60.)));
        redraw(ui);
        assert!(scroll.offset().y < px(0.));
        let positions =
            ["session-$1", "window-$1-@2", "session-$3"].map(|id| ui.debug_bounds(id).unwrap());
        let tree_bounds = ui.debug_bounds("session-tree").unwrap();
        let offset = scroll.offset();
        let expanded = desktop.read_with(ui, |s, _| s.expanded.clone());
        for phase in [
            Phase::Restoring,
            Phase::Ready,
            Phase::Reconnecting,
            Phase::Connecting,
            Phase::Authenticating,
            Phase::Restoring,
            Phase::Ready,
        ] {
            preview.update(ui, |p, cx| {
                p.state.phase = phase;
                cx.notify();
            });
            redraw(ui);
            assert!(ui.debug_bounds("session-list-waiting").is_none());
            assert!(ui.debug_bounds("add-session-row-fixture").is_none());
            assert_eq!(ui.debug_bounds("session-tree").unwrap(), tree_bounds);
            assert_eq!(
                positions,
                ["session-$1", "window-$1-@2", "session-$3"].map(|id| ui.debug_bounds(id).unwrap())
            );
            assert_eq!(scroll.offset(), offset);
            assert_eq!(desktop.read_with(ui, |s, _| s.expanded.clone()), expanded);
            assert!(ui.update(|w, _| focus.is_focused(w)));
        }
    }
    preview.update(ui, |p, cx| {
        p.state.remote = Default::default();
        p.state.phase = Phase::Ready;
        cx.notify();
    });
    redraw(ui);
    for (phase, waiting) in [
        (Phase::Connecting, true),
        (Phase::Restoring, true),
        (Phase::Reconnecting, true),
        (Phase::Ready, false),
        (Phase::Selecting, false),
        (Phase::MissingSession, false),
    ] {
        preview.update(ui, |p, cx| {
            p.state.phase = phase;
            cx.notify();
        });
        redraw(ui);
        let tree = ui.debug_bounds("session-tree").unwrap();
        let item = if waiting {
            "session-list-waiting"
        } else {
            "add-session-row-fixture"
        };
        assert_eq!(ui.debug_bounds(item), Some(tree));
        // The trailing space on the empty row opens the prompt only for a live listing.
        ui.simulate_click(
            point(tree.right() - px(2.), tree.center().y),
            Modifiers::default(),
        );
        desktop.update(ui, |s, _| {
            if waiting {
                assert!(s.dialog.is_none());
            } else {
                let Some(Dialog::Prompt {
                    connection,
                    operation: super::PromptOp::Session,
                    ..
                }) = s.dialog.take()
                else {
                    panic!("expected a session name prompt");
                };
                assert!(Arc::ptr_eq(&connection, &s.tabs[0].connection));
            }
        });
    }
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn status_actions_stay_at_right_with_long_status_badges_themes_and_splits(cx: &mut TestAppContext) {
    use dgl_core::agent::{Agent, AgentEvent, Kind, Notice};
    let (view, cx) = setup(cx);
    add_terminal(&view, cx);
    view.update(cx, |s, cx| {
        s.tabs[0].host.alias = "아주 긴 호스트 상태 문구 🚀 ".repeat(60);
        cx.notify();
    });
    let notice = Notice {
        endpoint: "fixture".into(),
        read: false,
        chat: None,
        event: AgentEvent {
            id: "test".into(),
            seq: 1,
            server: "server".into(),
            run: "run".into(),
            actor: "parent".into(),
            session: "$1".into(),
            window: "@1".into(),
            pane: "%1".into(),
            agent: Agent::Codex,
            kind: Kind::Approval,
            event: "PermissionRequest".into(),
            at: dgl_core::agent::now_ms(),
        },
    };
    for split in [false, true] {
        if split {
            view.update(cx, |s, cx| {
                assert!(
                    s.workspace
                        .split(1, super::workspace::Axis::Horizontal, 1200., 800.)
                );
                cx.notify();
            });
            add_terminal(&view, cx);
            view.update(cx, |s, _| s.workspace.active = 1);
        }
        for width in [420., 640., 1200.] {
            cx.simulate_resize(gpui::size(px(width), px(600.)));
            for theme in ["light", "dark"] {
                view.update(cx, |s, _| s.local.preferences.theme = theme.into());
                let mut previous = None;
                for unread in [0, 1, 12, 100, 0] {
                    view.update(cx, |s, cx| {
                        s.agents.inbox.recent =
                            std::iter::repeat_n(notice.clone(), unread).collect();
                        cx.notify();
                    });
                    redraw(cx);
                    let bar = cx.debug_bounds("status-bar").unwrap();
                    let status = cx.debug_bounds("connection-status").unwrap();
                    let actions = cx.debug_bounds("status-actions").unwrap();
                    let notifications = cx.debug_bounds("agent-notifications").unwrap();
                    let settings = cx.debug_bounds("settings").unwrap();
                    assert_eq!(bar.size.height, px(28.));
                    assert_eq!(bar.size.width, px(width));
                    assert_eq!(bar.bottom(), px(600.));
                    assert_eq!(actions.right(), bar.right() - px(16.));
                    assert!(status.right() <= actions.left());
                    assert!(notifications.size.width >= px(28.));
                    assert!(
                        notifications.top() >= bar.top() && notifications.bottom() <= bar.bottom()
                    );
                    assert!(
                        notifications.top() >= cx.debug_bounds("session-sidebar").unwrap().bottom()
                    );
                    // Settings stay at the right end of the app's toolbar, as in Vibe.
                    let toolbar = cx.debug_bounds("app-toolbar").unwrap();
                    assert_eq!((toolbar.top(), toolbar.size.width), (px(0.), px(width)));
                    assert_eq!(settings.right(), toolbar.right() - px(7.));
                    assert!(toolbar.contains(&settings.center()));
                    let icon = cx.debug_bounds("notification-icon").unwrap();
                    if unread > 0 {
                        assert!(icon.center().x < notifications.center().x);
                        let badge = cx.debug_bounds("unread-notifications").unwrap();
                        assert!(
                            badge.left() >= notifications.left()
                                && badge.right() <= notifications.right()
                        );
                        assert!(
                            badge.top() >= notifications.top()
                                && badge.bottom() <= notifications.bottom()
                        );
                    } else {
                        // A centered bell proves the badge no longer takes layout
                        // space, even though GPUI keeps its old debug bounds.
                        assert!(
                            (f32::from(icon.center().x - notifications.center().x)).abs() <= 1.
                        );
                    }
                    let positions = (notifications, settings);
                    if let Some(previous) = previous {
                        assert_eq!(positions, previous);
                    }
                    previous = Some(positions);
                }
            }
        }
    }
}

#[gpui::test]
fn status_action_dialogs_restore_focus_and_block_terminal_input(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    redraw(cx);
    cx.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    for id in ["agent-notifications", "settings"] {
        let button = cx.debug_bounds(id).unwrap();
        cx.simulate_click(button.center(), Modifiers::default());
        redraw(cx);
        assert!(view.read_with(cx, |s, _| match id {
            "agent-notifications" => matches!(s.dialog, Some(Dialog::Notifications)),
            _ => matches!(s.dialog, Some(Dialog::Settings)),
        }));
        cx.simulate_keystrokes("a ctrl-c");
        cx.simulate_input("차단");
        cx.simulate_keystrokes("escape");
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
        assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
        // Also exercise the dialog's close button.
        cx.simulate_click(button.center(), Modifiers::default());
        redraw(cx);
        let close = cx
            .debug_bounds(if id == "agent-notifications" {
                "close-notifications"
            } else {
                "cancel-dialog"
            })
            .unwrap();
        cx.simulate_click(close.center(), Modifiers::default());
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
        assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    }
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-shift-p"
    });
    redraw(cx);
    assert!(view.read_with(cx, |s, _| matches!(s.dialog, Some(Dialog::Settings))));
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
}

struct AgentPanelPreview {
    desktop: Entity<Desktop>,
    connection: Arc<Connection>,
    state: dgl_core::connection::State,
}

#[gpui::test]
fn notification_panel_anchors_resizes_scrolls_and_dismisses_without_background_actions(
    cx: &mut TestAppContext,
) {
    use dgl_core::agent::{Agent, AgentEvent, Kind, Notice};
    let (view, ui) = setup(cx);
    let terminal = add_terminal(&view, ui);
    redraw(ui);
    ui.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    let button = ui.debug_bounds("agent-notifications").unwrap();
    ui.simulate_click(button.center(), Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("notifications-empty").is_some());
    // Resizing an already open panel must use the button's new bounds immediately.
    for (width, height) in [(1200., 700.), (420., 600.), (320., 300.)] {
        ui.simulate_resize(gpui::size(px(width), px(height)));
        redraw(ui);
        let panel = ui.debug_bounds("notification-panel").unwrap();
        let button = ui.debug_bounds("agent-notifications").unwrap();
        assert_eq!(panel.size.width, px(360_f32.min(width - 16.)));
        if button.right() >= panel.size.width + px(8.) {
            assert_eq!(panel.right(), button.right());
        }
        assert_eq!(panel.bottom(), button.top() - px(8.));
        assert!(panel.left() >= px(8.) && panel.top() >= px(8.));
        assert!(panel.right() <= px(width - 8.));
    }
    ui.simulate_resize(gpui::size(px(640.), px(600.)));
    view.update(ui, |s, cx| {
        s.agents.inbox.recent = (0..100)
            .map(|i| Notice {
                endpoint: "fixture@127.0.0.1:1".into(),
                read: false,
                chat: None,
                event: AgentEvent {
                    id: format!("panel-{i}"),
                    seq: i,
                    server: "old-server".into(),
                    run: "run".into(),
                    actor: "parent".into(),
                    session: "$0".into(),
                    window: "@0".into(),
                    pane: "%0".into(),
                    agent: Agent::Codex,
                    kind: Kind::Approval,
                    event: "PermissionRequest".into(),
                    at: dgl_core::agent::now_ms(),
                },
            })
            .collect();
        cx.notify();
    });
    redraw(ui);
    let panel = ui.debug_bounds("notification-panel").unwrap();
    let list = ui.debug_bounds("notification-list").unwrap();
    assert!(panel.size.height <= px(540.));
    assert!(list.bottom() <= panel.bottom());
    let scroll = view.read_with(ui, |s, _| s.modal.scroll.clone());
    assert!(scroll.max_offset().height > px(0.));
    ui.simulate_event(ScrollWheelEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    redraw(ui);
    assert!(scroll.offset().y < px(0.));
    ui.simulate_keystrokes("tab shift-tab a ctrl-c");
    ui.simulate_input("차단");
    // Reclick the bell through the transparent dismissal layer.
    let bell = ui.debug_bounds("agent-notifications").unwrap();
    ui.simulate_click(bell.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    assert!(ui.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    // An outside click dismisses but cannot invoke a background control. Widen the
    // window first so the tall panel cannot cover the sidebar's host-add button.
    ui.simulate_resize(gpui::size(px(1200.), px(600.)));
    redraw(ui);
    let bell = ui.debug_bounds("agent-notifications").unwrap();
    ui.simulate_click(bell.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_some()));
    let add = ui.debug_bounds("add").unwrap();
    assert!(
        !ui.debug_bounds("notification-panel")
            .unwrap()
            .contains(&add.center())
    );
    ui.simulate_click(add.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    assert!(ui.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}
impl gpui::Render for AgentPanelPreview {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let state = self.state.clone();
        let connection = self.connection.clone();
        self.desktop.update(cx, |s, cx| {
            s.agent_details_state(connection, "검증".into(), Some("%1"), &state, cx)
        })
    }
}

#[gpui::test]
fn host_agent_status_opens_hook_setup_only_for_selected_connection(cx: &mut TestAppContext) {
    let (desktop, ui) = setup(cx);
    add_terminal(&desktop, ui);
    add_terminal(&desktop, ui);
    let open_status = |tab: usize, s: &mut Desktop, cx: &mut gpui::Context<Desktop>| {
        let connection = s.tabs[tab].connection.clone();
        s.dialog = Some(Dialog::Agents(connection.clone(), "fixture".into(), None));
        cx.notify();
        connection
    };
    let host = desktop.update(ui, |s, cx| open_status(0, s, cx));
    redraw(ui);
    assert!(ui.debug_bounds("agent-inspect").is_none());
    let advanced = ui.debug_bounds("agent-advanced-hooks").unwrap();
    ui.simulate_click(advanced.center(), Modifiers::default());
    redraw(ui);
    assert!(desktop.read_with(ui, |s, _| matches!(
        &s.dialog, Some(Dialog::AgentHooks(selected, _)) if Arc::ptr_eq(selected, &host)
    )));
    assert!(ui.debug_bounds("agent-inspect").is_some());
    assert!(ui.debug_bounds("agent-install").is_none());
    ui.simulate_keystrokes("escape");
    redraw(ui);
    let other = desktop.update(ui, |s, cx| open_status(1, s, cx));
    redraw(ui);
    let advanced = ui.debug_bounds("agent-advanced-hooks").unwrap();
    ui.simulate_click(advanced.center(), Modifiers::default());
    redraw(ui);
    assert!(desktop.read_with(ui, |s, _| matches!(
        &s.dialog, Some(Dialog::AgentHooks(selected, _)) if Arc::ptr_eq(selected, &other)
    )));
}

#[gpui::test]
fn panel_details_keep_all_runs_and_exclude_other_panes(cx: &mut TestAppContext) {
    use dgl_core::agent::{Agent, AgentEvent, Kind, Observation, Snapshot};
    let (desktop, ui) = setup(cx);
    let terminal = add_terminal(&desktop, ui);
    let connection = desktop.read_with(ui, |s, _| s.tabs[0].connection.clone());
    let mut state = (*connection.state()).clone();
    let event = |run: &str, pane: &str, kind| AgentEvent {
        id: run.into(),
        seq: 1,
        server: "server".into(),
        run: run.into(),
        actor: "parent".into(),
        session: "$1".into(),
        window: "@1".into(),
        pane: pane.into(),
        agent: Agent::Claude,
        kind,
        event: "Test".into(),
        at: dgl_core::agent::now_ms(),
    };
    state.agents = Snapshot {
        valid: true,
        observed_at: dgl_core::agent::now_ms(),
        observations: [
            event("one", "%1", Kind::Question),
            event("two", "%1", Kind::Response),
            event("other", "%2", Kind::Error),
        ]
        .into_iter()
        .map(|e| Observation {
            session: e.session.clone(),
            window: e.window.clone(),
            pane: e.pane.clone(),
            run: e.run.clone(),
            actor: e.actor.clone(),
            agent: e.agent,
            last: Some(e),
            phase: Default::default(),
            phase_seq: 0,
            supported: vec![],
            status: None,
        })
        .collect(),
        ..Default::default()
    };
    assert!(
        state
            .agents
            .label(Some("%1"), dgl_core::agent::now_ms())
            .contains("질문")
    );
    assert!(
        state
            .agents
            .label(Some("%2"), dgl_core::agent::now_ms())
            .contains("오류")
    );
    assert!(
        state
            .agents
            .label(Some("%3"), dgl_core::agent::now_ms())
            .contains("미확인")
    );
    let owner = desktop.clone();
    let (_, ui) = cx.add_window_view(|_, _| AgentPanelPreview {
        desktop: owner,
        connection,
        state,
    });
    redraw(ui);
    assert!(ui.debug_bounds("agent-go-one-parent").is_some());
    assert!(ui.debug_bounds("agent-go-two-parent").is_some());
    assert!(ui.debug_bounds("agent-go-other-parent").is_none());
    assert!(ui.debug_bounds("agent-inspect").is_none());
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn host_disconnect_only_closes_the_selected_connection(cx: &mut TestAppContext) {
    let (desktop, ui) = setup(cx);
    let first_terminal = add_terminal(&desktop, ui);
    let second_terminal = add_terminal(&desktop, ui);
    let (first_id, first_handle, second_id) = desktop.update(ui, |s, _| {
        s.local.hosts.push(HostProfile {
            alias: "긴 호스트 이름 ".repeat(20),
            ..s.tabs[0].host.clone()
        });
        s.reconcile_hosts();
        (
            s.tabs[0].id,
            s.tabs[0].connection.state().handle,
            s.tabs[1].id,
        )
    });
    assert!(!desktop.read_with(ui, |s, _| s.matches_selected_connection(
        "fixture",
        first_id,
        first_handle
    )));
    redraw(ui);
    let menu = ui.debug_bounds("host-menu-fixture").unwrap();
    ui.simulate_click(menu.center(), Modifiers::default());
    redraw(ui);
    let sidebar = ui.debug_bounds("session-sidebar").unwrap();
    let connection = ui.debug_bounds("sidebar-menu-common.connection").unwrap();
    let host = ui.debug_bounds("sidebar-menu-common.host").unwrap();
    // SFTP opens from a tab or a session, not from the host.
    assert!(ui.debug_bounds("open-files-fixture-None").is_none());
    let disconnect = ui.debug_bounds("host-disconnect").unwrap();
    let delete = ui.debug_bounds("delete-fixture").unwrap();
    let edit = ui.debug_bounds("edit-fixture").unwrap();
    let agent = ui.debug_bounds("agent-setup-fixture").unwrap();
    assert_eq!(connection.left(), host.left());
    assert_eq!(connection.right(), host.right());
    assert!(host.right() <= sidebar.right());
    assert!(connection.top() <= disconnect.top());
    assert!(disconnect.bottom() <= connection.bottom() && connection.bottom() < host.top());
    assert!(host.top() <= delete.top() && delete.bottom() <= edit.top());
    assert_eq!(edit.top(), agent.top());
    assert!(edit.right() <= agent.left() && agent.right() <= host.right());
    assert!(delete.right() <= host.right() && edit.bottom() <= host.bottom());
    ui.simulate_click(disconnect.center(), Modifiers::default());
    redraw(ui);
    assert!(desktop.read_with(ui, |s, _| s.tabs.len() == 1
        && s.tabs[0].id == first_id
        && s.workspace.selected() != Some(second_id)));
    assert!(first_terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
    assert!(second_terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn retry_buttons_keep_the_tab_terminal_and_connection(cx: &mut TestAppContext) {
    use dgl_core::connection::State;
    use std::time::Duration;
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap(),
    );
    let (port, server) = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                drop(socket);
            }
        });
        (port, server)
    });
    let (view, cx) = setup_with_runtime(cx, runtime.clone());
    let terminal = add_terminal_at_port(&view, cx, port);
    let (connection, group, tab) = view.read_with(cx, |s, _| {
        (
            s.tabs[0].connection.clone(),
            s.workspace.active,
            s.tabs[0].id,
        )
    });
    let wait = |stage: &str, predicate: &dyn Fn(&State) -> bool| {
        runtime.block_on(async {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !predicate(&connection.state()) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{stage}: connection did not settle; state={:?}",
                    connection.state()
                );
                // Keep the paused runtime runnable while real loopback I/O progresses.
                // A Tokio sleep/timeout here would auto-advance the retry clock.
                tokio::task::yield_now().await;
            }
        });
    };
    wait("initial automatic retry", &|s| {
        s.retry.wait_seconds == Some(1)
    });
    let handle = connection.state().handle;
    redraw(cx);
    assert_eq!(group, 1);
    let viewport = cx.debug_bounds("terminal-area-1").unwrap();
    let stop = cx.debug_bounds("stop-retry-1").unwrap();
    assert!(viewport.contains(&stop.center()), "stop overlays the grid");
    cx.simulate_click(stop.center(), Modifiers::default());
    wait("stop retrying", &|s| s.retry.stopped);
    view.update(cx, |_, cx| cx.notify());
    redraw(cx);
    // GPUI keeps old debug bounds after removing an element. Its old location
    // must no longer invoke StopRetrying (which would now report NotReady).
    let before = view.read_with(cx, |s, _| s.snackbar.recent.front().map(|n| n.id));
    cx.simulate_click(stop.center(), Modifiers::default());
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |s, _| s.snackbar.recent.front().map(|n| n.id)),
        before
    );
    assert!(!connection.state().can_stop_retrying());
    let retry = cx.debug_bounds("retry-now-1").unwrap();
    cx.simulate_click(retry.center(), Modifiers::default());
    wait("manual retry after stop", &|s| {
        !s.retry.stopped && s.retry.wait_seconds.is_some()
    });
    view.update(cx, |_, cx| cx.notify());
    redraw(cx);
    assert!(cx.debug_bounds("stop-retry-1").is_some());
    assert_eq!(connection.state().handle, handle);
    assert_eq!(connection.state().retry.attempt, 1);
    assert!(view.read_with(cx, |s, _| {
        s.tabs.len() == 1
            && s.tabs[0].id == tab
            && s.tabs[0].terminal.entity_id() == terminal.entity_id()
    }));
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    for attempt in 2..=3 {
        runtime.block_on(tokio::time::advance(Duration::from_secs(1)));
        wait(&format!("automatic retry attempt {attempt}"), &|s| {
            s.retry.attempt == attempt && (s.retry.wait_seconds.is_some() || s.retry_exhausted())
        });
    }
    wait("retry exhausted", &|s| s.retry_exhausted());
    view.update(cx, |_, cx| cx.notify());
    redraw(cx);
    assert_eq!(
        cx.debug_bounds("terminal-area-1").unwrap(),
        viewport,
        "changing retry controls must not resize the remote terminal"
    );
    for width in [320., 900.] {
        cx.simulate_resize(gpui::size(px(width), px(500.)));
        view.update(cx, |_, cx| cx.notify());
        redraw(cx);
        let retry = cx.debug_bounds("retry-center-1").unwrap();
        assert!(
            retry.left() >= px(0.) && retry.right() <= px(width),
            "width={width} retry={retry:?} area={:?}",
            cx.debug_bounds("terminal-area-1")
        );
        assert!(retry.top() > px(100.) && retry.bottom() < px(500.));
    }
    view.update(cx, |s, cx| {
        assert!(
            s.workspace
                .split(1, super::workspace::Axis::Horizontal, 900., 500.)
        );
        s.workspace.active = 1;
        cx.notify();
    });
    redraw(cx);
    let area = cx.debug_bounds("terminal-area-1").unwrap();
    let retry = cx.debug_bounds("retry-center-1").unwrap();
    assert!(retry.left() >= area.left() && retry.right() <= area.right());
    assert!((retry.center().x - area.center().x).abs() <= px(1.));
    cx.simulate_click(retry.center(), Modifiers::default());
    cx.simulate_click(retry.center(), Modifiers::default());
    wait("duplicate retry clicks after exhaustion", &|s| {
        !s.retry_exhausted() && s.retry.wait_seconds == Some(1)
    });
    assert_eq!(connection.state().retry.attempt, 1);
    assert_eq!(connection.state().handle, handle);
    connection.close();
    runtime.block_on(connection.join());
    server.abort();
    runtime.block_on(async {
        let _ = server.await;
    });
}

#[gpui::test]
fn agent_notice_missing_target_is_read_without_reconnect_or_input(cx: &mut TestAppContext) {
    use dgl_core::agent::{Agent, AgentEvent, Kind, Notice};
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    view.update(cx, |s, cx| {
        s.agents.inbox.recent.push_back(Notice {
            endpoint: "fixture@127.0.0.1:1".into(),
            read: false,
            chat: None,
            event: AgentEvent {
                id: "test".into(),
                seq: 1,
                server: "old-server".into(),
                run: "old-run".into(),
                actor: "parent".into(),
                session: "$0".into(),
                window: "@0".into(),
                pane: "%0".into(),
                agent: Agent::Codex,
                kind: Kind::Approval,
                event: "PermissionRequest".into(),
                at: dgl_core::agent::now_ms(),
            },
        });
        s.dialog = Some(Dialog::Notifications);
        cx.notify();
    });
    redraw(cx);
    let button = cx.debug_bounds("notice-fixture@127.0.0.1:1:test").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.agents.inbox.recent[0].read));
    assert!(view.read_with(cx, |s, _| {
        s.snackbar
            .current
            .as_ref()
            .unwrap()
            .request
            .message
            .contains("종료")
    }));
    assert_eq!(view.read_with(cx, |s, _| s.tabs.len()), 1);
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
}
fn input(view: &Entity<Desktop>, cx: &mut VisualTestContext) -> Entity<TextInput> {
    view.read_with(cx, |s, _| match s.dialog.as_ref().unwrap() {
        Dialog::Host { fields, .. } => fields[0].clone(),
        Dialog::Prompt { input, .. } => input.clone(),
        _ => panic!("input dialog"),
    })
}
#[gpui::test]
fn modal_focus_cycle_buttons_restore_and_occlusion(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let previous = cx.update(|w, cx| {
        let focus = view.read(cx).focus.clone();
        w.focus(&focus);
        focus
    });
    view.update(cx, |s, cx| {
        s.edit(None, cx);
        cx.notify();
    });
    redraw(cx);
    let first = input(&view, cx);
    assert!(cx.update(|w, cx| first.focus_handle(cx).is_focused(w)));
    cx.simulate_input("alias");
    assert_eq!(first.read_with(cx, |i, _| i.content.to_string()), "alias");
    cx.simulate_keystrokes("tab");
    let second = view.read_with(cx, |s, _| {
        if let Some(Dialog::Host { fields, .. }) = &s.dialog {
            fields[1].clone()
        } else {
            panic!()
        }
    });
    assert!(cx.update(|w, cx| second.focus_handle(cx).is_focused(w)));
    cx.simulate_keystrokes("shift-tab");
    assert!(cx.update(|w, cx| first.focus_handle(cx).is_focused(w)));
    cx.simulate_keystrokes("shift-tab");
    assert!(!cx.update(|w, cx| first.focus_handle(cx).is_focused(w)));
    cx.simulate_keystrokes("tab");
    assert!(cx.update(|w, cx| first.focus_handle(cx).is_focused(w)));
    // The host-add control is still rendered behind the scrim, but cannot replace the dialog.
    let add = cx.debug_bounds("add").unwrap();
    cx.simulate_click(add.center(), Modifiers::default());
    assert_eq!(input(&view, cx).entity_id(), first.entity_id());
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
    assert!(cx.update(|w, _| previous.is_focused(w)));
    // Settings retains its initial close button even with an editable accent field.
    view.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(cx);
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
}

fn add_terminal(view: &Entity<Desktop>, cx: &mut VisualTestContext) -> Entity<Terminal> {
    let terminal = add_terminal_at_port(view, cx, 1);
    // Workspace layout fixtures use an offline host. Its known outage has already been shown.
    view.update(cx, |s, _| s.tabs.last_mut().unwrap().network_issue = true);
    terminal
}
fn add_terminal_at_port(
    view: &Entity<Desktop>,
    cx: &mut VisualTestContext,
    port: u16,
) -> Entity<Terminal> {
    view.update(cx, |s, cx| {
        let host = HostProfile {
            id: "fixture".into(),
            alias: "fixture".into(),
            hostname: "127.0.0.1".into(),
            port,
            username: "fixture".into(),
            auth: AuthKind::Password,
            credential_ref: "fixture".into(),
            favorite: false,
            last_connected: 0,
            last_session: None,
            last_pane: None,
        };
        let _enter = s.runtime.enter();
        let connection = Connection::start(host.clone(), Credential::default(), None);
        let terminal = cx.new(|cx| Terminal::new(connection.clone(), 14, 5000, cx));
        let id = s.workspace.add_tab();
        s.tabs.push(Tab {
            id,
            refresh: None,
            host,
            connection,
            terminal: terminal.clone(),
            last_sequence: 0,
            network_issue: false,
            session_check: Default::default(),
            session: None,
            session_name: None,
            session_title: None,
            pending_target: None,
            selecting: None,
            check_request: None,
            created_session: None,
            preset: None,
        });
        cx.notify();
        terminal
    })
}
#[gpui::test]
fn accent_presets_hex_modes_restore_and_modal_input_isolation(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    view.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(cx);
    let input = view.read_with(cx, |s, _| s.accent_input.clone());
    let click = |selector: &'static str, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::default());
        redraw(cx);
    };
    scroll_detail_to(&view, cx, "accent-preset-#E6BB24");
    click("accent-preset-#E6BB24", cx);
    assert_eq!(input.read_with(cx, |i, _| i.content.to_string()), "#E6BB24");
    for mode in ["accent-system", "accent-default", "accent-custom"] {
        click(mode, cx);
    }
    view.read_with(cx, |s, _| {
        assert_eq!(s.local.preferences.accent.mode, "custom");
        assert_eq!(
            s.local.preferences.accent.custom_color.as_deref(),
            Some("#E6BB24")
        );
    });
    cx.update(|w, cx| {
        w.focus(&input.focus_handle(cx));
        input.update(cx, |i, cx| i.set_content("#invalid", cx));
    });
    cx.simulate_keystrokes("enter");
    assert!(view.read_with(cx, |s, _| s.accent_error));
    assert_eq!(
        view.read_with(cx, |s, _| s.local.preferences.accent.custom_color.clone())
            .as_deref(),
        Some("#E6BB24")
    );
    cx.update(|_, cx| input.update(cx, |i, cx| i.set_content("#ab12cd", cx)));
    redraw(cx);
    // Typing and applying must retain the entity, caret focus, and modal.
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    view.read_with(cx, |s, _| {
        assert_eq!(input.entity_id(), s.accent_input.entity_id());
        assert_eq!(
            s.local.preferences.accent.custom_color.as_deref(),
            Some("#AB12CD")
        );
        assert_eq!(
            dgl_core::model::LocalState::read(&s.path)
                .unwrap()
                .preferences
                .accent,
            s.local.preferences.accent
        );
    });
    cx.simulate_keystrokes("tab shift-tab");
    assert!(cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    let (path, runtime) = view.read_with(cx, |s, _| (s.path.clone(), s.runtime.clone()));
    let stored = dgl_core::model::LocalState::read(&path);
    let restored = cx.update(|_, cx| cx.new(|cx| Desktop::new(runtime, path, stored, cx)));
    assert_eq!(
        restored.read_with(cx, |s, cx| s.accent_input.read(cx).content.to_string()),
        "#AB12CD"
    );
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
}
#[gpui::test]
fn prompt_ime_enter_and_background_terminal_input(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    redraw(cx);
    cx.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    cx.simulate_keystrokes("tab");
    assert_eq!(
        terminal.read_with(cx, |t, cx| t.captured_inputs(cx).clone()),
        vec![vec![b'\t']]
    );
    terminal.update(cx, |t, cx| t.clear_captured_inputs(cx));
    view.update(cx, |s, cx| {
        s.prompt("세션 만들기", PromptOp::Session, cx);
        cx.notify();
    });
    redraw(cx);
    let name = input(&view, cx);
    cx.update(|w, cx| {
        name.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "한", Some(1..1), w, cx)
        })
    });
    cx.simulate_keystrokes("enter");
    assert!(view.read_with(cx, |s, _| s.dialog.is_some()));
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    // Commit IME, then Enter submits through the same handler as the confirm button.
    cx.update(|w, cx| name.update(cx, |i, cx| i.replace_text_in_range(None, "한글", w, cx)));
    // IME selection offsets are relative to the composition, including after a multibyte prefix.
    cx.update(|w, cx| {
        name.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ab", Some(1..1), w, cx);
            assert_eq!(i.selected_text_range(false, w, cx).unwrap().range, 3..3);
            i.unmark_text(w, cx);
        })
    });
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
    assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    view.update(cx, |s, cx| {
        s.edit(None, cx);
        cx.notify();
    });
    redraw(cx);
    let bounds = cx.debug_bounds("terminal").unwrap();
    // Click the visible edge of the terminal behind the modal, then type and scroll.
    let point = point(bounds.right() - px(5.), bounds.top() + px(5.));
    cx.simulate_click(point, Modifiers::default());
    cx.simulate_input("secret");
    cx.simulate_event(ScrollWheelEvent {
        position: point,
        delta: ScrollDelta::Lines(gpui::point(0., 5.)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    assert_eq!(
        input(&view, cx).read_with(cx, |i, _| i.content.to_string()),
        "secret"
    );
    cx.simulate_keystrokes("escape");
    redraw(cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(
        terminal.read_with(cx, |t, cx| t.captured_inputs(cx).clone()),
        vec![vec![b'\t']]
    );
}

#[gpui::test]
fn group_split_drag_move_merge_and_terminal_identity(cx: &mut TestAppContext) {
    use super::workspace::Axis;
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    redraw(cx);
    let tab = view.read_with(cx, |s, _| s.workspace.selected().unwrap());
    let split = cx.debug_bounds("split-1-Horizontal").unwrap();
    cx.simulate_click(split.center(), Modifiers::default());
    redraw(cx);
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 2);
    let right = view.read_with(cx, |s, _| s.workspace.active);
    assert!(view.read_with(cx, |s, _| s.workspace.selected().is_none()));
    let divider = view.read_with(cx, |s, _| {
        let b = s.pointer.group_bounds[&1];
        gpui::point(b.right() + px(2.), b.center().y)
    });
    cx.simulate_mouse_down(divider, gpui::MouseButton::Left, Modifiers::default());
    let moved = gpui::point(divider.x + px(30.), divider.y);
    cx.simulate_mouse_move(moved, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(moved, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    view.read_with(cx, |s, _| {
        assert!(matches!(s.workspace.layout, super::workspace::Layout::Split { ratio, .. } if ratio > 0.5));
        assert_eq!(super::workspace::Layout::load(&s.path.with_file_name("workspace-layout.json")), s.workspace.layout);
    });
    view.update(cx, |s, cx| {
        let b = s.pointer.group_bounds[&right];
        assert!(s.workspace.split(
            right,
            Axis::Vertical,
            f32::from(b.size.width),
            f32::from(b.size.height)
        ));
        cx.notify();
    });
    redraw(cx);
    let bottom = view.read_with(cx, |s, _| s.workspace.active);
    // Use GPUI's actual drag/drop dispatch to move the tab into the empty group.
    let from = cx.debug_bounds("tab-1").unwrap().center();
    let to = view.read_with(cx, |s, _| s.pointer.group_bounds[&bottom].center());
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        gpui::point(from.x + px(20.), from.y),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |s, _| s.workspace.groups[&bottom].selected),
        Some(tab)
    );
    assert_eq!(
        view.read_with(cx, |s, _| s.active_tab().unwrap().terminal.entity_id()),
        terminal.entity_id()
    );
    // Closing one tab leaves its group in place; merging explicitly removes it.
    view.update(cx, |s, cx| {
        s.close_tab(tab);
        assert!(s.workspace.groups[&bottom].tabs.is_empty());
        assert!(s.workspace.merge(bottom));
        cx.notify();
    });
    redraw(cx);
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 2);
}

#[gpui::test]
fn pane_toolbars_stay_above_each_terminal_and_disable_unavailable_actions(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let first = add_terminal(&view, cx);
    view.update(cx, |s, cx| {
        assert!(
            s.workspace
                .split(1, super::workspace::Axis::Horizontal, 1200., 800.)
        );
        cx.notify();
    });
    let second = add_terminal(&view, cx);
    cx.simulate_resize(gpui::size(px(850.), px(600.)));
    redraw(cx);
    let toolbar1 = cx.debug_bounds("tmux-toolbar-1").unwrap();
    let toolbar2 = cx.debug_bounds("tmux-toolbar-2").unwrap();
    let header1 = cx.debug_bounds("group-header-1").unwrap();
    let header2 = cx.debug_bounds("group-header-2").unwrap();
    assert!(toolbar1.top() >= header1.bottom());
    assert!(toolbar2.top() >= header2.bottom());
    assert!(toolbar1.right() <= header1.right());
    assert!(toolbar2.right() <= header2.right());
    assert!(cx.debug_bounds("terminal").unwrap().top() >= toolbar2.bottom());
    for (toolbar, category) in [
        (toolbar1, "tmux-category-1-split"),
        (toolbar1, "tmux-category-1-focus"),
        (toolbar1, "tmux-category-1-resize"),
        (toolbar1, "tmux-category-1-close"),
        (toolbar2, "tmux-category-2-split"),
        (toolbar2, "tmux-category-2-focus"),
        (toolbar2, "tmux-category-2-resize"),
        (toolbar2, "tmux-category-2-close"),
    ] {
        let bounds = cx.debug_bounds(category).unwrap();
        assert!(toolbar.contains(&bounds.center()));
        assert!(bounds.left() >= toolbar.left() && bounds.right() <= toolbar.right());
    }
    assert!(cx.debug_bounds("tmux 패널 분할 ↔").is_none());
    for button in [
        "tmux-1-split-0",
        "tmux-1-focus-0",
        "tmux-1-resize-0",
        "tmux-1-close-0",
        "tmux-2-split-1",
        "tmux-2-focus-3",
        "tmux-2-resize-3",
        "tmux-2-close-0",
    ] {
        let bounds = cx.debug_bounds(button).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::default());
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.dialog.is_none() && s.snackbar.is_none()));
    }
    assert_eq!(view.read_with(cx, |s, _| s.tabs.len()), 2);
    assert!(first.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    assert!(second.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn shortcut_buttons_are_spaced_and_send_modified_keys_to_selected_terminal(
    cx: &mut TestAppContext,
) {
    let (view, cx) = setup(cx);
    let first = add_terminal(&view, cx);
    let second = add_terminal(&view, cx);
    redraw(cx);
    let mut expected = Vec::new();
    for theme in ["light", "dark"] {
        view.update(cx, |s, cx| {
            s.local.preferences.theme = theme.into();
            cx.notify();
        });
        redraw(cx);
        let mut previous_right = None;
        for (selector, bytes) in [
            ("key-Esc", b"\x1b".as_slice()),
            ("key-Tab", b"\t".as_slice()),
            ("key-Enter", b"\r".as_slice()),
            ("key-Shift+Tab", b"\x1b[Z".as_slice()),
            ("key-Shift+←", b"\x1b[1;2D".as_slice()),
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert_eq!(bounds.size.height, px(30.));
            if let Some(right) = previous_right {
                assert!(bounds.left() > right);
            }
            previous_right = Some(bounds.right());
            cx.simulate_click(bounds.center(), Modifiers::default());
            redraw(cx);
            expected.push(bytes.to_vec());
            assert_eq!(
                second.read_with(cx, |t, cx| t.captured_inputs(cx).clone()),
                expected
            );
            assert!(first.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
            assert!(cx.update(|w, cx| second.focus_handle(cx).is_focused(w)));
        }
    }
    // On-screen modifiers encode the same events as the physical keyboard.
    cx.simulate_keystrokes("shift-tab shift-left");
    expected.extend([b"\x1b[Z".to_vec(), b"\x1b[1;2D".to_vec()]);
    assert_eq!(
        second.read_with(cx, |t, cx| t.captured_inputs(cx).clone()),
        expected
    );
    assert!(first.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    // Capture-only transports must stop changing phase during the toggle checks:
    // a real reconnect is supposed to clear the pending modifiers.
    let (runtime, connections) = view.read_with(cx, |s, _| {
        (
            s.runtime.clone(),
            s.tabs
                .iter()
                .map(|tab| tab.connection.clone())
                .collect::<Vec<_>>(),
        )
    });
    for connection in &connections {
        connection.close();
    }
    for connection in connections {
        runtime.block_on(connection.join());
    }
    redraw(cx);
    cx.update(|w, _| w.activate_window());
    redraw(cx);
    for key in ["key-Ctrl", "key-Alt"] {
        let point = cx.debug_bounds(key).unwrap().center();
        cx.simulate_click(point, Modifiers::default());
        redraw(cx);
    }
    cx.simulate_resize(gpui::size(px(900.), px(700.)));
    redraw(cx);
    assert!(second.read_with(cx, |t, cx| t.modifiers(cx).control && t.modifiers(cx).alt));
    cx.simulate_input("c");
    expected.push(b"\x1b\x03".to_vec());
    cx.simulate_input("c");
    expected.push(b"c".to_vec());
    assert_eq!(
        second.read_with(cx, |t, cx| t.captured_inputs(cx)),
        expected
    );
    assert_eq!(
        second.read_with(cx, |t, cx| t.modifiers(cx)),
        dgl_core::input::Modifiers::default()
    );
    let point = cx.debug_bounds("key-Ctrl").unwrap().center();
    cx.simulate_click(point, Modifiers::default());
    redraw(cx);
    view.update(cx, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(cx);
    assert_eq!(
        second.read_with(cx, |t, cx| t.modifiers(cx)),
        dgl_core::input::Modifiers::default()
    );
}

#[gpui::test]
fn shortcut_settings_change_the_bar_and_survive_reload(cx: &mut TestAppContext) {
    use dgl_core::{
        input::{TerminalKey, TerminalShortcut},
        model::LocalState,
    };
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    let (runtime, connection) = view.read_with(cx, |s, _| {
        (
            s.runtime.clone(),
            s.active_tab().unwrap().connection.clone(),
        )
    });
    connection.close();
    runtime.block_on(connection.join());
    redraw(cx);
    let launcher = cx.debug_bounds("cli-launcher").unwrap();
    cx.simulate_click(launcher.center(), Modifiers::default());
    redraw(cx);
    let settings = cx.debug_bounds("launcher-shortcut-settings").unwrap();
    let menu = cx.debug_bounds("cli-launcher-menu").unwrap();
    assert_eq!(settings.size.width, menu.size.width - px(2.));
    cx.simulate_click(settings.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| {
        s.launcher.opened.is_none()
            && matches!(s.dialog, Some(Dialog::Settings))
            && s.settings.category == SettingsCategory::Shortcuts
    }));
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    for selector in [
        "shortcut-setting-Ctrl",
        "shortcut-setting-Shift",
        "shortcut-setting-Alt",
        "shortcut-setting-Esc",
        "shortcut-setting-Tab",
        "shortcut-setting-Enter",
        "shortcut-setting-Shift+Tab",
        "shortcut-setting-Shift+←",
    ] {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::default());
        redraw(cx);
    }
    view.read_with(cx, |s, _| {
        let saved = LocalState::read(&s.path).unwrap();
        assert_eq!(
            saved.preferences.terminal_shortcuts,
            s.local.preferences.terminal_shortcuts
        );
        assert!(
            !saved
                .preferences
                .terminal_shortcuts
                .contains(&TerminalShortcut::Key(TerminalKey::Enter))
        );
    });
    // The close button leaves settings in one step.
    let close = cx.debug_bounds("cancel-dialog").unwrap();
    cx.simulate_click(close.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
    assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    // Removed keys no longer occupy the front of the bar.
    let bar = cx.debug_bounds("shortcut-bar").unwrap();
    let first = cx.debug_bounds("key-Ctrl+C").unwrap();
    assert_eq!(first.left(), bar.left());
    cx.simulate_click(first.center(), Modifiers::default());
    assert_eq!(
        terminal.read_with(cx, |t, cx| t.captured_inputs(cx).clone()),
        vec![b"\x03".to_vec()]
    );
    view.update(cx, |s, cx| {
        s.open_settings(SettingsCategory::Shortcuts);
        cx.notify();
    });
    redraw(cx);
    scroll_detail_to(&view, cx, "reset-shortcuts");
    click_id(cx, "reset-shortcuts");
    view.read_with(cx, |s, _| {
        assert_eq!(
            LocalState::read(&s.path)
                .unwrap()
                .preferences
                .terminal_shortcuts,
            TerminalShortcut::defaults()
        );
    });
    assert_eq!(
        terminal.read_with(cx, |t, cx| t.captured_inputs(cx).len()),
        1
    );
}

fn begin_tab_drag(cx: &mut VisualTestContext) {
    let from = cx.debug_bounds("tab-1").unwrap().center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(from.x + px(20.), from.y),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    redraw(cx);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
}

#[gpui::test]
fn tab_drag_splits_at_each_edge_and_preview_matches_result(cx: &mut TestAppContext) {
    use super::workspace::{DockEdge, Layout};
    for edge in [
        DockEdge::Left,
        DockEdge::Right,
        DockEdge::Top,
        DockEdge::Bottom,
    ] {
        let (view, cx) = setup(cx);
        let terminal = add_terminal(&view, cx);
        add_terminal(&view, cx);
        redraw(cx);
        let before = view.read_with(cx, |s, _| s.pointer.group_bounds[&1]);
        let to = match edge {
            DockEdge::Left => point(before.left() + px(8.), before.center().y),
            DockEdge::Right => point(before.right() - px(8.), before.center().y),
            DockEdge::Top => point(
                before.center().x,
                cx.debug_bounds("group-header-1").unwrap().bottom() + px(8.),
            ),
            DockEdge::Bottom => point(before.center().x, before.bottom() - px(8.)),
        };
        begin_tab_drag(cx);
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        let preview = cx.debug_bounds("tab-drop-preview-1").unwrap();
        assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 1);
        assert!(preview.size.width > px(0.) && preview.size.height > px(0.));
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        view.read_with(cx, |s, _| {
            assert_eq!(s.workspace.groups.len(), 2);
            let active = s.workspace.active;
            assert_eq!(s.workspace.groups[&active].tabs, vec![1]);
            assert_eq!(s.workspace.groups[&1].tabs, vec![2]);
            assert_eq!(
                s.active_tab().unwrap().terminal.entity_id(),
                terminal.entity_id()
            );
            assert_eq!(
                Layout::load(&s.path.with_file_name("workspace-layout.json")),
                s.workspace.layout
            );
            let actual = s.pointer.group_bounds[&active];
            assert!((f32::from(actual.origin.x - preview.origin.x)).abs() <= 3.);
            assert!((f32::from(actual.origin.y - preview.origin.y)).abs() <= 3.);
            assert!((f32::from(actual.size.width - preview.size.width)).abs() <= 3.);
            assert!((f32::from(actual.size.height - preview.size.height)).abs() <= 3.);
            assert!(s.pointer.dragging_tab.is_none());
        });
        assert!(!cx.update(|_, cx| cx.has_active_drag()));
        assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    }
}

#[gpui::test]
fn tab_drag_moves_into_occupied_group_and_reorders_in_header(cx: &mut TestAppContext) {
    use super::workspace::Axis;
    let (view, cx) = setup(cx);
    let first = add_terminal(&view, cx);
    add_terminal(&view, cx);
    redraw(cx);
    view.update(cx, |s, cx| {
        assert!(s.workspace.split(1, Axis::Horizontal, 1200., 800.));
        cx.notify();
    });
    let right = view.read_with(cx, |s, _| s.workspace.active);
    add_terminal(&view, cx);
    redraw(cx);
    let to = view.read_with(cx, |s, _| s.pointer.group_bounds[&right].center());
    begin_tab_drag(cx);
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    let preview = cx.debug_bounds("tab-drop-preview-2").unwrap();
    assert!(preview.contains(&to));
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |s, _| s.workspace.groups[&right].tabs.clone()),
        vec![3, 1]
    );
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 2);
    let before = cx.debug_bounds("tab-3").unwrap().center();
    begin_tab_drag(cx);
    cx.simulate_mouse_move(before, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(before, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |s, _| s.workspace.groups[&right].tabs.clone()),
        vec![1, 3]
    );
    assert_eq!(
        view.read_with(cx, |s, _| s.active_tab().unwrap().terminal.entity_id()),
        first.entity_id()
    );
    assert!(first.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn tab_drag_cancel_outside_and_small_groups_do_not_split(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    add_terminal(&view, cx);
    redraw(cx);
    let bounds = view.read_with(cx, |s, _| s.pointer.group_bounds[&1]);
    let edge = point(bounds.right() - px(8.), bounds.center().y);
    begin_tab_drag(cx);
    cx.simulate_mouse_move(edge, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("tab-drop-preview-1").is_some());
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(edge, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert!(!cx.update(|_, cx| cx.has_active_drag()));
    assert!(view.read_with(cx, |s, _| s.pointer.dragging_tab.is_none()));
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 1);
    let outside = point(px(20.), px(150.));
    begin_tab_drag(cx);
    cx.simulate_mouse_move(outside, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(outside, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |s, _| s.workspace.groups[&1].tabs.clone()),
        vec![1, 2]
    );
    cx.simulate_resize(gpui::size(px(640.), px(360.)));
    redraw(cx);
    let bounds = view.read_with(cx, |s, _| s.pointer.group_bounds[&1]);
    let edge = point(bounds.right() - px(8.), bounds.center().y);
    begin_tab_drag(cx);
    cx.simulate_mouse_move(edge, gpui::MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(edge, gpui::MouseButton::Left, Modifiers::default());
    redraw(cx);
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 1);
    assert_eq!(
        view.read_with(cx, |s, _| s.workspace.groups[&1].tabs.clone()),
        vec![1, 2]
    );
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn split_emoji_buttons_stay_at_right_of_overflowing_tab_bar(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    for _ in 0..8 {
        add_terminal(&view, cx);
    }
    view.update(cx, |s, _| {
        s.tabs[0].host.alias = "긴 호스트 이름".repeat(8);
        s.tabs[0].session = Some("$long-title".into());
        s.tabs[0].set_session_parts(("긴 세션 이름".repeat(4), "한".repeat(20) + " 제목 뒷부분"));
    });
    cx.simulate_resize(gpui::size(px(640.), px(480.)));
    redraw(cx);
    let header = cx.debug_bounds("group-header-1").unwrap();
    let title = cx.debug_bounds("tab-title-1").unwrap();
    let badge = cx.debug_bounds("tab-host-1").unwrap();
    // One line: the name, then the host and the session title in small type.
    let heading = cx.debug_bounds("tab-session-1").unwrap();
    assert!(title.right() <= badge.left() && badge.right() <= heading.left());
    assert!(title.size.width <= px(180.) && badge.size.width <= px(96.));
    for part in [title, badge, heading] {
        assert!(part.top() >= header.top() && part.bottom() <= header.bottom());
    }
    let tab = cx.debug_bounds("tab-1").unwrap();
    assert!(tab.size.width <= px(300.));
    assert!(heading.size.height < title.size.height);
    view.read_with(cx, |s, _| {
        assert_eq!(s.tabs[0].name(), "긴 세션 이름".repeat(4));
        assert_eq!(
            s.tabs[0].session_heading().as_deref(),
            Some(("한".repeat(20) + " 제목 뒷부분").as_str())
        );
        assert!(s.tabs[0].label().ends_with("제목 뒷부분"));
    });
    // Without a session title only the name and the host stay.
    view.update(cx, |s, cx| {
        s.tabs[0].set_session_parts(("이름만".into(), String::new()));
        cx.notify();
    });
    redraw(cx);
    // gpui keeps stale debug bounds across frames, so check the condition the row renders from.
    view.read_with(cx, |s, _| {
        assert_eq!(s.tabs[0].name(), "이름만");
        assert_eq!(s.tabs[0].session_heading(), None);
        assert_eq!(s.tabs[0].title(), "이름만");
    });
    let tools = cx.debug_bounds("group-tools-1").unwrap();
    let horizontal = cx.debug_bounds("split-1-Horizontal").unwrap();
    let vertical = cx.debug_bounds("split-1-Vertical").unwrap();
    assert!((f32::from(header.right() - tools.right())).abs() <= 1.);
    assert!(header.contains(&horizontal.center()));
    assert!(header.contains(&vertical.center()));
    assert!(vertical.left() >= horizontal.right());
    assert!(tools.size.width < px(100.));
    // The narrow group cannot be split horizontally even though the button is visible.
    cx.simulate_click(horizontal.center(), Modifiers::default());
    redraw(cx);
    assert_eq!(view.read_with(cx, |s, _| s.workspace.groups.len()), 1);
}

#[test]
fn tab_scrollbar_thumb_tracks_the_overflow_and_offset() {
    use super::workspace_ui::scroll_thumb;
    assert_eq!(scroll_thumb(400., 0., 0.), None);
    assert_eq!(scroll_thumb(0., 100., 0.), None);
    assert_eq!(scroll_thumb(400., 400., 0.), Some((0., 200.)));
    assert_eq!(scroll_thumb(400., 400., -200.), Some((100., 200.)));
    assert_eq!(scroll_thumb(400., 400., -400.), Some((200., 200.)));
    // Out-of-range offsets stay inside the track, and long strips keep a visible thumb.
    assert_eq!(scroll_thumb(400., 400., 50.), Some((0., 200.)));
    assert_eq!(scroll_thumb(400., 400., -900.), Some((200., 200.)));
    assert_eq!(scroll_thumb(400., 100_000., -100_000.), Some((376., 24.)));
}

#[gpui::test]
fn overflowing_tab_bar_shows_a_display_only_scrollbar(cx: &mut TestAppContext) {
    use super::workspace_ui::scroll_thumb;
    let (view, cx) = setup(cx);
    add_terminal(&view, cx);
    cx.simulate_resize(gpui::size(px(640.), px(480.)));
    redraw(cx);
    let thumb = |view: &Entity<Desktop>, cx: &mut VisualTestContext| {
        let scroll = view.read_with(cx, |s, _| s.pointer.tab_scroll[&1].clone());
        scroll_thumb(
            f32::from(scroll.bounds().size.width),
            f32::from(scroll.max_offset().width),
            f32::from(scroll.offset().x),
        )
    };
    assert_eq!(thumb(&view, cx), None);
    for _ in 0..8 {
        add_terminal(&view, cx);
    }
    redraw(cx);
    let header = cx.debug_bounds("group-header-1").unwrap();
    let track = cx.debug_bounds("tab-scrollbar-1").unwrap();
    let tab = cx.debug_bounds("tab-item-1").unwrap();
    assert!((f32::from(header.bottom() - track.bottom())).abs() <= 1.);
    assert_eq!(track.size.height, px(2.));
    // The tab keeps its full height above the track instead of overflowing the bar.
    assert!(tab.top() >= header.top() - px(1.) && tab.bottom() <= track.top());
    let (left, width) = thumb(&view, cx).unwrap();
    assert_eq!(left, 0.);
    assert!(width < f32::from(track.size.width));
    cx.simulate_event(ScrollWheelEvent {
        position: tab.center(),
        delta: ScrollDelta::Pixels(point(px(-200.), px(0.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    redraw(cx);
    assert!(thumb(&view, cx).unwrap().0 > 0.);
    // Pressing the track neither selects a tab nor moves the strip.
    let before = view.read_with(cx, |s, _| {
        (
            s.workspace.groups[&1].selected,
            s.pointer.tab_scroll[&1].offset(),
        )
    });
    cx.simulate_click(
        point(track.left() + px(4.), track.center().y),
        Modifiers::default(),
    );
    redraw(cx);
    let after = view.read_with(cx, |s, _| {
        (
            s.workspace.groups[&1].selected,
            s.pointer.tab_scroll[&1].offset(),
        )
    });
    assert_eq!(before, after);
}

#[gpui::test]
fn session_panel_selection_scrolls_its_tab_into_view(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    for _ in 0..9 {
        add_terminal(&view, cx);
    }
    cx.simulate_resize(gpui::size(px(640.), px(480.)));
    redraw(cx);
    let first = view.read_with(cx, |s, _| s.workspace.groups[&1].tabs[0]);
    let last = view.read_with(cx, |s, _| *s.workspace.groups[&1].tabs.last().unwrap());
    // Start from the left end with the first tab selected, so the last one is off-screen.
    view.update(cx, |s, cx| {
        s.activate_tab(first);
        s.pointer.tab_scroll[&1].set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    redraw(cx);
    let strip = |view: &Entity<Desktop>, cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| {
            let scroll = s.pointer.tab_scroll[&1].clone();
            let index = s.workspace.groups[&1].tabs.len() - 1;
            (
                scroll.bounds(),
                scroll.bounds_for_item(index).unwrap(),
                scroll.offset().x,
            )
        })
    };
    let (viewport, item, offset) = strip(&view, cx);
    assert!(item.right() + offset > viewport.right());
    // A session panel selection reveals the tab; plain activation does not move the strip.
    view.update(cx, |s, cx| {
        s.activate_tab(last);
        s.reveal_selected_tab();
        cx.notify();
    });
    redraw(cx);
    let (viewport, item, offset) = strip(&view, cx);
    assert!(offset < px(0.));
    assert!(item.left() + offset >= viewport.left() - px(1.));
    assert!(item.right() + offset <= viewport.right() + px(1.));
}

#[gpui::test]
fn launcher_layout_disabled_actions_dismissal_and_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    add_terminal(&view, cx);
    // This disconnected layout fixture must have a stable launch context even
    // when a retry deadline would otherwise expire between simulated clicks.
    let stop_fixture = |cx: &mut VisualTestContext| {
        let (runtime, connection) = view.read_with(cx, |s, _| {
            (
                s.runtime.clone(),
                s.active_tab().unwrap().connection.clone(),
            )
        });
        connection.close();
        runtime.block_on(connection.join());
        redraw(cx);
    };
    stop_fixture(cx);
    cx.simulate_resize(gpui::size(px(640.), px(480.)));
    redraw(cx);
    for theme in ["light", "dark"] {
        let terminal = view.read_with(cx, |s, _| s.active_tab().unwrap().terminal.clone());
        view.update(cx, |s, cx| {
            s.local.preferences.theme = theme.into();
            cx.notify();
        });
        redraw(cx);
        let trigger = cx.debug_bounds("cli-launcher").unwrap();
        assert!(trigger.right() <= px(640.));
        assert!(trigger.size.width >= px(40.));
        cx.simulate_click(trigger.center(), Modifiers::default());
        redraw(cx);
        let menu = cx.debug_bounds("cli-launcher-menu").unwrap();
        assert!(menu.bottom() <= trigger.top());
        for badge in [
            "launch-Claude Code-test",
            "launch-Codex-test",
            "launch-AGY-test",
            "launch-Grok Build-test",
        ] {
            assert!(cx.debug_bounds(badge).is_none());
        }
        let longest = cx.debug_bounds("launch-Claude Code-bypass").unwrap();
        let shortest = cx.debug_bounds("launch-AGY-bypass").unwrap();
        assert!(shortest.left() < longest.left());
        let option = cx.debug_bounds("launch-Claude Code-option-0").unwrap();
        assert_eq!(option.left(), longest.right());
        assert_eq!(option.top(), longest.top());
        assert!(menu.contains(&option.center()));
        let worktree = cx.debug_bounds("launch-Claude Code-option-1").unwrap();
        assert_eq!(worktree.left(), option.right());
        assert!(menu.contains(&worktree.center()));
        cx.simulate_click(worktree.center(), Modifiers::default());
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.launcher.opened.is_some()));
        assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
        assert!(view.read_with(cx, |s, _| {
            let saved = dgl_core::model::LocalState::read(&s.path).unwrap();
            let options = &saved.preferences.agent_launch[&dgl_core::agent::Agent::Claude].options;
            !options[0].checked
                && options[1].value == "--worktree"
                && options[1].checked == (theme == "light")
        }));
        assert!((menu.right() - worktree.right()).abs() <= px(2.));
        for (normal, bypass) in [
            ("launch-Claude Code-normal", "launch-Claude Code-bypass"),
            ("launch-Codex-normal", "launch-Codex-bypass"),
            ("launch-AGY-normal", "launch-AGY-bypass"),
            ("launch-Grok Build-normal", "launch-Grok Build-bypass"),
        ] {
            let normal = cx.debug_bounds(normal).unwrap();
            let bypass = cx.debug_bounds(bypass).unwrap();
            assert!(bypass.size.width >= px(48.));
            assert_eq!(normal.right(), bypass.left());
            assert_eq!(normal.top(), bypass.top());
            assert!(normal.size.width >= px(44.) && normal.size.height >= px(44.));
            assert!(menu.contains(&normal.center()) && menu.contains(&bypass.center()));
            cx.simulate_click(normal.center(), Modifiers::default());
            cx.simulate_click(bypass.center(), Modifiers::default());
            assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
            assert!(view.read_with(cx, |s, _| s.launcher.opened.is_some()));
        }
        view.read_with(cx, |s, _| {
            let saved = dgl_core::model::LocalState::read(&s.path).unwrap();
            for agent in dgl_core::launcher::LAUNCH_AGENTS {
                assert_eq!(
                    saved.preferences.agent_launch[&agent].bypass_checked,
                    theme == "light"
                );
            }
        });
        cx.simulate_keystrokes("escape");
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.launcher.opened.is_none()));
        assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
        assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
        cx.simulate_click(trigger.center(), Modifiers::default());
        redraw(cx);
        cx.simulate_click(point(px(300.), px(100.)), Modifiers::default());
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.launcher.opened.is_none()));
        cx.simulate_click(trigger.center(), Modifiers::default());
        redraw(cx);
        // Changing active tabs invalidates the open menu without sending anything.
        add_terminal(&view, cx);
        stop_fixture(cx);
        redraw(cx);
        assert!(view.read_with(cx, |s, _| s.launcher.opened.is_none()));
    }
}

#[gpui::test]
fn launcher_settings_edit_options_bypass_and_delete_the_default(cx: &mut TestAppContext) {
    use dgl_core::{agent::Agent, launcher::OptionKind, model::LocalState};
    let (view, cx) = setup(cx);
    view.update(cx, |s, cx| {
        s.open_settings(SettingsCategory::Launch);
        cx.notify();
    });
    redraw(cx);
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        let center = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(center, Modifiers::default());
        redraw(cx);
    };
    click(cx, "launch-bypass-edit-Claude");
    cx.simulate_keystrokes(&format!("{}-a", crate::platform::EDIT_MODIFIER));
    cx.simulate_input("--custom");
    click(cx, "save-launch-editor");
    click(cx, "launch-option-add-Claude");
    cx.simulate_input("Model");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("Select the model");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("--model 'two words'");
    click(cx, "save-launch-editor");
    view.read_with(cx, |s, _| {
        let config = &LocalState::read(&s.path).unwrap().preferences.agent_launch[&Agent::Claude];
        assert_eq!(config.bypass, "--custom");
        assert_eq!(config.options[1].value, "--worktree");
        assert_eq!(config.options[2].value, "--model 'two words'");
        assert_eq!(config.options[2].description, "Select the model");
        assert_eq!(config.options[2].kind, OptionKind::Argument);
    });
    click(cx, "launch-option-edit-Claude-2");
    cx.simulate_keystrokes(&format!("{}-a", crate::platform::EDIT_MODIFIER));
    cx.simulate_input("Changed");
    click(cx, "save-launch-editor");
    click(cx, "launch-option-delete-Claude-1");
    view.read_with(cx, |s, _| {
        let config = &LocalState::read(&s.path).unwrap().preferences.agent_launch[&Agent::Claude];
        assert_eq!(config.options.len(), 2);
        assert_eq!(config.options[0].name, "Code Mode");
        assert_eq!(config.options[1].name, "Changed");
    });
}

#[gpui::test]
fn launcher_scrolls_only_options_and_keeps_labels_above_checks(cx: &mut TestAppContext) {
    use dgl_core::agent::Agent;
    let (view, cx) = setup(cx);
    cx.simulate_resize(gpui::size(px(420.), px(520.)));
    view.update(cx, |s, cx| {
        s.update_agent_launch(Agent::Claude, |config| {
            let options = &mut config.options;
            let mut long = options[0].clone();
            long.name = "A long option name with more text than the visible label".into();
            options.resize(13, long);
        });
        cx.notify();
    });
    redraw(cx);
    let center = cx.debug_bounds("cli-launcher").unwrap().center();
    cx.simulate_click(center, Modifiers::default());
    redraw(cx);
    let normal = cx.debug_bounds("launch-Claude Code-normal").unwrap();
    let bypass = cx.debug_bounds("launch-Claude Code-bypass").unwrap();
    let strip = cx.debug_bounds("launch-options-Claude Code").unwrap();
    let label = cx
        .debug_bounds("launch-Claude Code-option-2-label")
        .unwrap();
    let check = cx
        .debug_bounds("launch-Claude Code-option-2-check")
        .unwrap();
    assert!(normal.left() >= px(0.) && strip.right() <= px(420.));
    assert_eq!(normal.right(), bypass.left());
    assert_eq!(bypass.right(), strip.left());
    let bypass_label = cx.debug_bounds("launch-Claude Code-bypass-label").unwrap();
    let bypass_check = cx.debug_bounds("launch-Claude Code-bypass-check").unwrap();
    assert!(bypass_label.bottom() <= bypass_check.top());
    assert!((bypass_label.center().x - bypass_check.center().x).abs() <= px(1.));
    assert!(label.size.width <= px(88.) && label.bottom() <= check.top());
    assert!((label.center().x - check.center().x).abs() <= px(1.));
    let last = cx.debug_bounds("launch-Claude Code-option-12").unwrap();
    assert!(last.right() > strip.right());
    cx.simulate_event(ScrollWheelEvent {
        position: strip.center(),
        delta: ScrollDelta::Pixels(point(px(-1500.), px(0.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    redraw(cx);
    assert_eq!(
        normal,
        cx.debug_bounds("launch-Claude Code-normal").unwrap()
    );
    assert_eq!(
        bypass,
        cx.debug_bounds("launch-Claude Code-bypass").unwrap()
    );
    let last = cx.debug_bounds("launch-Claude Code-option-12").unwrap();
    assert!(strip.contains(&last.center()));
    cx.simulate_click(last.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.launcher.opened.is_some()
        && s.agent_launch(Agent::Claude).options[12].checked));
}

#[gpui::test]
fn input_tools_stay_under_terminals_with_fixed_ends_in_narrow_and_split_windows(
    cx: &mut TestAppContext,
) {
    let (view, cx) = setup(cx);
    add_terminal(&view, cx);
    view.update(cx, |s, cx| {
        s.local.preferences.terminal_shortcuts = dgl_core::input::TerminalShortcut::all();
        cx.notify();
    });
    for width in [640., 1200.] {
        cx.simulate_resize(gpui::size(px(width), px(800.)));
        for theme in ["light", "dark"] {
            view.update(cx, |s, cx| {
                s.local.preferences.theme = theme.into();
                cx.notify();
            });
            redraw(cx);
            let sidebar = cx.debug_bounds("session-sidebar").unwrap();
            let tools = cx.debug_bounds("terminal-input-tools").unwrap();
            let compose = cx.debug_bounds("open-composer").unwrap();
            let shortcuts = cx.debug_bounds("shortcut-bar").unwrap();
            let cli = cx.debug_bounds("cli-launcher").unwrap();
            assert!(tools.left() >= sidebar.right());
            assert!(tools.bottom() <= sidebar.bottom());
            assert!(compose.right() <= shortcuts.left());
            assert!(shortcuts.right() <= cli.left());
            assert!(cli.right() <= px(width));
            cx.simulate_event(ScrollWheelEvent {
                position: shortcuts.center(),
                delta: ScrollDelta::Pixels(point(px(10000.), px(0.))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
            });
            redraw(cx);
            let key_before = cx.debug_bounds("key-Ctrl+A").unwrap();
            cx.simulate_event(ScrollWheelEvent {
                position: shortcuts.center(),
                delta: ScrollDelta::Pixels(point(px(-400.), px(0.))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
            });
            redraw(cx);
            assert_eq!(compose, cx.debug_bounds("open-composer").unwrap());
            assert_eq!(cli, cx.debug_bounds("cli-launcher").unwrap());
            let key_after = cx.debug_bounds("key-Ctrl+A").unwrap();
            assert!(key_after.left() < key_before.left());
        }
    }
    view.update(cx, |s, cx| {
        assert!(
            s.workspace
                .split(1, super::workspace::Axis::Horizontal, 1200., 800.)
        );
        cx.notify();
    });
    add_terminal(&view, cx);
    redraw(cx);
    let compose = cx.debug_bounds("open-composer").unwrap();
    cx.simulate_click(compose.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| matches!(s.dialog, Some(Dialog::Compose(2)))));
    cx.simulate_keystrokes("escape");
    view.update(cx, |s, cx| {
        s.workspace.active = 1;
        cx.notify();
    });
    redraw(cx);
    cx.simulate_click(compose.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| matches!(s.dialog, Some(Dialog::Compose(1)))));
}

#[gpui::test]
fn composer_restores_focus_draft_selection_and_blocks_terminal(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let terminal = add_terminal(&view, cx);
    redraw(cx);
    cx.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    view.update(cx, |s, cx| {
        s.open_composer(cx);
        cx.notify();
    });
    redraw(cx);
    let input = view.read_with(cx, |s, _| s.composers[&1].input.clone());
    assert!(cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    cx.simulate_input("첫 줄 😀");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("둘째 줄");
    assert_eq!(
        input.read_with(cx, |i, _| i.content.to_string()),
        "첫 줄 😀\n둘째 줄"
    );
    redraw(cx);
    let title = cx.debug_bounds("composer-session").unwrap();
    let count = cx.debug_bounds("composer-count").unwrap();
    assert!(title.bottom() <= count.top());
    assert!(count.bottom() <= cx.debug_bounds("send-composer-enter").unwrap().top());
    cx.simulate_keystrokes("shift-left shift-left");
    let selection =
        cx.update(|w, cx| input.update(cx, |i, cx| i.selected_text_range(false, w, cx).unwrap()));
    cx.simulate_keystrokes("tab shift-tab");
    redraw(cx);
    assert!(cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    view.update(cx, |s, cx| {
        s.open_composer(cx);
        cx.notify();
    });
    redraw(cx);
    assert_eq!(
        input.entity_id(),
        view.read_with(cx, |s, _| s.composers[&1].input.entity_id())
    );
    let restored =
        cx.update(|w, cx| input.update(cx, |i, cx| i.selected_text_range(false, w, cx).unwrap()));
    assert_eq!(selection.range, restored.range);
    cx.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ㅎ", Some(1..1), w, cx);
        })
    });
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(!input.read_with(cx, |i, _| i.is_composing()));
    view.update(cx, |s, cx| {
        s.open_composer(cx);
        cx.notify();
    });
    redraw(cx);
    let cancel = cx.debug_bounds("cancel-dialog").unwrap();
    // Even a directly focused background terminal cannot forward keys or an IME commit.
    cx.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-c enter");
    cx.simulate_input("blocked");
    assert!(terminal.read_with(cx, |t, cx| t.captured_inputs(cx).is_empty()));
    cx.simulate_click(cancel.center(), Modifiers::default());
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none()));
    view.update(cx, |s, cx| {
        s.close_tab(1);
        cx.notify();
    });
    assert!(view.read_with(cx, |s, _| s.composers.is_empty()));
}

#[gpui::test]
fn composer_history_actions_layout_preview_insertion_and_confirmation(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.open_composer(cx);
        cx.notify();
    });
    ui.simulate_resize(gpui::size(px(850.), px(720.)));
    redraw(ui);
    let input = view.read_with(ui, |s, _| s.composers[&1].input.clone());
    let save = ui.debug_bounds("composer-save").unwrap();
    let history = ui.debug_bounds("composer-history").unwrap();
    let hide = ui.debug_bounds("cancel-dialog").unwrap();
    let send = ui.debug_bounds("send-composer").unwrap();
    let send_enter = ui.debug_bounds("send-composer-enter").unwrap();
    assert!(send.right() < send_enter.left());
    assert_eq!(send.top(), send_enter.top());
    assert!(
        save.right() < history.left()
            && history.right() < hide.left()
            && hide.right() < send.left()
    );
    assert_eq!(save.top(), send.top());
    ui.simulate_resize(gpui::size(px(400.), px(680.)));
    redraw(ui);
    assert!(
        ui.debug_bounds("composer-history").unwrap().bottom()
            < ui.debug_bounds("cancel-dialog").unwrap().top()
    );
    let send = ui.debug_bounds("send-composer").unwrap();
    let send_enter = ui.debug_bounds("send-composer-enter").unwrap();
    assert!(send.right() < send_enter.left() && send_enter.right() <= px(400.));
    assert_eq!(send.top(), send_enter.top());
    ui.simulate_input(" \n　");
    click_id(ui, "composer-save");
    assert_eq!(input.read_with(ui, |i, _| i.content.to_string()), " \n　");
    click_id(ui, "composer-history");
    click_id(ui, "composer-clear");
    assert!(view.read_with(ui, |s, _| s.modal.built("composer-clear")
        && !s.modal.built("composer-confirm-clear")));
    ui.simulate_keystrokes("escape");
    redraw(ui);
    let original = format!("  한글 😀\n두 번째\n{}", "길게 표시\n".repeat(40));
    input.update(ui, |i, cx| i.set_content(&original, cx));
    redraw(ui);
    click_id(ui, "composer-save");
    assert!(ui.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    assert!(input.read_with(ui, |i, _| i.content.is_empty()));
    ui.simulate_input("앞😀뒤");
    ui.simulate_keystrokes("left shift-left");
    click_id(ui, "composer-history");
    let preview = ui.debug_bounds("composer-preview-0").unwrap();
    assert_eq!(preview.size.height, px(40.));
    ui.simulate_mouse_move(preview.center(), None, Modifiers::default());
    ui.run_until_parked();
    ui.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    redraw(ui);
    let tooltip = ui.debug_bounds("composer-tooltip").unwrap();
    assert!(tooltip.size.height > preview.size.height && tooltip.size.height <= px(260.));
    let full = ui.debug_bounds("composer-tooltip-text").unwrap();
    assert!(full.size.height > tooltip.size.height);
    ui.simulate_mouse_move(tooltip.center(), None, Modifiers::default());
    ui.simulate_event(ScrollWheelEvent {
        position: tooltip.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    redraw(ui);
    assert!(ui.debug_bounds("composer-tooltip-text").unwrap().top() < full.top());
    ui.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    redraw(ui); // Hoverable tooltips start the hide timer during prepaint.
    ui.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    redraw(ui);
    click_id(ui, "composer-insert-0");
    assert!(ui.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    assert_eq!(
        input.read_with(ui, |i, _| i.content.to_string()),
        format!("앞{original}뒤")
    );
    click_id(ui, "composer-history");
    click_id(ui, "composer-insert-0");
    assert_eq!(
        input.read_with(ui, |i, _| i.content.to_string()),
        format!("앞{original}{original}뒤")
    );
    click_id(ui, "composer-save");
    click_id(ui, "composer-history");
    click_id(ui, "composer-remove-0");
    click_id(ui, "composer-clear");
    assert!(view.read_with(ui, |s, _| s.modal.built("composer-confirm-clear")));
    click_id(ui, "cancel-dialog");
    view.read_with(ui, |s, _| {
        assert_eq!(s.composer_history.texts(), [original.as_str()])
    });
    click_id(ui, "composer-clear");
    click_id(ui, "composer-confirm-clear");
    assert!(view.read_with(ui, |s, _| s.composer_history.texts().is_empty()));
    assert!(ui.debug_bounds("composer-empty").is_some());
}

#[gpui::test]
fn composer_limit_trims_immediately_and_only_the_limit_is_saved(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        for i in 0..11 {
            s.composer_history.save(format!("private-draft-{i}").into());
        }
        assert_eq!(s.composer_history.texts().len(), 10);
        s.open_settings(SettingsCategory::Terminal);
        cx.notify();
    });
    redraw(ui);
    scroll_detail_to(&view, ui, "composer-limit--1");
    click_id(ui, "composer-limit--1");
    view.read_with(ui, |s, _| {
        let texts = s.composer_history.texts();
        assert_eq!(texts.len(), 9);
        assert_eq!(texts.last(), Some(&"private-draft-2"));
        let saved = std::fs::read_to_string(&s.path).unwrap();
        assert!(!saved.contains("private-draft"));
        assert_eq!(
            super::LocalState::read(&s.path)
                .unwrap()
                .preferences
                .composer_history_limit,
            9
        );
    });
    click_id(ui, "composer-limit-1");
    view.read_with(ui, |s, _| {
        assert_eq!(s.composer_history.texts().len(), 9);
        assert_eq!(s.local.preferences.composer_history_limit, 10);
    });
}

#[gpui::test]
fn composer_completion_preserves_other_drafts_and_restores_focus_on_success(
    cx: &mut TestAppContext,
) {
    use super::composer::Pending;
    use dgl_core::connection::{Completion, CompletionOutcome};
    let (view, cx) = setup(cx);
    add_terminal(&view, cx);
    let second = add_terminal(&view, cx);
    redraw(cx);
    cx.update(|w, cx| w.focus(&second.focus_handle(cx)));
    view.update(cx, |s, cx| {
        s.open_composer(cx);
        cx.notify();
    });
    redraw(cx);
    let input = view.read_with(cx, |s, _| s.composers[&2].input.clone());
    cx.simulate_input("second draft");
    view.update(cx, |s, cx| {
        let composer = s.composers.get_mut(&2).unwrap();
        composer.pending = Some(Pending::Text {
            request: 700,
            enter: false,
        });
        composer.input.update(cx, |i, _| i.read_only = true);
        cx.notify();
    });
    redraw(cx);
    cx.simulate_input("blocked");
    click_id(cx, "composer-save");
    assert!(view.read_with(cx, |s, _| s.composer_history.texts().is_empty()));
    let send = cx.debug_bounds("send-composer").unwrap();
    cx.simulate_click(send.center(), Modifiers::default());
    cx.simulate_click(send.center(), Modifiers::default());
    click_id(cx, "send-composer-enter");
    for key in ["space", "enter"] {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
    }
    assert_eq!(
        input.read_with(cx, |i, _| i.content.to_string()),
        "second draft"
    );
    assert_eq!(
        view.read_with(cx, |s, _| s.composers[&2].pending),
        Some(Pending::Text {
            request: 700,
            enter: false
        })
    );
    cx.simulate_keystrokes("escape");
    redraw(cx);
    view.update(cx, |s, cx| {
        s.workspace.select(1, 1);
        s.open_composer(cx);
        cx.notify();
    });
    redraw(cx);
    cx.simulate_input("first draft");
    view.update(cx, |s, cx| {
        assert!(super::composer::complete(
            &mut s.composers,
            &mut s.composer_history,
            &mut s.dialog,
            &s.tabs[1],
            false,
            &Completion {
                value: None,
                request_id: 700,
                outcome: CompletionOutcome::Sent,
                error: None
            },
            cx
        ));
        assert!(matches!(s.dialog, Some(Dialog::Compose(1))));
        assert!(!s.composers.contains_key(&2));
        assert_eq!(s.composer_history.texts(), ["second draft"]);
        let composer = s.composers.get_mut(&1).unwrap();
        composer.pending = Some(Pending::Text {
            request: 701,
            enter: false,
        });
        assert!(super::composer::complete(
            &mut s.composers,
            &mut s.composer_history,
            &mut s.dialog,
            &s.tabs[0],
            true,
            &Completion {
                value: None,
                request_id: 701,
                outcome: CompletionOutcome::Failed,
                error: Some(dgl_core::Error::Network)
            },
            cx
        ));
        assert!(s.composers[&1].error.is_some());
        assert_eq!(s.composer_history.texts(), ["second draft"]);
        assert_eq!(
            s.composers[&1].input.read(cx).content.as_ref(),
            "first draft"
        );
        let failure = s.composers[&1].error.clone();
        s.dismiss_dialog(cx);
        s.open_composer(cx);
        assert_eq!(s.composers[&1].error, failure);
        s.composers.get_mut(&1).unwrap().pending = Some(Pending::Text {
            request: 702,
            enter: false,
        });
        assert!(super::composer::complete(
            &mut s.composers,
            &mut s.composer_history,
            &mut s.dialog,
            &s.tabs[0],
            true,
            &Completion {
                value: None,
                request_id: 702,
                outcome: CompletionOutcome::Sent,
                error: None
            },
            cx
        ));
        cx.notify();
    });
    redraw(cx);
    assert!(view.read_with(cx, |s, _| s.dialog.is_none() && s.composers.is_empty()));
    view.read_with(cx, |s, _| {
        assert_eq!(s.composer_history.texts(), ["first draft", "second draft"])
    });
    assert!(cx.update(|w, cx| second.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn shortcut_editor_drag_cancel_remove_readd_and_back_restore(cx: &mut TestAppContext) {
    use dgl_core::input::{Modifier, TerminalKey, TerminalShortcut as S};
    let (view, cx) = setup(cx);
    for theme in ["light", "dark"] {
        let original = vec![
            S::Modifier(Modifier::Ctrl),
            S::Modifier(Modifier::Shift),
            S::Key(TerminalKey::Enter),
        ];
        view.update(cx, |s, cx| {
            s.local.preferences.theme = theme.into();
            s.local.preferences.terminal_shortcuts = original.clone();
            s.open_settings(SettingsCategory::Shortcuts);
            cx.notify();
        });
        redraw(cx);
        let from = cx.debug_bounds("shortcut-drag-Enter").unwrap().center();
        let row = cx.debug_bounds("shortcut-row-0").unwrap();
        let to = point(row.center().x, row.top() + px(4.));
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            point(from.x + px(20.), from.y),
            gpui::MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        view.read_with(cx, |s, _| {
            assert_eq!(s.local.preferences.terminal_shortcuts, original)
        });
        cx.simulate_keystrokes("escape");
        redraw(cx);
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        view.read_with(cx, |s, _| {
            assert_eq!(s.local.preferences.terminal_shortcuts, original)
        });
        let from = cx.debug_bounds("shortcut-drag-Enter").unwrap().center();
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            point(from.x + px(20.), from.y),
            gpui::MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::default());
        redraw(cx);
        view.read_with(cx, |s, _| {
            assert_eq!(
                s.local.preferences.terminal_shortcuts[0],
                S::Key(TerminalKey::Enter)
            );
            assert_eq!(
                dgl_core::model::LocalState::read(&s.path)
                    .unwrap()
                    .preferences
                    .terminal_shortcuts,
                s.local.preferences.terminal_shortcuts
            );
        });
        click_id(cx, "shortcut-setting-Enter");
        scroll_detail_to(&view, cx, "shortcut-setting-Enter");
        click_id(cx, "shortcut-setting-Enter");
        view.read_with(cx, |s, _| {
            assert_eq!(
                s.local.preferences.terminal_shortcuts.last(),
                Some(&S::Key(TerminalKey::Enter))
            )
        });
        // The shortcuts are a category page, so one Esc closes settings.
        cx.simulate_keystrokes("escape");
        redraw(cx);
        view.read_with(cx, |s, _| assert!(s.dialog.is_none()));
    }
    // Reaching the editor from the navigation starts it at the top with the entry focused.
    view.update(cx, |s, cx| {
        s.open_settings(SettingsCategory::General);
        cx.notify();
    });
    redraw(cx);
    click_id(cx, "settings-nav-shortcuts");
    view.read_with(cx, |s, _| {
        assert_eq!(s.settings.category, SettingsCategory::Shortcuts);
        assert_eq!(s.modal.scroll.offset(), point(px(0.), px(0.)));
    });
    assert!(is_focused(&view, cx, "settings-nav-shortcuts"));
    assert!(cx.debug_bounds("shortcut-row-0").is_some());
}

#[test]
fn renames_start_from_the_current_name_and_creations_start_empty() {
    use dgl_core::model::{RemotePane, RemoteSession, RemoteState, RemoteWindow};
    let remote = RemoteState {
        sessions: vec![RemoteSession {
            id: "$1".into(),
            name: "work #1".into(),
            attached: 1,
        }],
        windows: vec![RemoteWindow {
            id: "@1".into(),
            session: "$1".into(),
            name: "editor".into(),
            active: true,
            layout: String::new(),
            index: 0,
            width: 80,
            height: 24,
            zoomed: false,
            visible_layout: String::new(),
        }],
        panes: vec![RemotePane {
            id: "%1".into(),
            window: "@1".into(),
            width: 80,
            height: 24,
            active: true,
            mode: String::new(),
            command: "zsh".into(),
            title: "build".into(),
            left: 0,
            top: 0,
        }],
    };
    let name = |op: PromptOp| op.current_name(&remote);
    assert_eq!(name(PromptOp::RenameSession("$1".into())), "work #1");
    assert_eq!(name(PromptOp::RenameWindow("@1".into())), "editor");
    assert_eq!(name(PromptOp::RenamePane("%1".into())), "build");
    assert_eq!(name(PromptOp::RenameSession("$2".into())), "");
    assert_eq!(name(PromptOp::Session), "");
    assert_eq!(name(PromptOp::Window("$1".into())), "");
}

#[gpui::test]
fn local_is_first_fixed_and_does_not_connect_on_app_start(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        assert!(s.tabs.is_empty());
        let local = s.local_host();
        assert!(s.credentials(&local, cx).is_some());
        assert!(s.dialog.is_none());
        for id in ["b", "a"] {
            s.local.hosts.push(serde_json::from_value(serde_json::json!({
                "id": id, "alias": id, "hostname": "localhost", "username": "fixture", "credentialRef": id
            })).unwrap());
        }
        s.host_order.reconcile(&s.local.hosts);
        assert!(s.host_order.drop_before("a", Some("b")));
        assert!(!s.host_order.drop_before(super::local_host::ID, Some("a")));
        cx.notify();
    });
    redraw(ui);
    let local = ui.debug_bounds("host-row-:local").unwrap();
    assert!(local.top() < ui.debug_bounds("host-row-a").unwrap().top());
    assert!(local.top() < ui.debug_bounds("host-row-b").unwrap().top());
    let menu = ui.debug_bounds("host-menu-:local").unwrap();
    ui.simulate_click(menu.center(), Modifiers::default());
    redraw(ui);
    assert!(ui.debug_bounds("sidebar-menu-common.host").is_some());
    assert!(ui.debug_bounds("agent-setup-:local").is_some());
    assert!(ui.debug_bounds("sidebar-menu-common.connection").is_none());
    assert!(ui.debug_bounds("edit-:local").is_none());
    assert!(ui.debug_bounds("delete-:local").is_none());
    view.read_with(ui, |s, _| {
        assert!(s.tabs.is_empty());
        assert_eq!(s.local.hosts.len(), 2);
        assert!(
            !s.host_order
                .ids()
                .iter()
                .any(|id| id == super::local_host::ID)
        );
    });
}

#[gpui::test]
fn tree_highlight_follows_the_active_tab_even_when_another_tab_lists_the_host(
    cx: &mut TestAppContext,
) {
    use super::hierarchy::{Kind, Row};
    let (view, ui) = setup(cx);
    add_terminal(&view, ui);
    add_terminal(&view, ui);
    view.update(ui, |s, _| {
        s.tabs[0].session = Some("$1".into());
        s.tabs[1].session = Some("$2".into());
        let first = s.tabs[0].id;
        s.activate_tab(first);
        let row = |session: &str| Row {
            kind: Kind::Session,
            key: session.into(),
            session: session.into(),
            window: None,
            pane: None,
            label: super::hierarchy::Label {
                title: session.into(),
                subtitle: String::new(),
                detail: String::new(),
            },
            children: vec![],
        };
        // The second tab supplies the listing.
        let mut listed = (*s.tabs[1].connection.state()).clone();
        listed.session = Some("$2".into());
        assert!(s.row_selected("fixture", &row("$1"), &listed));
        assert!(!s.row_selected("fixture", &row("$2"), &listed));
        // Without a tab of the host in front, its tree shows the listing's own session.
        assert!(s.row_selected("other", &row("$2"), &listed));
    });
}

#[gpui::test]
fn current_tab_mark_follows_the_active_groups_tab_and_its_sidebar_row(cx: &mut TestAppContext) {
    use super::workspace::Axis;
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1200.), px(700.)));
    view.update(ui, |s, cx| {
        s.local.hosts = vec![ordered_host("fixture", None)];
        s.reconcile_hosts();
        cx.notify();
    });
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        assert!(s.workspace.split(1, Axis::Horizontal, 1200., 700.));
        cx.notify();
    });
    add_terminal(&view, ui);
    redraw(ui);
    // Both groups show their selected tab, but only the active group's tab has the accent.
    view.read_with(ui, |s, _| {
        assert_eq!(s.workspace.selected(), Some(2));
        assert_eq!(s.workspace.groups[&1].selected, Some(1));
    });
    let under = |ui: &mut VisualTestContext, mark: &'static str, tab: &'static str| {
        let (mark, tab) = (
            ui.debug_bounds(mark).unwrap(),
            ui.debug_bounds(tab).unwrap(),
        );
        assert_eq!((mark.left(), mark.right()), (tab.left(), tab.right()));
        assert_eq!((mark.bottom(), mark.size.height), (tab.bottom(), px(2.)));
    };
    under(ui, "tab-current-2", "tab-item-2");
    under(ui, "tab-selected-1", "tab-item-1");
    // Tab 1 was current before the split and gpui keeps stale debug bounds, so only the
    // mark's presence is checked here; the fresh tree window below checks an absence.
    // A collapsed host marks its own row for the current tab.
    let mark = ui.debug_bounds("host-current-fixture").unwrap();
    let row = ui.debug_bounds("host-row-fixture").unwrap();
    assert_eq!((mark.origin, mark.bottom()), (row.origin, row.bottom()));
    assert_eq!(mark.size.width, px(3.));
    // The mark has no handlers, so a click still selects the tab above it.
    let tab = ui.debug_bounds("tab-1").unwrap();
    ui.simulate_click(tab.center(), Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert_eq!(s.workspace.selected(), Some(1));
        assert_eq!(s.workspace.active, 1);
    });
    under(ui, "tab-current-1", "tab-item-1");
    // In a listed tree the current tab's session row carries the mark instead.
    let mut state = view.update(ui, |s, _| {
        s.tabs[0].session = Some("$1".into());
        (*s.tabs[0].connection.state()).clone()
    });
    state.remote = serde_json::from_value(serde_json::json!({
        "sessions":[{"id":"$1","name":"one","attached":0},{"id":"$2","name":"two","attached":0}],
        "windows":[],"panes":[]
    }))
    .unwrap();
    let (_preview, tree) = cx.add_window_view(|_, _| HierarchyPreview {
        desktop: view.clone(),
        state,
        width: 272.,
        scroll: None,
    });
    redraw(tree);
    let mark = tree.debug_bounds("session-current-$1").unwrap();
    let row = tree.debug_bounds("session-$1").unwrap();
    assert!(mark.right() <= row.left() + px(3.));
    assert!(mark.top() <= row.top() && mark.bottom() >= row.bottom());
    assert!(tree.debug_bounds("session-current-$2").is_none());
    let row = tree.debug_bounds("session-$1").unwrap();
    tree.simulate_click(row.center(), Modifiers::default());
    view.read_with(tree, |s, _| assert_eq!(s.workspace.selected(), Some(1)));
}

#[gpui::test]
fn preset_settings_persist_and_paused_rows_keep_their_own_menu(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1024.), px(800.)));
    view.update(ui, |s, cx| {
        s.local.hosts = vec![ordered_host("one", None)];
        s.open_settings(SettingsCategory::Presets);
        s.edit_preset("one", None, "work", None, true, cx);
        let Some(Dialog::Preset(edit)) = &s.dialog else {
            panic!()
        };
        edit.directory
            .update(cx, |i, cx| i.set_content("/srv/project", cx));
        s.save_preset(cx);
        assert!(matches!(s.dialog, Some(Dialog::Settings)));
        assert_eq!(
            super::LocalState::read(&s.path).unwrap().session_presets["one"]["work"],
            "/srv/project"
        );
        s.edit_preset("one", None, "work", None, true, cx);
        s.save_preset(cx);
        assert!(matches!(&s.dialog,Some(Dialog::Preset(e)) if e.error.is_some()));
        s.dialog = None;
        s.expanded.insert(super::host_tree::expand_key("one"));
        cx.notify();
    });
    redraw(ui);
    let with_preset = ui.debug_bounds("host-tree-one").unwrap().size.height;
    let row = ui.debug_bounds("preset-row-one-work").unwrap();
    let star = ui.debug_bounds("preset-row-one-work-preset-star").unwrap();
    assert!(row.contains(&star.center()));
    let control = ui.debug_bounds("preset-row-one-work-menu").unwrap();
    ui.simulate_click(control.center(), Modifiers::default());
    redraw(ui);
    let control = ui.debug_bounds("remove-preset-one-work").unwrap();
    ui.simulate_click(control.center(), Modifiers::default());
    redraw(ui);
    // GPUI retains old debug selector bounds. The live tree loses the removed row's height.
    assert!(ui.debug_bounds("host-tree-one").unwrap().size.height < with_preset);
    view.read_with(ui, |s, _| {
        assert!(
            super::LocalState::read(&s.path)
                .unwrap()
                .session_presets
                .is_empty()
        )
    });
}
#[gpui::test]
fn sidebar_nests_each_hosts_sessions_under_its_row(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1000.), px(700.)));
    view.update(ui, |s, cx| {
        s.local.hosts = vec![ordered_host("fixture", None), ordered_host("b", None)];
        s.reconcile_hosts();
        cx.notify();
    });
    redraw(ui);
    let sidebar = ui.debug_bounds("session-sidebar").unwrap();
    let hosts = ui.debug_bounds("host-section").unwrap();
    // One list fills the sidebar under its title; no separate sessions section.
    assert!(hosts.top() >= sidebar.top() && hosts.bottom() <= sidebar.bottom());
    assert!(hosts.size.height > sidebar.size.height * 0.8);
    assert!(ui.debug_bounds("sidebar-divider").is_none());
    assert!(ui.debug_bounds("session-section").is_none());
    let row = ui.debug_bounds("host-row-fixture").unwrap();
    let chevron = ui.debug_bounds("expand-host-fixture").unwrap();
    assert!(chevron.left() >= row.left() && chevron.right() <= row.right());
    assert!(ui.debug_bounds("host-tree-fixture").is_none());
    // A host's first tab expands it; its tree sits indented right under its row,
    // above the next host.
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.expanded.insert(super::host_tree::expand_key("fixture"));
        cx.notify();
    });
    redraw(ui);
    let row = ui.debug_bounds("host-row-fixture").unwrap();
    let tree = ui.debug_bounds("host-tree-fixture").unwrap();
    let next = ui.debug_bounds("host-row-b").unwrap();
    assert!(tree.top() >= row.bottom() - px(1.) && tree.bottom() <= next.top() + px(1.));
    let sessions = ui.debug_bounds("session-tree").unwrap();
    assert!(sessions.left() > tree.left() && sessions.right() <= tree.right());
    for id in ["new-session-fixture", "refresh-sessions-fixture"] {
        let action = ui.debug_bounds(id).unwrap();
        assert!(
            action.top() >= row.top() && action.bottom() <= row.bottom(),
            "{id}"
        );
    }
    // Collapsing hides the tree and keeps the tab and its connection.
    let chevron = ui.debug_bounds("expand-host-fixture").unwrap();
    ui.simulate_click(chevron.center(), Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(!s.host_expanded("fixture"));
        assert_eq!(s.tabs.len(), 1);
    });
    // GPUI keeps stale bounds of removed elements; the next host moving up proves
    // the tree is gone.
    assert!(ui.debug_bounds("host-row-b").unwrap().top() < next.top());
    // A long host list scrolls inside the one list.
    view.update(ui, |s, cx| {
        s.local.hosts = (0..60)
            .map(|i| ordered_host(&format!("h{i}"), None))
            .collect();
        s.reconcile_hosts();
        cx.notify();
    });
    redraw(ui);
    assert_eq!(ui.debug_bounds("host-section").unwrap(), hosts);
    assert!(ui.debug_bounds("host-row-h59").unwrap().top() > hosts.bottom());
}

#[gpui::test]
fn recent_targets_save_the_last_click_and_keep_local_separate(cx: &mut TestAppContext) {
    use super::local_host::Recent;
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        let recent = s.path.with_file_name("local-session.json");
        s.local.hosts = vec![ordered_host("a", None)];
        for session in ["$1", "$2", "$3"] {
            s.recent_local.session = Some(session.into());
            s.local.hosts[0].last_session = Some(format!("{session}0"));
            s.recent_save.local = true;
            s.recent_save.hosts = true;
            s.recent_save.defer();
        }
        assert!(!s.path.exists() && !recent.exists());
        s.recent_save.due = Some(std::time::Instant::now());
        s.tick(cx);
        assert_eq!(Recent::load(&recent).session.as_deref(), Some("$3"));
        let saved = super::LocalState::read(&s.path).unwrap();
        assert_eq!(saved.hosts.len(), 1);
        assert_eq!(saved.hosts[0].last_session.as_deref(), Some("$30"));
        assert!(s.recent_save.due.is_none());
        s.recent_local.session = Some("$4".into());
        s.recent_save.local = true;
        s.recent_save.defer();
        assert!(
            s.flush_recent(),
            "quitting before the timer saves immediately"
        );
        assert_eq!(Recent::load(&recent).session.as_deref(), Some("$4"));
    });
}

#[gpui::test]
fn rapid_window_clicks_wait_for_attachment_and_only_the_latest_target_survives(
    cx: &mut TestAppContext,
) {
    use dgl_core::connection::Phase;
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let (view, ui) = setup_with_runtime(cx, runtime);
    view.update(ui, |s, cx| {
        // The new tab's connection has not been polled yet. A second live
        // listing can still route clicks to it without creating other tabs.
        let host = ordered_host("a", Some("$1"));
        let id = s.create_tab(host.clone(), Credential::default(), None, cx);
        let mut listing = (*s.tabs[0].connection.state()).clone();
        listing.phase = Phase::Restoring;
        listing.session_list_revision = 1;
        listing
            .remote
            .sessions
            .push(dgl_core::model::RemoteSession {
                id: "$1".into(),
                name: "one".into(),
                attached: 0,
            });
        for target in ["@1", "@2", "@3"] {
            assert_eq!(
                s.route_session(host.clone(), "$1", Some(target.into()), None, &listing, cx),
                Some(id)
            );
        }
        assert_eq!(s.tabs.len(), 1);
        let tab = &mut s.tabs[0];
        assert!(tab.selecting.is_none());
        assert_eq!(
            tab.pending_target.as_ref().unwrap().window.as_deref(),
            Some("@3")
        );
        listing.generation.connection += 1;
        listing.phase = Phase::Ready;
        tab.submit_target(&listing).unwrap();
        assert!(tab.pending_target.is_none() && tab.selecting.is_none());
    });
}

#[cfg(unix)]
fn psmux_fixture(runtime: &tokio::runtime::Runtime, state: &std::path::Path) -> Arc<Connection> {
    use dgl_core::local::{LocalConfig, Multiplexer};
    let _enter = runtime.enter();
    Connection::start_local(LocalConfig {
        executable: "python3".into(),
        multiplexer: Multiplexer::Psmux,
        arguments: vec![
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../fixtures/psmux/control_client.py"
            )
            .into(),
            state.to_str().unwrap().into(),
        ],
        ..Default::default()
    })
}

#[cfg(unix)]
fn drive_psmux_until(
    runtime: &tokio::runtime::Runtime,
    connection: &Connection,
    mut done: impl FnMut() -> bool,
) {
    use dgl_core::connection::Phase;
    use std::time::Duration;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !done() {
                let state = connection.state();
                assert!(
                    !matches!(state.phase, Phase::Failed | Phase::Closed),
                    "{state:?}"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{:?}", connection.state()));
    })
}

#[cfg(unix)]
#[gpui::test]
fn preset_click_shows_progress_before_the_server_answers_and_clears_on_failure_or_open(
    cx: &mut TestAppContext,
) {
    use dgl_core::connection::Phase;
    use std::time::Instant;
    // The actor only runs inside block_on, so a fast machine cannot race the first paint.
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let (view, ui) = setup_with_runtime(cx, runtime.clone());
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.json");
    std::fs::write(&state, "[]").unwrap();
    let connection = psmux_fixture(&runtime, &state);
    drive_psmux_until(&runtime, &connection, || {
        connection.state().phase == Phase::Selecting
    });
    view.update(ui, |s, cx| {
        let host = s.local_host();
        s.local.session_presets.insert(
            host.id.clone(),
            [
                ("work".into(), String::new()),
                (
                    "a-long-project-name-with-a-missing-directory".into(),
                    dir.path().join("missing").display().to_string(),
                ),
            ]
            .into(),
        );
        s.expanded.insert(super::host_tree::expand_key(&host.id));
        s.probes.insert(
            host.id.clone(),
            super::host_tree::Probe::new(host, connection.clone(), Instant::now()),
        );
        cx.notify();
    });
    redraw(ui);
    let long_row = "preset-row-:local-a-long-project-name-with-a-missing-directory";
    let before = ui.debug_bounds(long_row).unwrap();
    click_id(ui, long_row);
    let long_status = ui
        .debug_bounds("preset-row-:local-a-long-project-name-with-a-missing-directory-connecting")
        .unwrap();
    assert_eq!(before.size, ui.debug_bounds(long_row).unwrap().size);
    assert!(long_status.right() <= before.right() && long_status.size.width > px(0.));
    assert!(
        ui.debug_bounds("preset-row-:local-work-connecting")
            .is_none()
    );
    drive_psmux_until(&runtime, &connection, || {
        view.update(ui, |s, cx| {
            s.tick(cx);
            s.active_tab().unwrap().preset.is_none()
        })
    });
    view.read_with(ui, |s, _| {
        assert!(s.snackbar.is_some());
        assert_eq!(
            s.active_tab().unwrap().name(),
            super::t("common.select_session")
        );
    });
    redraw(ui);
    click_id(ui, "preset-row-:local-work");
    let row = ui.debug_bounds("preset-row-:local-work").unwrap();
    let status = ui
        .debug_bounds("preset-row-:local-work-connecting")
        .unwrap();
    assert_eq!(status.size, long_status.size);
    assert!(status.right() <= row.right());
    let request = view.read_with(ui, |s, _| {
        let tab = s.active_tab().unwrap();
        assert_eq!(tab.name(), "work");
        tab.preset.as_ref().unwrap().request.unwrap()
    });
    click_id(ui, "preset-row-:local-work");
    view.read_with(ui, |s, _| {
        assert_eq!(s.tabs[0].preset.as_ref().unwrap().request, Some(request))
    });
    drive_psmux_until(&runtime, &connection, || {
        view.update(ui, |s, cx| {
            s.tick(cx);
            connection.state().phase == Phase::Ready && s.active_tab().unwrap().preset.is_none()
        })
    });
    view.read_with(ui, |s, _| {
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tabs[0].session.as_deref(), Some("$1"));
        assert_eq!(s.tabs[0].name(), "work");
    });
    connection.close();
    runtime.block_on(connection.join());
}

#[cfg(unix)]
#[gpui::test]
fn clicking_a_live_local_listing_moves_one_client_to_the_tab_and_focuses_its_pane(
    cx: &mut TestAppContext,
) {
    use dgl_core::connection::Phase;
    use std::time::{Duration, Instant};
    let (view, ui) = setup(cx);
    ui.update(|w, _| w.activate_window());
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.json");
    std::fs::write(state.with_extension("md"), "# Results\nline two").unwrap();
    std::fs::write(
        &state,
        r#"[{"id":"$1","name":"first"},{"id":"$2","name":"second"}]"#,
    )
    .unwrap();
    let runtime = view.read_with(ui, |s, _| s.runtime.clone());
    let connection = psmux_fixture(&runtime, &state);
    drive_psmux_until(&runtime, &connection, || {
        connection.state().phase == Phase::Selecting
    });
    let listing = connection.state();
    view.update(ui, |s, cx| {
        let host = s.local_host();
        s.expanded.insert(super::host_tree::expand_key(&host.id));
        s.probes.insert(
            host.id.clone(),
            super::host_tree::Probe::new(host.clone(), connection.clone(), Instant::now()),
        );
        assert!(
            s.select_session_tab(
                &connection,
                listing.generation.connection + 1,
                "$1",
                None,
                None,
                cx
            )
            .is_none()
        );
        let mut edited = host;
        edited.username.push_str("-edited");
        assert!(s.take_probe_tab(&edited, Some(&listing), cx).is_none());
        assert_eq!(s.probes.len(), 1);
        let probe = s.probes.values_mut().next().unwrap();
        let used = probe.used;
        probe.used -= super::host_tree::PROBE_IDLE;
        probe.resume();
        assert!(probe.refresh.is_none());
        probe.used = used;
        probe.resume();
        let refresh = probe.refresh.unwrap();
        probe.resume();
        assert_eq!(probe.refresh, Some(refresh));
        assert_eq!(probe.used, used);
        assert!(!connection.state().checking);
        cx.notify();
    });
    redraw(ui);
    click_id(ui, "session-$1");
    view.update(ui, |s, cx| {
        assert!(s.probes.is_empty());
        assert!(Arc::ptr_eq(&s.tabs[0].connection, &connection));
        assert_eq!(s.tabs[0].session.as_deref(), Some("$1"));
        for _ in 0..4 {
            assert_eq!(
                s.select_session_tab(
                    &connection,
                    listing.generation.connection,
                    "$1",
                    None,
                    None,
                    cx
                ),
                Some(s.tabs[0].id)
            );
        }
        s.tick_probes(&mut Vec::new(), cx);
        assert_eq!(s.tabs.len(), 1);
    });
    drive_psmux_until(&runtime, &connection, || {
        connection.state().phase == Phase::Ready
    });
    view.update(ui, |s, cx| s.tick(cx));
    redraw(ui);
    let focus = view.read_with(ui, |s, cx| {
        let tab = s.active_tab().unwrap();
        assert_eq!(tab.connection.state().handle, listing.handle);
        assert_eq!(tab.connection.state().session.as_deref(), Some("$1"));
        assert!(tab.selecting.is_none() && tab.pending_target.is_none());
        tab.terminal.focus_handle(cx)
    });
    assert!(ui.update(|window, _| focus.is_focused(window)));
    // A live OSC 8 label reaches the owning desktop tab. Wait for the
    // viewport resize to settle before submitting the modified click.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        view.update(ui, |s, cx| s.tick(cx));
        redraw(ui);
        let origin = ui.debug_bounds("terminal").unwrap().origin;
        ui.simulate_click(
            origin + point(px(4.), px(5.)),
            Modifiers {
                control: true,
                ..Default::default()
            },
        );
        redraw(ui);
        if view.read_with(ui, |s, _| s.modal.built("preview-accept")) {
            break;
        }
        assert!(Instant::now() < deadline, "missing link confirmation");
        std::thread::sleep(Duration::from_millis(20));
    }
    click_id(ui, "preview-accept");
    while !view.read_with(ui, |s, _| s.modal.built("preview-toggle")) {
        assert!(Instant::now() < deadline, "missing local Markdown preview");
        std::thread::sleep(Duration::from_millis(10));
        redraw(ui);
    }
    click_id(ui, "preview-toggle");
    click_id(ui, "cancel-dialog");
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    // The same OSC 8 label is selectable without opening anything. An
    // explicit right click on the selection offers the text and its path.
    let width = view.read_with(ui, |s, _| {
        super::terminal::fonts::TerminalFace::default()
            .cell_size(s.local.preferences.font_size as f32)
            .0
    });
    let start = ui.debug_bounds("terminal").unwrap().origin + point(px(width * 0.5), px(5.));
    let end = start + point(px(width * 6.), px(0.));
    let plain = Modifiers::default();
    ui.simulate_mouse_down(start, gpui::MouseButton::Left, plain);
    ui.simulate_mouse_move(end, gpui::MouseButton::Left, plain);
    ui.simulate_mouse_up(end, gpui::MouseButton::Left, plain);
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    let open = |ui: &mut VisualTestContext| {
        ui.simulate_mouse_down(start, gpui::MouseButton::Right, plain);
        ui.simulate_mouse_up(start, gpui::MouseButton::Right, plain);
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert!(s.modal.built("selection-copy"));
            assert!(!s.modal.built("selection-join"));
            assert!(s.modal.built("selection-paste"));
            assert!(s.modal.built("selection-open"));
        });
    };
    let clipboard = |ui: &mut VisualTestContext| {
        ui.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap())
    };
    open(ui);
    click_id(ui, "selection-copy");
    assert_eq!(clipboard(ui), "Results");
    assert!(ui.update(|w, _| focus.is_focused(w)));
    open(ui);
    click_id(ui, "selection-copy-link");
    assert_eq!(
        clipboard(ui),
        state
            .with_extension("md")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    open(ui);
    click_id(ui, "selection-open");
    assert!(view.read_with(ui, |s, _| s.modal.built("preview-accept")));
    click_id(ui, "cancel-dialog");
    let log = std::fs::read_to_string(state.with_extension("log")).unwrap();
    assert!(!log.contains("send-keys"));
    assert_eq!(log.matches("\"-V\"").count(), 1);
    assert_eq!(log.matches("\"attach-session\"").count(), 1);
    open(ui);
    let terminal = view.read_with(ui, |s, _| s.tabs[0].terminal.clone());
    terminal.update(ui, |t, cx| {
        let current = connection.target().unwrap();
        let mut stale = current.clone();
        stale.generation.pane += 1;
        assert!(t.paste_from_menu(&stale, "wrong pane", cx).is_err());
        assert!(t.paste_from_menu(&current, &"a".repeat(65537), cx).is_err());
        assert!(t.captured_inputs(cx).is_empty());
    });
    ui.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("one\ntwo".into())));
    click_id(ui, "selection-paste");
    assert_eq!(
        terminal.read_with(ui, |t, cx| t.captured_inputs(cx)),
        [b"one\rtwo"]
    );
    connection.close();
    runtime.block_on(connection.join());
}

#[gpui::test]
fn host_probes_list_without_tabs_and_close_with_their_host(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.local.hosts = vec![ordered_host("a", None)];
        s.reconcile_hosts();
        let host = super::host_tree::probe_host(&ordered_host("a", Some("$1")));
        assert_eq!(host.last_session, None);
        let _enter = s.runtime.enter();
        let connection = Connection::start(host.clone(), Credential::default(), None);
        s.probes.insert(
            "a".into(),
            super::host_tree::Probe::new(host, connection, std::time::Instant::now()),
        );
        s.expanded.insert(super::host_tree::expand_key("a"));
        cx.notify();
    });
    redraw(ui);
    // The probe lists the host's tree without opening a tab.
    assert!(ui.debug_bounds("host-tree-a").is_some());
    view.read_with(ui, |s, _| {
        assert!(s.tabs.is_empty());
        let source = s.tree_source("a").unwrap();
        assert!(source.connection.is_some());
    });
    // Idle: the connection closes and its last rows stay as a read-only cache.
    view.update(ui, |s, cx| {
        s.probes.get_mut("a").unwrap().used -= super::host_tree::PROBE_IDLE;
        s.tick_probes(&mut Vec::new(), cx);
        let probe = &s.probes["a"];
        assert!(probe.connection.is_none() && probe.cached.is_some());
        assert!(s.tree_source("a").unwrap().connection.is_none());
    });
    redraw(ui);
    assert!(ui.debug_bounds("session-list-paused").is_some());
    // Collapsing drops the probe entirely; a deleted host's probe goes as well.
    let chevron = ui.debug_bounds("expand-host-a").unwrap();
    ui.simulate_click(chevron.center(), Modifiers::default());
    view.update(ui, |s, cx| {
        assert!(s.probes.is_empty() && s.tree_source("a").is_none());
        let host = ordered_host("a", None);
        let _enter = s.runtime.enter();
        let connection = Connection::start(host.clone(), Credential::default(), None);
        s.probes.insert(
            "a".into(),
            super::host_tree::Probe::new(host, connection, std::time::Instant::now()),
        );
        s.expanded.insert(super::host_tree::expand_key("a"));
        s.local.hosts.clear();
        s.tick_probes(&mut Vec::new(), cx);
        assert!(s.probes.is_empty());
    });
}

#[gpui::test]
fn tmux_buffer_clipboard_is_an_opt_in_saved_setting(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    assert!(view.read_with(ui, |s, _| {
        !s.local.preferences.desktop_tmux_buffer_clipboard
    }));
    view.update(ui, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(ui);
    click_id(ui, "settings-nav-terminal");
    for expected in [true, false] {
        scroll_detail_to(&view, ui, "tmux-buffer-clipboard");
        click_id(ui, "tmux-buffer-clipboard");
        let path = view.read_with(ui, |s, _| {
            assert_eq!(s.local.preferences.desktop_tmux_buffer_clipboard, expected);
            s.path.clone()
        });
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["preferences"]["desktopTmuxBufferClipboard"],
            serde_json::Value::Bool(expected)
        );
    }
}

#[gpui::test]
fn scroll_assist_choice_is_saved_and_reaches_pane_terminals(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    assert!(view.read_with(ui, |s, _| {
        s.local.preferences.terminal_scroll_assist == "auto"
    }));
    add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(ui);
    click_id(ui, "settings-nav-terminal");
    for (id, expected) in [
        ("scroll-assist-off", dgl_core::scroll::ScrollAssist::Off),
        ("scroll-assist-on", dgl_core::scroll::ScrollAssist::On),
        ("scroll-assist-auto", dgl_core::scroll::ScrollAssist::Auto),
    ] {
        scroll_detail_to(&view, ui, id);
        click_id(ui, id);
        view.update(ui, |s, cx| s.tick(cx));
        let path = view.read_with(ui, |s, cx| {
            assert_eq!(
                s.local.preferences.terminal_scroll_assist,
                expected.preference()
            );
            assert_eq!(s.tabs[0].terminal.read(cx).scroll_assist, expected);
            s.path.clone()
        });
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["preferences"]["terminalScrollAssist"],
            serde_json::Value::String(expected.preference().into())
        );
    }
}

#[gpui::test]
fn chrome_parts_repaint_for_desktop_changes_not_for_terminal_output(cx: &mut TestAppContext) {
    use super::chrome::Part;
    // Leave the connection task unpolled. A state change would make
    // `Desktop::tick` notify all parts while we count renders.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (view, ui) = setup_with_runtime(cx, Arc::new(runtime));
    let terminal = add_terminal(&view, ui);
    // Sticky modifiers only hold in an active window.
    ui.update(|w, _| w.activate_window());
    redraw(ui);
    ui.run_until_parked();
    let group = view.read_with(ui, |s, _| s.workspace.active);
    let parts = [
        Part::Sidebar,
        Part::GroupHeader(group),
        Part::PaneToolbar(group),
        Part::InputTools,
        Part::StatusBar,
    ];
    let renders = |ui: &mut VisualTestContext| {
        view.read_with(ui, |s, _| parts.map(|part| s.chrome.renders(part)))
    };
    let first = renders(ui);
    assert!(first.iter().all(|n| *n > 0), "{first:?}");
    // The toolbar wraps: its cached view takes the height the first frame measured.
    let toolbar = view.read_with(ui, |s, _| s.chrome.toolbar_heights[&group]);
    let selector: &'static str = Box::leak(
        format!("tmux-toolbar-{}", view.read_with(ui, |s, _| s.tabs[0].id)).into_boxed_str(),
    );
    assert_eq!(ui.debug_bounds(selector).unwrap().size.height, toolbar);
    // Terminal output repaints the window but none of the chrome.
    for _ in 0..3 {
        terminal.update(ui, |_, cx| cx.notify());
        ui.run_until_parked();
    }
    assert_eq!(renders(ui), first);
    // The shortcut bar follows the terminal's sticky modifiers, which do not notify
    // `Desktop`; the other parts stay.
    terminal.update(ui, |t, cx| {
        t.shortcut(
            dgl_core::input::TerminalShortcut::Modifier(dgl_core::input::Modifier::Ctrl),
            cx,
        )
    });
    ui.run_until_parked();
    assert!(terminal.read_with(ui, |t, cx| t.modifiers(cx).control));
    let sticky = renders(ui);
    assert_eq!(sticky[3], first[3] + 1);
    assert_eq!(
        (sticky[0], sticky[1], sticky[4]),
        (first[0], first[1], first[4])
    );
    // A palette that changes while rendering (no notification) repaints every part.
    view.update(ui, |s, _| {
        s.local.preferences.theme = if s.palette == super::theme::Palette::new(true) {
            "light".into()
        } else {
            "dark".into()
        };
    });
    terminal.update(ui, |_, cx| cx.notify());
    ui.run_until_parked();
    let themed = renders(ui);
    assert_eq!(themed, sticky.map(|n| n + 1), "theme change for {parts:?}");
    // Any `Desktop` change repaints them.
    view.update(ui, |_, cx| cx.notify());
    ui.run_until_parked();
    let notified = renders(ui);
    assert_eq!(
        notified,
        themed.map(|n| n + 1),
        "desktop notification for {parts:?}"
    );
    // A group that is gone leaves no view or measurement behind.
    view.update(ui, |s, cx| {
        assert!(
            s.workspace
                .split(group, super::workspace::Axis::Horizontal, 1600., 1000.)
        );
        cx.notify();
    });
    ui.run_until_parked();
    let second = view.read_with(ui, |s, _| s.workspace.active);
    assert_ne!(second, group);
    assert!(view.read_with(ui, |s, _| s.chrome.renders(Part::GroupHeader(second))) > 0);
    view.update(ui, |s, cx| {
        s.workspace.merge(second);
        cx.notify();
    });
    ui.run_until_parked();
    view.read_with(ui, |s, _| {
        let gone = [group, second]
            .into_iter()
            .find(|id| !s.workspace.groups.contains_key(id))
            .unwrap();
        assert_eq!(s.chrome.renders(Part::GroupHeader(gone)), 0);
        assert!(!s.chrome.toolbar_heights.contains_key(&gone));
    });
}

fn agent_status_snapshot() -> dgl_core::agent::Snapshot {
    use dgl_core::agent::{
        AccountInfo, Agent, AgentStatus, CacheUsage, ContextPart, ContextUsage, LivePhase,
        ModelInfo, Observation, Snapshot, UsageLimit, now_ms,
    };
    let now = now_ms();
    let observation = |pane: &str, agent, status| Observation {
        session: "$1".into(),
        window: "@1".into(),
        pane: pane.into(),
        run: format!("run{pane}"),
        actor: "parent".into(),
        agent,
        last: None,
        phase: Default::default(),
        phase_seq: 0,
        supported: vec![],
        status,
    };
    let part = |category: &str, tokens| ContextPart {
        category: category.into(),
        name: None,
        tokens: Some(tokens),
        kind: None,
    };
    let claude = AgentStatus {
        at: Some(now),
        sources: vec!["mod".into(), "hook".into()],
        model: Some(ModelInfo {
            id: Some("claude-opus".into()),
            name: Some("Opus 4.x".into()),
        }),
        effort: Some("high".into()),
        thinking: Some(true),
        context: Some(ContextUsage {
            used: Some(84_000),
            size: Some(200_000),
            percent: Some(42.),
            compact_percent: Some(85.),
            breakdown: vec![
                part("system_prompt", 3_000),
                part("messages", 60_000),
                part("free", 116_000),
            ],
            breakdown_total: Some(84_000),
            breakdown_window: Some(200_000),
        }),
        cache: Some(CacheUsage {
            input: Some(1_200),
            read: Some(80_000),
            write: Some(2_800),
            output: Some(900),
            ttl: Some("5m".into()),
            last_at: Some(now - 60_000),
            hit_ratio: None,
        }),
        cost_usd: Some(1.23),
        account: Some(AccountInfo {
            kind: Some("subscription".into()),
            plan: Some("max".into()),
            key: Some("a".repeat(64)),
        }),
        limits: vec![
            UsageLimit {
                id: "five_hour".into(),
                used_percent: Some(63.),
                resets_at: Some(now / 1000 + 7_500),
                ..Default::default()
            },
            UsageLimit {
                id: "seven_day".into(),
                used_percent: Some(95.),
                resets_at: Some(now / 1000 + 4 * 86_400),
                ..Default::default()
            },
        ],
        limits_at: None,
        context_at: Some(now),
        alert: None,
    };
    Snapshot {
        valid: true,
        observed_at: now,
        foreground_runs: [("%1".into(), "run%1".into()), ("%2".into(), "run%2".into())].into(),
        observations: vec![
            Observation {
                phase: LivePhase::Working,
                ..observation("%1", Agent::Claude, Some(claude))
            },
            observation("%2", Agent::Codex, None),
        ],
        ..Default::default()
    }
}

#[gpui::test]
fn agent_status_chip_fits_and_opens_details(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let terminal = add_terminal(&view, ui);
    view.update(ui, |s, cx| {
        let mut snapshot = agent_status_snapshot();
        snapshot.observations[0].phase = Default::default();
        snapshot.observations[0].status = None;
        s.agents.hud.snapshot = Some(("$1".into(), "%1".into(), snapshot));
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("agent-status-chip").is_none());
    assert!(ui.debug_bounds("agent-status-panel").is_none());
    view.update(ui, |s, cx| {
        s.agents.hud.snapshot = Some(("$1".into(), "%1".into(), agent_status_snapshot()));
        cx.notify();
    });
    for width in [420., 640., 1200.] {
        ui.simulate_resize(gpui::size(px(width), px(800.)));
        redraw(ui);
        let bar = ui.debug_bounds("status-bar").unwrap();
        let status = ui.debug_bounds("connection-status").unwrap();
        let chip = ui.debug_bounds("agent-status-chip").unwrap();
        let actions = ui.debug_bounds("status-actions").unwrap();
        assert_eq!(bar.size.height, px(28.));
        assert_eq!(actions.right(), bar.right() - px(16.));
        assert!(status.right() <= chip.left(), "{width}");
        assert!(chip.right() <= actions.left(), "{width}");
        assert!(chip.top() >= bar.top() && chip.bottom() <= bar.bottom());
        assert_eq!(chip.size.height, px(24.));
        assert!(chip.size.width > px(28.));
    }
    // Opening the icon shows the session's detailed status and preserves terminal focus on close.
    ui.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    let chip = ui.debug_bounds("agent-status-chip").unwrap();
    ui.simulate_click(chip.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| matches!(s.dialog, Some(Dialog::AgentStatus))));
    let popover = ui.debug_bounds("agent-status-popover").unwrap();
    assert!(popover.bottom() <= chip.top());
    assert!(popover.left() >= px(0.) && popover.right() <= px(1200.));
    for selector in [
        "agent-status-limit-five_hour",
        "agent-status-limit-seven_day",
        "agent-status-context-gauge",
        "agent-status-breakdown",
        "agent-status-cache",
    ] {
        assert!(ui.debug_bounds(selector).is_some(), "{selector}");
    }
    // The breakdown is its own setting: it stays without the context figures, which leave
    // the popover. The popover opens above the chip, so its rows keep their distance from
    // the bottom; debug bounds outlive removed elements, so the popover's height is the
    // proof: it shrinks once without the figures and again without the breakdown.
    let with_figures = ui.debug_bounds("agent-status-popover").unwrap();
    let set = |ui: &mut VisualTestContext, context: bool, breakdown: bool| {
        view.update(ui, |s, cx| {
            s.local.preferences.agent_status.context = context;
            s.local.preferences.agent_status.breakdown = breakdown;
            cx.notify();
        });
        redraw(ui);
        ui.debug_bounds("agent-status-popover").unwrap()
    };
    let alone = set(ui, false, true);
    let neither = set(ui, false, false);
    assert!(
        neither.size.height < alone.size.height && alone.size.height < with_figures.size.height,
        "{neither:?} {alone:?} {with_figures:?}"
    );
    assert_eq!(alone.bottom(), with_figures.bottom());
    set(ui, true, true);
    cx_input_is_blocked(ui, &terminal);
    ui.simulate_keystrokes("escape");
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    assert!(ui.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    // Turning the status-bar place off removes the chip; the bar keeps its layout.
    view.update(ui, |s, cx| {
        s.local.preferences.agent_status.status_bar = false;
        cx.notify();
    });
    redraw(ui);
    let status = ui.debug_bounds("connection-status").unwrap();
    let actions = ui.debug_bounds("status-actions").unwrap();
    assert!((f32::from(actions.left() - status.right())).abs() <= 1.);
}

fn cx_input_is_blocked(ui: &mut VisualTestContext, terminal: &Entity<Terminal>) {
    ui.simulate_keystrokes("a");
    ui.simulate_input("차단");
    redraw(ui);
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}

#[gpui::test]
fn agent_status_sidebar_panel_folds_and_settings_toggle_fields(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    add_terminal(&view, ui);
    ui.simulate_resize(gpui::size(px(1200.), px(800.)));
    view.update(ui, |s, cx| {
        s.local.preferences.agent_status.right_sidebar = false;
        let mut snapshot = agent_status_snapshot();
        let mut previous = snapshot.observations[0].clone();
        previous.run = "older-claude".into();
        previous.status.as_mut().unwrap().at = Some(dgl_core::agent::now_ms() - 7_200_000);
        snapshot.observations.insert(0, previous);
        snapshot.observations[2].phase = dgl_core::agent::LivePhase::Working;
        let mut outside = snapshot.observations[0].clone();
        outside.session = "$2".into();
        outside.pane = "%3".into();
        outside.run = "outside".into();
        snapshot
            .foreground_runs
            .insert("%3".into(), outside.run.clone());
        snapshot.observations.push(outside);
        s.agents.hud.snapshot = Some(("$1".into(), "%1".into(), snapshot));
        cx.notify();
    });
    redraw(ui);
    let sidebar = ui.debug_bounds("session-sidebar").unwrap();
    let panel = ui.debug_bounds("agent-status-panel").unwrap();
    let hosts = ui.debug_bounds("host-section").unwrap();
    assert!(panel.top() >= hosts.bottom());
    assert!(panel.bottom() <= sidebar.bottom() && panel.right() <= sidebar.right());
    let bounds = ui.debug_bounds("agent-status-run%1-parent").unwrap();
    assert!(bounds.left() >= panel.left() && bounds.right() <= panel.right());
    assert!(ui.debug_bounds("agent-status-run%2-parent").is_none());
    assert!(
        ui.debug_bounds("agent-status-older-claude-parent")
            .is_none()
    );
    assert!(ui.debug_bounds("agent-status-outside-parent").is_none());
    assert!(ui.debug_bounds("agent-status-limit-five_hour").is_some());
    assert!(ui.debug_bounds("agent-status-limit-seven_day").is_some());
    let divider = ui.debug_bounds("agent-status-resize").unwrap().center();
    let moved = gpui::point(divider.x, divider.y - px(75.));
    ui.simulate_mouse_down(divider, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_move(moved, gpui::MouseButton::Left, Modifiers::default());
    ui.simulate_mouse_up(moved, gpui::MouseButton::Left, Modifiers::default());
    redraw(ui);
    let resized = ui.debug_bounds("agent-status-panel").unwrap();
    let hosts_after = ui.debug_bounds("host-section").unwrap();
    assert!(resized.size.height > panel.size.height + px(55.));
    assert!(hosts_after.size.height < hosts.size.height - px(55.));
    let saved = view.read_with(ui, |s, _| {
        dgl_core::model::LocalState::read(&s.path).unwrap()
    });
    assert!(
        saved
            .preferences
            .agent_status
            .sidebar_height_percent
            .is_some()
    );
    let open = resized.size.height;
    let toggle = ui.debug_bounds("agent-status-toggle").unwrap();
    ui.simulate_click(toggle.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.agents.hud.collapsed));
    let folded = ui.debug_bounds("agent-status-panel").unwrap();
    assert!(folded.size.height < open);
    assert_eq!(folded.bottom(), sidebar.bottom());
    // The header also opens a larger view of the same tab.
    let toggle = ui.debug_bounds("agent-status-toggle").unwrap();
    ui.simulate_click(toggle.center(), Modifiers::default());
    redraw(ui);
    assert!(!view.read_with(ui, |s, _| s.agents.hud.collapsed));
    assert_eq!(
        ui.debug_bounds("agent-status-panel").unwrap().size.height,
        open
    );
    let expand = ui.debug_bounds("agent-status-open").unwrap();
    ui.simulate_click(expand.center(), Modifiers::default());
    redraw(ui);
    view.read_with(ui, |s, _| {
        assert!(matches!(s.dialog, Some(Dialog::AgentStatus)));
        assert!(s.agents.hud.from_sidebar);
    });
    assert!(ui.debug_bounds("agent-status-popover").is_some());
    assert!(
        ui.debug_bounds("agent-status-older-claude-parent")
            .is_none()
    );
    assert!(ui.debug_bounds("agent-status-run%2-parent").is_none());
    assert!(ui.debug_bounds("agent-status-outside-parent").is_none());
    let close = ui.debug_bounds("close-agent-status").unwrap();
    ui.simulate_click(close.center(), Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    view.update(ui, |s, cx| {
        let (session, pane, _) = s.agents.hud.snapshot.as_mut().unwrap();
        *session = "$2".into();
        *pane = "%3".into();
        cx.notify();
    });
    redraw(ui);
    assert!(ui.debug_bounds("agent-status-outside-parent").is_some());
    // Changing a displayed field saves it on this device.
    view.update(ui, |s, cx| {
        s.dialog = Some(Dialog::Settings);
        cx.notify();
    });
    redraw(ui);
    click_id(ui, "settings-nav-agents");
    scroll_detail_to(&view, ui, "agent-status-setting-9");
    click_id(ui, "agent-status-setting-9");
    let path = view.read_with(ui, |s, _| {
        assert!(s.local.preferences.agent_status.cost);
        s.path.clone()
    });
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["preferences"]["agentStatus"]["cost"], true);
    // Hiding the panel leaves the host list to the sidebar's bottom.
    view.update(ui, |s, cx| {
        s.dialog = None;
        s.local.preferences.agent_status.sidebar = false;
        cx.notify();
    });
    redraw(ui);
    let hosts = ui.debug_bounds("host-section").unwrap();
    assert_eq!(hosts.bottom(), sidebar.bottom());
}

#[gpui::test]
fn agent_status_right_sidebar_keeps_its_width_and_yields_to_narrow_windows(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1200.), px(800.)));
    redraw(ui);
    // Nothing to describe before the first tab.
    assert!(ui.debug_bounds("agent-sidebar").is_none());
    add_terminal(&view, ui);
    redraw(ui);
    // The default place is the right edge, reserved before any CLI is observed.
    let idle = ui.debug_bounds("agent-sidebar").unwrap();
    let tools = ui.debug_bounds("terminal-input-tools").unwrap();
    assert_eq!((idle.right(), idle.size.width), (px(1200.), px(272.)));
    assert_eq!(tools.right(), idle.left());
    assert!(ui.debug_bounds("agent-sidebar-empty").is_some());
    view.update(ui, |s, cx| {
        s.agents.hud.snapshot = Some(("$1".into(), "%1".into(), agent_status_snapshot()));
        cx.notify();
    });
    redraw(ui);
    let shown = ui.debug_bounds("agent-sidebar").unwrap();
    assert_eq!(shown, idle);
    let details = ui.debug_bounds("agent-status-run%1-parent").unwrap();
    assert!(details.left() >= shown.left() && details.right() <= shown.right());
    // The host list has its whole sidebar back.
    assert!(ui.debug_bounds("agent-status-panel").is_none());
    assert_eq!(
        ui.debug_bounds("host-section").unwrap().bottom(),
        ui.debug_bounds("session-sidebar").unwrap().bottom()
    );
    // The larger view opens inside the window, then folding returns the width.
    click_id(ui, "agent-status-open");
    let popover = ui.debug_bounds("agent-status-popover").unwrap();
    assert!(popover.left() >= px(0.) && popover.right() <= px(1200.));
    assert!(popover.top() >= px(0.) && popover.bottom() <= px(800.));
    click_id(ui, "close-agent-status");
    click_id(ui, "agent-status-toggle");
    let folded = ui.debug_bounds("agent-sidebar").unwrap();
    assert_eq!((folded.right(), folded.size.width), (px(1200.), px(36.)));
    assert_eq!(
        ui.debug_bounds("terminal-input-tools").unwrap().right(),
        folded.left()
    );
    click_id(ui, "agent-status-toggle");
    assert_eq!(ui.debug_bounds("agent-sidebar").unwrap(), shown);
    // 288 + 480 + 272: one pixel less moves the panel under the host list.
    for (width, right) in [(1040., true), (1039., false), (1040., true)] {
        ui.simulate_resize(gpui::size(px(width), px(800.)));
        redraw(ui);
        assert_eq!(view.read_with(ui, |s, _| s.agents.hud.right), right);
        let tools = ui.debug_bounds("terminal-input-tools").unwrap();
        let hosts = ui.debug_bounds("host-section").unwrap();
        let sidebar = ui.debug_bounds("session-sidebar").unwrap();
        assert_eq!(
            tools.right(),
            px(width) - px(if right { 272. } else { 0. }),
            "{width}"
        );
        assert_eq!(hosts.bottom() == sidebar.bottom(), right, "{width}");
    }
    // The setting moves the panel back to the left and stays on this device.
    view.update(ui, |s, cx| {
        s.open_settings(SettingsCategory::Agents);
        cx.notify();
    });
    redraw(ui);
    scroll_detail_to(&view, ui, "agent-status-setting-10");
    click_id(ui, "agent-status-setting-10");
    let path = view.read_with(ui, |s, _| {
        assert!(!s.local.preferences.agent_status.right_sidebar);
        assert!(!s.agents.hud.right);
        s.path.clone()
    });
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["preferences"]["agentStatus"]["rightSidebar"], false);
    let panel = ui.debug_bounds("agent-status-panel").unwrap();
    assert!(panel.right() <= ui.debug_bounds("session-sidebar").unwrap().right());
}

#[gpui::test]
fn settings_nav_switches_categories_keeps_nav_focus_and_resets_detail_scroll(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, cx| {
        s.open_settings(SettingsCategory::General);
        cx.notify();
    });
    redraw(ui);
    // A fresh dialog focuses its close button; the categories come next in the ring.
    assert!(is_focused(&view, ui, "cancel-dialog"));
    ui.simulate_keystrokes("tab");
    assert!(is_focused(&view, ui, "settings-nav-general"));
    ui.simulate_keystrokes("shift-tab");
    assert!(is_focused(&view, ui, "cancel-dialog"));
    click_id(ui, "settings-nav-agents");
    let scrolled = scroll_detail_to(&view, ui, "agent-status-setting-9");
    assert!(scrolled.y < px(0.), "the agents page scrolls");
    assert!(is_focused(&view, ui, "settings-nav-agents"));
    for category in [
        SettingsCategory::Shortcuts,
        SettingsCategory::Power,
        SettingsCategory::Agents,
    ] {
        let nav: &'static str = category.nav_id();
        click_id(ui, nav);
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::Settings)));
            assert_eq!(s.settings.category, category);
            assert_eq!(s.modal.scroll.offset(), point(px(0.), px(0.)));
        });
        assert!(is_focused(&view, ui, nav), "{nav}");
    }
    // Clicking the shown category keeps its page and scroll.
    let scrolled = scroll_detail_to(&view, ui, "agent-status-setting-9");
    click_id(ui, "settings-nav-agents");
    view.read_with(ui, |s, _| assert_eq!(s.modal.scroll.offset(), scrolled));
}

#[gpui::test]
fn settings_categories_render_only_their_controls(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    view.update(ui, |s, _| {
        s.local
            .trust
            .insert("fixture:22".into(), "SHA256:fixture".into());
    });
    // Controls by focus id: debug bounds outlive removed elements.
    let table: [(SettingsCategory, &[&str]); SettingsCategory::ALL.len()] = [
        (
            SettingsCategory::General,
            &[
                "language-system",
                "theme-dark",
                "accent-custom",
                "apply-accent",
                "show-all-hierarchy",
                "sftp-open-limit-1",
                "sftp-open-limit--1",
            ],
        ),
        (
            SettingsCategory::Terminal,
            &[
                "font-size-1",
                "composer-limit-1",
                "terminal-font",
                "scroll-assist-auto",
                "tmux-buffer-clipboard",
            ],
        ),
        (
            SettingsCategory::Shortcuts,
            &[
                "shortcut-drag-Ctrl",
                "shortcut-setting-Ctrl",
                "reset-shortcuts",
            ],
        ),
        (SettingsCategory::Power, &["power-saving-off"]),
        (SettingsCategory::Presets, &["preset-add"]),
        (SettingsCategory::Agents, &["notification-setting-0"]),
        (
            SettingsCategory::Launch,
            &["launch-bypass-edit-Claude", "launch-option-add-Grok"],
        ),
        (
            SettingsCategory::Sync,
            &["export-settings", "import-settings", "sync-folder"],
        ),
        (SettingsCategory::Security, &["forget-fixture:22"]),
        (
            SettingsCategory::About,
            &["about-website", "about-repository"],
        ),
    ];
    for (category, controls) in &table {
        view.update(ui, |s, cx| {
            s.open_settings(*category);
            cx.notify();
        });
        redraw(ui);
        view.read_with(ui, |s, _| {
            assert!(s.modal.built("cancel-dialog"));
            for id in [
                "decorations-auto",
                "decorations-always",
                "decorations-never",
            ] {
                assert_eq!(
                    s.modal.built(id),
                    cfg!(target_os = "linux") && *category == SettingsCategory::General
                );
            }
            for nav in SettingsCategory::ALL {
                assert!(s.modal.built(nav.nav_id()), "{}", nav.nav_id());
            }
            for i in 0..=10 {
                let id = format!("agent-status-setting-{i}");
                assert_eq!(
                    s.modal.built(&id),
                    *category == SettingsCategory::Agents,
                    "{id} on {category:?}"
                );
            }
            for (other, ids) in &table {
                for &id in *ids {
                    assert_eq!(s.modal.built(id), other == category, "{id} on {category:?}");
                }
            }
        });
        if *category == SettingsCategory::About {
            let body = ui.debug_bounds("dialog-body").unwrap();
            for &link in *controls {
                let bounds = ui.debug_bounds(link).unwrap();
                assert!(bounds.left() >= body.left() && bounds.right() <= body.right());
            }
        }
    }
    // Rows without controls are on their own pages too.
    for (category, id) in [
        (SettingsCategory::Terminal, "scrollback-setting"),
        (SettingsCategory::Shortcuts, "settings-group-app-shortcuts"),
        (SettingsCategory::Security, "settings-storage"),
    ] {
        view.update(ui, |s, cx| {
            s.open_settings(category);
            cx.notify();
        });
        redraw(ui);
        let page: &'static str =
            Box::leak(format!("settings-page-{}", category.id()).into_boxed_str());
        let page = ui.debug_bounds(page).unwrap();
        let row = ui.debug_bounds(id).unwrap();
        assert!(
            row.top() >= page.top() && row.bottom() <= page.bottom(),
            "{id}"
        );
    }
}

#[gpui::test]
fn synced_marks_appear_only_on_shared_settings_while_a_sync_file_is_attached(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    let pages = [
        (
            SettingsCategory::General,
            &["synced-theme", "synced-accent"][..],
        ),
        (
            SettingsCategory::Terminal,
            &["synced-font-size", "synced-scrollback"][..],
        ),
        (
            SettingsCategory::Agents,
            &[
                "synced-notification-setting-0",
                "synced-notification-setting-1",
                "synced-notification-setting-2",
            ][..],
        ),
        (
            SettingsCategory::Launch,
            &["synced-claude", "synced-codex", "synced-agy", "synced-grok"][..],
        ),
    ];
    let show = |ui: &mut VisualTestContext, category: SettingsCategory| {
        view.update(ui, |s, cx| {
            s.open_settings(category);
            cx.notify();
        });
        redraw(ui);
    };
    // Debug bounds outlive removed elements, so check the detached state first.
    for (category, ids) in pages {
        show(ui, category);
        for id in ids {
            assert!(ui.debug_bounds(id).is_none(), "{id} while detached");
        }
    }
    show(ui, SettingsCategory::Launch);
    assert!(ui.debug_bounds("launch-plaintext-warning").is_some());
    view.update(ui, |s, _| {
        let file = s.path.with_file_name("dgl-sync.json");
        let store = s.path.with_file_name("cloud-sync.json");
        s.cloud_sync.attach_for_test(file, &store);
    });
    for (category, ids) in pages {
        show(ui, category);
        for id in ids {
            assert!(ui.debug_bounds(id).is_some(), "{id} while attached");
        }
    }
    // Language, font family and OS notifications stay on this device.
    for id in [
        "synced-language",
        "synced-terminal-font",
        "synced-notification-setting-3",
    ] {
        assert!(ui.debug_bounds(id).is_none(), "{id}");
    }
}

#[gpui::test]
fn settings_nav_is_fixed_and_narrow_windows_stack_it_above_the_detail(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1200.), px(800.)));
    view.update(ui, |s, cx| {
        s.open_settings(SettingsCategory::Agents);
        cx.notify();
    });
    redraw(ui);
    let nav = ui.debug_bounds("settings-nav").unwrap();
    let body = ui.debug_bounds("dialog-body").unwrap();
    let general = ui.debug_bounds("settings-nav-general").unwrap();
    assert!(nav.right() <= body.left());
    assert!(nav.top() <= body.top() + px(1.) && nav.bottom() >= body.bottom() - px(1.));
    let panel = ui.debug_bounds("dialog-panel").unwrap();
    assert_eq!(panel.size.width, px(crate::settings_ui::PANEL_WIDTH));
    scroll_detail_to(&view, ui, "agent-status-setting-9");
    assert!(view.read_with(ui, |s, _| s.modal.scroll.offset().y < px(0.)));
    assert_eq!(ui.debug_bounds("settings-nav").unwrap(), nav);
    assert_eq!(ui.debug_bounds("settings-nav-general").unwrap(), general);
    // The panel keeps its height when the category changes.
    click_id(ui, "settings-nav-power");
    assert_eq!(ui.debug_bounds("dialog-panel").unwrap(), panel);
    for (width, height) in [(640., 480.), (400., 300.)] {
        ui.simulate_resize(gpui::size(px(width), px(height)));
        redraw(ui);
        let nav = ui.debug_bounds("settings-nav").unwrap();
        let body = ui.debug_bounds("dialog-body").unwrap();
        let panel = ui.debug_bounds("dialog-panel").unwrap();
        assert!(nav.bottom() <= body.top(), "{width}x{height}");
        assert!(body.size.height > px(0.), "{width}x{height}");
        assert!(nav.left() >= panel.left() && nav.right() <= panel.right());
        assert!(body.left() >= panel.left() && body.right() <= panel.right());
        assert!(panel.left() >= px(0.) && panel.right() <= px(width));
        assert!(panel.top() >= px(0.) && panel.bottom() <= px(height));
        let close = ui.debug_bounds("cancel-dialog").unwrap();
        assert!(close.top() >= body.bottom() && close.bottom() <= panel.bottom());
        // The strip scrolls sideways instead of wrapping.
        let first = ui.debug_bounds("settings-nav-general").unwrap();
        let second = ui.debug_bounds("settings-nav-terminal").unwrap();
        assert_eq!(first.top(), second.top());
    }
}

#[gpui::test]
fn tab_reveals_each_settings_category_in_the_navigation_scroll(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    // A narrow strip and a wide but short column both hide later categories.
    for (width, height) in [(400., 300.), (640., 480.), (1200., 420.)] {
        ui.simulate_resize(gpui::size(px(width), px(height)));
        view.update(ui, |s, cx| {
            s.open_settings(SettingsCategory::General);
            cx.notify();
        });
        redraw(ui);
        assert!(is_focused(&view, ui, "cancel-dialog"), "{width}x{height}");
        let about = ui.debug_bounds("settings-nav-about").unwrap();
        let nav = ui.debug_bounds("settings-nav").unwrap();
        assert!(
            about.right() > nav.right() || about.bottom() > nav.bottom(),
            "{width}x{height}: the last category starts hidden"
        );
        for category in SettingsCategory::ALL {
            ui.simulate_keystrokes("tab");
            redraw(ui);
            let id = category.nav_id();
            assert!(is_focused(&view, ui, id), "{width}x{height} {id}");
            let nav = ui.debug_bounds("settings-nav").unwrap();
            let item = ui.debug_bounds(id).unwrap();
            assert!(
                item.left() >= nav.left()
                    && item.right() <= nav.right()
                    && item.top() >= nav.top()
                    && item.bottom() <= nav.bottom(),
                "{width}x{height} {id} {item:?} {nav:?}"
            );
        }
        // Revealing a category leaves the detail scroll alone.
        view.read_with(ui, |s, _| {
            assert_eq!(s.modal.scroll.offset(), point(px(0.), px(0.)))
        });
        ui.simulate_keystrokes("escape");
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.dialog.is_none()));
    }
}

#[gpui::test]
fn terminal_font_and_launch_editor_return_to_their_category_entry(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(gpui::size(px(1200.), px(560.)));
    view.update(ui, |s, cx| {
        s.open_settings(SettingsCategory::Terminal);
        cx.notify();
    });
    redraw(ui);
    let saved = scroll_detail_to(&view, ui, "terminal-font");
    for back in [
        "escape",
        "terminal-font-back",
        "cancel-dialog",
        "settings-nav-terminal",
    ] {
        click_id(ui, "terminal-font");
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::TerminalFont)))
        });
        // The navigation stays, with the terminal category still selected.
        assert!(ui.debug_bounds("settings-nav-terminal").is_some());
        assert!(ui.debug_bounds("terminal-font-preview").is_some());
        assert!(!view.read_with(ui, |s, _| s.modal.built("font-size-1")));
        if back == "escape" {
            ui.simulate_keystrokes("escape");
            redraw(ui);
        } else {
            click_id(ui, back);
        }
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::Settings)), "{back}");
            assert_eq!(s.settings.category, SettingsCategory::Terminal);
            assert_eq!(s.modal.scroll.offset(), saved, "{back}");
        });
        assert!(is_focused(&view, ui, "terminal-font"), "{back}");
    }
    // Another category from the font list starts at its top.
    click_id(ui, "terminal-font");
    click_id(ui, "settings-nav-power");
    view.read_with(ui, |s, _| {
        assert!(matches!(s.dialog, Some(Dialog::Settings)));
        assert_eq!(s.settings.category, SettingsCategory::Power);
    });
    click_id(ui, "settings-nav-launch");
    let saved = scroll_detail_to(&view, ui, "launch-option-add-Grok");
    assert!(saved.y < px(0.));
    for back in ["escape", "cancel-dialog", "save-launch-editor"] {
        click_id(ui, "launch-option-add-Grok");
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::LaunchEditor(_))))
        });
        match back {
            "escape" => {
                ui.simulate_keystrokes("escape");
                redraw(ui);
            }
            "save-launch-editor" => {
                ui.simulate_input("Option");
                ui.simulate_keystrokes("tab tab");
                ui.simulate_input("--flag");
                redraw(ui);
                click_id(ui, back);
            }
            _ => click_id(ui, back),
        }
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::Settings)), "{back}");
            assert_eq!(s.settings.category, SettingsCategory::Launch);
            // A saved option adds a row above the entry, which is then revealed.
            if back == "save-launch-editor" {
                assert!(s.modal.scroll.offset().y <= saved.y);
            } else {
                assert_eq!(s.modal.scroll.offset(), saved, "{back}");
            }
        });
        assert!(is_focused(&view, ui, "launch-option-add-Grok"), "{back}");
        redraw(ui);
        let body = ui.debug_bounds("dialog-body").unwrap();
        let entry = ui.debug_bounds("launch-option-add-Grok").unwrap();
        assert!(
            entry.top() >= body.top() && entry.bottom() <= body.bottom(),
            "{back} {entry:?} {body:?}"
        );
    }
    view.read_with(ui, |s, _| {
        let options = &s.agent_launch(dgl_core::agent::Agent::Grok).options;
        assert_eq!(options.last().unwrap().value, "--flag");
    });
}

#[gpui::test]
fn settings_reopen_on_general_and_escape_closes_from_any_category(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    let terminal = add_terminal(&view, ui);
    redraw(ui);
    ui.update(|w, cx| w.focus(&terminal.focus_handle(cx)));
    for category in SettingsCategory::ALL {
        click_id(ui, "settings");
        view.read_with(ui, |s, _| {
            assert!(matches!(s.dialog, Some(Dialog::Settings)));
            assert_eq!(s.settings.category, SettingsCategory::General);
        });
        assert!(is_focused(&view, ui, "cancel-dialog"));
        assert!(ui.debug_bounds("language-system").is_some());
        if category != SettingsCategory::General {
            click_id(ui, category.nav_id());
            assert!(is_focused(&view, ui, category.nav_id()));
        }
        view.read_with(ui, |s, _| assert_eq!(s.settings.category, category));
        terminal.read_with(ui, |t, _| assert!(!t.enabled));
        cx_input_is_blocked(ui, &terminal);
        ui.simulate_keystrokes("escape");
        redraw(ui);
        view.read_with(ui, |s, _| assert!(s.dialog.is_none(), "{category:?}"));
        terminal.read_with(ui, |t, _| assert!(t.enabled));
        assert!(ui.update(|w, cx| terminal.focus_handle(cx).is_focused(w)));
    }
    assert!(terminal.read_with(ui, |t, cx| t.captured_inputs(cx).is_empty()));
}
