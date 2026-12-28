use super::activity::section;
use super::*;
impl Desktop {
    fn vibe_hosts(&self) -> Vec<HostProfile> {
        std::iter::once(self.local_host())
            .chain(self.local.hosts.clone())
            .collect()
    }
    fn source_vibe(&self, id: &str) -> Option<Arc<Connection>> {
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
            let after = if same {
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
            if watching
                && let Some(state) = self.vibe.hosts.get(id)
                && self.vibe.tabs.refresh(id, state, home, &conn)
            {
                cx.notify();
            }
            if selected {
                self.advance_session_import(&conn, cx);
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
        let v = &mut self.vibe;
        let choosing = q["op"] == "model" && q["picker"] == "chat";
        if v.here.conversation.is_empty() && (choosing || q["op"] == "orchestrate") {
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
            // Keep only explicit draft choices. Other fields follow the project defaults.
            let (field, value) = if choosing {
                v.close_setup();
                ("profile", q["profile"].take())
            } else {
                ("orchestrate", q["level"].take())
            };
            let key = v.key();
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
        let host = v.here.host.clone();
        let key = v.key();
        let initial = v.initial_options().cloned();
        if let Some(options) = &initial {
            q["initial"] = options.clone();
        }
        // A submodule request uses a separate prompt, never the composer's text.
        let text = q
            .get("target")
            .is_none()
            .then(|| text(&q["text"]).to_string());
        let plan = q["plan"] == true;
        let id = self.dispatch_host(version, q, cx)?;
        self.vibe.sent.insert(
            host,
            PendingDraft {
                id: id.clone(),
                key,
                text,
                initial,
                plan,
            },
        );
        Some(id)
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
            || self
                .vibe
                .requested
                .as_ref()
                .is_some_and(|(id, _)| id == &host)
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
        self.vibe.terminal = self
            .vibe
            .terminals
            .get(&self.vibe.scope())
            .and_then(|t| t.last().copied());
        self.vibe.prompt = None;
        self.vibe.task_scroll = ScrollHandle::new();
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
        let s = v.state();
        let Some(project) = s.selected() else {
            return self.projects(cx);
        };
        let p = self.palette;
        let models = v.setup == Some(Models);
        let mut out = v
            .list(if models { "v-models" } else { "v-settings" })
            .p(px(GUTTER))
            .gap_2();
        if models {
            let task = v.picker.strip_prefix("task:");
            let assignment = v.assignment.as_ref().filter(|_| task.is_some());
            if let Some(id) = task
                && (v.task() != id
                    || s.status != "waiting"
                    || !assignment.is_some_and(|ticket| s.approvals.contains(ticket))
                    || !s.tasks.iter().any(|t| t.id == id && t.status == "proposed"))
            {
                return column().flex_1().child(t("vibe.stale")).child(self.vbtn(
                    "v-recheck-tasks",
                    t("vibe.tasks"),
                    cx,
                    |s, _, _| {
                        s.vibe.close_setup();
                        if s.vibe.here.screen != Tasks {
                            s.vibe.go(Tasks);
                        }
                    },
                ));
            }
            if !s.agents.iter().any(VibeAgent::selectable) {
                return column().flex_1().child(
                    out.child(t(if s.checking_agents.is_empty() {
                        "vibe.empty_models"
                    } else {
                        "vibe.discovering"
                    }))
                    .child(self.agent_connections(agents::Source::Project(s), cx)),
                );
            }
            out = out.child(
                row()
                    .flex_wrap()
                    .child(self.vbtn(
                        "v-back-setup",
                        t("vibe.agent_connections"),
                        cx,
                        |s, _, _| {
                            s.vibe.category = Some(0);
                            s.vibe.navigation.reset_scroll("v-settings");
                            s.vibe.open_setup(Settings);
                        },
                    ))
                    .when(!s.checking_agents.is_empty(), |d| {
                        d.child(t("agent.inspecting"))
                    }),
            );
            for a in s.agents.iter().filter(|a| a.selectable()) {
                for (name, levels) in &a.models {
                    let label = format!("{}  ·  {name}", a.agent);
                    let group = row().flex_wrap().bg(rgb(p.panel)).px_2().py_1().child(
                        title(label.clone())
                            .id(SharedString::from(format!("v-name-{}-{name}", a.agent)))
                            .min_w(px(184.))
                            .native_tooltip(label),
                    );
                    let mut choices = row().max_w_full().flex_wrap();
                    for effort in std::iter::once("").chain(levels.iter().map(String::as_str)) {
                        let mut q = json!({"op":"model","picker":v.picker,"profile":{"agent":a.agent,"model":name,"effort":effort}});
                        if let Some(ticket) = assignment {
                            q["approval"] = ticket.id.clone().into();
                            q["revision"] = ticket.revision.into();
                        }
                        let id = format!("v-model-{}-{name}-{effort}", a.agent);
                        let label = if levels.is_empty() {
                            t("vibe.use_model")
                        } else if effort.is_empty() {
                            t("vibe.default")
                        } else {
                            effort
                        };
                        choices = choices.child(
                            if v.picker == "add" {
                                self.vbtn(id, label.to_string(), cx, move |s, _, cx| {
                                    s.form(t("vibe.add_role"), t("vibe.role"), q.clone(), cx)
                                })
                            } else {
                                self.cmd(id, label.to_string(), q, cx)
                            }
                            .min_w(px(60.)),
                        );
                    }
                    out = out.child(group.child(choices));
                }
            }
        } else if v.category.unwrap_or_default() == 0 {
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
            out = out.child(section(p, t("vibe.models_roles")));
            let settings = &project.settings;
            for (picker, label) in [
                (
                    "main".to_owned(),
                    format!("{}  {}", t("vibe.main"), profile(&settings["main"])),
                ),
                ("add".to_owned(), t("vibe.add_role").into()),
            ]
            .into_iter()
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
            ) {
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
                    .flex_1()
                    .justify_start(),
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
            out = out.child(section(p, t("vibe.fallback"))).child(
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
                                .flex_1()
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
                out = out.child(
                    self.vbtn(
                        "v-picker-fallback",
                        t("vibe.fallback_add"),
                        cx,
                        |s, _, _| {
                            s.vibe.picker = "fallback".into();
                            s.vibe.open_setup(Models)
                        },
                    )
                    .justify_start(),
                );
            }
        } else {
            let settings = &project.settings;
            let git = v.category == Some(3);
            let mut options = group(p).child(section(
                p,
                t(if git {
                    "vibe.git_work"
                } else {
                    "vibe.collaboration"
                }),
            ));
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
                options = options.child(
                    self.vcheckbox(
                        format!("v-toggle-{key}"),
                        t(label),
                        enabled,
                        cx,
                        self.cmd_action(json!({"op":"toggle","field":key})),
                    )
                    .w_full()
                    .h_auto()
                    .min_h(px(CONTROL_HEIGHT))
                    .py_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(on_off(enabled)),
                    )
                    .when(s.busy || !s.connected, |d| d.opacity(0.6)),
                );
            }
            out = out.child(options);
        }
        column().flex_1().child(out)
    }
}
