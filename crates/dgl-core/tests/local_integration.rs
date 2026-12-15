//! Run explicitly with DGL_LOCAL_TMUX=/absolute/tmux cargo test -p dgl-core --test local_integration -- --ignored.
use dgl_core::{
    command::Operation,
    connection::{Action, Connection, Phase},
    flow::{MAX_EVENTS, OutputKind},
    local::LocalConfig,
    model::Size,
};
use std::{sync::Arc, time::Duration};
static NEXT_SOCKET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct Fixture {
    config: LocalConfig,
}
impl Fixture {
    fn new() -> Self {
        let executable =
            std::env::var_os("DGL_LOCAL_TMUX").expect("set DGL_LOCAL_TMUX to a real tmux binary");
        Self {
            config: LocalConfig {
                executable: executable.into(),
                arguments: vec![
                    "-L".into(),
                    // One server per test: the tests run in parallel.
                    format!(
                        "dgl-local-test-{}-{}",
                        std::process::id(),
                        NEXT_SOCKET.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    ),
                    "-f".into(),
                    "/dev/null".into(),
                ],
                ..Default::default()
            },
        }
    }
    fn external(&self, args: &[&str]) -> String {
        let out = std::process::Command::new(&self.config.executable)
            .args(&self.config.arguments)
            .args(args)
            .env_remove("TMUX")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::process::Command::new(&self.config.executable)
            .args(&self.config.arguments)
            .arg("kill-server")
            .output();
    }
}
async fn until(c: &Connection, mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !f() {
            assert!(
                !matches!(c.state().phase, Phase::Failed | Phase::Closed),
                "{:?}",
                c.state()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("state timeout: {:?}", c.state()));
}
async fn action(c: &Connection, op: Operation) {
    let id = c.action(Action::Manage { operation: op }).unwrap();
    until(c, || {
        c.completions()
            .into_iter()
            .find(|v| v.request_id == id)
            .is_some_and(|v| {
                assert_eq!(v.error, None);
                true
            })
    })
    .await;
}
fn drain(c: &Arc<Connection>) -> tokio::task::JoinHandle<()> {
    let out = c.output();
    let subscription = out.subscribe().unwrap();
    tokio::spawn(async move {
        loop {
            while let Ok(Some(event)) = out.poll(subscription) {
                out.ack(subscription, event.sequence).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket"]
async fn first_viewport_captures_once_and_switching_does_not_wait_for_forced_shutdown() {
    let fixture = Fixture::new();
    let new = || {
        fixture
            .external(&["new-session", "-d", "-P", "-F", "#{session_id}", "/bin/cat"])
            .trim()
            .to_owned()
    };
    let first = new();
    let second = new();
    let c = Connection::start_local(LocalConfig {
        last_session: Some(first.clone()),
        ..fixture.config.clone()
    });
    let out = c.output();
    let sub = out.subscribe().unwrap();
    let snapshot = c.action(Action::Snapshot).unwrap();
    let resize = c
        .action(Action::Resize {
            columns: 107,
            rows: 31,
        })
        .unwrap();
    let mut completed = Vec::new();
    until(&c, || {
        completed.extend(c.completions().into_iter().map(|r| {
            assert_eq!(r.error, None);
            r.request_id
        }));
        completed.len() == 2
    })
    .await;
    assert_eq!(completed, [snapshot, resize]);
    assert_eq!(c.state().phase, Phase::Ready);
    let resets = |sub| {
        let mut sizes = Vec::new();
        while let Some(event) = out.poll(sub).unwrap() {
            if event.kind == OutputKind::ResetEnd {
                sizes.push(event.size);
            }
            out.ack(sub, event.sequence).unwrap();
        }
        sizes
    };
    let expected = [Size::new(107, 31).unwrap()];
    assert_eq!(resets(sub), expected);
    // A surface that joins a running connection still needs its own full capture.
    let sub = out.subscribe().unwrap();
    let id = c.action(Action::Snapshot).unwrap();
    until(&c, || {
        c.completions()
            .iter()
            .any(|r| r.request_id == id && r.error.is_none())
    })
    .await;
    assert_eq!(resets(sub), expected);
    let old = c.target().unwrap();
    let id = c
        .action(Action::SelectTarget {
            session: second.clone(),
            window: None,
            pane: None,
        })
        .unwrap();
    let resize = c
        .action(Action::Resize {
            columns: 115,
            rows: 32,
        })
        .unwrap();
    completed.clear();
    tokio::time::timeout(
        Duration::from_millis(1500),
        until(&c, || {
            completed.extend(c.completions().into_iter().map(|r| {
                assert_eq!(r.error, None);
                r.request_id
            }));
            completed.len() == 2
        }),
    )
    .await
    .expect("switching should not require the two-second kill timeout");
    assert_eq!(completed, [id, resize]);
    assert_eq!(resets(sub), [Size::new(115, 32).unwrap()]);
    assert_eq!(c.state().session.as_ref(), Some(&second));
    assert_eq!(
        c.input(old, b"x".to_vec()),
        Err(dgl_core::Error::StaleGeneration)
    );
    c.close();
    c.join().await;
    for session in [&first, &second] {
        fixture.external(&["has-session", "-t", session]);
    }
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket"]
async fn absent_local_server_is_a_missing_session_without_retries_or_autostart() {
    let fixture = Fixture::new();
    let c = Connection::start_local(LocalConfig {
        last_session: Some("$3".into()),
        ..fixture.config.clone()
    });
    until(&c, || c.state().phase == Phase::MissingSession).await;
    assert_eq!(c.state().generation.connection, 1);
    assert!(c.state().remote.sessions.is_empty());
    assert!(c.state().session_list_revision > 0);
    c.close();
    c.join().await;
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket"]
async fn pane_removed_during_capture_recovers_on_the_same_connection() {
    let fixture = Fixture::new();
    let session = fixture
        .external(&["new-session", "-d", "-P", "-F", "#{session_id}", "/bin/cat"])
        .trim()
        .to_owned();
    for _ in 0..4 {
        fixture.external(&["split-window", "-hd", "-t", &session, "/bin/cat"]);
    }
    let c = Connection::start_local(LocalConfig {
        last_session: Some(session),
        ..fixture.config.clone()
    });
    let output = c.output();
    let sub = output.subscribe().unwrap();
    until(&c, || c.state().phase == Phase::Ready).await;
    let generation = c.state().generation.connection;
    let removed = c.state().remote.panes[4].id.clone();
    let target = c.target().unwrap();
    while output.metrics().1 < MAX_EVENTS {
        output
            .try_push(
                sub,
                target.clone(),
                OutputKind::Live,
                Size::default(),
                vec![],
            )
            .unwrap();
    }
    // Hold the first group of captures while the next pane disappears.
    let capture = c.action(Action::Snapshot).unwrap();
    until(&c, || c.state().phase == Phase::Restoring).await;
    fixture.external(&["kill-pane", "-t", &removed]);
    while let Some(event) = output.poll(sub).unwrap() {
        output.ack(sub, event.sequence).unwrap();
    }
    until(&c, || {
        c.completions().iter().any(|r| {
            if r.request_id != capture {
                return false;
            }
            assert_eq!(r.error, None);
            true
        })
    })
    .await;
    let state = c.state();
    assert_eq!(state.phase, Phase::Ready);
    assert_eq!(state.generation.connection, generation);
    assert_eq!(state.render_targets.len(), 4);
    assert!(!state.render_targets.contains_key(&removed));
    let key = c.input(c.target().unwrap(), b"k".to_vec()).unwrap();
    until(&c, || {
        c.completions()
            .iter()
            .any(|r| r.request_id == key && r.error.is_none())
    })
    .await;
    c.close();
    c.join().await;
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket"]
async fn external_resize_keeps_keys_on_the_same_pane_but_rejects_old_pointer_coordinates() {
    let fixture = Fixture::new();
    let session = fixture
        .external(&["new-session", "-d", "-P", "-F", "#{session_id}", "/bin/cat"])
        .trim()
        .to_owned();
    let c = Connection::start_local(LocalConfig {
        last_session: Some(session.clone()),
        ..fixture.config.clone()
    });
    let output = c.output();
    let sub = output.subscribe().unwrap();
    until(&c, || c.state().phase == Phase::Ready).await;
    let target = c.target().unwrap();
    // Hold the renderer at a known point in the next capture, without a timing race.
    while output.metrics().1 < MAX_EVENTS {
        output
            .try_push(
                sub,
                target.clone(),
                OutputKind::Live,
                Size::default(),
                vec![],
            )
            .unwrap();
    }
    fixture.external(&["resize-window", "-t", &session, "-x", "112", "-y", "35"]);
    until(&c, || c.state().phase == Phase::Restoring).await;
    assert!(c.state().resizing && c.state().accepts_input());
    assert!(!c.state().accepts_pointer());
    assert_eq!(
        c.input(target.clone(), b"\x1b[<0;1;1M".to_vec()),
        Err(dgl_core::Error::NotReady)
    );
    let key = c.input(target.clone(), b"k".to_vec()).unwrap();
    while let Some(event) = output.poll(sub).unwrap() {
        output.ack(sub, event.sequence).unwrap();
    }
    until(&c, || {
        c.completions()
            .iter()
            .any(|r| r.request_id == key && r.error.is_none())
    })
    .await;
    assert_eq!(
        c.input(target.clone(), b"\x1b[<0;1;1M".to_vec()),
        Err(dgl_core::Error::StaleGeneration)
    );
    assert!(c.target().unwrap().same_input_destination(&target));
    c.close();
    c.join().await;
}
#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket and never the user's server"]
async fn isolated_local_inventory_management_input_detach_and_reconnect() {
    let fixture = Fixture::new();
    let c = Connection::start_local(fixture.config.clone());
    until(&c, || c.state().phase == Phase::Selecting).await;
    assert!(c.state().remote.sessions.is_empty()); // no auto-create
    action(
        &c,
        Operation::NewSession {
            name: "local fixture;".into(),
        },
    )
    .await;
    assert_eq!(c.state().remote.sessions[0].name, "local fixture;");
    let session = c.state().remote.sessions[0].id.clone();
    let reader = drain(&c);
    c.action(Action::SelectSession {
        id: session.clone(),
    })
    .unwrap();
    until(&c, || c.state().phase == Phase::Ready).await;
    let pane = c.state().pane.clone().unwrap();
    action(
        &c,
        Operation::Split {
            target: pane.clone(),
            horizontal: true,
        },
    )
    .await;
    assert_eq!(c.state().remote.panes.len(), 2);
    action(
        &c,
        Operation::ResizePane {
            target: pane.clone(),
            direction: 'R',
        },
    )
    .await;
    action(
        &c,
        Operation::RenamePane {
            target: pane.clone(),
            name: "pane fixture".into(),
        },
    )
    .await;
    action(
        &c,
        Operation::NewWindow {
            target: session.clone(),
            name: "second".into(),
        },
    )
    .await;
    let window = c
        .state()
        .remote
        .windows
        .iter()
        .find(|w| w.name == "second")
        .unwrap()
        .id
        .clone();
    action(
        &c,
        Operation::SelectWindow {
            target: window.clone(),
        },
    )
    .await;
    action(
        &c,
        Operation::RenameWindow {
            target: window,
            name: "renamed".into(),
        },
    )
    .await;
    fixture.external(&["rename-session", "-t", &session, "external rename"]);
    until(&c, || {
        c.state()
            .remote
            .sessions
            .iter()
            .any(|s| s.name == "external rename")
    })
    .await;
    let stale = c.state().input_target().unwrap();
    let id = c
        .input(
            stale.clone(),
            b"printf 'DGL_LOCAL_%s\\n' INPUT_OK\n".to_vec(),
        )
        .unwrap();
    until(&c, || {
        c.completions()
            .iter()
            .any(|v| v.request_id == id && v.error.is_none())
    })
    .await;
    until(&c, || {
        fixture
            .external(&["capture-pane", "-p", "-t", &stale.pane_id])
            .lines()
            .any(|line| line == "DGL_LOCAL_INPUT_OK")
    })
    .await;
    c.close();
    c.join().await;
    reader.abort();
    assert!(c.input(stale, b"MUST_NOT_REPLAY".to_vec()).is_err());
    assert!(
        fixture
            .external(&["list-sessions", "-F", "#{session_name}"])
            .contains("external rename")
    );
    let mut config = fixture.config.clone();
    config.last_session = Some(session);
    config.last_pane = Some(pane.clone());
    let restored = Connection::start_local(config);
    let reader = drain(&restored);
    until(&restored, || restored.state().phase == Phase::Ready).await;
    assert_eq!(restored.state().pane.as_ref(), Some(&pane));
    assert!(
        !fixture
            .external(&["capture-pane", "-p"])
            .contains("MUST_NOT_REPLAY")
    );
    let target = restored.state().pane.clone().unwrap();
    action(&restored, Operation::KillPane { target }).await;
    restored.close();
    restored.join().await;
    reader.abort();
}
#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket"]
async fn session_inventory_after_external_exit_and_restart() {
    let fixture = Fixture::new();
    let session = fixture
        .external(&["new-session", "-d", "-P", "-F", "#{session_id}"])
        .trim()
        .to_owned();
    let config = LocalConfig {
        last_session: Some(session.clone()),
        ..fixture.config.clone()
    };
    let tab = Connection::start_local(config.clone());
    let reader = drain(&tab);
    until(&tab, || tab.state().phase == Phase::Ready).await;
    let attached = tab.state().session_list_revision;
    fixture.external(&["set-option", "-s", "exit-empty", "off"]);
    fixture.external(&["kill-session", "-t", &session]);
    until(&tab, || {
        let s = tab.state();
        s.phase == Phase::MissingSession
            && s.remote.sessions.is_empty()
            && s.session_list_revision > attached
    })
    .await;
    tab.close();
    tab.join().await;
    reader.abort();
    let reopened = Connection::start_local(config);
    until(&reopened, || {
        reopened.state().phase == Phase::MissingSession
    })
    .await;
    let first = reopened.state().session_list_revision;
    assert!(first > attached);
    reopened.action(Action::Refresh).unwrap();
    until(&reopened, || reopened.state().session_list_revision > first).await;
    assert!(reopened.state().remote.sessions.is_empty());
    reopened.close();
    reopened.join().await;
}
async fn preset_action(c: &Connection, action: Action) -> dgl_core::Result<String> {
    let request = c.action(action)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(done) = c
                .completions()
                .into_iter()
                .find(|r| r.request_id == request)
            {
                return done
                    .value
                    .ok_or(done.error.unwrap_or(dgl_core::Error::Protocol));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX and a private socket"]
async fn preset_reopens_or_recreates_in_the_literal_start_directory() {
    let fixture = Fixture::new();
    // Keep the server running when the target is killed, so new IDs are distinguishable.
    fixture.external(&["new-session", "-d", "-s", "keep"]);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp
        .path()
        .canonicalize()
        .unwrap()
        .join("project '#{pane_id};");
    std::fs::create_dir(&path).unwrap();
    let directory = path.to_str().unwrap();
    let name = "work #{id};";
    let c = Connection::start_local(fixture.config.clone());
    until(&c, || c.state().phase == Phase::Selecting).await;
    let open = |generation, dir: &str| Action::OpenPreset {
        name: name.into(),
        directory: dir.into(),
        generation,
    };
    let generation = c.state().generation.connection;
    assert_eq!(
        preset_action(&c, open(generation + 1, directory)).await,
        Err(dgl_core::Error::StaleGeneration)
    );
    assert_eq!(
        preset_action(&c, open(generation, "/no-such-dgl-preset-directory")).await,
        Err(dgl_core::Error::InvalidArgument)
    );
    assert!(c.state().remote.sessions.iter().all(|s| s.name != name));
    let first = preset_action(&c, open(generation, directory))
        .await
        .unwrap();
    let cwd = |id: &str| Action::PresetDirectory {
        session: id.into(),
        generation,
    };
    assert_eq!(
        preset_action(&c, cwd(&first)).await.as_deref(),
        Ok(directory)
    );

    c.close();
    c.join().await;
    let c = Connection::start_local(fixture.config.clone());
    until(&c, || c.state().phase == Phase::Selecting).await;
    assert_eq!(
        preset_action(&c, open(generation, "/no-such-dgl-preset-directory")).await,
        Ok(first.clone())
    );
    fixture.external(&["kill-session", "-t", &first]);
    let other = Connection::start_local(fixture.config.clone());
    until(&other, || other.state().phase == Phase::Selecting).await;
    let (a, b) = tokio::join!(
        preset_action(&c, open(generation, directory)),
        preset_action(&other, open(other.state().generation.connection, directory))
    );
    let second = a.unwrap();
    assert_ne!(second, first);
    assert_eq!(b.unwrap(), second);
    assert_eq!(
        preset_action(&c, cwd(&second)).await.as_deref(),
        Ok(directory)
    );
    fixture.external(&["rename-session", "-t", &second, "renamed"]);
    let restored = preset_action(&c, open(generation, "")).await.unwrap();
    assert_ne!(restored, second);
    assert_eq!(c.state().remote.sessions.len(), 3);
    c.close();
    other.close();
    c.join().await;
    other.join().await;
}
/// The next synced buffer text, or `None` once `wait` passes without one.
async fn clipboard(c: &Connection, wait: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < deadline {
        if let Some(text) = c.take_clipboard_text() {
            return Some(text);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    None
}
#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX; uses a private socket and never the user's server"]
async fn isolated_local_paste_buffers_reach_the_clipboard_only_when_enabled() {
    let fixture = Fixture::new();
    let c = Connection::start_local(fixture.config.clone());
    until(&c, || c.state().phase == Phase::Selecting).await;
    action(
        &c,
        Operation::NewSession {
            name: "paste".into(),
        },
    )
    .await;
    let session = c.state().remote.sessions[0].id.clone();
    let reader = drain(&c);
    c.action(Action::SelectSession { id: session }).unwrap();
    until(&c, || c.state().phase == Phase::Ready).await;
    let quiet = Duration::from_millis(500);
    let wait = Duration::from_secs(10);
    // Off by default: a changed buffer is not even read.
    fixture.external(&["set-buffer", "-b", "before", "not copied"]);
    assert_eq!(clipboard(&c, quiet).await, None);
    c.set_paste_buffer_sync_enabled(true);
    // Named buffers with shell and format syntax, and tmux's automatic names.
    let text = "한글 \t'#{pane_id}' $(x)\nline\n";
    fixture.external(&["set-buffer", "-b", "a b'#{x}", text]);
    if fixture.external(&["-V"]).starts_with("tmux 3.3") {
        // 3.3 has no %paste-buffer-changed. Opting in must leave this
        // connection usable without polling or copying an unrelated buffer.
        assert_eq!(clipboard(&c, quiet).await, None);
        let key = c.input(c.target().unwrap(), b" ".to_vec()).unwrap();
        until(&c, || {
            c.completions()
                .iter()
                .any(|r| r.request_id == key && r.error.is_none())
        })
        .await;
        assert_eq!(c.state().phase, Phase::Ready);
        c.close();
        c.join().await;
        reader.abort();
        return;
    }
    assert_eq!(clipboard(&c, wait).await.as_deref(), Some(text));
    fixture.external(&["set-buffer", "automatic"]);
    assert_eq!(clipboard(&c, wait).await.as_deref(), Some("automatic"));
    // Bytes that are not text are dropped; the control stream is unaffected.
    let file = std::env::temp_dir().join(format!("dgl-paste-{}.bin", std::process::id()));
    std::fs::write(&file, b"%end 1 1 1\n\xff\xfe\0binary").unwrap();
    fixture.external(&["load-buffer", "-b", "binary", file.to_str().unwrap()]);
    let _ = std::fs::remove_file(&file);
    assert_eq!(clipboard(&c, quiet).await, None);
    assert_eq!(c.state().phase, Phase::Ready);
    fixture.external(&["set-buffer", "-b", "after", "still synced"]);
    assert_eq!(clipboard(&c, wait).await.as_deref(), Some("still synced"));
    // Turning it off drops later changes.
    c.set_paste_buffer_sync_enabled(false);
    fixture.external(&["set-buffer", "-b", "off", "not copied"]);
    assert_eq!(clipboard(&c, quiet).await, None);
    c.close();
    c.join().await;
    reader.abort();
}

#[tokio::test]
#[ignore = "requires explicit DGL_LOCAL_TMUX and a private socket"]
async fn terminal_preview_uses_the_selected_pane_directory() {
    use dgl_core::sftp::PreviewFile;
    let fixture = Fixture::new();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    std::fs::write(path.join("한 글.md"), "hello").unwrap();
    let pane = fixture.external(&[
        "new-session",
        "-dP",
        "-F",
        "#{pane_id}",
        "-c",
        path.to_str().unwrap(),
    ]);
    let pane = pane.trim();
    fixture.external(&["split-window", "-t", pane, "-c", "/"]);
    let file = PreviewFile::parse("./한 글.md:1").unwrap();
    let got = file.local(fixture.config.clone(), pane).await.unwrap();
    assert_eq!(got.bytes, b"hello");
    assert!(
        file.local(fixture.config.clone(), "%9999999")
            .await
            .is_err()
    );
}
