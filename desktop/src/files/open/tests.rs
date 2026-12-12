use super::{
    Arc, AuthKind, Browser, CopyRequest, Credential, Dialog, Duration, Job, Progress, sftp,
};
use crate::files::tests::{click, files_tab, listing};
use crate::ui_tests::{redraw, setup};
use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext,
    VisualTestContext, px, size,
};
use std::fs;

#[gpui::test]
fn general_settings_save_the_local_open_limit_and_stop_at_zero(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1180.), px(900.)));
    view.update(ui, |s, cx| {
        s.open_settings(crate::settings::SettingsCategory::General);
        cx.notify();
    });
    redraw(ui);
    view.update(ui, |s, cx| {
        s.modal.scroll.set_offset(gpui::point(px(0.), px(-2000.)));
        cx.notify();
    });
    redraw(ui);
    click(ui, "sftp-open-limit-1");
    view.update(ui, |s, _| {
        let saved = super::LocalState::decode(&fs::read(&s.path).unwrap()).unwrap();
        assert_eq!(saved.preferences.desktop_sftp_open_limit_mb, 6);
        s.local.preferences.desktop_sftp_open_limit_mb = 1;
    });
    click(ui, "sftp-open-limit--1");
    click(ui, "sftp-open-limit--1");
    assert_eq!(
        view.read_with(ui, |s, _| s.local.preferences.desktop_sftp_open_limit_mb),
        0
    );
}

fn double_click(ui: &mut VisualTestContext, position: Point<Pixels>, modifiers: Modifiers) {
    ui.simulate_click(position, modifiers);
    ui.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers,
        click_count: 2,
        first_mouse: false,
    });
    ui.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers,
        click_count: 2,
    });
    redraw(ui);
}

#[gpui::test]
fn double_click_requires_a_regular_file_within_the_limit_and_explicit_confirmation(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1200.), px(800.)));
    let id = view.update(ui, |s, cx| {
        let (_, id) = files_tab(s, cx);
        let mut folder = listing(
            "/work",
            &[("note.txt", false, true), ("link", false, false)],
        );
        folder.entries[0].size = Some(5 * 1024 * 1024);
        folder.entries[1].size = Some(10);
        s.files.get_mut(&id).unwrap().folders.listing = folder;
        id
    });
    redraw(ui);
    let position = ui.debug_bounds("file-row-/work/note.txt").unwrap().center();
    let link = ui.debug_bounds("file-row-/work/link").unwrap().center();
    let plain = Modifiers::default();
    ui.simulate_click(position, plain);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    double_click(ui, link, plain);
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    double_click(
        ui,
        position,
        Modifiers {
            control: true,
            ..plain
        },
    );
    assert!(view.read_with(ui, |s, _| s.dialog.is_none()));
    double_click(ui, position, plain);
    view.read_with(ui, |s, _| {
        let Some(Dialog::OpenFile(open)) = &s.dialog else {
            panic!("expected confirmation")
        };
        assert_eq!(open.source, "/work/note.txt");
        assert!(s.files[&id].jobs.is_empty() && s.downloads.temporary.is_empty());
    });
    click(ui, "cancel-dialog");
    view.update(ui, |s, _| {
        assert!(s.dialog.is_none() && s.files[&id].jobs.is_empty());
        for (limit, size, allowed) in [
            (5, None, false),
            (5, Some(5 * 1024 * 1024 + 1), false),
            (6, Some(5 * 1024 * 1024 + 1), true),
            (0, Some(0), false),
            (1, Some(0), true),
        ] {
            s.local.preferences.desktop_sftp_open_limit_mb = limit;
            s.files.get_mut(&id).unwrap().folders.listing.entries[0].size = size;
            s.request_file_open(id, "/work", "note.txt");
            assert_eq!(s.dialog.take().is_some(), allowed);
        }
    });
    double_click(ui, position, plain);
    view.update(ui, |s, _| {
        assert!(matches!(s.dialog, Some(Dialog::OpenFile(_))));
        s.files.get_mut(&id).unwrap().folders.listing.entries[0].size = Some(1);
    });
    click(ui, "accept-file-open");
    view.read_with(ui, |s, _| {
        assert!(s.dialog.is_none());
        assert!(s.files[&id].jobs.is_empty() && s.downloads.temporary.is_empty());
    });
}

