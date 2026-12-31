//! Import a live terminal. Neither the preview nor the attachment creates a user session.
use super::*;
use dgl_core::model::RemoteSession;

#[derive(Clone, Default)]
pub(super) struct Import {
    target: Option<RemoteSession>,
    preview: Option<String>,
    submitted: Option<(String, String)>,
}

impl Desktop {
    pub(crate) fn open_vibe_session(
        &mut self,
        host: &str,
        source: &Arc<Connection>,
        generation: u64,
        target: &RemoteSession,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = source.state();
        if state.generation.connection != generation
            || !state.browses_sessions()
            || state.checking
            || !state
                .remote
                .sessions
                .iter()
                .any(|r| r.id == target.id && r.name == target.name)
            || self
                .tree_source(host)
                .and_then(|s| s.connection)
                .is_none_or(|c| !Arc::ptr_eq(&c, source))
        {
            self.snackbar.show_snackbar(t("vibe.session_error"));
            return;
        }
        self.set_vibe(true, w, cx);
        if self
            .vibe
            .connections
            .get(host)
            .is_some_and(|c| !Arc::ptr_eq(c, source))
        {
            self.vibe.disconnect_host(host, cx);
        }
        self.vibe.connections.insert(host.into(), source.clone());
        self.vibe.here = Place {
            host: host.into(),
            ..Default::default()
        };
        self.vibe.tabs.open(&self.vibe.here, false);
        self.vibe.open_setup(Projects);
        self.vibe.back.clear();
        self.vibe.forward.clear();
        self.vibe.raised = None;
        self.form(
            t("vibe.import_session"),
            "",
            json!({"op":"sessionFolder"}),
            cx,
        );
        self.choose_session(Some(target.clone()));
    }

    pub(super) fn pick_session(&mut self, cx: &App) {
        if self.vibe.prompt.as_ref().is_some_and(|f| {
            f.command["op"] == "register"
                && !f.sending()
                && f.current(&self.vibe)
                && !f.input.read(cx).is_composing()
        }) {
            self.choose_session(None);
        }
    }

    fn choose_session(&mut self, target: Option<RemoteSession>) {
        if let Some(f) = &mut self.vibe.prompt {
            f.sessions = Some(Import {
                target,
                ..Default::default()
            });
            self.vibe.navigation.reset_scroll("v-session-list");
            self.vibe.tick = 0;
        }
    }

