//! The single Windows window can be released before GPUI delivers app quit.
//! Signal every client from whichever callback runs first. Only main waits.
use crate::{Connection, Desktop};
use gpui::{App, Context};
use std::{
    cell::{OnceCell, RefCell},
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Shutdown {
    started: OnceCell<Instant>,
    connections: RefCell<Vec<Arc<Connection>>>,
    log: Option<File>,
}

impl Shutdown {
    pub(super) fn new(settings: &Path) -> Rc<Self> {
        // The release binary has no console. Open the optional log once, before
        // any shutdown callbacks, and keep failures out of the startup path.
        let log = if std::env::var("DGL_SHUTDOWN_LOG").as_deref() == Ok("1") {
            settings.parent().and_then(|dir| {
                fs::create_dir_all(dir).ok()?;
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("shutdown.log"))
                    .ok()
            })
        } else {
            None
        };
        Rc::new(Self {
            log,
            ..Default::default()
        })
    }

    pub(super) fn install(self: Rc<Self>, cx: &mut Context<Desktop>) {
        let quit = self.clone();
        cx.on_app_quit(move |desktop, cx| {
            quit.begin(desktop, cx, "app_quit");
            async {}
        })
        .detach();
        cx.on_release(move |desktop, cx| self.begin(desktop, cx, "window_closed"))
            .detach();
    }

    fn begin(&self, desktop: &mut Desktop, cx: &App, stage: &'static str) {
        if self.started.set(Instant::now()).is_err() {
            return;
        }
        self.log(stage);
        let saved = desktop.flush_recent();
        self.log(if saved {
            "recent_flushed"
        } else {
            "recent_save_failed"
        });
        desktop.window_size.flush();
        self.log("window_size_flush_returned");
        // Dropping the browsers cancels their SFTP jobs and pending listings.
        desktop.close_file_browsers();
        self.log("sftp_cancel_requested");
        let tabs = desktop.tabs.iter().map(|tab| &tab.connection);
        let probes = desktop
            .probes
            .values()
            .filter_map(|p| p.connection.as_ref());
        self.close_connections(tabs.chain(probes).cloned());
        // The protected store can be slow. Everything else is already on its way by now.
        desktop.flush_drafts(cx);
        self.log("drafts_flush_returned");
    }

    fn close_connections(&self, clients: impl Iterator<Item = Arc<Connection>>) {
        let mut connections = self.connections.borrow_mut();
        for connection in clients {
            connection.close();
            connections.push(connection);
        }
        self.log("connections_close_requested");
    }

    pub(super) fn finish(&self, runtime: Runtime) {
        self.finish_with_timeout(runtime, TIMEOUT);
    }

    fn finish_with_timeout(&self, runtime: Runtime, timeout: Duration) {
        let start = self.started.get_or_init(Instant::now);
        let remaining = || timeout.saturating_sub(start.elapsed());
        self.log("event_loop_returned");
        let connections = self.connections.take();
        if !connections.is_empty() {
            // All actors are already closing concurrently. Use one wall-clock
            // wait independent of Tokio's timer driver, even if workers stall.
            let (done, completion) = mpsc::channel();
            runtime.spawn(async move {
                for connection in connections {
                    connection.join().await;
                }
                let _ = done.send(());
            });
            self.log(match completion.recv_timeout(remaining()) {
                Ok(()) => "connections_joined",
                Err(mpsc::RecvTimeoutError::Timeout) => "connections_timeout",
                Err(mpsc::RecvTimeoutError::Disconnected) => "connections_interrupted",
            });
        }
        self.log("runtime_shutdown");
        runtime.shutdown_timeout(remaining());
        self.log("runtime_returned");
    }

    // Static stage names only. Never log host, session or file names.
    fn log(&self, stage: &'static str) {
        if let (Some(mut log), Some(start)) = (self.log.as_ref(), self.started.get()) {
            let elapsed = start.elapsed().as_millis();
            let line = format!("pid={} elapsed_ms={elapsed} {stage}\n", std::process::id());
            let _ = log.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, Credential, LocalState, Phase, host_tree::Probe, ui_tests, window_size::WindowSize,
    };
    use gpui::{TestAppContext, px, size};

    fn runtime() -> Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn idle_runtime_returns_without_spending_the_grace_period() {
        let dir = tempfile::tempdir().unwrap();
        let shutdown = Shutdown::new(&dir.path().join("settings.json"));
        let runtime = runtime();
        let start = Instant::now();
        shutdown.finish(runtime);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn pending_joins_on_a_responsive_runtime_end_at_the_production_deadline() {
        // Hold the actors on a separate unpolled runtime. The runtime under
        // test can run the join task, but the actors cannot signal completion.
        let actors = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let shutdown = Shutdown::default();
        {
            let _enter = actors.enter();
            shutdown.close_connections((0..3).map(|_| Connection::start_local(Default::default())));
        }
        let runtime = runtime();
        let start = Instant::now();
        shutdown.finish(runtime);
        let elapsed = start.elapsed();
        assert!(
            (Duration::from_millis(2900)..Duration::from_secs(5)).contains(&elapsed),
            "{elapsed:?}"
        );
    }

    #[test]
    fn stalled_connections_and_worker_share_one_deadline() {
        let runtime = runtime();
        // Block the only worker, so neither the actors nor a Tokio timer can advance.
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        runtime.spawn(async move {
            started.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shutdown.log");
        let shutdown = Shutdown {
            log: Some(File::create(&path).unwrap()),
            ..Default::default()
        };
        {
            let _enter = runtime.enter();
            shutdown.close_connections((0..8).map(|_| {
                Connection::start(
                    ui_tests::ordered_host("test", None),
                    Credential::default(),
                    None,
                )
            }));
        }
        let budget = Duration::from_millis(400);
        let start = Instant::now();
        shutdown.finish_with_timeout(runtime, budget);
        let elapsed = start.elapsed();
        release.send(()).unwrap();
        assert!(
            elapsed >= budget && elapsed < budget + budget / 2,
            "{elapsed:?}"
        );
        let log = fs::read_to_string(path).unwrap();
        assert!(log.contains("connections_timeout"));
        assert!(log.ends_with("runtime_returned\n"));
    }

    #[test]
    fn blocking_work_gets_only_the_time_left_after_window_cleanup() {
        let runtime = runtime();
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let shutdown = Shutdown::default();
        let start = Instant::now();
        shutdown
            .started
            .set(start - Duration::from_millis(400))
            .unwrap();
        shutdown.finish_with_timeout(runtime, Duration::from_millis(500));
        let elapsed = start.elapsed();
        release.send(()).unwrap();
        assert!(
            elapsed >= Duration::from_millis(90) && elapsed < Duration::from_millis(350),
            "{elapsed:?}"
        );
    }

    #[gpui::test]
    fn window_release_saves_pending_state_and_stops_tabs_and_live_probes(cx: &mut TestAppContext) {
        check_cleanup(cx, true);
    }

    #[gpui::test]
    fn app_quit_then_window_release_runs_the_same_cleanup_once(cx: &mut TestAppContext) {
        check_cleanup(cx, false);
    }

    fn check_cleanup(cx: &mut TestAppContext, close_window_first: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let log = dir.path().join("shutdown.log");
        let shutdown = Rc::new(Shutdown {
            log: Some(File::create(&log).unwrap()),
            ..Default::default()
        });
        let runtime = Arc::new(runtime());
        let (view, ui) = cx.add_window_view(|window, cx| {
            let mut desktop = Desktop::new(
                ui_tests::test_runtime(runtime.clone(), cx),
                path.clone(),
                Ok(LocalState::default()),
                cx,
            );
            shutdown.clone().install(cx);
            desktop.watch_window_size(window, cx);
            desktop
        });
        let resized = size(px(1120.), px(780.));
        ui.simulate_resize(resized);
        let (tab, probe) = view.update(ui, |desktop, cx| {
            let host = ui_tests::ordered_host("tab", Some("$1"));
            desktop.local.hosts.push(host.clone());
            desktop.create_tab(host, Credential::default(), None, cx);
            desktop.recent_save.hosts = true;
            let host = ui_tests::ordered_host("probe", None);
            let probe = desktop.connect(&host, Credential::default(), None);
            desktop.probes.insert(
                host.id.clone(),
                Probe::new(host, probe.clone(), Instant::now()),
            );
            (desktop.tabs[0].connection.clone(), probe)
        });
        assert!(!path.with_file_name("window.json").exists());
        drop(view);
        if close_window_first {
            ui.update(|window, _| window.remove_window());
            ui.run_until_parked();
        }
        cx.quit();
        assert_eq!(shutdown.connections.borrow().len(), 2);
        assert_eq!(
            LocalState::read(&path).unwrap().hosts[0]
                .last_session
                .as_deref(),
            Some("$1")
        );
        let saved = WindowSize::load(&path.with_file_name("window.json"));
        assert_eq!(WindowSize::fit(saved, None), resized);
        for client in [&tab, &probe] {
            assert_eq!(client.action(Action::Refresh), Err(dgl_core::Error::Closed));
        }
        shutdown.finish(Arc::try_unwrap(runtime).unwrap());
        assert_eq!(tab.state().phase, Phase::Closed);
        assert_eq!(probe.state().phase, Phase::Closed);
        let events = fs::read_to_string(log).unwrap();
        let first = if close_window_first {
            "window_closed"
        } else {
            "app_quit"
        };
        assert!(events.lines().next().unwrap().ends_with(first), "{events}");
        assert_eq!(events.matches("connections_close_requested").count(), 1);
        assert!(events.contains("connections_joined"));
    }
}
