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
        let home = visible && self.vibe.here.screen == Home;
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
        self.vibe
            .hosts
            .retain(|id, _| hosts.iter().any(|h| &h.id == id));
        for host in hosts {
            let id = &host.id;
            let selected = visible && !home && id == &self.vibe.here.host;
            let pending =
                self.vibe.sent.contains_key(id) || self.vibe.hosts.get(id).is_some_and(|s| s.busy);
            if !home && !selected && !pending {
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
            if selected && self.host_tab(id).is_none() {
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
                if !home && !selected {
                    // A replacement cannot complete the old connection's requests.
                    continue;
                }
                self.vibe.connections.insert(id.clone(), conn.clone());
                if selected && self.vibe.requested.is_none() && !self.vibe.here.project.is_empty() {
                    let place = &self.vibe.here;
                    self.vibe.requested = Some((
                        id.clone(),
                        json!({"op":"snapshot",
                        "project":place.project, "conversation":place.conversation}),
                    ));
                }
            }
            let after = if same {
                self.vibe.hosts.get(id).map_or(0, |s| s.version)
            } else {
                0
            };
            if let Some(s) = conn.vibe().overview(after, home && !pending) {
                let moved = self
                    .vibe
                    .hosts
                    .get(id)
                    .is_none_or(|old| old.project != s.project);
                if selected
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
                    if moved
                        && self.vibe.here.screen == Projects
                        && self
                            .vibe
                            .prompt
                            .as_ref()
                            .is_none_or(|f| f.sessions.is_none())
                    {
                        self.vibe.here.screen = Chat;
                    }
                }
                self.vibe.accept(id, s, cx);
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
                        self.dispatch(s.version, q, cx);
                    } else {
                        self.vibe.here.screen = Projects;
                    }
                    cx.notify();
                }
            }
        }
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
                || state.selected().is_none()
                || state.project != v.here.project
                || !state.conversation.is_empty()
            {
                self.snackbar.show_snackbar(t("vibe.stale"));
                return None;
            }
            // Keep only explicit draft choices. Other fields follow the project defaults.
            let (field, value) = if choosing {
                v.here.screen = Chat;
                ("profile", q["profile"].take())
            } else {
                ("orchestrate", Value::Bool(!v.orchestrating()))
            };
            let key = v.key();
            v.initial.entry(key).or_insert_with(|| json!({}))[field] = value;
            cx.notify();
            return None;
        }
        if q["op"] != "send" {
            return self.dispatch_host(version, q, cx);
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
        let id = self.dispatch_host(version, q, cx)?;
        self.vibe.sent.insert(
            host,
            PendingDraft {
                id: id.clone(),
                key,
                text,
                initial,
            },
        );
        Some(id)
    }
    fn dispatch_host(&mut self, version: u64, q: Value, cx: &mut Context<Self>) -> Option<String> {
        #[cfg(debug_assertions)]
        if self.vibe.sample {
            return self.simulate(q, cx);
        }
        let host = &self.vibe.here.host;
        let conn = self.vibe.connections.get(host)?.clone();
        if !self.showing_vibe()
            || self
                .source_vibe(host)
                .is_none_or(|source| !Arc::ptr_eq(&source, &conn))
            || self.vibe.requested.is_some()
            || (q["op"] != "snapshot"
                && q["op"] != "install"
                && q["op"] != "register"
                && q["op"] != "folders"
                && q["op"] != "sessionFolder"
                && q["op"] != "importSession"
                && (self.vibe.state().project != self.vibe.here.project
                    || self.vibe.state().conversation != self.vibe.here.conversation))
            || self.vibe.state().version != version
            || !self.vibe.state().connected
            || self.vibe.state().busy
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
        match conn.vibe_request(version, q) {
            Ok(id) => {
                if let Some(s) = self.vibe.hosts.get_mut(host) {
                    if !matches!(op.as_str(), "references" | "folders" | "sessionFolder") {
                        s.busy = true;
                    }
                }
                if op == "model" {
                    self.vibe.here.screen = match self.vibe.picker.as_str() {
                        "chat" => Chat,
                        t if t.starts_with("task:") => Tasks,
                        _ => Settings,
                    };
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
        self.vibe.back.push(self.vibe.here.clone());
        self.vibe.forward.clear();
        self.vibe.maximized = None;
        self.vibe.here.screen = Chat;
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
            self.simulate(request, cx);
            return;
        }
        let Some(h) = self.vibe_hosts().into_iter().find(|h| h.id == host) else {
            return;
        };
        self.vibe.auto.remove(&host);
        if let Some(id) = self.host_tab(&host) {
            self.activate_tab(id);
        } else {
            self.start_tab(host_tree::probe_host(&h), cx);
        }
        if project.is_empty() {
            self.vibe.here.screen = Projects;
        }
        self.vibe.requested = (!project.is_empty()).then_some((host, request));
        self.vibe.tick = 0;
        self.poll_vibe(cx);
    }
    pub(super) fn connection_controls(&self, cx: &mut Context<Self>) -> Div {
        let id = &self.vibe.here.host;
        let Some(tab) = self.tabs.iter().find(|t| &t.host.id == id) else {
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
                            s.activate_tab(tid);
                            s.reconnect(cx);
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
                    s.activate_tab(tid);
                    s.reconnect(cx);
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
        let mut out = self.vibe.list("v-settings").p(px(GUTTER)).gap_2();
        if v.here.screen == Models {
            out = out.child(section(p, t("vibe.choose")));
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
                    |s, _, _| s.vibe.go(Tasks),
                ));
            }
            for a in s.agents.iter().filter(|a| a.active) {
                for (name, levels) in &a.models {
                    let mut group = group(p).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}  ·  {name}", a.agent)),
                    );
                    let mut choices = row().flex_wrap();
                    for effort in std::iter::once("").chain(levels.iter().map(String::as_str)) {
                        let mut q = json!({"op":"model","picker":v.picker,"profile":{"agent":a.agent,"model":name,"effort":effort}});
                        if let Some(ticket) = assignment {
                            q["approval"] = ticket.id.clone().into();
                            q["revision"] = ticket.revision.into();
                        }
                        let id = format!("v-model-{}-{name}-{effort}", a.agent);
                        let label = if effort.is_empty() {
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
                    group = group.child(choices);
                    out = out.child(group);
                }
            }
            out = out.child(self.vbtn("v-back-setup", t("vibe.setup"), cx, |s, _, _| {
                s.vibe.go(Settings)
            }));
        } else {
            out = out.child(section(p, t("vibe.setup"))).child(
                row()
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(160.)).child(t("vibe.check_hint")))
                    .child(self.ask(
                        "v-project-name",
                        t("vibe.rename"),
                        t("vibe.name"),
                        json!({"op":"renameProject"}),
                        cx,
                    )),
            );
            for agent in dgl_core::agent::Agent::ALL {
                let key = agent.key();
                let mut tools = row().flex_wrap().child(self.cmd(
                    format!("v-probe-{key}"),
                    t("vibe.check"),
                    json!({"op":"probe","agent":key}),
                    cx,
                ));
                let mut info = agent.label().to_string();
                if let Some(a) = s.agents.iter().find(|a| a.agent == key) {
                    info.push_str(&format!(
                        "  {}   {}\n{}",
                        a.version,
                        if a.active {
                            t("vibe.ready")
                        } else {
                            a.error.as_deref().unwrap_or_default()
                        },
                        a.path
                    ));
                    if a.token.is_some() && !a.version.is_empty() {
                        for (install, label) in [(true, "vibe.hook"), (false, "vibe.unhook")] {
                            if install || a.installed {
                                tools=tools.child(self.ask(format!("v-hook-{key}-{install}"),t(label),"",json!({"op":"hook","agent":key,"token":a.token,"install":install,"context":a.path}),cx));
                            }
                        }
                    }
                    if let Some(installer) = a.installer.as_ref().filter(|s| !s.is_empty()) {
                        tools = tools.child(self.ask(
                            format!("v-update-{key}"),
                            t("vibe.update"),
                            "",
                            json!({"op":"update","agent":key,"context":installer}),
                            cx,
                        ));
                    }
                }
                out = out.child(group(p).child(div().child(info)).child(tools));
            }
            out = out.child(section(p, t("vibe.model")));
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
                let mut line = row().child(
                    self.vbtn(format!("v-picker-{picker}"), label, cx, move |s, _, _| {
                        s.vibe.picker = picker.clone();
                        s.vibe.go(Models)
                    })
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
            let mut options = group(p);
            for (key, label) in [
                ("orchestrate", "vibe.orchestrate"),
                ("isolate", "vibe.isolate"),
                ("autoPlan", "vibe.auto_plan"),
                ("autoApply", "vibe.auto_apply"),
            ] {
                let enabled = settings[key] == true;
                options = options.child(
                    row().child(div().flex_1().min_w_0().child(t(label))).child(
                        self.ask(
                            format!("v-toggle-{key}"),
                            t(if enabled {
                                "vibe.disable"
                            } else {
                                "vibe.enable"
                            }),
                            "",
                            json!({"op":"toggle","field":key,"context":t(label)}),
                            cx,
                        )
                        .min_w(px(76.))
                        .when(enabled, |d| d.bg(rgb(p.selection))),
                    ),
                );
            }
            out = out.child(options);
        }
        column()
            .flex_1()
            .child(out)
            .child(
                toolbar(p).child(self.vbtn("v-setup-back", t("vibe.back"), cx, |s, _, _| {
                    s.vibe.go(Chat)
                })),
            )
    }
}