    pub(super) fn cancel_session_import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.vibe.prompt else {
            return;
        };
        if f.sessions.as_ref().is_some_and(|i| i.submitted.is_some()) {
            return;
        }
        if f.command["op"] == "register" {
            f.sessions = None;
        } else {
            self.set_vibe(false, w, cx);
        }
    }

    fn session_import_failed(&mut self) {
        if let Some(f) = &mut self.vibe.prompt
            && f.command["op"] == "register"
        {
            f.sessions = None;
        } else {
            self.vibe.prompt = None;
        }
        self.snackbar.show_snackbar(t("vibe.session_error"));
    }

    // Wait for the host subscription (and explicit installation, if needed).
    // A reconnect never resumes an earlier lookup or registration.
    pub(super) fn advance_session_import(
        &mut self,
        conn: &Arc<Connection>,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = &self.vibe.prompt else { return };
        let Some(import) = &f.sessions else { return };
        let live = conn.state();
        let generation = live.generation.connection;
        let state = self.vibe.target_state();
        if self.vibe.target_host() != f.host
            || Some((live.handle, generation)) != f.connection
            || !live.browses_sessions()
            || live.checking
            || (import.preview.is_some() && !state.connected)
        {
            self.session_import_failed();
            return;
        }
        let Some(target) = &import.target else { return };
        if state.busy || self.vibe.requested.is_some() {
            return;
        }
        if let Some((receipt, path)) = &import.submitted {
            let ok = state.connected
                && state.ack == *receipt
                && state.selected().is_some_and(|p| p.path == *path)
                && live
                    .remote
                    .sessions
                    .iter()
                    .any(|s| s.id == target.id && s.name == target.name);
            let sid = target.id.clone();
            let host = f.host.clone();
            let project = state.project.clone();
            let conversation = state.conversation.clone();
            if ok && let Some(id) = self.select_session_tab(conn, generation, &sid, None, None, cx)
            {
                self.vibe.prompt = None;
                self.vibe.enter_project(&host, project, conversation);
                self.vibe.attached(self.vibe.scope(), id);
                self.vibe.reveal_terminal = true;
            } else {
                self.session_import_failed();
            }
            cx.notify();
        } else if import.preview.is_none() && state.connected && state.installed {
            let q = json!({"op":"sessionFolder","session":target.id,"name":target.name});
            let id = self.dispatch(state.version, q, cx).unwrap_or_default();
            if let Some(i) = self.vibe.prompt.as_mut().and_then(|f| f.sessions.as_mut()) {
                i.preview = Some(id);
            }
            cx.notify();
        }
    }

    fn import_session(&mut self, preview: &str, path: &str, cx: &mut Context<Self>) {
        let Some(f) = &self.vibe.prompt else { return };
        let Some(import) = &f.sessions else { return };
        if import.preview.as_deref() != Some(preview)
            || import.submitted.is_some()
            || f.connection != self.vibe.prompt_connection(&f.host)
        {
            return;
        }
        let q = json!({"op":"importSession","preview":preview,"path":path,"confirmed":true});
        if let Some(id) = self.dispatch(self.vibe.target_state().version, q, cx)
            && let Some(i) = self.vibe.prompt.as_mut().and_then(|f| f.sessions.as_mut())
        {
            i.submitted = Some((id, path.to_string()));
        }
    }

    pub(super) fn session_dialog(
        &self,
        dialog: Div,
        import: &Import,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let v = &self.vibe;
        let state = v.target_state();
        let mut items = v
            .list("v-session-list")
            .gap_1()
            .bg(rgb(self.palette.bg))
            .p_2();
        let mut buttons = row().justify_end();
        if import.submitted.is_none() {
            buttons = buttons.child(self.vbtn(
                "v-session-cancel",
                t("vibe.cancel"),
                cx,
                |s, w, cx| s.cancel_session_import(w, cx),
            ));
        }
        if let Some(target) = &import.target {
            items = items.child(
                div()
                    .flex_shrink_0()
                    .child(format!("{}  ·  {}", target.name, target.id)),
            );
        }
        if !state.connected || state.busy {
            items = items.child(if state.error.is_empty() {
                t("files.loading").to_owned()
            } else {
                state.error.clone()
            });
        } else if !state.installed {
            if state.runner.is_some() && !state.error.is_empty() {
                items = items.child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(self.palette.danger))
                        .child(state.error.clone()),
                );
            }
            items = items.child(div().flex_shrink_0().child(state.runner_notice()));
            // This button installs at once. A downgrade is rare and needs the setup screen's prompt.
            let newer = state.runner.as_ref().is_some_and(|r| r.installed_newer);
            if let Some(label) = state.runner_action().filter(|_| !newer) {
                if state
                    .runner
                    .as_ref()
                    .is_some_and(|r| !r.installed_version.is_empty())
                {
                    items = items.child(div().flex_shrink_0().child(t("vibe.consent")));
                }
                buttons = buttons.child(
                    self.cmd(
                        "v-session-install",
                        label,
                        json!({"op":"install","confirmed":true}),
                        cx,
                    )
                    .bg(rgb(self.palette.selection)),
                );
            }
        } else if import.target.is_none() {
            let live = v.connections.get(v.target_host()).map(|c| c.state());
            let mut empty = true;
            for target in live
                .iter()
                .flat_map(|s| &s.remote.sessions)
                .filter(|s| !manager_session(&s.name))
            {
                empty = false;
                let target = target.clone();
                items = items.child(
                    self.vrow(
                        format!("v-session-{}", target.id),
                        format!("{}  ·  {}", target.name, target.id),
                        cx,
                        move |s, _, _| s.choose_session(Some(target.clone())),
                    )
                    .w_full()
                    .flex_shrink_0(),
                );
            }
            if empty {
                items = items.child(t("vibe.session_empty"));
            }
        } else {
            buttons = row()
                .child(self.vbtn("v-session-back", t("vibe.back"), cx, |s, _, _| {
                    s.choose_session(None)
                }))
                .child(div().flex_1())
                .child(buttons);
            let listing = state
                .folders
                .as_ref()
                .filter(|f| import.preview.as_ref() == Some(&f.id) && !f.loading);
            if let Some(page) = listing
                && !page.failed
                && let Some(tmux) = &page.tmux
            {
                items = items.child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(self.palette.muted))
                        .child(t("vibe.session_note")),
                );
                for (key, label, path) in [
                    ("root", "vibe.session_root", &tmux.root),
                    ("cwd", "vibe.session_cwd", &page.path),
                ] {
                    if path.is_empty() || (key == "cwd" && page.path == tmux.root) {
                        continue;
                    }
                    let action = match state.projects.iter().find(|p| &p.path == path) {
                        Some(p) => format!("{} · {}", t("vibe.session_existing"), p.name),
                        None => t("vibe.session_new").to_owned(),
                    };
                    let path = path.clone();
                    let preview = page.id.clone();
                    items = items
                        .child(div().flex_shrink_0().child(path.clone()))
                        .child(
                            self.vbtn(
                                format!("v-session-use-{key}"),
                                format!("{} · {action}", t(label)),
                                cx,
                                move |s, _, cx| s.import_session(&preview, &path, cx),
                            )
                            .bg(rgb(self.palette.selection))
                            .flex_shrink_0(),
                        );
                }
            } else if listing.is_some() || import.preview.as_deref() == Some("") {
                items = items.child(
                    div()
                        .text_color(rgb(self.palette.danger))
                        .child(t("vibe.session_error")),
                );
            } else {
                items = items.child(t("files.loading"));
            }
        }
        dialog
            .child(
                column()
                    .h(px((height - 140.).clamp(64., 270.)))
                    .child(items),
            )
            .child(buttons)
    }
}
