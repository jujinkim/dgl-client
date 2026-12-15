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
    let dir = Arc::new(tempfile::tempdir().unwrap());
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
            temporary: None,
            open: None,
            #[cfg(target_os = "macos")]
            promise: None,
        };
        let file = job.download(0).unwrap();
        assert_eq!(file.path, path);
        assert!(file.temporary.is_none());
        assert!(job.download(1).is_none());
        job.request.upload = true;
        assert!(job.download(0).is_none());
        job.request.upload = false;
        job.temporary = Some(Arc::new(tempfile::tempdir().unwrap()));
        assert!(job.download(0).is_none());
        job.temporary = Some(dir.clone());
        let staged = job.download(0).unwrap();
        assert_eq!(staged.path, path);
        assert!(Arc::ptr_eq(staged.temporary.as_ref().unwrap(), &dir));
        job.temporary = None;
        job.request.destination = "relative".into();
        assert!(job.download(0).is_none());
        job.request.destination = dir.path().to_str().unwrap().into();
        job.progress.copied[0] = "../outside".into();
        assert!(job.download(0).is_none());
        s.open_download(&file, true, cx);
        s.open_download(&file, false, cx);
        fs::remove_file(&path).unwrap();
        s.open_download(&file, false, cx);
        assert_eq!(s.downloads.opened, [dir.path(), &path]);
        assert!(s.downloads.temporary.is_empty());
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

