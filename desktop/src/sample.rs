//! Debug-only manual workspace with invented hosts. Its terminals talk to the multiplexer
//! fixture of this repository and its SFTP tab lists files from memory.
use super::*;
use dgl_core::local::{LocalConfig, Multiplexer};
use std::path::Path;

impl Desktop {
    /// `screen` is `manual`, `sftp` or `split`.
    pub(crate) fn preview_manual(&mut self, screen: &str, folder: &Path, cx: &mut Context<Self>) {
        let host = |id: &str, alias: &str, session: &str| HostProfile {
            id: id.into(),
            alias: alias.into(),
            hostname: format!("{id}.example"),
            username: "dev".into(),
            last_session: Some(session.into()),
            port: 22,
            auth: Default::default(),
            credential_ref: id.into(),
            favorite: false,
            last_connected: 0,
            last_pane: None,
        };
        let studio = host("studio", "Mac Studio", "$1");
        self.local.hosts = vec![
            studio.clone(),
            host("build", "Build server", "$1"),
            host("pi", "Raspberry Pi", "$1"),
        ];
        self.reconcile_hosts();
        let sessions = [("$1", "api", "editor"), ("$2", "deploy", "logs")];
        let state = folder.join("sample.json");
        let listed: Vec<_> = sessions
            .iter()
            .map(|(id, name, window)| serde_json::json!({"id":id,"name":name,"window":window}))
            .collect();
        std::fs::write(&state, serde_json::to_vec(&listed).unwrap()).unwrap();
        for (id, ..) in sessions {
            let mut host = studio.clone();
            host.last_session = Some(id.into());
            let connection = {
                let _enter = self.runtime.enter();
                Connection::start_local(LocalConfig {
                    executable: "python3".into(),
                    multiplexer: Multiplexer::Psmux,
                    arguments: vec![
                        concat!(
                            env!("CARGO_MANIFEST_DIR"),
                            "/../fixtures/psmux/control_client.py"
                        )
                        .into(),
                        state.display().to_string(),
                    ],
                    last_session: Some(id.into()),
                    ..Default::default()
                })
            };
            self.install_tab(host, connection, Default::default(), cx);
        }
        let first = self.tabs[0].id;
        self.activate_tab(first);
        if screen == "manual" {
            return;
        }
        let files = self.preview_files(first, cx);
        if screen == "split" {
            self.workspace
                .split_tab(files, 1, workspace::DockEdge::Right, 1200., 800.);
        }
    }
}
