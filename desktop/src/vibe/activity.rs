use super::*;
mod tools;
use tools::ToolRun;
pub(super) fn stamp(time: Option<f64>) -> String {
    time.filter(|n| n.is_finite())
        .and_then(|n| jiff::Timestamp::from_second(n as i64).ok())
        .map(|dt| crate::i18n::local_time(dt, "%H:%M:%S"))
        .unwrap_or_default()
}

pub(super) fn section(p: theme::Palette, name: &str) -> Div {
    row()
        .px(px(GUTTER))
        .h(px(36.))
        .border_b_1()
        .border_color(rgb(p.line))
        .text_size(px(12.))
        .text_color(rgb(p.muted))
        .child(title(name.to_owned()))
}
fn bucket(item: &VibeSummary) -> usize {
    if item.approvals > 0 || item.pending_reviews() > 0 {
        1
    } else {
        match item.status.as_str() {
            "failed" => 2,
            "running" | "waiting" | "stopping" => 3,
            _ => 4,
        }
    }
}

fn summary_badges(r: &VibeSummary) -> Vec<(String, bool)> {
    let mut badges = Vec::new();
    if r.approvals > 0 && r.status != "waiting" {
        badges.push((t("vibe.waiting").to_owned(), true));
    }
    if r.pending_reviews() > 0 {
        badges.push((tr!("vibe.summary_review", r.pending_reviews()), true));
    }
    if r.original_changed {
        badges.push((t("vibe.summary_original").to_owned(), false));
    }
    if r.applying > 0 {
        badges.push((tr!("vibe.summary_applying", r.applying), false));
    }
    if r.applied > 0 {
        badges.push((tr!("vibe.summary_applied", r.applied), false));
    }
    if r.previous_reviews > 0 {
        badges.push((tr!("vibe.summary_previous", r.previous_reviews), false));
    }
    badges
}

pub(super) fn goal(task: &VibeTask) -> String {
    match task.kind.as_str() {
        "plan" => t("vibe.plan"),
        "propose" => t("vibe.proposal"),
        "review" => t("vibe.review"),
        "main" => t("vibe.main"),
        _ => &task.spec.goal,
    }
    .into()
}

fn start_hint(model: &str, state: Option<&VibeHostOverview>) -> &'static str {
    if !model.is_empty() {
        t("vibe.first_message")
    } else if state.is_some_and(|s| {
        !s.checking_agents.is_empty() && !s.agents.iter().any(VibeAgent::selectable)
    }) {
        t("vibe.discovering")
    } else {
        t("vibe.start")
    }
}

fn model_label(model: String) -> String {
    if model.is_empty() {
        t("vibe.choose").into()
    } else {
        model
    }
}

fn composer_panel(p: theme::Palette) -> Div {
    column()
        .w_full()
        .bg(rgb(p.panel))
        .border_t_1()
        .border_color(rgb(p.line))
        .px(px(GUTTER))
}

pub(super) const DRAFT_MIN: f32 = 34.;
const DRAFT_DEFAULT: f32 = 62.;
const HISTORY_MIN: f32 = 40.;

pub(super) struct DraftDrag {
    key: String,
    start_y: f32,
    height: f32,
    max: f32,
}

impl Panel {
    pub(super) fn resize_draft(&mut self, e: &MouseMoveEvent) {
        let Some(drag) = &self.draft_drag else { return };
        if !e.dragging() || drag.key != self.key() || self.switching_page() {
            self.draft_drag = None;
            return;
        }
        if let Some(chat) = self.chats.get_mut(&drag.key) {
            chat.draft_height =
                (drag.height + drag.start_y - f32::from(e.position.y)).clamp(DRAFT_MIN, drag.max);
        }
    }
}

/// A side question and its answer stand out from the work they run beside.
fn aside_tag(p: theme::Palette) -> Div {
    div()
        .flex_shrink_0()
        .px_1()
        .rounded_sm()
        .bg(rgb(p.selection))
        .text_color(rgb(p.accent))
        .font_family(platform::TERMINAL_FONT)
        .child("/btw")
}

fn message(
    p: theme::Palette,
    m: &VibeMessage,
    connected: bool,
    logo: Option<Svg>,
    body: Div,
) -> Div {
    let aside = matches!(m.role.as_str(), "aside" | "reply");
    let question = m
        .exchange
        .as_ref()
        .map(|x| x.question.clone())
        .filter(|q| !q.is_empty());
    let delivery = m.delivery(connected);
    let who = if m.is_user_action() {
        t("vibe.you").into()
    } else if m.agent.is_empty() {
        t("vibe.main").into()
    } else {
        m.author()
    };
    let message = if m.is_user_action() {
        group(p).gap(px(6.))
    } else if aside {
        group(p)
            .gap_1()
            .border_l_2()
            .border_color(rgb(if m.state == "failed" {
                p.danger
            } else {
                p.accent
            }))
    } else {
        column().gap(px(6.)).px(px(GUTTER + 1.)).py_1()
    };
    message
        .child(
            row()
                .text_size(px(12.))
                .text_color(rgb(if m.is_user_action() {
                    p.muted
                } else {
                    p.accent
                }))
                .children(logo.filter(|_| !m.is_user_action()))
                .when(aside, |d| d.gap_2().child(aside_tag(p)))
                .child(title(format!(
                    "{who} {}",
                    if m.streaming { "…" } else { "" }
                )))
                .when(!delivery.is_empty(), |d| {
                    let lost = matches!(m.state.as_str(), "unsent" | "unsure");
                    d.gap_2().child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(if lost { p.caution } else { p.muted }))
                            .child(t(delivery)),
                    )
                })
                .child(stamp(m.time)),
        )
        .children(question.map(|q| {
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(q)
        }))
        .child(body)
}

