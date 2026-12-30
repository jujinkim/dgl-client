use super::activity::section;
use super::*;
impl Desktop {
    pub(crate) fn vibe_host_name(&self, id: &str) -> String {
        let host = self.vibe_hosts().into_iter().find(|h| h.id == id);
        host.map_or_else(|| id.to_owned(), |h| h.alias)
    }
    /// Collects new questions of running requests for the notification inbox, in both modes.
    pub(crate) fn follow_vibe(&mut self, now: u64) {
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            return;
        }
        let settings = self.local.preferences.agent_notifications.clone();
        let hosts: std::collections::BTreeSet<_> = self
            .tabs
            .iter()
            .map(|t| &t.host.id)
            .chain(self.probes.keys())
            .cloned()
            .collect();
        for host in hosts {
            if let Some(conn) = self.source_vibe(&host)
                && self
                    .agents
                    .inbox
                    .follow_vibe(&host, conn.vibe(), &settings, now)
            {
                // Without a tab this connection would close while the request still runs.
                self.touch_probe(&host);
            }
        }
    }
    pub(super) fn vibe_hosts(&self) -> Vec<HostProfile> {
        std::iter::once(self.local_host())
            .chain(self.local.hosts.clone())
            .collect()
    }
    pub(super) fn source_vibe(&self, id: &str) -> Option<Arc<Connection>> {
        let last = self.vibe.connections.get(id);
        self.tabs
            .iter()
            .filter(|t| t.host.id == id)
            .max_by_key(|t| {
                let state = t.connection.state();
                (
                    state.browses_sessions(),
                    last.is_some_and(|c| Arc::ptr_eq(c, &t.connection)),
                    Some(t.id) == self.workspace.selected(),
                )
            })
            .map(|t| t.connection.clone())
            .or_else(|| self.probes.get(id)?.connection.clone())
    }
    pub(crate) fn poll_vibe(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            return;
        }
        // Resolve in-flight receipts even if the user switches to manual mode.
        let visible = self.showing_vibe();
        if !visible && !self.vibe.saving() && self.vibe.sent.is_empty() {
            return;
        }
        let now = dgl_core::agent::now_ms();
        if now.saturating_sub(self.vibe.tick) < 200 {
            return;
        }
        self.vibe.tick = now;
        let home = visible && self.vibe.home_summary() && self.vibe.setup.is_none();
        let refresh = now.saturating_sub(self.vibe.home_tick) >= 5000;
        if home && refresh {
            self.vibe.home_tick = now;
        }
        let hosts = self.vibe_hosts();
        let removed: Vec<_> = self
            .vibe
            .connections
            .keys()
            .filter(|id| !hosts.iter().any(|h| &h.id == *id))
            .cloned()
            .collect();
        for id in removed {
            self.vibe.disconnect_host(&id, cx);
        }
        self.vibe.hosts.retain(|id, _| {
            let keep = hosts.iter().any(|h| &h.id == id);
            if !keep {
                self.vibe.tabs.forget_host(id);
            }
            keep
        });
        for host in hosts {
            let id = &host.id;
            let selected = visible && !home && id == self.vibe.target_host();
            // The project picker may be observing a second host. Keep the working
            // project's lease and receipts alive without treating the picker as a visit.
            let active = self.vibe.here.screen != Home && id == &self.vibe.here.host;
            let watching = visible
                && (active && !selected
                    || self.vibe.tabs.background().any(|page| &page.host == id));
            let pending =
                self.vibe.sent.contains_key(id) || self.vibe.hosts.get(id).is_some_and(|s| s.busy);
            if !home && !selected && !pending && !watching {
                self.vibe.auto.remove(id);
                continue;
            }
            let auto = self.local.preferences.vibe_auto.contains(id);
            if home && refresh && auto {
                if self.source_vibe(id).is_none()
                    && !self.vibe.auto.contains_key(id)
                    && (id == local_host::ID
                        || (self.local.trust.contains_key(&host.endpoint())
                            && matches!(storage::read_optional(&host.credential_ref), Ok(Some(_)))))
                {
                    if self.host_expanded(id) {
                        self.refresh_host(&host, cx);
                    } else {
                        self.toggle_host(&host, cx);
                    }
                    self.vibe.auto.insert(id.clone(), now);
                }
                if self.host_tab(id).is_none() {
                    self.touch_probe(id);
                } else {
                    self.vibe.auto.remove(id);
                }
            }
            let Some(conn) = self.source_vibe(id) else {
                if self.vibe.connections.contains_key(id) {
                    self.vibe.disconnect_host(id, cx);
                }
                if !home || !auto {
                    self.vibe.auto.remove(id);
                }
                continue;
            };
            if (selected || watching) && self.host_tab(id).is_none() {
                self.touch_probe(id);
            }
            let same = self
                .vibe
                .connections
                .get(id)
                .is_some_and(|old| Arc::ptr_eq(old, &conn));
            if !same {
                if self.vibe.connections.contains_key(id) {
                    self.vibe.disconnect_host(id, cx);
                }
                if !home && !selected && !watching {
                    // A replacement cannot complete the old connection's requests.
                    continue;
                }
                self.vibe.connections.insert(id.clone(), conn.clone());
                if selected
                    && id == &self.vibe.here.host
                    && self.vibe.requested.is_none()
                    && !self.vibe.here.project.is_empty()
                {
                    let place = &self.vibe.here;
                    self.vibe.requested = Some((
                        id.clone(),
                        json!({"op":"snapshot",
                        "project":place.project, "conversation":place.conversation,
                        "latest":self.vibe.selecting_latest()}),
                    ));
                }
            }
            let after = if same && !self.vibe.rechecking_import(id) {
                self.vibe.hosts.get(id).map_or(0, |s| s.version)
            } else {
                0
            };
            if let Some(s) = conn.vibe().overview(after, home && !pending) {
                if selected
                    && active
                    && s.connected
                    && !s.busy
                    && let Some(project) = s.selected()
                {
                    let recent = self
                        .local
                        .preferences
                        .vibe_recent
                        .entry(id.clone())
                        .or_default();
                    let item = dgl_core::model::RecentProject {
                        id: project.id.clone(),
                        name: project.name.clone(),
                    };
                    if recent.first() != Some(&item) && self.vibe.requested.is_none() {
                        recent.retain(|r| r.id != item.id);
                        recent.insert(0, item);
                        recent.truncate(12);
                        self.save();
                    }
                }
                self.vibe.accept(id, s, cx);
                cx.notify();
            }
            // Home, notification leases and background tabs only inspect. An explicit
            // selection can update before its queued project selection is restored.
            if selected
                && self.local.preferences.vibe_runner_auto_update
                && self.vibe.target_host() == id
                && (self.vibe.setup == Some(Projects) || active)
                && self.vibe.prompt.as_ref().is_none_or(|f| {
                    f.sessions.is_some()
                        && f.host == *id
                        && f.generation == Some(conn.state().generation.connection)
                })
                && self.runner_target_matches(id, &conn)
                && conn.state().browses_sessions()
                && !conn.state().checking
                && let Some(s) = self.vibe.hosts.get(id)
                && s.connected
                && !s.installed
                && !s.busy
                && s.error.is_empty()
                && s.runner.as_ref().is_some_and(|r| r.can_auto_update)
            {
                self.dispatch(
                    s.version,
                    json!({"op":"install","automatic":true,"confirmed":true}),
                    cx,
                );
            }
            let waiting = self.vibe.switching_page().then_some(&self.vibe.here);
            if watching
                && let Some(state) = self.vibe.hosts.get(id)
                && self.vibe.tabs.refresh(id, state, home, waiting, &conn)
            {
                cx.notify();
            }
            if selected {
                self.advance_session_import(&conn, cx);
                self.load_archived_chats(cx);
            }
            if selected
                && let Some((target, request)) = &self.vibe.requested
                && target == id
            {
                let Some(s) = self.vibe.hosts.get(id) else {
                    continue;
                };
                if s.connected && !s.busy {
                    let q = request.clone();
                    self.vibe.requested = None;
                    if s.installed {
                        self.dispatch_selection(s.version, q, cx);
                    } else {
                        self.vibe.selecting = Some(PageSelection {
                            latest: q["latest"] == true,
                            receipt: None,
                        });
                        self.vibe.open_setup(Projects);
                    }
                    cx.notify();
                }
            }
        }
    }
    pub(super) fn dispatch_selection(&mut self, version: u64, q: Value, cx: &mut Context<Self>) {
        let latest = q["latest"] == true;
        let receipt = self.dispatch(version, q, cx);
        self.vibe.selecting = Some(PageSelection { latest, receipt });
    }
    pub(super) fn dispatch(
        &mut self,
        version: u64,
        mut q: Value,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.vibe.archived() && archive::starts_work(&q) {
            self.snackbar.show_snackbar(t("vibe.archived_note"));
            return None;
        }
        let v = &mut self.vibe;
        let choosing = q["op"] == "model" && q["picker"] == "chat";
        if v.here.conversation.is_empty()
            && (choosing || matches!(text(&q["op"]), "orchestrate" | "fast"))
        {
            let state = v.state();
            if state.version != version
                || v.requested.is_some()
                || v.selecting.is_some()
                || state.selected().is_none()
                || state.project != v.here.project
                || !state.conversation.is_empty()
            {
                self.snackbar.show_snackbar(t("vibe.stale"));
                return None;
            }
            if q["op"] == "fast" {
                v.choose_draft_fast(text(&q["agent"]), q["enabled"] == true);
                cx.notify();
                return None;
            }
            // Keep only explicit draft choices. Other fields follow the project defaults.
            let (field, value) = if choosing {
                v.close_setup();
                ("profile", q["profile"].take())
            } else {
                ("orchestrate", q["level"].take())
            };
            let key = v.key();
            v.mark_options_edited(&key);
            v.initial.entry(key).or_insert_with(|| json!({}))[field] = value;
            cx.notify();
            return None;
        }
        if q["op"] != "send" {
            let model = q["op"] == "model";
            let id = self.dispatch_host(version, q, cx)?;
            if model {
                self.vibe.back_setup();
            }
            return Some(id);
        }
        if let Some(options) = v.initial_request() {
            q["initial"] = options;
        }
        // A submodule request uses a separate prompt, never the composer's text.
        let text = q
            .get("target")
            .is_none()
            .then(|| text(&q["text"]).to_string());
        let plan = q["plan"] == true;
        let id = self.dispatch_host(version, q, cx)?;
        self.vibe.remember_send(id.clone(), text, plan, cx);
        Some(id)
    }
    fn runner_target_matches(&self, id: &str, conn: &Arc<Connection>) -> bool {
        let active = self
            .tabs
            .iter()
            .find(|t| Arc::ptr_eq(&t.connection, conn))
            .map(|t| &t.host)
            .or_else(|| {
                self.probes
                    .get(id)
                    .filter(|p| p.connection.as_ref().is_some_and(|c| Arc::ptr_eq(c, conn)))
                    .map(|p| &p.host)
            });
        active.is_some_and(|host| {
            host.id == id
                && (id == local_host::ID
                    || self.local.hosts.iter().any(|saved| {
                        saved.id == id
                            && saved.endpoint() == host.endpoint()
                            && saved.username == host.username
                    }))
        })
    }
    fn dispatch_host(&mut self, version: u64, q: Value, cx: &mut Context<Self>) -> Option<String> {
        let state = self.vibe.target_state();
        if state.version != version || !state.connected || state.busy {
            self.snackbar.show_snackbar(t("vibe.stale"));
            return None;
        }
        let q = self.with_permissions(q);
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            return self.simulate(q, cx);
        }
        let host = self.vibe.target_host().to_owned();
        let conn = self.vibe.connections.get(&host)?.clone();
        if !self.showing_vibe()
            || self
                .source_vibe(&host)
                .is_none_or(|source| !Arc::ptr_eq(&source, &conn))
            || (q["op"] == "install" && !self.runner_target_matches(&host, &conn))
            || (!(q["op"] == "install" && q["automatic"] == true)
                && self
                    .vibe
                    .requested
                    .as_ref()
                    .is_some_and(|(id, _)| id == &host))
            || (q["op"] != "snapshot"
                && q["op"] != "install"
                && q["op"] != "register"
                && q["op"] != "folders"
                && q["op"] != "sessionFolder"
                && q["op"] != "importSession"
                && (self.vibe.selecting.is_some()
                    || host != self.vibe.here.host
                    || state.project != self.vibe.here.project
                    || state.conversation != self.vibe.here.conversation))
        {
            self.snackbar.show_snackbar(t("vibe.stale"));
            return None;
        }
        if q["op"] == "terminal" {
            let state = conn.state();
            if !state.browses_sessions()
                || state.checking
                || conn.vibe().overview(version, false).is_some()
            {
                self.snackbar.show_snackbar(t("vibe.stale"));
                return None;
            }
            let generation = state.generation.connection;
            let directory = self.vibe.state().selected()?.path.clone();
            let name = format!("dgl-project-{:x}", dgl_core::agent::now_ms());
            match conn.action(Action::OpenPreset {
                name,
                directory,
                generation,
            }) {
                Ok(request) => {
                    self.vibe.creating.insert(
                        (conn.state().handle, request),
                        (self.vibe.scope(), generation),
                    );
                }
                Err(_) => self.snackbar.show_snackbar(t("vibe.stale")),
            }
            return None;
        }
        let op = text(&q["op"]).to_string();
        let agent = text(&q["agent"]).to_owned();
        match conn.vibe_request(version, q) {
            Ok(id) => {
                if let Some(s) = self.vibe.hosts.get_mut(&host)
                    && !matches!(op.as_str(), "references" | "folders" | "sessionFolder")
                {
                    s.busy = true;
                    s.busy_agent = agent;
                    s.update_progress(&op);
                }
                self.vibe.tick = 0;
                cx.notify();
                Some(id)
            }
            Err(dgl_core::Error::NotReady) if op == "importSettings" => {
                self.vibe.import_not_ready();
                None
            }
            Err(_) => {
                self.snackbar.show_snackbar(t("vibe.stale"));
                None
            }
        }
    }
    pub(super) fn open_vibe(
        &mut self,
        host: String,
        project: String,
        chat: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.vibe.close_setup();
        self.vibe.back.push(self.vibe.here.clone());
        self.vibe.forward.clear();
        self.vibe.reveal_chat();
        self.vibe.here = Place {
            host: host.clone(),
            project: project.clone(),
            conversation: chat.clone().unwrap_or_default(),
            screen: Chat,
        };
        self.vibe.tabs.open(&self.vibe.here, chat.is_none());
        self.select_vibe(host, project, chat, cx)
    }
    pub(super) fn select_vibe(
        &mut self,
        host: String,
        project: String,
        chat: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.vibe.reference = None;
        self.vibe.selecting = None;
        self.vibe.here.host = host.clone();
        self.vibe.here.project = project.clone();
        // A project shortcut opens the latest chat. History and New chat can
        // explicitly select the empty conversation even when other chats exist.
        let latest = chat.is_none();
        self.vibe.here.conversation = chat.unwrap_or_default();
        let request = json!({"op":"snapshot","project":project,
            "conversation":self.vibe.here.conversation,"latest":latest});
        self.vibe.prompt = None;
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            self.dispatch_selection(self.vibe.state().version, request, cx);
            return;
        }
        self.vibe.requested = (!project.is_empty()).then_some((host.clone(), request));
        self.connect_vibe_host(host, cx);
    }
    pub(super) fn connect_vibe_host(&mut self, host: String, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            return;
        }
        let Some(h) = self.vibe_hosts().into_iter().find(|h| h.id == host) else {
            return;
        };
        self.vibe.auto.remove(&host);
        let browsing = self.vibe.project_host.is_some();
        if let Some(id) = self.host_tab(&host) {
            if !browsing {
                self.activate_tab(id);
            }
        } else {
            let previous = self.workspace.selected();
            if self.start_tab(host_tree::probe_host(&h), cx).is_some()
                && browsing
                && let Some(id) = previous
            {
                self.activate_tab(id);
            }
        }
        self.vibe.tick = 0;
        self.poll_vibe(cx);
    }
    pub(super) fn connection_controls(&self, cx: &mut Context<Self>) -> Div {
        let id = self.vibe.target_host();
        let Some(tab) = self.tabs.iter().find(|t| t.host.id == id) else {
            return div().child(t("vibe.connect"));
        };
        let state = tab.connection.state();
        let tid = tab.id;
        if state.phase == Phase::TrustRequired
            && let Some(fp) = state.fingerprint.clone()
        {
            let endpoint = tab.host.endpoint();
            return column()
                .p_2()
                .child(tr!("workspace.first_connection_prompt", endpoint, fp))
                .child(self.vbtn(
                    "v-trust",
                    t("workspace.trust_after_verify"),
                    cx,
                    move |s, _, cx| {
                        if s.tabs.iter().find(|t| t.id == tid).is_none_or(|t| {
                            t.host.endpoint() != endpoint
                                || t.connection.state().fingerprint.as_ref() != Some(&fp)
                        }) {
                            return;
                        }
                        if let Err(e) = storage::write(
                            &storage::trust_ref(&endpoint),
                            &Credential {
                                password: fp.clone(),
                                private_key: String::new(),
                                passphrase: String::new(),
                            },
                        ) {
                            s.snackbar.show_snackbar(tr!(
                                "workspace.host_key_save_failed",
                                storage::describe(&e)
                            ));
                            return;
                        }
                        s.local.trust.insert(endpoint.clone(), fp.clone());
                        if s.save() {
                            s.reconnect_tab(tid, cx);
                        }
                    },
                ));
        }
        column()
            .p_2()
            .child(state.retry_message().unwrap_or_else(|| {
                t(if state.phase == Phase::Shell {
                    "vibe.unavailable"
                } else {
                    "vibe.offline"
                })
                .into()
            }))
            .child(self.vbtn(
                "v-reconnect",
                t("workspace.retry_refresh"),
                cx,
                move |s, _, cx| {
                    s.reconnect_tab(tid, cx);
                },
            ))
    }
    pub(super) fn vibe_settings(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        if v.setup == Some(ImportSettings) {
            return self.import_settings(cx);
        }
        let s = v.state();
        let Some(project) = s.selected() else {
            return self.projects(cx);
        };
        let p = self.palette;
        if v.setup == Some(Models) {
            return self.model_picker(s, cx);
        }
        let mut out = v.list("v-settings").px(px(24.)).py(px(GUTTER)).gap_3();
        if v.category.unwrap_or_default() == 0 {
            out = out
                .child(
                    row()
                        .child(title(t("vibe.agent_connections")))
                        .child(self.ask(
                            "v-project-name",
                            t("vibe.rename"),
                            t("vibe.name"),
                            json!({"op":"renameProject"}),
                            cx,
                        )),
                )
                .child(
                    self.yolo_option("v-toggle-yolo", self.yolo(), cx, |s, _, _| {
                        s.set_yolo(!s.yolo())
                    }),
                )
                .child(self.agent_connections(agents::Source::Project(s), cx));
        } else if v.category == Some(1) {
            out = out.child(
                section(p, t("vibe.models_roles")).px_0().child(
                    self.vbtn(
                        "v-import-project",
                        t("vibe.import_project"),
                        cx,
                        |s, _, _| {
                            s.vibe.open_setup(ImportSettings);
                        },
                    )
                    .text_color(rgb(p.accent))
                    .child(UiIcon::ChevronRight.render(p.muted)),
                ),
            );
            let settings = &project.settings;
            for (picker, label) in std::iter::once((
                "main".to_owned(),
                format!("{}  {}", t("vibe.main"), profile(&settings["main"])),
            ))
            .chain(
                settings["roles"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| {
                        (
                            format!("role:{name}"),
                            format!("{name}  {}", profile(value)),
                        )
                    }),
            )
            .chain([("add".to_owned(), t("vibe.add_role").into())])
            {
                let role = picker.strip_prefix("role:").map(str::to_owned);
                let agent = match &role {
                    Some(role) => &settings["roles"][role]["agent"],
                    None if picker == "main" => &settings["main"]["agent"],
                    None => &Value::Null,
                };
                let mut line = row().children(self.logo(text(agent), 16.)).child(
                    self.vbtn(
                        format!("v-picker-{picker}"),
                        label.clone(),
                        cx,
                        move |s, _, _| {
                            s.vibe.picker = picker.clone();
                            s.vibe.open_setup(Models)
                        },
                    )
                    .native_tooltip(label)
                    .min_w_0()
                    .flex_shrink()
                    .bg(rgb(p.panel))
                    .child(UiIcon::ChevronRight.render(p.muted)),
                );
                if let Some(role) = role {
                    line = line.child(
                        self.ask(
                            format!("v-drop-{role}"),
                            t("vibe.delete"),
                            "",
                            json!({"op":"removeRole","role":role,"context":role}),
                            cx,
                        )
                        .text_color(rgb(p.danger)),
                    );
                }
                out = out.child(line);
            }
            out = out.child(section(p, t("vibe.fallback")).px_0()).child(
                div()
                    .text_color(rgb(p.muted))
                    .child(t("vibe.fallback_note")),
            );
            for (i, value) in s.fallbacks().iter().enumerate() {
                let label = profile(value);
                out = out.child(
                    row()
                        .child(
                            div()
                                .debug_selector(move || format!("v-fallback-row-{i}"))
                                .min_w_0()
                                .truncate()
                                .child(format!("{}.  {label}", i + 1)),
                        )
                        .when(i > 0, |d| {
                            d.child(self.vicon(
                                format!("v-fallback-up-{i}"),
                                UiIcon::ArrowUp,
                                format!("{}  {label}", t("vibe.fallback_raise")),
                                cx,
                                self.cmd_action(json!({"op":"raiseFallback","index":i})),
                            ))
                        })
                        .child(self.vicon(
                            format!("v-fallback-drop-{i}"),
                            UiIcon::Close,
                            format!("{}  {label}", t("vibe.delete")),
                            cx,
                            self.cmd_action(json!({"op":"removeFallback","index":i})),
                        )),
                );
            }
            if s.fallbacks().len() < MAX_FALLBACKS {
                out = out.child(fit(self
                    .vbtn(
                        "v-picker-fallback",
                        t("vibe.fallback_add"),
                        cx,
                        |s, _, _| {
                            s.vibe.picker = "fallback".into();
                            s.vibe.open_setup(Models)
                        },
                    )
                    .bg(rgb(p.panel))));
            }
        } else {
            let settings = &project.settings;
            let git = v.category == Some(3);
            let mut options = column().flex_shrink_0().gap_3().child(
                section(
                    p,
                    t(if git {
                        "vibe.git_work"
                    } else {
                        "vibe.collaboration"
                    }),
                )
                .px_0(),
            );
            if !git {
                options = options.child(self.team_choices(true, cx));
            }
            for (key, label) in [
                ("isolate", "vibe.isolate"),
                ("autoPlan", "vibe.auto_plan"),
                ("autoApply", "vibe.auto_apply"),
            ] {
                if git != matches!(key, "isolate" | "autoApply") {
                    continue;
                }
                let enabled = settings[key] == true;
                options = options.child(fit(self
                    .vcheckbox(
                        format!("v-toggle-{key}"),
                        t(label),
                        enabled,
                        cx,
                        self.cmd_action(json!({"op":"toggle","field":key})),
                    )
                    .whitespace_nowrap()
                    .child(checked_state(p, enabled))
                    .when(s.busy || !s.connected, |d| d.opacity(0.6))));
            }
            out = out.child(options);
        }
        column().flex_1().child(out)
    }
}