fn wait_for_transfer(job: &Job, ready: impl Fn(&Progress) -> bool) {
    let start = std::time::Instant::now();
    loop {
        let progress = job.transfer.progress();
        assert_eq!(progress.error, None);
        if ready(&progress) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "{progress:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
#[ignore = "requires the isolated OpenSSH server from scripts/integration.py"]
fn desktop_sftp_open_round_trip(cx: &mut TestAppContext) {
    let (view, ui) = setup(cx);
    ui.simulate_resize(size(px(1200.), px(800.)));
    let env = |name| std::env::var(name).unwrap();
    // Keep all three parent columns inside the fixture when a save refreshes the listing.
    let parents = std::path::PathBuf::from(env("DGL_TEST_ROOT")).join("editor/work");
    fs::create_dir_all(&parents).unwrap();
    let dir = tempfile::tempdir_in(parents).unwrap();
    let remote = dir.path().to_str().unwrap();
    fs::write(dir.path().join("open.txt"), b"document").unwrap();
    fs::write(
        dir.path().join("preview.png"),
        include_bytes!("../../../../assets/app-icon/linux-48.png"),
    )
    .unwrap();
    fs::write(dir.path().join("second file.txt"), b"another").unwrap();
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
        s.request_file_open(id, &folder, "preview.png");
        assert!(matches!(s.dialog, Some(Dialog::OpenFile(_))));
        id
    });
    redraw(ui);
    click(ui, "preview-file");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ui.debug_bounds("preview-canvas").is_none() {
        assert!(std::time::Instant::now() < deadline, "preview timed out");
        std::thread::sleep(Duration::from_millis(15));
        redraw(ui);
    }
    click(ui, "preview-in");
    click(ui, "preview-fit");
    click(ui, "cancel-dialog");
    view.update(ui, |s, cx| {
        assert!(
            s.dialog.is_none() && s.files[&id].jobs.is_empty() && s.files[&id].edits.is_empty()
        );
        assert!(s.downloads.opened.is_empty());
        let folder = s.files[&id].folders.listing.path.clone();
        s.request_file_open(id, &folder, "open.txt");
        cx.notify();
    });
    redraw(ui);
    // The in-app editor never launches another app or starts a file watcher.
    click(ui, "edit-file");
    let wait = |ui: &mut VisualTestContext, ready: fn(&super::FileBrowser) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            redraw(ui);
            if view.read_with(ui, |s, _| ready(&s.files[&id])) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "editor timed out");
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    wait(ui, |tab| tab.busy.is_none());
    assert!(ui.debug_bounds("file-editor").is_some());
    view.read_with(ui, |s, _| {
        assert!(s.downloads.opened.is_empty() && s.files[&id].edits.is_empty());
    });
    let key = crate::platform::EDIT_MODIFIER;
    ui.simulate_keystrokes(&format!("{key}-a"));
    ui.simulate_input("new text");
    assert_eq!(fs::read(dir.path().join("open.txt")).unwrap(), b"document");
    ui.simulate_keystrokes(&format!("{key}-s"));
    wait(ui, |tab| {
        !tab.editor.as_ref().unwrap().saving && tab.folders.attempt.is_none()
    });
    assert_eq!(fs::read(dir.path().join("open.txt")).unwrap(), b"new text");
    fs::write(dir.path().join("open.txt"), b"document").unwrap();
    ui.simulate_input(" draft");
    redraw(ui);
    click(ui, "editor-save-1");
    wait(ui, |tab| tab.editor.as_ref().unwrap().error.is_some());
    assert_eq!(fs::read(dir.path().join("open.txt")).unwrap(), b"document");
    click(ui, "editor-close-1");
    click(ui, "cancel-dialog");
    view.update(ui, |s, cx| {
        assert!(s.dialog.is_none() && s.files[&id].editing());
        s.request_close(s.files[&id].tab, true, cx);
        assert!(matches!(s.dialog, Some(Dialog::Delete { .. })));
    });
    redraw(ui);
    click(ui, "cancel-dialog");
    view.update(ui, |s, cx| {
        assert!(s.dialog.is_none() && s.files[&id].editing());
        assert!(!s.allow_editor_close(crate::files::EditorClose::Quit, cx));
    });
    redraw(ui);
    click(ui, "cancel-dialog");
    click(ui, "editor-close-1");
    click(ui, "confirm-delete");
    view.read_with(ui, |s, _| {
        assert!(s.dialog.is_none(), "discard dialog is still open");
        assert!(s.files[&id].editor.is_none(), "discard kept editor");
    });
    ui.update(|w, cx| assert_eq!(view.read(cx).focused_files(w, cx), Some(id)));
    let folder = view.read_with(ui, |s, _| s.files[&id].folders.listing.path.clone());
    let row = ui
        .debug_bounds(format!("file-row-{folder}/open.txt").leak())
        .unwrap()
        .center();
    ui.simulate_mouse_down(row, MouseButton::Right, Modifiers::default());
    ui.simulate_mouse_up(row, MouseButton::Right, Modifiers::default());
    redraw(ui);
    assert!(view.read_with(ui, |s, _| matches!(s.dialog, Some(Dialog::OpenFile(_)))));
    click(ui, "accept-file-open");
    let path = view.update(ui, |s, cx| {
        wait_for_transfer(&s.files[&id].jobs[0], |p| p.done);
        s.tick_files(cx);
        s.tick_files(cx);
        let path = s.files[&id].jobs[0].download(0).unwrap().path;
        assert_eq!(s.downloads.opened.as_slice(), std::slice::from_ref(&path));
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(fs::read(&path).unwrap(), b"document");
        path
    });
    redraw(ui);
    click(ui, "open-download-1-0-0");
    click(ui, "open-download-folder-1-0-0");
    click(ui, "files-clear-finished-1");
    view.update(ui, |s, cx| {
        assert!(s.files[&id].jobs.is_empty());
        assert_eq!(s.downloads.opened, [&path, &path, path.parent().unwrap()]);
        assert!(s.downloads.temporary.is_empty());
        assert_eq!(s.files[&id].edits.len(), 1);
        s.downloads.opened.clear();
        let folder = s.files[&id].folders.listing.path.clone();
        s.request_file_open(id, &folder, "open.txt");
        s.accept_file_open(cx);
        assert_eq!(s.downloads.opened.as_slice(), std::slice::from_ref(&path));
        s.downloads.opened.clear();
        assert!(s.files[&id].jobs.is_empty());

        // Save with replacement while browsing elsewhere. A burst of saves
        // uploads only the last revision to the originally approved path.
        s.files.get_mut(&id).unwrap().folders.listing.path = "/elsewhere".into();
        let source = dir.path().join("open.txt");
        fs::write(&path, b"partial").unwrap();
        let replacement = path.with_extension("new");
        fs::write(&replacement, b"modified").unwrap();
        fs::rename(replacement, &path).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            s.tick_files(cx);
            if !s.files[&id].jobs.is_empty() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{:?}",
                s.files[&id].error
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let job = &s.files[&id].jobs[0];
        assert!(job.request.upload);
        assert_eq!(job.request.destination, folder);
        wait_for_transfer(job, |p| p.done);
        s.tick_files(cx);
        assert_eq!(fs::read(&source).unwrap(), b"modified");
        let tab = s.files.get_mut(&id).unwrap();
        assert_eq!(tab.jobs.len(), 1);
        tab.clear_finished();
        tab.folders.listing.path = folder;
    });

    // Only the first file has been published while the second awaits approval.
    let saved = tempfile::tempdir().unwrap();
    let first = saved.path().join("open.txt");
    let second = saved.path().join("second file.txt");
    fs::write(&second, b"existing").unwrap();
    let request = CopyRequest {
        upload: false,
        sources: vec![
            format!("{remote}/open.txt"),
            format!("{remote}/second file.txt"),
        ],
        destination: saved.path().to_str().unwrap().into(),
        name: None,
    };
    view.update(ui, |s, cx| {
        let tab = s.files.get_mut(&id).unwrap();
        tab.start(request.clone(), &s.runtime);
        wait_for_transfer(&tab.jobs[0], |p| p.conflict.is_some());
        s.tick_files(cx);
    });
    redraw(ui);
    assert!(ui.debug_bounds("open-download-folder-1-0").is_none());
    assert!(ui.debug_bounds("open-download-folder-1-0-1").is_none());
    assert!(ui.debug_bounds("open-download-1-0-1").is_none());
    click(ui, "open-download-folder-1-0-0");
    click(ui, "open-download-1-0-0");
    assert_eq!(fs::read(&second).unwrap(), b"existing");
    click(ui, "overwrite-1-0");
    view.update(ui, |s, cx| {
        wait_for_transfer(&s.files[&id].jobs[0], |p| p.done);
        s.tick_files(cx);
    });
    ui.simulate_resize(size(px(620.), px(900.)));
    redraw(ui);
    for (row, folder, file) in [
        (
            "file-job-0-item-0",
            "open-download-folder-1-0-0",
            "open-download-1-0-0",
        ),
        (
            "file-job-0-item-1",
            "open-download-folder-1-0-1",
            "open-download-1-0-1",
        ),
    ] {
        let bounds = ui.debug_bounds(row).unwrap();
        for action in [folder, file] {
            let button = ui.debug_bounds(action).unwrap();
            assert!(bounds.contains(&button.center()), "{row} / {action}");
            assert!(button.right() <= bounds.right(), "{action} clipped");
        }
    }
    click(ui, "open-download-folder-1-0-1");
    click(ui, "open-download-1-0-1");
    view.update(ui, |s, _| {
        assert_eq!(
            s.downloads.opened,
            [saved.path(), &first, saved.path(), &second]
        );
        assert_eq!(fs::read(&second).unwrap(), b"another");
        assert!(s.downloads.temporary.is_empty());
        s.downloads.opened.clear();
    });

    // File-URL drags can only report the local copy handed to the file manager.
    let stage = Arc::new(tempfile::tempdir().unwrap());
    let staged = stage.path().join("second file.txt");
    view.update(ui, |s, cx| {
        let tab = s.files.get_mut(&id).unwrap();
        let mut request = request.clone();
        request.destination = stage.path().to_str().unwrap().into();
        tab.start_job(request, &s.runtime, Some(stage));
        wait_for_transfer(&tab.jobs[1], |p| p.done);
        s.tick_files(cx);
        assert!(s.downloads.opened.is_empty());
    });
    redraw(ui);
    click(ui, "open-download-1-1-1");
    click(ui, "open-download-folder-1-1-1");
    view.update(ui, |s, _| {
        assert_eq!(s.downloads.opened, [&staged, staged.parent().unwrap()]);
        assert_eq!(s.downloads.temporary.len(), 1);
        s.downloads.opened.clear();
    });

    // Finder supplies the final folder and may have renamed the promised file.
    #[cfg(target_os = "macos")]
    {
        let finder = tempfile::tempdir().unwrap();
        let renamed = finder.path().join("open 2.txt");
        view.update(ui, |s, cx| {
            let tab = s.files.get_mut(&id).unwrap();
            let request = CopyRequest {
                upload: false,
                sources: vec![format!("{remote}/open.txt")],
                destination: finder.path().to_str().unwrap().into(),
                name: Some("open 2.txt".into()),
            };
            let batch = Arc::new(sftp::DownloadBatch::new(request.sources.clone()));
            let _guard = s.runtime.enter();
            tab.jobs
                .push(Job::start_promise(&tab.browser, request, batch));
            wait_for_transfer(&tab.jobs[2], |p| p.done);
            s.tick_files(cx);
        });
        redraw(ui);
        click(ui, "open-download-folder-1-2-0");
        click(ui, "open-download-1-2-0");
        view.read_with(ui, |s, _| {
            assert_eq!(s.downloads.opened, [finder.path(), &renamed]);
            assert_eq!(fs::read(&renamed).unwrap(), b"modified");
        });
    }
    click(ui, "files-clear-finished-1");
    let on_quit = view.update(ui, |s, cx| {
        assert!(s.files[&id].jobs.is_empty());
        let folder = s.files[&id].folders.listing.path.clone();
        let browser = s.files[&id].browser.clone();
        s.request_file_open(id, &folder, "second file.txt");
        s.accept_file_open(cx);
        wait_for_transfer(&s.files[&id].jobs[0], |p| p.done);
        s.tick_files(cx);
        let dirty = s.files[&id].jobs[0].download(0).unwrap().path;
        fs::write(&dirty, b"just before close").unwrap();
        let tab = s.files[&id].tab;
        s.finish_close(tab, false, cx);
        assert!(!path.parent().unwrap().exists());
        assert_eq!(fs::read(&dirty).unwrap(), b"just before close");
        assert_eq!(
            fs::read(dir.path().join("second file.txt")).unwrap(),
            b"another"
        );
        fs::remove_dir_all(dirty.parent().unwrap()).unwrap();
        assert_eq!(s.downloads.temporary.len(), 1);
        assert_eq!(fs::read(&staged).unwrap(), b"another");
        s.downloads.temporary.clear();
        assert!(!staged.exists() && first.exists() && second.exists());

        // A normal app quit must release even a copy whose row is still visible.
        let (_, id) = files_tab(s, cx);
        let tab = s.files.get_mut(&id).unwrap();
        tab.browser = browser;
        tab.folders.listing = s
            .runtime
            .block_on(tab.browser.browse(Some(&folder)))
            .unwrap();
        s.request_file_open(id, &folder, "open.txt");
        s.accept_file_open(cx);
        wait_for_transfer(&s.files[&id].jobs[0], |p| p.done);
        s.tick_files(cx);
        #[cfg(windows)]
        std::rc::Rc::new(crate::windows_shutdown::Shutdown::default()).install(cx);
        s.files[&id].jobs[0].download(0).unwrap().path
    });
    redraw(ui);
    assert!(on_quit.is_file());
    cx.quit();
    assert!(!on_quit.parent().unwrap().exists());
}