#[gpui::test]
fn transfer_actions_only_use_published_local_names_and_handle_removed_files(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local name.txt");
    fs::write(&path, b"hello").unwrap();
    view.update(ui, |s, cx| {
        let mut job = Job {
            request: CopyRequest {
                upload: false,
                sources: vec!["/work/remote.txt".into(), "/work/pending.txt".into()],
                destination: dir.path().to_str().unwrap().into(),
                name: None,
            },
            transfer: Default::default(),
            progress: Progress {
                files: ["local name.txt", "pending.txt"]
                    .into_iter()
                    .map(|name| sftp::ItemProgress {
                        name: name.into(),
                        ..Default::default()
                    })
                    .collect(),
                copied: vec!["local name.txt".into()],
                completed: 1,
                done: true,
                error: Some("Cancelled".into()),
                ..Default::default()
            },
            staged: false,
            open: None,
            #[cfg(target_os = "macos")]
            promise: None,
        };
        assert_eq!(job.download_path(0).unwrap(), path);
        assert!(job.download_path(1).is_none());
        job.request.upload = true;
        assert!(job.download_path(0).is_none());
        job.request.upload = false;
        job.staged = true;
        assert!(job.download_path(0).is_none());
        job.staged = false;
        job.progress.copied[0] = "../outside".into();
        assert!(job.download_path(0).is_none());
        s.open_download(dir.path(), true, cx);
        s.open_download(&path, false, cx);
        fs::remove_file(&path).unwrap();
        s.open_download(&path, false, cx);
        assert_eq!(s.downloads.opened, [dir.path(), &path]);
    });
}

#[gpui::test]
fn external_drop_requires_a_settled_destination_and_keeps_it_when_browsing(
    cx: &mut TestAppContext,
) {
    let (view, ui) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a"), dir.path().join("b")];
    view.update(ui, |s, cx| {
        let (_, id) = files_tab(s, cx);
        let tab = s.files.get_mut(&id).unwrap();
        assert!(!tab.upload_paths(&paths, &s.runtime));
        tab.folders.listing = listing("/first", &[]);
        tab.busy = Some("files.working");
        assert!(!tab.upload_paths(&paths, &s.runtime));
        tab.busy = None;
        assert!(!tab.upload_paths(&[], &s.runtime));
        assert!(tab.upload_paths(&paths, &s.runtime));
        tab.folders.listing = listing("/second", &[]);
        assert_eq!(tab.jobs.len(), 1);
        let job = &tab.jobs[0];
        assert!(job.request.upload);
        assert_eq!(job.request.destination, "/first");
        assert_eq!(job.request.sources, paths.map(|p| p.display().to_string()));
    });
}

#[gpui::test]
#[ignore = "requires the isolated OpenSSH server from scripts/integration.py"]
fn desktop_sftp_open_round_trip(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1200.), px(800.)));
    let env = |name| std::env::var(name).unwrap();
    let dir = tempfile::tempdir_in(env("DGL_TEST_ROOT")).unwrap();
    let remote = dir.path().to_str().unwrap();
    fs::write(dir.path().join("open.txt"), b"document").unwrap();
    let id = view.update(ui, |s, cx| {
        let (_, id) = files_tab(s, cx);
        let tab = s.files.get_mut(&id).unwrap();
        let mut host = tab.host.clone();
        host.auth = AuthKind::PrivateKey;
        host.port = env("DGL_TEST_PORT").parse().unwrap();
        host.username = env("DGL_TEST_USER");
        let credential = Credential {
            private_key: fs::read_to_string(env("DGL_TEST_KEY_FILE")).unwrap(),
            password: String::new(),
            passphrase: String::new(),
        };
        tab.browser = Arc::new(Browser::new(
            host,
            credential,
            Some(env("DGL_TEST_FINGERPRINT")),
            None,
            None,
        ));
        tab.folders.listing = s
            .runtime
            .block_on(tab.browser.browse(Some(remote)))
            .unwrap();
        // OpenSSH resolves aliases such as /tmp -> /private/tmp on macOS.
        let folder = tab.folders.listing.path.clone();
        s.request_file_open(id, &folder, "open.txt");
        assert!(matches!(s.dialog, Some(Dialog::OpenFile(_))));
        id
    });
    redraw(ui);
    click(ui, "accept-file-open");
    let path = view.update(ui, |s, cx| {
        let job = &s.files[&id].jobs[0];
        let start = std::time::Instant::now();
        while !job.transfer.progress().done {
            assert!(start.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(job.transfer.progress().error, None);
        s.tick_files(cx);
        s.tick_files(cx);
        let path = s.files[&id].jobs[0].download_path(0).unwrap();
        assert_eq!(s.downloads.opened.as_slice(), std::slice::from_ref(&path));
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(fs::read(&path).unwrap(), b"document");
        path
    });
    redraw(ui);
    click(ui, "open-download-1-0-0");
    click(ui, "open-download-folder-1-0");
    click(ui, "files-clear-finished-1");
    view.update(ui, |s, _| {
        assert!(s.files[&id].jobs.is_empty());
        s.files.remove(&id);
        assert_eq!(s.downloads.opened, [&path, &path, path.parent().unwrap()]);
        assert!(path.exists());
        s.downloads.temporary.clear();
        assert!(!path.exists());
    });
}
