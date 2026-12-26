use super::tasks::task_name;
use super::*;
pub(super) fn stamp(time: Option<f64>) -> String {
    time.and_then(|n| chrono::DateTime::from_timestamp(n as i64, 0))
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

pub(super) fn section(p: theme::Palette, name: &str) -> Div {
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
pub(super) fn goal(task: &VibeTask) -> String {
    match task.kind.as_str() {
        "plan" => t("vibe.plan"),
        "review" => t("vibe.review"),
        "main" => t("vibe.main"),
        _ => &task.spec.goal,
    }
    .into()
}
#[derive(PartialEq)]
enum ChatRow {
    More,
    Start,
    Message { seq: u64, index: usize },
    Approval(String),
    Restart,
}

pub(super) struct ChatList {
    pub(super) scroll: ListState,
    rows: Vec<ChatRow>,
    expanded: HashSet<u64>,
}

impl Default for ChatList {
    fn default() -> Self {
        Self {
            scroll: ListState::new(0, ListAlignment::Bottom, px(120.)),
            rows: Vec::new(),
            expanded: HashSet::new(),
        }
    }
}

impl ChatList {
    // ListState follows the end until the user scrolls up. Re-anchor by
    // event number when paging or filtering changes indices above the reader.
    fn sync(&mut self, rows: Vec<ChatRow>) {
        let keep = self
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(a, b)| a == b)
            .count();
        if keep == self.rows.len() && keep == rows.len() {
            return;
        }
        let top = self.scroll.logical_scroll_top();
        self.scroll.splice(keep..self.rows.len(), rows.len() - keep);
        if top.item_ix >= keep
            && let Some(old) = self.rows.get(top.item_ix)
            && let Some(item_ix) = rows.iter().position(|new| match (old, new) {
                (ChatRow::Message { seq: a, .. }, ChatRow::Message { seq: b, .. }) => a == b,
                _ => old == new,
            })
        {
            self.scroll.scroll_to(ListOffset { item_ix, ..top });
        }
        self.rows = rows;
    }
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
        let mut tree = self.vibe.list("v-tree");
        match self.vibe.here.screen {
            Files | Changes => tree = tree.child(self.file_tree(cx)),
            Tasks => {
                let selected = self.vibe.task();
                for task in &self.vibe.state().tasks {
                    let id = task.id.clone();
                    tree = tree.child(
                        self.vbtn(
                            format!("v-task-{id}"),
                            task_name(task),
                            cx,
                            move |s, _, cx| {
                                s.select_task(&id, cx);
                            },
                        )
                        .when(selected == task.id, |d| d.bg(rgb(self.palette.selection)))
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
        let mut panel = self
            .vibe
            .list("v-hosts")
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
        let mut panel = self.vibe.list("v-summary");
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
        let bar = self
            .vibe
            .strip("v-overview-actions")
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
    pub(super) fn approval(&self, a: &VibeApproval, cx: &mut Context<Self>) -> Div {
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
            "permission" => "vibe.permission",
            _ => return column().child(t("vibe.protocol")),
        };
        let agent = self
            .vibe
            .state()
            .tasks
            .iter()
            .find(|task| task.id == a.task)
            .map(|task| text(&task.profile["agent"]))
            .unwrap_or_default();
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
                    .child(format!("◆  {}  {agent}", t(label))),
            )
            .child(
                div()
                    .font_family(platform::TERMINAL_FONT)
                    .text_size(px(12.))
                    .child(a.body.clone()),
            )
            .when(self.vibe.state().connected, |card| card.child(buttons))
    }
    pub(super) fn send_vibe(&mut self, cx: &mut Context<Self>) {
        let key = self.vibe.key();
        let s = self.vibe.state();
        if !s.connected || s.running() || s.busy {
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
    fn chat_row(&self, key: &str, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let chat = &self.vibe.chats[key];
        let v = &self.vibe;
        let state = v.state();
        let p = self.palette;
        let item = column().w_full().gap_1().px_2().py_1();
        match &chat.rows[index] {
            ChatRow::More => {
                item.child(self.cmd("v-more", t("vibe.more"), json!({"op":"older"}), cx))
            }
            ChatRow::Start => {
                let hint = if profile(v.composer_profile()).is_empty() {
                    "vibe.start"
                } else {
                    "vibe.first_message"
                };
                item.child(t(hint))
                    .child(self.vbtn("v-check", t("vibe.setup"), cx, |s, _, _| {
                        s.vibe.go(Settings)
                    }))
            }
            ChatRow::Restart => {
                let mut buttons = row().flex_wrap();
                if state.status == "failed" {
                    buttons = buttons.child(self.vbtn(
                        "v-failure-setup",
                        t("vibe.setup"),
                        cx,
                        |s, _, _| s.vibe.go(Settings),
                    ));
                }
                if state.connected && !state.busy && !state.run.is_empty() {
                    buttons = buttons.child(self.ask(
                        "v-restart",
                        t("vibe.restart"),
                        "",
                        json!({"op":"restart","run":state.run,"context":t("vibe.restart_hint")}),
                        cx,
                    ));
                }
                item.child(buttons)
            }
            ChatRow::Approval(id) => {
                if let Some(a) = state.approvals.iter().find(|a| a.id == *id) {
                    item.child(self.approval(a, cx))
                } else {
                    item
                }
            }
            ChatRow::Message { seq, index } => {
                let seq = *seq;
                let m = &state.messages[*index];
                if m.role == "failed" {
                    item.child(
                        div()
                            .debug_selector(move || format!("v-failed-{seq}"))
                            .text_color(rgb(p.danger))
                            .child(format!(
                                "{}  {}  {}",
                                t("vibe.failed"),
                                m.agent,
                                stamp(m.time)
                            )),
                    )
                    .child(m.body.clone())
                } else if m.role == "tool" {
                    let opened = chat.expanded.contains(&seq);
                    let summary: String = m
                        .body
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(180)
                        .collect();
                    let target = key.to_owned();
                    let mut tool = item.child(
                        self.vbtn(
                            format!("v-tool-{seq}"),
                            format!(
                                "{}  {}  {summary}",
                                if opened { "▾" } else { "▸" },
                                t("vibe.tools")
                            ),
                            cx,
                            move |s, _, _| {
                                if let Some(chat) = s.vibe.chats.get_mut(&target)
                                    && !chat.expanded.insert(seq)
                                {
                                    chat.expanded.remove(&seq);
                                }
                            },
                        )
                        .w_full()
                        .font_family(platform::TERMINAL_FONT)
                        .text_color(rgb(p.muted)),
                    );
                    if opened {
                        tool = tool.child(self.output_block(
                            &format!("v-tool-{seq}"),
                            t("vibe.tools"),
                            &m.body,
                            true,
                            cx,
                        ));
                    }
                    tool
                } else {
                    let who = if m.is_user_action() {
                        t("vibe.you")
                    } else if m.agent.is_empty() {
                        t("vibe.main")
                    } else {
                        &m.agent
                    };
                    item.child(
                        row()
                            .text_size(px(12.))
                            .text_color(rgb(if m.is_user_action() {
                                p.muted
                            } else {
                                p.accent
                            }))
                            .child(title(format!(
                                "{who} {}",
                                if m.streaming { "…" } else { "" }
                            )))
                            .child(stamp(m.time)),
                    )
                    .child(self.markdown(
                        &format!("v-msg-{seq}"),
                        &m.body,
                        &m.blocks,
                        &m.links,
                        cx,
                    ))
                }
            }
        }
        .into_any_element()
    }

    pub(super) fn chat_view(&mut self, cx: &mut Context<Self>) -> Div {
        let key = self.vibe.key();
        let p = self.palette;
        let draft = self.composer(cx);
        draft.update(cx, |i, _| i.palette = p);
        let v = &self.vibe;
        let state = v.state();
        if state.selected().is_none()
            || v.requested.is_some()
            || state.project != v.here.project
            || state.conversation != v.here.conversation
        {
            return self.projects(cx);
        }
        let mut bar = self
            .vibe
            .strip("v-chat-bar")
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
        if let Some(c) = state.chat().filter(|_| state.connected) {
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
        let model = profile(v.composer_profile());
        let mut rows = Vec::with_capacity(state.messages.len() + state.approvals.len() + 2);
        if state.older {
            rows.push(ChatRow::More);
        }
        if state.messages.is_empty() {
            rows.push(ChatRow::Start);
        }
        for (index, m) in state.messages.iter().enumerate() {
            if query.is_empty() || m.body.to_lowercase().contains(&query) {
                rows.push(ChatRow::Message { seq: m.seq, index });
            }
        }
        rows.extend(
            state
                .approvals
                .iter()
                .map(|a| ChatRow::Approval(a.id.clone())),
        );
        if matches!(state.status.as_str(), "failed" | "stopped") {
            rows.push(ChatRow::Restart);
        }
        let controls = self
            .vibe
            .strip("v-compose-controls")
            .child(self.vbtn("v-attach", "@", cx, Self::start_reference))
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
        let connected = state.connected;
        let chat = self.vibe.chats.entry(key.clone()).or_default();
        chat.sync(rows);
        let chat = div()
            .id(SharedString::from(format!("v-messages-{key}")))
            .flex_1()
            .min_h_0()
            .child(
                gpui::list(
                    chat.scroll.clone(),
                    cx.processor(move |s, i, _, cx| s.chat_row(&key, i, cx)),
                )
                .size_full(),
            );
        column().flex_1().child(bar).child(chat).child(
            column()
                .flex_shrink_0()
                .px_1()
                .child(self.reference_view(draft, cx))
                .when(connected, |composer| {
                    composer.child(
                        row()
                            .child(div().flex_1().min_w_0().child(controls))
                            .child(send.bg(rgb(p.accent_fill)).text_color(rgb(p.on_accent))),
                    )
                }),
        )
    }
    pub(super) fn bottom_panel(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let mut bar = self.vibe.strip("v-bottom-nav");
        let compact = height < COMPACT_HEIGHT;
        let close = |cx: &mut Context<Self>| {
            self.vbtn("v-hide-tray", "×", cx, |s, w, _| s.vibe.close_tool(w))
        };
        if compact && v.tool != 0 {
            bar = bar.child(close(cx));
        }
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
                self.vbtn(format!("v-tray-{n}"), t(label), cx, move |s, w, cx| {
                    if s.vibe.tool == n {
                        s.vibe.close_tool(w);
                        return;
                    }
                    s.vibe.open_tool(n, w, cx);
                    if n >= 2 {
                        s.vibe.log_mut(false).mode = n;
                    }
                })
                .when(n == v.tool, |d| {
                    d.text_color(rgb(p.accent))
                        .border_b_1()
                        .border_color(rgb(p.accent))
                }),
            );
        }
        if !compact && v.tool > 0 {
            bar = bar.child(self.max_btn(2, cx)).child(close(cx));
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
            let mut tabs = self.vibe.strip("v-term-tabs");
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
            bottom = bottom.child(self.event_view(false, cx));
        }
        bottom
    }
}