#[derive(PartialEq)]
enum ChatRow {
    More,
    Start,
    Tools(ToolRun),
    Message { seq: u64, index: usize },
    Approval(String),
    Finished,
    Restart,
}

pub(super) struct ChatList {
    pub(super) scroll: ListState,
    draft_height: f32,
    rows: Vec<ChatRow>,
    expanded: HashSet<u64>,
    unfolded: HashSet<u64>,
}

impl Default for ChatList {
    fn default() -> Self {
        Self {
            scroll: ListState::new(0, ListAlignment::Bottom, px(120.)),
            draft_height: DRAFT_DEFAULT,
            rows: Vec::new(),
            expanded: HashSet::new(),
            unfolded: HashSet::new(),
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
                (ChatRow::Tools(a), ChatRow::Tools(b)) => a.anchor == b.anchor,
                _ => old == new,
            })
        {
            self.scroll.scroll_to(ListOffset { item_ix, ..top });
        }
        self.rows = rows;
    }
}

impl Panel {
    pub(super) fn toggle_row(&mut self, chat: &str, seq: u64) {
        if let Some(chat) = self.chats.get_mut(chat)
            && !chat.expanded.insert(seq)
        {
            chat.expanded.remove(&seq);
        }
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
    pub(super) fn projects_list(&self, popup: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let v = &self.vibe;
        let prefix = if popup { "v-setup" } else { "v" };
        let query = if popup { String::new() } else { v.query(cx) };
        let mut tree = column().flex_shrink_0();
        let now = jiff::ZonedDateTime::now();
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
                let alias = self.host_label(host);
                let draft = v.has_new_draft(host, id, cx);
                let mut spoken = format!("{name} · {alias}");
                if draft {
                    spoken.push_str(&format!(" · {}", t("vibe.draft")));
                }
                let marker = format!("{prefix}-draft-{host}-{id}");
                let project = self
                    .vbutton(
                        format!("{prefix}-project-{host}-{id}").into(),
                        spoken.into(),
                        cx,
                        move |s, _, cx| {
                            // Only a click on the project name prefers an unsent first message.
                            let chat = s.vibe.has_new_draft(&h, &k, cx).then(String::new);
                            s.open_vibe(h.clone(), k.clone(), chat, cx)
                        },
                    )
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(EDGE))
                    .gap(px(6.))
                    .child(
                        if active {
                            UiIcon::ChevronDown
                        } else {
                            UiIcon::ChevronRight
                        }
                        .render(p.muted),
                    )
                    .child(
                        column()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                row()
                                    .text_size(px(12.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(rgb(p.muted))
                                            .child(alias),
                                    )
                                    // A folded project shows it as well.
                                    .when(draft, |d| {
                                        d.child(
                                            div()
                                                .debug_selector(move || marker)
                                                .flex_shrink_0()
                                                .whitespace_nowrap()
                                                .text_color(rgb(p.accent))
                                                .child(t("vibe.draft")),
                                        )
                                    }),
                            ),
                    )
                    .when(n > 0, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(p.caution))
                                .child(format!("◆ {n}")),
                        )
                    });
                tree = tree.child(
                    row()
                        .w_full()
                        .h(px(52.))
                        .pr(px(EDGE))
                        .gap_0()
                        .when(active, |d| d.bg(rgb(p.selection)))
                        .child(project)
                        .child(self.project_menu_button(prefix, host, id, name, cx)),
                );
                if active && let Some(s) = s.filter(|s| s.project == *id) {
                    for c in s.conversations.iter().filter(|c| c.archived == 0) {
                        let (h, k, cid) = (host.clone(), id.clone(), c.id.clone());
                        tree = tree.child(
                            self.conversation_row(
                                format!("{prefix}-c-{cid}"),
                                c,
                                &now,
                                cx,
                                move |s, _, cx| {
                                    s.open_vibe(h.clone(), k.clone(), Some(cid.clone()), cx)
                                },
                            )
                            .pl(px(28.))
                            .when(c.id == s.conversation, |d| {
                                d.text_color(rgb(p.accent))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .bg(rgb(p.hover))
                            }),
                        );
                    }
                    let (h, k) = (host.clone(), id.clone());
                    let mut label = format!("＋ {}", t("vibe.new"));
                    if draft {
                        label.push_str(&format!(" · {}", t("vibe.draft")));
                    }
                    tree = tree.child(row().pl(px(22.)).py_1().child(self.vbtn(
                        format!("{prefix}-new"),
                        label,
                        cx,
                        move |s, _, cx| s.open_vibe(h.clone(), k.clone(), Some(String::new()), cx),
                    )));
                }
            }
        }
        tree
    }
    pub(super) fn vibe_tree(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut tree = self.vibe.list(match self.vibe.explorer() {
            Explorer::Projects => "v-tree",
            Explorer::Files => "v-files-tree",
            Explorer::Changes => "v-changes-tree",
        });
        match self.vibe.explorer() {
            Explorer::Files | Explorer::Changes => {
                tree = tree.child(self.file_tree(self.vibe.explorer(), cx))
            }
            Explorer::Projects => {
                tree = tree.child(self.projects_list(false, cx)).child(
                    fit(self
                        .vbtn("v-add-host", t("vibe.register"), cx, |s, _, _| {
                            s.vibe.open_setup(Projects)
                        })
                        .text_color(rgb(self.palette.accent)))
                    .px(px(INSET))
                    .py_2(),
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
            .child(section(p, t("common.hosts")));
        let enabled = self.local.preferences.vibe_runner_auto_update;
        panel = panel.child(
            fit(self.vcheckbox(
                "v-runner-auto",
                t("vibe.runner_auto"),
                enabled,
                cx,
                move |s, _, cx| {
                    s.local.preferences.vibe_runner_auto_update = !enabled;
                    if !s.save() {
                        s.local.preferences.vibe_runner_auto_update = enabled;
                    }
                    s.vibe.tick = 0;
                    cx.notify();
                },
            ))
            .px(px(INSET))
            .py_1(),
        );
        for h in std::iter::once(self.local_host()).chain(self.local.hosts.iter().cloned()) {
            let id = h.id.clone();
            let active = id == v.target_host();
            let enabled = self.local.preferences.vibe_auto.contains(&id);
            panel = panel.child(
                row()
                    .h(px(42.))
                    .pr(px(EDGE))
                    .child(
                        self.vrow(format!("v-host-{id}"), h.alias, cx, move |s, _, cx| {
                            s.vibe.project_host = Some(id.clone());
                            s.connect_vibe_host(id.clone(), cx)
                        })
                        .h_full()
                        .flex_1()
                        .min_w_0()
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
                        .bg(rgb(p.selection))
                        .text_color(rgb(p.accent))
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
            fit(self
                .vbtn("v-new-host", t("host.add_short"), cx, |s, _, cx| {
                    s.edit(None, cx)
                })
                .text_color(rgb(p.accent)))
            .px(px(INSET))
            .py_2(),
        );
        let state = v.target_state();
        if !v.target_host().is_empty() {
            panel = panel.child(section(p, &self.host_label(v.target_host())));
            if !state.connected {
                panel = panel.child(self.connection_controls(cx));
            } else if !state.installed {
                panel = panel.child(div().px(px(GUTTER)).pt_3().child(state.runner_notice()));
                if let Some(label) = state.runner_action() {
                    let host = v.target_host().to_owned();
                    let version = state.version;
                    let newer = state.runner.as_ref().is_some_and(|r| r.installed_newer);
                    panel = panel.child(
                        fit(self
                            .vbtn("v-install", label, cx, move |s, _, cx| {
                                if s.vibe.target_host() == host
                                    && s.vibe.target_state().version == version
                                {
                                    s.form(label, "", json!({"op":"install"}), cx);
                                }
                            })
                            // Updating the app is the normal way out, so don't highlight a downgrade.
                            .map(|b| {
                                if newer {
                                    b.text_color(rgb(p.muted))
                                } else {
                                    b.bg(rgb(p.selection))
                                }
                            }))
                        .px(px(GUTTER))
                        .py_3(),
                    );
                }
            } else {
                panel = panel.child(
                    fit(self
                        .ask(
                            "v-register",
                            t("vibe.register"),
                            t("vibe.path"),
                            json!({"op":"register"}),
                            cx,
                        )
                        .bg(rgb(p.selection)))
                    .px(px(GUTTER))
                    .py_3(),
                );
            }
        }
        column().flex_1().child(
            panel
                .child(section(p, t("vibe.projects")))
                .child(self.projects_list(true, cx)),
        )
    }
    pub(super) fn overview(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let filter = v.query(cx);
        let mut panel = self.vibe.list("v-summary");
        if v.search {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .px(px(GUTTER))
                    .py_1()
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
        let approvals: u32 = rows.iter().map(|(_, r, _)| r.approvals).sum();
        let bar = self
            .vstrip("v-overview-actions")
            .when(width >= 600., |d| {
                d.child(title(format!("{} (experimental)", t("vibe.home"))))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(format!(
                        "{} {running}   {} {approvals}",
                        t("vibe.running"),
                        t("vibe.approval")
                    )),
            )
            .child(
                self.vbtn("v-filter", t(labels[v.filter]), cx, |s, _, _| {
                    s.vibe.filter = (s.vibe.filter + 1) % 5
                })
                .when(v.filter != 0, |d| d.bg(rgb(p.selection))),
            )
            .child(
                self.vbtn("v-sort", t("vibe.sort"), cx, |s, _, _| {
                    s.vibe.sort = !s.vibe.sort
                })
                .when(v.sort, |d| d.bg(rgb(p.selection))),
            )
            .child(self.vicon(
                "v-refresh",
                UiIcon::Refresh,
                t("vibe.refresh"),
                cx,
                |s, _, _| s.vibe.home_tick = 0,
            ));
        if filter.is_empty() {
            panel = panel.child(self.home_usage(width, cx));
        }
        if rows.is_empty() && filter.is_empty() {
            panel = panel
                .child(div().px(px(GUTTER)).py_3().child(t("vibe.connect")))
                .child(self.projects_list(false, cx));
        }
        panel = panel.child(
            fit(self
                .vbtn(
                    "v-start",
                    format!("＋ {}", t("vibe.new_task")),
                    cx,
                    |s, _, _| s.vibe.open_setup(Projects),
                )
                .text_color(rgb(p.accent)))
            .px(px(INSET))
            .py_2(),
        );
        if !rows
            .iter()
            .any(|(_, r, _)| v.filter == 0 || bucket(r) == v.filter)
            && (!filter.is_empty() || v.filter != 0)
        {
            panel = panel.child(
                div()
                    .px(px(GUTTER))
                    .py_3()
                    .text_color(rgb(p.muted))
                    .child(t("vibe.empty")),
            );
        }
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
                let state = if r.status == "waiting" && r.approvals == 0 {
                    "waiting_change"
                } else {
                    r.status.as_str()
                };
                let badges = summary_badges(r);
                let mut spoken = format!(
                    "{} · {project} · {} · {} · {}/{}",
                    status_style(p, state).1,
                    r.name,
                    r.agent,
                    r.done,
                    r.total
                );
                for (label, _) in &badges {
                    spoken.push_str(" · ");
                    spoken.push_str(label);
                }
                let time = if r.status == "running"
                    && let Some(start) = r.started
                {
                    let elapsed = (dgl_core::agent::now_ms() / 1000).saturating_sub(start as u64);
                    format!("{:02}:{:02}", elapsed / 60, elapsed % 60)
                } else {
                    stamp(r.time)
                };
                let details = row()
                    .w_full()
                    .gap_3()
                    .when(width >= 640., |d| {
                        d.h(px(30.))
                            .child(div().w(px(144.)).child(badge(p, state)))
                            .child(div().w(relative(0.18)).truncate().child((*project).clone()))
                            .child(title(r.name.clone()))
                            .child(
                                div()
                                    .w(px(64.))
                                    .truncate()
                                    .text_color(rgb(p.muted))
                                    .child(r.agent.clone()),
                            )
                            .child(
                                div()
                                    .w(px(48.))
                                    .text_right()
                                    .text_color(rgb(p.muted))
                                    .child(format!("{}/{}", r.done, r.total)),
                            )
                            .child(
                                div()
                                    .w(px(62.))
                                    .text_right()
                                    .text_color(rgb(p.muted))
                                    .child(time.clone()),
                            )
                    })
                    .when(width < 640., |d| {
                        d.h(px(44.))
                            .child(
                                column()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(r.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(rgb(p.muted))
                                            .child(format!("{project} · {}  {time}", r.agent)),
                                    ),
                            )
                            .child(
                                column()
                                    .items_end()
                                    .max_w(relative(0.45))
                                    .child(badge(p, state))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(p.muted))
                                            .child(format!("{}/{}", r.done, r.total)),
                                    ),
                            )
                    });
                panel = panel.child(
                    self.vbutton(
                        format!("v-work-{h}-{c}").into(),
                        spoken.into(),
                        cx,
                        move |s, _, cx| s.open_vibe(h.clone(), k.clone(), Some(c.clone()), cx),
                    )
                    .w_full()
                    .px(px(GUTTER))
                    .py(px(6.))
                    .h_auto()
                    .flex_col()
                    .rounded_none()
                    .border_0()
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(details)
                    .when(!badges.is_empty(), |d| {
                        d.child(row().w_full().flex_wrap().gap_1().children(
                            badges.into_iter().map(|(label, attention)| {
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_size(px(12.))
                                    .bg(rgb(if attention {
                                        p.selection
                                    } else {
                                        p.session_header
                                    }))
                                    .text_color(rgb(if attention { p.fg } else { p.muted }))
                                    .child(label)
                            }),
                        ))
                    }),
                );
            }
        }
        column().flex_1().child(bar).child(panel)
    }
    pub(super) fn approval(&self, a: &VibeApproval, cx: &mut Context<Self>) -> Div {
        self.approval_row(a, false, cx)
    }

    pub(super) fn approval_row(
        &self,
        a: &VibeApproval,
        details: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefix = if details { "v-popup" } else { "v" };
        let p = self.palette;
        let state = self.vibe.state();
        let expand = (!details).then(|| {
            self.vicon(
                format!("v-request-{}", a.id),
                UiIcon::Expand,
                t("vibe.approval"),
                cx,
                |s, _, _| s.vibe.open_setup(Requests),
            )
        });
        let card = self.approval_card(a, state, expand);
        let body = div()
            .font_family(platform::TERMINAL_FONT)
            .text_size(px(12.))
            .child(a.body.clone());
        // It can still be read there, but an answer would continue the work.
        if self.vibe.archived() {
            return card.child(body);
        }
        if a.kind == "question"
            && let Some(form) = &a.form
        {
            return card.child(self.question_form(a, form, prefix, cx));
        }
        let mut q = json!({"op":"decide","approval":a.id,"revision":a.revision,"answer":false});
        let mut buttons = row().flex_wrap().gap_2().child(self.cmd(
            format!("{prefix}-deny-{}", a.id),
            t("vibe.decline"),
            q.clone(),
            cx,
        ));
        q["answer"] = true.into();
        buttons = buttons.child(
            if a.kind == "question" {
                self.ask(
                    format!("{prefix}-answer-{}", a.id),
                    t("vibe.answer"),
                    t("vibe.answer"),
                    q,
                    cx,
                )
            } else {
                self.cmd(
                    format!("{prefix}-approve-{}", a.id),
                    t(if a.kind == "proposal" {
                        "vibe.start_work"
                    } else {
                        "vibe.approve"
                    }),
                    q,
                    cx,
                )
            }
            .bg(rgb(p.selection))
            .border_color(rgb(p.accent))
            .text_color(rgb(p.accent))
            .font_weight(FontWeight::SEMIBOLD),
        );
        if a.is_plan() {
            buttons = buttons.child(self.ask(
                format!("{prefix}-revise-{}", a.id),
                t("vibe.revise"),
                t("vibe.message"),
                json!({"op":"revise","approval":a.id,"revision":a.revision}),
                cx,
            ));
        }
        card.child(body)
            .children(state.connected.then_some(buttons))
    }

    pub(super) fn approval_card(
        &self,
        a: &VibeApproval,
        state: &VibeHostOverview,
        expand: Option<Stateful<Div>>,
    ) -> Div {
        let p = self.palette;
        let label = match a.kind.as_str() {
            "question" => "vibe.question",
            "plan" => "vibe.plan",
            "proposal" => "vibe.proposal",
            "limit" => "vibe.limit",
            "permission" => "vibe.permission",
            _ => return column().child(t("vibe.protocol")),
        };
        let agent = state
            .tasks
            .iter()
            .find(|task| task.id == a.task)
            .map(|task| text(&task.profile["agent"]))
            .unwrap_or_default();
        group(p).border_l_2().border_color(rgb(p.caution)).child(
            row()
                .text_color(rgb(p.caution))
                .child(
                    if a.kind == "question" {
                        UiIcon::Question
                    } else {
                        UiIcon::Approval
                    }
                    .render(p.caution),
                )
                .child(title(format!("{}  {agent}", t(label))))
                .children(expand),
        )
    }
    pub(super) fn send_vibe(&mut self, cx: &mut Context<Self>) {
        let key = self.vibe.key();
        if !self.vibe.can_send()
            || self
                .vibe
                .expanded_draft
                .as_ref()
                .is_some_and(|pinned| pinned != &key)
        {
            return;
        }
        let Some(i) = self.vibe.drafts.get(&key).map(|v| v.read(cx)) else {
            return;
        };
        if i.is_composing() || i.content.trim().is_empty() {
            return;
        }
        if profile(self.vibe.composer_profile()).is_empty() {
            self.vibe.picker = "chat".into();
            self.vibe.open_setup(Models);
            return;
        }
        let state = self.vibe.state();
        let mut q = json!({"op":"send","text":i.content.as_ref()});
        let aside = dgl_core::vibe::aside(&i.content);
        if aside.is_some_and(|question| question.is_empty() || state.chat().is_none()) {
            return; // The line above the message says what is missing.
        }
        if state.running() {
            // Every piece of a streaming answer changes the version. Name the chat instead.
            q["project"] = state.project.clone().into();
            q["conversation"] = state.conversation.clone().into();
        } else if aside.is_none() && self.vibe.plans.contains(&key) {
            q["plan"] = true.into();
        }
        if self.dispatch(state.version, q, cx).is_some() && self.vibe.setup == Some(EditDraft) {
            self.vibe.close_setup();
        }
    }

    pub(super) fn draft_editor(&mut self, cx: &mut Context<Self>) -> Div {
        let draft = self.composer(cx);
        let p = self.palette;
        column()
            .flex_1()
            .px(px(GUTTER))
            .pt_2()
            .children(self.aside_hint(&draft, cx))
            .child(self.reference_view(draft, None, cx))
            .child(
                row()
                    .h(px(TOOLBAR_HEIGHT))
                    .child(
                        self.vbtn("v-draft-attach", "@", cx, Self::start_reference)
                            .native_tooltip(t("vibe.reference")),
                    )
                    .child(title(profile(self.vibe.composer_profile())))
                    .when(self.vibe.state().connected, |bar| {
                        bar.child(self.resume_button("v-draft-resume", cx).unwrap_or_else(|| {
                            self.vbtn("v-draft-send", t("vibe.send"), cx, |s, _, cx| {
                                s.send_vibe(cx)
                            })
                            .bg(rgb(p.accent_fill))
                            .text_color(rgb(p.on_accent))
                        }))
                    }),
            )
    }

    fn draft_grip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        div()
            .debug_selector(|| "v-draft-resize".into())
            .w_full()
            .h(px(9.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(42.)).h(px(3.)).rounded_sm().bg(rgb(p.muted)))
            .when(self.vibe.navigation.still.get().is_none(), |grip| {
                grip.cursor_row_resize()
                    .hover(move |d| d.bg(rgb(p.selection)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, w, cx| {
                            let v = &mut s.vibe;
                            let key = v.key();
                            if v.setup.is_some() || v.switching_page() {
                                return;
                            }
                            let Some(chat) = v.chats.get_mut(&key) else {
                                return;
                            };
                            w.prevent_default();
                            cx.stop_propagation();
                            if e.click_count == 2 {
                                chat.draft_height = DRAFT_DEFAULT;
                            } else {
                                // Start at the actual size after a window or split resize,
                                // including the input's 4px padding and 1px border on each edge.
                                let height =
                                    f32::from(v.drafts[&key].read(cx).text_bounds().size.height)
                                        + 10.;
                                let history = f32::from(chat.scroll.viewport_bounds().size.height);
                                v.draft_drag = Some(DraftDrag {
                                    key,
                                    start_y: f32::from(e.position.y),
                                    height,
                                    max: (height + history - HISTORY_MIN).max(DRAFT_MIN),
                                });
                            }
                            cx.notify();
                        }),
                    )
            })
    }

    /// Shown while a side question is typed, because it goes somewhere else than every other message.
    fn aside_hint(&self, draft: &Entity<TextInput>, cx: &App) -> Option<Div> {
        dgl_core::vibe::aside(&draft.read(cx).content)?;
        let p = self.palette;
        let state = self.vibe.state();
        Some(
            row()
                .debug_selector(|| "v-aside-hint".into())
                .items_start()
                .gap_2()
                .pb_1()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(UiIcon::Info.render(p.muted))
                .child(div().flex_1().min_w_0().child(t(if state.chat().is_some() {
                    "vibe.aside_hint"
                } else {
                    "vibe.aside_first"
                }))),
        )
    }
    fn chat_row(&self, key: &str, index: usize, short: bool, cx: &mut Context<Self>) -> AnyElement {
        let chat = &self.vibe.chats[key];
        let v = &self.vibe;
        let state = v.state();
        let p = self.palette;
        let item = column().w_full().gap(px(6.)).px(px(GUTTER)).py(px(6.));
        match &chat.rows[index] {
            ChatRow::More => item.child(fit(self.cmd(
                "v-more",
                t("vibe.more"),
                json!({"op":"older"}),
                cx,
            ))),
            ChatRow::Start => item
                .when(short, |d| d.flex_row().items_center().py_0())
                .child(start_hint(&profile(v.composer_profile()), Some(state)))
                .child(fit(self
                    .vbtn("v-check", t("vibe.setup"), cx, |s, _, _| {
                        s.vibe.open_setup(Settings)
                    })
                    .bg(rgb(p.selection)))),
            ChatRow::Finished => item
                .debug_selector(|| "v-chat-finished".into())
                .child(badge(p, &state.status)),
            ChatRow::Restart => {
                let mut buttons = row().flex_wrap();
                if state.status == "failed" {
                    buttons = buttons.child(self.vbtn(
                        "v-failure-setup",
                        t("vibe.setup"),
                        cx,
                        |s, _, _| s.vibe.open_setup(Settings),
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
            ChatRow::Tools(run) => self.tool_group(item, key, run, cx),
            ChatRow::Message { seq, index } => {
                let seq = *seq;
                let m = &state.messages[*index];
                if m.role == "failed" {
                    item.child(
                        group(p)
                            .border_color(rgb(p.danger))
                            .child(
                                div()
                                    .debug_selector(move || format!("v-failed-{seq}"))
                                    .text_color(rgb(p.danger))
                                    .child(format!(
                                        "{}  {}  {}",
                                        t("vibe.failed"),
                                        m.author(),
                                        stamp(m.time)
                                    )),
                            )
                            .child(m.body.clone()),
                    )
                } else if m.role == "fallback" {
                    item.child(
                        group(p).border_color(rgb(p.caution)).child(
                            row()
                                .items_start()
                                .debug_selector(move || format!("v-fallback-{seq}"))
                                .child(UiIcon::Usage.render(p.caution))
                                .child(div().flex_1().min_w_0().child(m.body.clone()))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(rgb(p.muted))
                                        .child(stamp(m.time)),
                                ),
                        ),
                    )
                } else if let Some(x) = m.exchange.as_ref().filter(|_| m.role != "reply") {
                    item.child(self.exchange_row(key, m, x, chat.expanded.contains(&seq), cx))
                } else if m.role == "tool" {
                    self.tool_row(item, key, m, chat.expanded.contains(&seq), cx)
                } else {
                    let body =
                        self.markdown(&format!("v-msg-{seq}"), &m.body, &m.blocks, &m.links, cx);
                    item.child(message(
                        p,
                        m,
                        state.connected,
                        self.logo(&m.agent, 16.),
                        body,
                    ))
                }
            }
        }
        .into_any_element()
    }

    pub(super) fn chat_view(
        &mut self,
        width: f32,
        height: f32,
        side: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = self.vibe.key();
        let p = self.palette;
        let compact = height < COMPACT_HEIGHT;
        // At the minimum split height leave room for one message row, both toolbars
        // and a full line of editable text (24px plus 4px padding on each side).
        let short = height < 200.;
        let draft = self.composer(cx);
        let running = self.vibe.state().running();
        draft.update(cx, |i, _| {
            i.palette = p;
            i.set_placeholder(if running {
                "vibe.message_running"
            } else {
                "vibe.message"
            });
        });
        let v = &self.vibe;
        let state = v.state();
        if state.selected().is_none()
            || v.requested.is_some()
            || state.project != v.here.project
            || state.conversation != v.here.conversation
        {
            return column()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(t("vibe.connect"))
                .child(
                    self.vbtn("v-select-project", t("vibe.projects"), cx, |s, _, _| {
                        s.vibe.open_setup(Projects)
                    }),
                );
        }
        let mut progress = self.chat_progress(compact, cx);
        let v = &self.vibe;
        let state = v.state();
        let bar = (!side).then(|| {
            // In short windows keep the approval buttons and composer visible together.
            let heading = if compact && let Some(strip) = progress.take() {
                strip.border_t_0().w_auto().flex_1()
            } else {
                title(
                    state
                        .chat()
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| t("vibe.new").into()),
                )
            };
            self.vstrip("v-chat-bar")
                .when(compact, |bar| bar.h(px(COMPACT_TOOLBAR_HEIGHT)))
                .child(heading)
                .when(!side && width >= 480., |bar| {
                    bar.child(self.vicon(
                        "v-review",
                        UiIcon::Changes,
                        t("vibe.diff"),
                        cx,
                        |s, w, cx| {
                            s.explore(Explorer::Changes, f32::from(w.viewport_size().width), cx)
                        },
                    ))
                    .child(self.vicon(
                        "v-tasks",
                        UiIcon::Tasks,
                        t("vibe.tasks"),
                        cx,
                        |s, _, cx| s.navigate(Tasks, cx),
                    ))
                })
                .child(self.vicon(
                    "v-chat-menu",
                    UiIcon::More,
                    t("vibe.chat_actions"),
                    cx,
                    |s, _, _| s.vibe.open_setup(ChatMenu),
                ))
        });
        let query = v.query(cx);
        let sending = state.connected
            && state
                .progress
                .as_ref()
                .is_some_and(|p| p.phase == "vibe.sending");
        let model = model_label(profile(v.composer_profile()));
        let mut rows = Vec::with_capacity(state.messages.len() + state.approvals.len() + 2);
        if state.older {
            rows.push(ChatRow::More);
        }
        if state.messages.is_empty() && !sending && !state.running() {
            rows.push(ChatRow::Start);
        }
        tools::append_messages(&mut rows, &state.messages, &query, v.chats.get(&key));
        rows.extend(
            state
                .approvals
                .iter()
                .map(|a| ChatRow::Approval(a.id.clone())),
        );
        if !sending && query.is_empty() && matches!(state.status.as_str(), "done" | "stopped") {
            rows.push(ChatRow::Finished);
        }
        if !sending && !v.archived() && matches!(state.status.as_str(), "failed" | "stopped") {
            rows.push(ChatRow::Restart);
        }
        let prominent = |button: Stateful<Div>| {
            button
                .flex_shrink_0()
                .min_w(px(68.))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let stop = running.then(|| {
            prominent(
                self.cmd(
                    "v-stop",
                    t("vibe.stop"),
                    json!({"op":"stop","run":state.run}),
                    cx,
                )
                .border_color(rgb(p.danger))
                .text_color(rgb(p.danger))
                .bg(rgb(p.input)),
            )
        });
        // The unsent message stays above. Only resuming the chat brings its controls back.
        let resume = self.resume_button("v-resume-chat", cx).map(prominent);
        let (controls, send) = match resume {
            Some(resume) => (
                row()
                    .debug_selector(|| "v-archived-note".into())
                    .h(px(if compact {
                        COMPACT_TOOLBAR_HEIGHT
                    } else {
                        TOOLBAR_HEIGHT
                    }))
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(UiIcon::Info.render(p.muted))
                    .child(div().flex_1().min_w_0().child(t("vibe.archived_note")))
                    .into_any_element(),
                resume,
            ),
            None => {
                let controls = self
                    .vstrip("v-compose-controls")
                    .when(compact, |bar| bar.h(px(COMPACT_TOOLBAR_HEIGHT)))
                    .px_0()
                    .border_b_0()
                    .child(
                        self.vbtn("v-attach", "@", cx, Self::start_reference)
                            .native_tooltip(t("vibe.reference"))
                            .w(px(30.))
                            .px_0(),
                    )
                    .child(
                        self.vbtn("v-model", model.clone(), cx, |s, _, _| {
                            s.vibe.picker = "chat".into();
                            s.vibe.open_setup(Models);
                        })
                        .child(UiIcon::ChevronDown.render(p.muted))
                        .native_tooltip(model)
                        .max_w(relative(0.48)),
                    )
                    .children(self.fast_chip(cx))
                    .child(self.team_chip(width >= 560., cx))
                    .child(self.yolo_chip(cx))
                    // It decides how the next request starts, so it has no meaning during one.
                    .when(!running, |controls| controls.child(self.plan_chip(cx)))
                    .child(
                        self.vcheckbox(
                            "v-enter-send",
                            t("vibe.enter_send"),
                            self.local.preferences.vibe_enter_sends,
                            cx,
                            |s, _, _| {
                                s.local.preferences.vibe_enter_sends =
                                    !s.local.preferences.vibe_enter_sends;
                                s.save();
                            },
                        )
                        .whitespace_nowrap()
                        .native_tooltip(t("vibe.enter_send_hint")),
                    );
                let send = prominent(
                    self.vbtn("v-send", t("vibe.send"), cx, |s, _, cx| s.send_vibe(cx))
                        .bg(rgb(p.accent_fill))
                        .text_color(rgb(p.on_accent)),
                );
                (controls.into_any_element(), send)
            }
        };
        let hint = self.aside_hint(&draft, cx);
        let connected = state.connected;
        let chat = self.vibe.chats.entry(key.clone()).or_default();
        chat.sync(rows);
        let draft_height = if short { DRAFT_MIN } else { chat.draft_height };
        // The rows are built while the list is laid out, after this page has been drawn.
        let still = self.vibe.navigation.still.get();
        let chat = div()
            .debug_selector(|| "v-chat-body".into())
            .id(SharedString::from(format!("v-messages-{key}")))
            .w_full()
            .flex_1()
            .min_h(px(if short { 0. } else { HISTORY_MIN }))
            .child(
                gpui::list(
                    chat.scroll.clone(),
                    cx.processor(move |s, i, _, cx| match still {
                        Some(tab) => s.with_page(tab, |s| s.chat_row(&key, i, short, cx)),
                        None => s.chat_row(&key, i, short, cx),
                    }),
                )
                .size_full(),
            );
        let editing = still.is_none() && self.vibe.setup == Some(EditDraft);
        let input = if editing {
            div().w_full().h(px(draft_height))
        } else {
            div()
                .flex()
                .w_full()
                .min_h_0()
                .gap_1()
                .child(
                    column()
                        .flex_1()
                        .child(self.reference_view(draft, Some(draft_height), cx)),
                )
                .child(self.vicon(
                    "v-expand-draft",
                    UiIcon::Expand,
                    t("vibe.expand_draft"),
                    cx,
                    |s, _, _| s.vibe.open_setup(EditDraft),
                ))
        };
        column()
            .flex_1()
            .bg(rgb(p.bg))
            .items_center()
            .children(bar)
            .child(chat)
            .children(progress)
            .child(
                composer_panel(p)
                    .when(!short, |d| d.child(self.draft_grip(cx)))
                    .children(hint)
                    .child(input)
                    .when(connected, |composer| {
                        composer.child(
                            row()
                                .child(div().flex_1().min_w_0().child(controls))
                                .children(stop)
                                .child(send),
                        )
                    }),
            )
    }
    pub(super) fn bottom_panel(&mut self, height: f32, width: f32, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
        let compact = height < COMPACT_HEIGHT;
        let mut bar = self
            .vstrip("v-bottom-nav")
            .when(compact, |bar| bar.h(px(COMPACT_TOOLBAR_HEIGHT)))
            .px_0()
            .border_t_1();
        let close = |cx: &mut Context<Self>| {
            self.vicon(
                "v-hide-tray",
                UiIcon::Close,
                t("vibe.close_panel"),
                cx,
                |s, w, _| s.vibe.close_tool(w),
            )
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
                self.vrow(format!("v-tray-{n}"), t(label), cx, move |s, w, cx| {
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
                        .border_b_2()
                        .border_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                }),
            );
        }
        if !compact && v.tool > 0 {
            bar = bar
                .child(div().flex_1())
                .child(self.tray_max_button(cx))
                .child(close(cx));
        }
        let mut bottom = column().bg(rgb(p.panel)).child(bar);
        if v.tool == 0 {
            return bottom.flex_shrink_0();
        }
        bottom = bottom
            .when(v.raised == Some(Raised::Tray), |d| d.flex_1())
            .when(v.raised != Some(Raised::Tray), |d| {
                // Keep room for the composer and a visible message above the dock.
                let limit = (height * 0.48).min(height - 288.).max(MIN_TRAY_HEIGHT);
                d.h(px(v.sizes[2].clamp(MIN_TRAY_HEIGHT, limit)))
                    .flex_shrink_0()
            });
        if v.tool == 1 {
            let mut tabs = self.vstrip("v-term-tabs");
            if v.here.screen != Home && v.state().selected().is_some() {
                tabs = tabs.child(self.cmd(
                    "v-shell",
                    t("vibe.terminal"),
                    json!({"op":"terminal"}),
                    cx,
                ));
                for id in v.terminals.get(&v.scope()).into_iter().flatten().copied() {
                    tabs = tabs.child(
                        self.vrow(
                            format!("v-pty-{id}"),
                            format!(">_ {id}"),
                            cx,
                            move |s, w, cx| {
                                s.vibe.terminal.insert(s.vibe.scope(), id);
                                if let Some(t) = s.tabs.iter().find(|t| t.id == id) {
                                    w.focus(&t.terminal.focus_handle(cx));
                                }
                            },
                        )
                        .when(v.terminal() == Some(id), |d| d.bg(rgb(p.selection))),
                    );
                }
            }
            bottom = bottom.child(tabs);
            if let Some(tab) = self.tabs.iter().find(|tab| v.terminal_visible(tab.id)) {
                bottom = bottom.child(div().flex_1().min_h_0().child(tab.terminal.clone()));
            }
        } else {
            bottom = bottom.child(self.event_view(false, width >= 640., cx));
        }
        bottom
    }
}

#[cfg(test)]
mod tests {
    use super::{bucket, summary_badges};
    use crate::ui_tests::{redraw, setup};
    use dgl_core::{i18n::t, tr};
    use gpui::{TestAppContext, px, size};
    use serde_json::json;

    #[gpui::test]
    fn overview_separates_previous_copies_from_current_reviews(cx: &mut TestAppContext) {
        let (view, ui) = setup(cx);
        view.update(ui, |s, cx| {
            s.preview_vibe("home", cx);
            let state = s.vibe.hosts.get_mut("Mac Studio").unwrap();
            state.usage.clear();
            state.summaries = serde_json::from_value(json!([
                {"project":"0","conversation":"0","name":"Earlier","status":"done",
                 "reviews":2,"previousReviews":2,"originalChanged":true},
                {"project":"0","conversation":"1","name":"Mixed","status":"running",
                 "reviews":4,"previousReviews":1,"applying":1,"applied":2},
                {"project":"0","conversation":"2","name":"Older runner","status":"failed","reviews":1}
            ])).unwrap();
            let rows = &state.summaries;
            assert_eq!(bucket(&rows[0]), 4);
            assert_eq!(summary_badges(&rows[0]), [
                (t("vibe.summary_original").to_owned(), false),
                (tr!("vibe.summary_previous", 2), false),
            ]);
            assert_eq!(bucket(&rows[1]), 1);
            assert_eq!(summary_badges(&rows[1]), [
                (tr!("vibe.summary_review", 2), true),
                (tr!("vibe.summary_applying", 1), false),
                (tr!("vibe.summary_applied", 2), false),
                (tr!("vibe.summary_previous", 1), false),
            ]);
            assert_eq!(bucket(&rows[2]), 1);
            assert_eq!(rows[2].pending_reviews(), 1);
        });
        for width in [420., 1440.] {
            ui.simulate_resize(size(px(width), px(900.)));
            redraw(ui);
            let mixed = ui.debug_bounds("v-work-Mac Studio-1").unwrap();
            let next = ui.debug_bounds("v-work-Mac Studio-2").unwrap();
            let earlier = ui.debug_bounds("v-work-Mac Studio-0").unwrap();
            assert!(mixed.size.height > px(if width < 640. { 56. } else { 42. }));
            assert!(mixed.bottom() <= next.top() && next.bottom() <= earlier.top());
            assert!(mixed.right() <= px(width));
        }
    }
}
