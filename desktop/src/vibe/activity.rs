use super::*;
fn stamp(time: Option<f64>) -> String {
    time.and_then(|n| chrono::DateTime::from_timestamp(n as i64, 0))
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn log_line(e: &VibeEvent, mode: usize) -> Option<String> {
    if (mode == 3 && !matches!(e.kind.as_str(), "conflict" | "error" | "failed"))
        || (mode == 4 && e.kind == "tool")
    {
        return None;
    }
    Some(format!(
        "{}  {}  {}  {}   {}",
        stamp(e.time),
        e.agent,
        e.task.chars().take(6).collect::<String>(),
        if e.kind == "tool" {
            t("vibe.tool")
        } else {
            &e.kind
        },
        if e.kind == "sequential" {
            t("vibe.sequential")
        } else {
            e.body.lines().next().unwrap_or("")
        }
    ))
}

#[derive(Clone)]
pub(super) struct HomeLogRow {
    host: String,
    project: String,
    conversation: String,
    seq: u64,
    time: Option<f64>,
    pub(super) source: String,
    line: String,
}

impl HomeLogRow {
    fn open(&self, app: &mut Desktop, cx: &mut Context<Desktop>) {
        // The list can refresh or lose a connection between painting and clicking.
        if app.vibe.here.screen == Home
            && app.vibe.hosts.get(&self.host).is_some_and(|s| {
                s.connected
                    && s.home_events.iter().any(|e| {
                        e.seq == self.seq
                            && e.project == self.project
                            && e.conversation == self.conversation
                    })
            })
        {
            app.vibe.search = false;
            app.open_vibe(
                self.host.clone(),
                self.project.clone(),
                Some(self.conversation.clone()),
                cx,
            );
        }
    }
}
fn section(p: theme::Palette, name: &str) -> Div {
    row()
        .px_2()
        .h(px(29.))
        .bg(rgb(p.session_header))
        .text_size(px(12.))
        .child(title(name.to_owned()))
}
fn bucket(item: &VibeSummary) -> usize {
    if item.approvals + item.reviews > 0 {
        1
    } else {
        match item.status.as_str() {
            "failed" => 2,
            "running" | "waiting" | "stopping" => 3,
            _ => 4,
        }
    }
}
fn goal(task: &VibeTask) -> String {
    match task.kind.as_str() {
        "plan" => t("vibe.plan"),
        "review" => t("vibe.review"),
        "main" => t("vibe.main"),
        _ => &task.spec.goal,
    }
    .into()
}
fn display_body(message: &VibeMessage) -> String {
    let mut body = message.body.clone();
    for path in &message.links {
        for link in [format!("]({path})"), format!("](./{path})")] {
            while let Some(end) = body.find(&link) {
                let Some(start) = body[..end].rfind('[') else {
                    break;
                };
                body.replace_range(end..end + link.len(), "");
                body.remove(start);
            }
        }
    }
    body
}
fn markdown(p: theme::Palette, body: &str) -> Div {
    let mut out = column().gap_1().text_size(px(14.));
    let mut code = false;
    for line in body.lines() {
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        let heading = line.starts_with('#') && !code;
        let mono = code || line.starts_with('|');
        let mut value = String::new();
        let mut highlights = Vec::new();
        if mono {
            value.push_str(line);
        } else {
            let line = if heading {
                line.trim_start_matches('#').trim_start()
            } else {
                line
            };
            let line = if let Some(item) = line.strip_prefix("- ") {
                value.push_str("• ");
                item
            } else {
                line
            };
            for (bold, segment) in line.split("**").enumerate() {
                for (inline, span) in segment.split('`').enumerate() {
                    let start = value.len();
                    value.push_str(span);
                    if !span.is_empty() && (bold % 2 == 1 || inline % 2 == 1) {
                        highlights.push((
                            start..value.len(),
                            HighlightStyle {
                                font_weight: (bold % 2 == 1).then_some(FontWeight::SEMIBOLD),
                                color: (inline % 2 == 1).then_some(rgb(p.accent).into()),
                                background_color: (inline % 2 == 1).then_some(rgb(p.input).into()),
                                ..Default::default()
                            },
                        ));
                    }
                }
            }
        }
        out = out.child(
            div()
                .w_full()
                .when(mono, |d| {
                    d.font_family(platform::TERMINAL_FONT)
                        .bg(rgb(p.input))
                        .text_size(px(12.))
                })
                .when(heading, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(StyledText::new(value).with_highlights(highlights)),
        );
    }
    out
}
impl Desktop {
    pub(super) fn host_label(&self, host: &str) -> String {
        if host == local_host::ID {
            return "Local".into();
        }
        self.local
            .hosts
            .iter()
            .find(|h| h.id == host)
            .map(|h| h.alias.clone())
            .unwrap_or_else(|| host.into())
    }
    fn projects_list(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let v = &self.vibe;
        let query = v.query(cx);
        let mut tree = column().flex_shrink_0();
        let mut sources: Vec<_> = v
            .hosts
            .keys()
            .chain(self.local.preferences.vibe_recent.keys())
            .collect();
        sources.sort();
        sources.dedup();
        for host in sources {
            let s = v.hosts.get(host);
            let mut seen = HashSet::new();
            let items = self
                .local
                .preferences
                .vibe_recent
                .get(host)
                .into_iter()
                .flatten()
                .map(|r| (&r.id, &r.name))
                .chain(
                    s.into_iter()
                        .flat_map(|s| &s.projects)
                        .map(|r| (&r.id, &r.name)),
                );
            for (id, name) in items {
                if !seen.insert(id) || !name.to_lowercase().contains(&query) {
                    continue;
                }
                let active = host == &v.here.host && id == &v.here.project;
                let (h, k) = (host.clone(), id.clone());
                let n = s.map_or(0, |s| {
                    s.summaries
                        .iter()
                        .filter(|r| r.project == *id)
                        .map(|r| r.approvals)
                        .sum::<u32>()
                });
                tree = tree
                    .child(
                        self.vbtn(
                            format!("v-project-{host}-{id}"),
                            format!("{}  {name}", if active { "▾" } else { "▸" }),
                            cx,
                            move |s, _, cx| s.open_vibe(h.clone(), k.clone(), None, cx),
                        )
                        .w_full()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(active, |d| d.bg(rgb(p.selection)))
                        .when(n > 0, |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_color(rgb(p.caution))
                                    .child(format!("◆ {n}")),
                            )
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .pl(px(24.))
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(self.host_label(host)),
                    );
                if active && let Some(s) = s {
                    for c in &s.conversations {
                        let (h, k, cid) = (host.clone(), id.clone(), c.id.clone());
                        tree = tree.child(
                            self.vbtn(
                                format!("v-c-{cid}"),
                                format!(
                                    "{}  {}",
                                    if c.archived != 0 {
                                        t("vibe.archived")
                                    } else if c.status.as_deref() == Some("running") {
                                        "●"
                                    } else {
                                        "○"
                                    },
                                    c.name
                                ),
                                cx,
                                move |s, _, cx| {
                                    s.open_vibe(h.clone(), k.clone(), Some(cid.clone()), cx)
                                },
                            )
                            .pl(px(22.))
                            .w_full()
                            .when(c.id == s.conversation, |d| d.text_color(rgb(p.accent))),
                        );
                    }
                    let (h, k) = (host.clone(), id.clone());
                    tree = tree.child(
                        self.vbtn(
                            "v-new",
                            format!("＋ {}", t("vibe.new")),
                            cx,
                            move |s, _, cx| {
                                s.open_vibe(h.clone(), k.clone(), Some(String::new()), cx)
                            },
                        )
                        .pl(px(22.)),
                    );
                }
            }
        }
        tree
    }
    pub(super) fn vibe_tree(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut tree = list("v-tree");
        match self.vibe.here.screen {
            Files | Changes => tree = tree.child(self.file_tree(cx)),
            Tasks => {
                for task in &self.vibe.state().tasks {
                    let id = task.id.clone();
                    tree = tree.child(
                        self.vbtn(format!("v-task-{id}"), goal(task), cx, move |s, _, cx| {
                            s.vibe.task = id.clone();
                            s.dispatch(s.vibe.state().version, json!({"op":"task","task":id}), cx);
                        })
                        .w_full(),
                    )
                }
            }
            _ => {
                tree = tree.child(self.projects_list(cx)).child(
                    self.vbtn("v-add-host", t("vibe.register"), cx, |s, _, _| {
                        s.vibe.go(Projects)
                    })
                    .text_color(rgb(self.palette.accent)),
                )
            }
        }
        tree
    }
    pub(super) fn projects(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let mut panel = list("v-hosts")
            .child(section(p, t("vibe.projects")))
            .child(self.projects_list(cx))
            .child(section(p, t("common.hosts")));
        for h in std::iter::once(self.local_host()).chain(self.local.hosts.iter().cloned()) {
            let id = h.id.clone();
            let active = id == v.here.host;
            let enabled = self.local.preferences.vibe_auto.contains(&id);
            panel = panel.child(
                row()
                    .h(px(32.))
                    .child(
                        self.vbtn(format!("v-host-{id}"), h.alias, cx, move |s, _, cx| {
                            s.select_vibe(id.clone(), String::new(), None, cx)
                        })
                        .when(active, |d| d.bg(rgb(p.selection))),
                    )
                    .child(if enabled {
                        self.vbtn(
                            format!("v-auto-{}", h.id),
                            format!("✓ {}", t("vibe.auto")),
                            cx,
                            move |s, _, _| {
                                s.local.preferences.vibe_auto.retain(|k| k != &h.id);
                                s.save();
                            },
                        )
                    } else {
                        self.ask(
                            format!("v-auto-{}", h.id),
                            t("vibe.auto"),
                            "",
                            json!({"op":"auto","host":h.id,"context":t("vibe.confirm_auto")}),
                            cx,
                        )
                    }),
            );
        }
        panel = panel.child(
            self.vbtn("v-new-host", t("host.add_short"), cx, |s, _, cx| {
                s.edit(None, cx)
            }),
        );
        let state = v.state();
        if !v.here.host.is_empty() {
            panel = panel.child(section(p, &self.host_label(&v.here.host)));
            if !state.connected {
                panel = panel.child(self.connection_controls(cx));
            } else if !state.installed {
                panel = panel.child(div().p_2().child(t("vibe.consent"))).child(
                    self.ask(
                        "v-install",
                        t("vibe.install"),
                        "",
                        json!({"op":"install"}),
                        cx,
                    )
                    .bg(rgb(p.selection)),
                );
            } else {
                panel = panel.child(
                    self.ask(
                        "v-register",
                        t("vibe.register"),
                        t("vibe.path"),
                        json!({"op":"register"}),
                        cx,
                    )
                    .bg(rgb(p.selection)),
                );
            }
        }
        column().flex_1().child(panel)
    }
    pub(super) fn overview(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let filter = v.query(cx);
        let mut panel = list("v-summary");
        if v.search {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .px_2()
                    .text_color(rgb(p.muted))
                    .child(format!(
                        "{} · {} · {}",
                        t("vibe.project"),
                        t("vibe.agent"),
                        t("vibe.status")
                    )),
            );
        }
        let labels = [
            "vibe.all",
            "vibe.attention",
            "vibe.failed",
            "vibe.running",
            "vibe.recent",
        ];
        let mut rows = vec![];
        for (host, s) in &v.hosts {
            if !s.connected {
                continue;
            }
            for r in &s.summaries {
                let Some(project) = s.projects.iter().find(|p| p.id == r.project) else {
                    continue;
                };
                if format!("{} {} {} {}", project.name, r.name, r.agent, r.status)
                    .to_lowercase()
                    .contains(&filter)
                {
                    rows.push((host, r, &project.name));
                }
            }
        }
        let running = rows
            .iter()
            .filter(|(_, r, _)| r.status == "running")
            .count();
        let waiting = rows
            .iter()
            .filter(|(_, r, _)| r.status == "waiting")
            .count();
        let bar = strip("v-overview-actions")
            .child(title(t("vibe.home")))
            .child(div().text_size(px(12.)).child(format!(
                "{} {running}   {} {waiting}",
                t("vibe.running"),
                t("vibe.waiting")
            )))
            .child(self.vbtn("v-filter", t(labels[v.filter]), cx, |s, _, _| {
                s.vibe.filter = (s.vibe.filter + 1) % 5
            }))
            .child(self.vbtn("v-sort", t("vibe.sort"), cx, |s, _, _| {
                s.vibe.sort = !s.vibe.sort
            }))
            .child(self.vbtn("v-refresh", "↻", cx, |s, _, _| s.vibe.home_tick = 0));
        if rows.is_empty() && filter.is_empty() {
            panel = panel
                .child(div().px_2().py_2().child(t("vibe.connect")))
                .child(self.projects_list(cx));
        }
        panel = panel.child(
            self.vbtn(
                "v-start",
                format!("＋ {}", t("vibe.new_task")),
                cx,
                |s, _, _| s.vibe.go(Projects),
            )
            .text_color(rgb(p.accent)),
        );
        rows.sort_by(|a, b| {
            if v.sort {
                a.2.cmp(b.2)
            } else {
                b.1.time
                    .partial_cmp(&a.1.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        });
        for (i, label) in labels.iter().enumerate().skip(1) {
            if v.filter != 0 && v.filter != i {
                continue;
            }
            let group: Vec<_> = rows.iter().filter(|(_, r, _)| bucket(r) == i).collect();
            if group.is_empty() {
                continue;
            }
            panel = panel.child(section(p, &format!("{}    {}", t(label), group.len())));
            for (host, r, project) in group {
                let (h, k, c) = ((*host).clone(), r.project.clone(), r.conversation.clone());
                let state = if r.approvals > 0 {
                    "waiting"
                } else if r.reviews > 0 {
                    "review"
                } else {
                    r.status.as_str()
                };
                let time = if r.status == "running"
                    && let Some(start) = r.started
                {
                    let elapsed = (dgl_core::agent::now_ms() / 1000).saturating_sub(start as u64);
                    format!("{:02}:{:02}", elapsed / 60, elapsed % 60)
                } else {
                    stamp(r.time)
                };
                panel = panel.child(
                    self.vbutton(
                        format!("v-work-{h}-{c}").into(),
                        format!(
                            "{} · {project} · {} · {} · {}/{}",
                            status_style(p, state).1,
                            r.name,
                            r.agent,
                            r.done,
                            r.total
                        )
                        .into(),
                        cx,
                        move |s, _, cx| s.open_vibe(h.clone(), k.clone(), Some(c.clone()), cx),
                    )
                    .w_full()
                    .h(px(30.))
                    .gap_1()
                    .child(div().w(relative(0.21)).child(badge(p, state)))
                    .child(div().w(relative(0.18)).truncate().child((*project).clone()))
                    .child(title(r.name.clone()))
                    .child(
                        div()
                            .w(relative(0.12))
                            .truncate()
                            .text_color(rgb(p.muted))
                            .child(r.agent.clone()),
                    )
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .child(format!("{}/{}  {time}", r.done, r.total)),
                    ),
                );
            }
        }
        column().flex_1().child(bar).child(panel)
    }
    fn approval(&self, a: &VibeApproval, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut q = json!({"op":"decide","approval":a.id,"revision":a.revision,"answer":false});
        let mut buttons = row().flex_wrap().child(self.cmd(
            format!("v-deny-{}", a.id),
            t("vibe.decline"),
            q.clone(),
            cx,
        ));
        q["answer"] = true.into();
        let label = match a.kind.as_str() {
            "question" => "vibe.question",
            "plan" => "vibe.plan",
            "limit" => "vibe.limit",
            _ => "vibe.permission",
        };
        buttons = buttons.child(
            if a.kind == "question" {
                self.ask(
                    format!("v-answer-{}", a.id),
                    t("vibe.answer"),
                    t("vibe.answer"),
                    q,
                    cx,
                )
            } else {
                self.cmd(format!("v-approve-{}", a.id), t("vibe.approve"), q, cx)
            }
            .bg(rgb(p.selection)),
        );
        if matches!(a.kind.as_str(), "plan" | "limit") {
            buttons = buttons.child(self.ask(
                format!("v-revise-{}", a.id),
                t("vibe.revise"),
                t("vibe.message"),
                json!({"op":"revise","approval":a.id,"revision":a.revision}),
                cx,
            ));
        }
        column()
            .flex_shrink_0()
            .border_l_2()
            .border_color(rgb(p.caution))
            .bg(rgb(p.panel))
            .p_2()
            .gap_1()
            .child(
                div()
                    .text_color(rgb(p.caution))
                    .child(format!("◆  {}", t(label))),
            )
            .child(
                div()
                    .font_family(platform::TERMINAL_FONT)
                    .text_size(px(12.))
                    .child(a.body.clone()),
            )
            .child(buttons)
    }
    pub(super) fn send_vibe(&mut self, cx: &mut Context<Self>) {
        let key = self.vibe.key();
        let s = self.vibe.state();
        if s.running() || s.busy {
            return;
        }
        let Some(i) = self.vibe.drafts.get(&key).map(|v| v.read(cx)) else {
            return;
        };
        if i.is_composing() || i.content.trim().is_empty() {
            return;
        }
        let value = i.content.to_string();
        self.dispatch(s.version, json!({"op":"send","text":value}), cx);
    }
    pub(super) fn chat_view(&mut self, cx: &mut Context<Self>) -> Div {
        let key = self.vibe.key();
        let p = self.palette;
        let draft = self
            .vibe
            .drafts
            .entry(key.clone())
            .or_insert_with(|| {
                cx.new(|cx| {
                    let mut i = TextInput::vibe(cx);
                    i.compact = true;
                    i
                })
            })
            .clone();
        draft.update(cx, |i, _| i.palette = p);
        let scroll = self.vibe.scrolls.entry(key).or_default().clone();
        let v = &self.vibe;
        let state = v.state();
        if state.selected().is_none()
            || v.requested.is_some()
            || state.project != v.here.project
            || state.conversation != v.here.conversation
        {
            return self.projects(cx);
        }
        let mut bar = strip("v-chat-bar")
            .child(
                title(
                    state
                        .chat()
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| t("vibe.new").into()),
                )
                .min_w(px(125.)),
            )
            .child(self.vbtn(
                "v-review",
                format!("± {}", t("vibe.diff")),
                cx,
                |s, _, cx| s.navigate(Changes, cx),
            ))
            .child(self.vbtn("v-tasks", t("vibe.tasks"), cx, |s, _, cx| {
                s.navigate(Tasks, cx)
            }));
        if let Some(c) = state.chat() {
            bar = bar
                .child(self.ask(
                    "v-rename",
                    t("vibe.rename"),
                    t("vibe.name"),
                    json!({"op":"rename"}),
                    cx,
                ))
                .child(self.cmd(
                    "v-archive",
                    t(if c.archived > 0 {
                        "vibe.resume"
                    } else {
                        "vibe.archive"
                    }),
                    json!({"op":"archive"}),
                    cx,
                ))
                .child(self.ask(
                    "v-delete",
                    t("vibe.delete"),
                    "",
                    json!({"op":"delete","context":c.name}),
                    cx,
                ));
        }
        let query = v.query(cx);
        let mut chat = list("v-messages")
            .track_scroll(&scroll)
            .px_2()
            .gap_2()
            .py_2();
        if state.older {
            chat = chat.child(self.cmd("v-more", t("vibe.more"), json!({"op":"older"}), cx));
        }
        let model = profile(v.composer_profile());
        if state.messages.is_empty() {
            let hint = if model.is_empty() {
                "vibe.start"
            } else {
                "vibe.first_message"
            };
            chat =
                chat.child(t(hint))
                    .child(self.vbtn("v-check", t("vibe.setup"), cx, |s, _, _| {
                        s.vibe.go(Settings)
                    }));
        }
        for m in state
            .messages
            .iter()
            .filter(|m| m.body.to_lowercase().contains(&query))
        {
            if m.role == "tool" {
                let seq = m.seq;
                chat = chat.child(
                    self.vbtn(
                        format!("v-tool-{seq}"),
                        format!("›  {}  {}", t("vibe.tools"), m.body),
                        cx,
                        move |s, _, _| {
                            if !s.vibe.expanded.insert(seq) {
                                s.vibe.expanded.remove(&seq);
                            }
                        },
                    )
                    .font_family(platform::TERMINAL_FONT)
                    .text_color(rgb(p.muted)),
                );
                if v.expanded.contains(&seq) {
                    chat = chat.child(div().flex_shrink_0().child(m.body.clone()));
                }
                continue;
            }
            let who = if m.role == "user" {
                t("vibe.you")
            } else if m.agent.is_empty() {
                t("vibe.main")
            } else {
                &m.agent
            };
            let mut item = column()
                .gap_1()
                .flex_shrink_0()
                .py_1()
                .child(
                    row()
                        .text_size(px(12.))
                        .text_color(rgb(if m.role == "user" { p.muted } else { p.accent }))
                        .child(title(format!(
                            "{who} {}",
                            if m.streaming { "…" } else { "" }
                        )))
                        .child(stamp(m.time)),
                )
                .child(markdown(p, &display_body(m)));
            for (i, link) in m.links.iter().enumerate() {
                let name = link.clone();
                item = item.child(
                    self.vbtn(
                        format!("v-link-{}-{i}", m.seq),
                        name.clone(),
                        cx,
                        move |s, _, cx| s.open_document(&name, cx),
                    )
                    .text_color(rgb(p.accent)),
                );
            }
            chat = chat.child(item);
        }
        for a in &state.approvals {
            chat = chat.child(self.approval(a, cx));
        }
        if matches!(state.status.as_str(), "failed" | "stopped") {
            chat = chat.child(self.ask(
                "v-restart",
                t("vibe.restart"),
                "",
                json!({"op":"restart"}),
                cx,
            ));
        }
        let controls = strip("v-compose-controls")
            .child(self.vbtn("v-attach", "@", cx, |s, _, cx| s.navigate(Files, cx)))
            .child(
                self.vbtn(
                    "v-model",
                    if model.is_empty() {
                        t("vibe.choose").to_owned()
                    } else {
                        model
                    },
                    cx,
                    |s, _, _| {
                        s.vibe.picker = "chat".into();
                        s.vibe.go(Models);
                    },
                )
                .max_w(relative(0.48)),
            )
            .child(self.cmd(
                "v-orch",
                format!(
                    "{} {}",
                    t("vibe.orchestrate"),
                    t(if v.orchestrating() {
                        "vibe.on"
                    } else {
                        "vibe.off"
                    })
                ),
                json!({"op":"orchestrate"}),
                cx,
            ));
        let send = if state.running() {
            self.cmd(
                "v-stop",
                t("vibe.stop"),
                json!({"op":"stop","run":state.run}),
                cx,
            )
        } else {
            self.vbtn("v-send", t("vibe.send"), cx, |s, _, cx| s.send_vibe(cx))
        };
        column().flex_1().child(bar).child(chat).child(
            column().flex_shrink_0().px_1().child(draft).child(
                row()
                    .child(div().flex_1().min_w_0().child(controls))
                    .child(send.bg(rgb(p.accent_fill)).text_color(rgb(p.on_accent))),
            ),
        )
    }
    pub(super) fn task_view(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let state = v.state();
        let p = self.palette;
        let mut tasks = list("v-tasks-list").child(section(
            p,
            &format!(
                "{}    {}/{}",
                t("vibe.tasks"),
                state.tasks.iter().filter(|x| x.status == "done").count(),
                state.tasks.len()
            ),
        ));
        if !compact {
            for a in &state.approvals {
                tasks = tasks.child(self.approval(a, cx));
            }
        }
        let mut files = std::collections::BTreeSet::new();
        for task in &state.tasks {
            let id = task.id.clone();
            let d = &task.spec;
            let name = if d.id.is_empty() {
                goal(task)
            } else {
                format!("{}  {}", d.id, goal(task))
            };
            let mut block = column()
                .flex_shrink_0()
                .px_1()
                .py_1()
                .border_b_1()
                .border_color(rgb(p.line))
                .child(
                    row().child(badge(p, &task.status)).child(
                        self.vbtn(format!("v-job-{id}"), name, cx, move |s, _, cx| {
                            s.vibe.task = id.clone();
                            s.dispatch(s.vibe.state().version, json!({"op":"task","task":id}), cx);
                        })
                        .flex_1(),
                    ),
                )
                .child(
                    div()
                        .w_full()
                        .pl_2()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(profile(&task.profile)),
                );
            if !d.depends.is_empty() {
                block = block.child(format!("{}  →  {}", d.depends.join(" + "), d.id));
            }
            if !task.wait.is_empty() {
                let msg = match task.wait.as_str() {
                    "depends" => t("vibe.depends"),
                    "writer" => t("vibe.writer"),
                    "review" => t("vibe.review"),
                    "slots" => t("vibe.slots"),
                    _ => &task.wait,
                };
                block = block.child(div().text_color(rgb(p.caution)).child(msg.to_owned()));
            }
            if !compact || v.task == task.id {
                block = block.child(div().text_size(px(12.)).child(format!(
                    "{}  {}   {}\n{}\n{}",
                    d.role,
                    d.access,
                    d.target,
                    d.paths.join(", "),
                    d.done
                )));
                if !task.result.is_empty() {
                    block = block.child(markdown(p, &task.result));
                }
                if !task.error.is_empty() {
                    block = block.child(div().text_color(rgb(p.danger)).child(task.error.clone()));
                }
            }
            if task.status == "proposed" {
                let task = task.id.clone();
                block = block.child(self.vbtn(
                    format!("v-assign-{task}"),
                    t("vibe.choose"),
                    cx,
                    move |s, _, _| {
                        s.vibe.picker = format!("task:{task}");
                        s.vibe.go(Models);
                    },
                ));
            }
            files.extend(&task.files);
            tasks = tasks.child(block);
        }
        tasks = tasks.child(section(p, t("vibe.changes")));
        for w in &state.workspaces {
            let id = w.id.clone();
            tasks = tasks.child(row().child(badge(p, &w.status)).child(self.vbtn(
                format!("v-changes-{id}"),
                format!(
                    "{}  {}",
                    t("vibe.diff"),
                    w.base.chars().take(8).collect::<String>()
                ),
                cx,
                move |s, _, cx| {
                    s.vibe.go(Changes);
                    s.dispatch(
                        s.vibe.state().version,
                        json!({"op":"git","workspace":id}),
                        cx,
                    );
                },
            )));
        }
        for (i, file) in files.into_iter().enumerate() {
            let name: String = file.clone();
            tasks = tasks.child(self.vbtn(
                format!("v-mod-{i}"),
                name.clone(),
                cx,
                move |s, _, cx| s.open_document(&name, cx),
            ));
        }
        column().flex_1().child(tasks).child(
            self.vbtn("v-diff", t("vibe.changes"), cx, |s, _, cx| {
                s.navigate(Changes, cx)
            })
            .bg(rgb(p.selection)),
        )
    }
    pub(super) fn home_log_rows(&self, mode: usize, query: &str) -> Vec<HomeLogRow> {
        let mut entries = vec![];
        for (host, s) in &self.vibe.hosts {
            if !s.connected {
                continue;
            }
            let alias = self.host_label(host);
            let mut seen = HashSet::new();
            for e in &s.home_events {
                if e.project.is_empty() || e.conversation.is_empty() || !seen.insert(e.seq) {
                    continue;
                }
                let Some(project) = s.projects.iter().find(|p| p.id == e.project) else {
                    continue;
                };
                let Some(line) = log_line(e, mode) else {
                    continue;
                };
                let name = if e.conversation_name.is_empty() {
                    &e.conversation
                } else {
                    &e.conversation_name
                };
                let source = format!("{alias} · {} · {name}", project.name);
                if query.is_empty()
                    || source.to_lowercase().contains(query)
                    || line.to_lowercase().contains(query)
                {
                    entries.push(HomeLogRow {
                        host: host.clone(),
                        project: e.project.clone(),
                        conversation: e.conversation.clone(),
                        seq: e.seq,
                        time: e.time,
                        source,
                        line,
                    });
                }
            }
        }
        entries.sort_by(|a, b| {
            b.time
                .partial_cmp(&a.time)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.host.cmp(&b.host))
                .then_with(|| b.seq.cmp(&a.seq))
        });
        entries
    }
    pub(super) fn event_view(&self, mode: usize, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let query = v.query(cx);
        let panel = column().flex_1().bg(rgb(p.input));
        if v.here.screen == Home {
            let entries = self.home_log_rows(mode, &query);
            if entries.is_empty() {
                return panel.child(
                    div()
                        .debug_selector(|| "v-home-logs-empty".into())
                        .p_2()
                        .text_color(rgb(p.muted))
                        .child(t("vibe.logs_empty")),
                );
            }
            return panel.child(
                uniform_list(
                    ("v-home-logs", mode),
                    entries.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let entry = &entries[i];
                                let target = entry.clone();
                                s.vbutton(
                                    format!("v-home-log-{}-{}", entry.host, entry.seq).into(),
                                    format!("{} · {}", entry.source, entry.line).into(),
                                    cx,
                                    move |s, _, cx| target.open(s, cx),
                                )
                                .w_full()
                                .h(px(40.))
                                .child(
                                    column()
                                        .flex_1()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_color(rgb(p.accent))
                                                .child(entry.source.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(platform::TERMINAL_FONT)
                                                .child(entry.line.clone()),
                                        ),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full(),
            );
        }
        let state = v.state();
        if state.project != v.here.project || state.conversation != v.here.conversation {
            return panel;
        }
        let mut entries = vec![];
        for e in &state.events {
            if v.here.screen == Tasks && !v.task.is_empty() && v.task != e.task {
                continue;
            }
            if let Some(line) = log_line(e, mode)
                && line.to_lowercase().contains(&query)
            {
                entries.push((e.time.unwrap_or(0.), line));
            }
        }
        entries.sort_by(|a, b| a.0.total_cmp(&b.0));
        panel.child(
            uniform_list(("v-logs", mode), entries.len(), move |range, _, _| {
                range
                    .map(|i| {
                        div()
                            .px_2()
                            .h(px(21.))
                            .text_size(px(12.))
                            .truncate()
                            .font_family(platform::TERMINAL_FONT)
                            .child(entries[i].1.clone())
                    })
                    .collect::<Vec<_>>()
            })
            .size_full(),
        )
    }
    pub(super) fn bottom_panel(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let mut bar = strip("v-bottom-nav");
        let logs = if v.here.screen == Home {
            "vibe.home_logs"
        } else {
            "vibe.logs"
        };
        for (i, label) in ["vibe.shell", logs, "vibe.problems", "vibe.history"]
            .iter()
            .enumerate()
        {
            let n = i + 1;
            bar = bar.child(
                self.vbtn(format!("v-tray-{n}"), t(label), cx, move |s, _, _| {
                    s.vibe.tool = if s.vibe.tool == n { 0 } else { n };
                    s.vibe.maximized = None;
                })
                .when(n == v.tool, |d| {
                    d.text_color(rgb(p.accent))
                        .border_b_1()
                        .border_color(rgb(p.accent))
                }),
            );
        }
        bar = bar.child(self.vbtn("v-log-filter", t("vibe.filter"), cx, |s, w, cx| {
            s.vibe.search = true;
            w.focus(&s.vibe.query.as_ref().unwrap().focus_handle(cx));
        }));
        if v.tool > 0 {
            bar = bar.child(self.max_btn(2, cx)).child(self.vbtn(
                "v-hide-tray",
                "×",
                cx,
                |s, _, _| {
                    s.vibe.tool = 0;
                    s.vibe.maximized = None;
                },
            ));
        }
        let mut bottom = column().bg(rgb(p.panel)).child(bar);
        if v.tool == 0 {
            return bottom.flex_shrink_0();
        }
        bottom = bottom
            .when(v.maximized == Some(2), |d| d.flex_1())
            .when(v.maximized.is_none(), |d| {
                d.h(px(v.sizes[2].min(height * 0.48))).flex_shrink_0()
            });
        if v.tool == 1 {
            let mut tabs = strip("v-term-tabs");
            if v.here.screen != Home && v.state().selected().is_some() {
                tabs = tabs.child(self.cmd(
                    "v-shell",
                    t("vibe.terminal"),
                    json!({"op":"terminal"}),
                    cx,
                ));
                for id in v.terminals.get(&v.scope()).into_iter().flatten().copied() {
                    tabs = tabs.child(self.vbtn(
                        format!("v-pty-{id}"),
                        format!(">_ {id}"),
                        cx,
                        move |s, w, cx| {
                            s.vibe.terminal = Some(id);
                            if let Some(t) = s.tabs.iter().find(|t| t.id == id) {
                                w.focus(&t.terminal.focus_handle(cx));
                            }
                        },
                    ));
                }
            }
            bottom = bottom.child(tabs);
            if let Some(tab) = self.tabs.iter().find(|tab| v.terminal_visible(tab.id)) {
                bottom = bottom.child(div().flex_1().min_h_0().child(tab.terminal.clone()));
            }
        } else {
            bottom = bottom.child(self.event_view(v.tool, cx));
        }
        bottom
    }
}
