use super::activity::stamp;
use super::*;
use gpui::UniformListScrollHandle;
use std::cell::RefCell;

fn in_tab(e: &VibeEvent, mode: usize) -> bool {
    match mode {
        3 => matches!(e.kind.as_str(), "conflict" | "error" | "failed"),
        4 => e.kind != "tool",
        _ => true,
    }
}
fn log_columns(e: &VibeEvent) -> [String; 5] {
    [
        stamp(e.time),
        e.agent.clone(),
        e.task.chars().take(6).collect(),
        if e.kind == "tool" {
            t("vibe.tool").into()
        } else {
            e.kind.clone()
        },
        e.body
            .chars()
            .take(240)
            .take_while(|c| *c != '\n')
            .collect(),
    ]
}

#[derive(Clone)]
pub(super) struct LogRow {
    host: String,
    project: String,
    conversation: String,
    pub(super) seq: u64,
    time: Option<f64>,
    pub(super) source: String,
    columns: [String; 5],
}

impl LogRow {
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

type LogKey = (String, u64);
const FIELDS: [&str; 4] = [
    "vibe.project",
    "vibe.agent",
    "vibe.log_task",
    "vibe.log_kind",
];

#[derive(Default)]
pub(super) struct LogState {
    pub(super) mode: usize,
    pub(super) query: Option<Entity<TextInput>>,
    filters: [String; 4],
    linked_task: bool,
    picking: Option<usize>,
    detail: Option<LogKey>,
    pub(super) scroll: UniformListScrollHandle,
    keys: RefCell<Vec<LogKey>>,
}

impl LogState {
    fn latest(&self) {
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
    }

    // The virtual list uses a pixel offset. Re-anchor its first visible event
    // (including any partial row) when a host publishes a newer page.
    fn anchor(&self, rows: &[LogRow], height: f32) {
        let mut old = self.keys.borrow_mut();
        let scroll = &self.scroll.0.borrow().base_handle;
        let y = f32::from(scroll.offset().y);
        let index = (-y / height).floor() as usize;
        if y < 0.
            && let Some((host, seq)) = old.get(index)
        {
            if let Some(next) = rows.iter().position(|r| r.host == *host && r.seq == *seq) {
                if next != index {
                    scroll.set_offset(point(px(0.), px(y + (index as f32 - next as f32) * height)));
                }
            } else {
                scroll.set_offset(point(px(0.), px(0.)));
            }
        }
        old.clear();
        old.extend(rows.iter().map(|e| (e.host.clone(), e.seq)));
    }

    fn accepts(&self, host: &str, project: &str, e: &VibeEvent) -> bool {
        let [p, agent, task, kind] = &self.filters;
        (p.is_empty() || *p == format!("{host}:{project}"))
            && (agent.is_empty() || *agent == e.agent)
            && (task.is_empty() || *task == format!("{host}:{}", e.task))
            && (kind.is_empty() || *kind == e.kind)
    }

    pub(super) fn search(&self, cx: &App) -> String {
        self.query
            .as_ref()
            .map(|v| v.read(cx).content.trim().to_lowercase())
            .unwrap_or_default()
    }
}

impl Panel {
    fn log_key(&self, side: bool) -> String {
        if self.here.screen == Home {
            "home".into()
        } else if side {
            format!("tasks:{}", self.key())
        } else {
            self.key()
        }
    }
    pub(super) fn dismiss_log_popup(&mut self, width: f32, window: &mut Window, cx: &App) -> bool {
        for side in [false, true] {
            let visible = if side {
                self.right_visible(width) && self.inspector() == Some(Inspector::Logs)
            } else {
                self.tool >= 2
            };
            if !visible {
                continue;
            }
            let log = self.log_mut(side);
            if let Some(index) = log.picking.take() {
                let prefix = if side { "v-side-log" } else { "v-log" };
                let trigger = self
                    .navigation
                    .button(&format!("{prefix}-filter-{index}").into(), cx);
                window.focus(&trigger);
                return true;
            }
            if log.detail.take().is_some() {
                return true;
            }
        }
        false
    }

    pub(super) fn log_mut(&mut self, side: bool) -> &mut LogState {
        self.logs
            .entry(self.log_key(side))
            .or_insert_with(|| LogState {
                mode: 2,
                ..Default::default()
            })
    }
    // A manual history filter may refer to a task from an older run.
    // Only a filter linked to the current task list selects a detail row.
    pub(super) fn task(&self) -> &str {
        self.logs
            .get(&self.key())
            .filter(|log| log.linked_task)
            .and_then(|log| log.filters[2].rsplit_once(':'))
            .map_or("", |(_, id)| id)
    }
    pub(super) fn select_log_task(&mut self, id: String) {
        let key = if id.is_empty() {
            String::new()
        } else {
            format!("{}:{id}", self.here.host)
        };
        let chat = self.key();
        for name in [format!("tasks:{chat}"), chat] {
            let state = self.logs.entry(name).or_insert_with(|| LogState {
                mode: 2,
                ..Default::default()
            });
            state.filters[2] = key.clone();
            state.linked_task = !id.is_empty();
            state.detail = None;
            state.picking = None;
            state.latest();
        }
    }
    fn home_read(&mut self, host: &str, request: Value) {
        let Some(conn) = self.connections.get(host) else {
            return;
        };
        let Some(state) = self.hosts.get_mut(host) else {
            return;
        };
        if self.here.screen != Home || !state.connected || state.busy || state.home_loading {
            return;
        }
        match conn.vibe_request(state.version, request) {
            Ok(_) => {
                state.home_loading = true;
                state.home_error.clear();
            }
            Err(_) => state.home_error = t("vibe.stale").into(),
        }
    }

    pub(super) fn body_requests(&self, cx: &App) -> Vec<(String, Value)> {
        let state = &self.logs["home"];
        let search = !state.search(cx).is_empty();
        let mut out = vec![];
        if !search && state.detail.is_none() {
            return out;
        }
        for (id, s) in &self.hosts {
            if !s.connected || s.home_loading || s.busy || !s.home_error.is_empty() {
                continue;
            }
            let seqs: Vec<_> = s
                .home_events
                .iter()
                .rev()
                .filter(|e| {
                    e.truncated
                        && match &state.detail {
                            Some((host, seq)) => host == id && *seq == e.seq,
                            None => state.accepts(id, &e.project, e) && in_tab(e, state.mode),
                        }
                })
                .take(120)
                .map(|e| e.seq)
                .collect();
            if !seqs.is_empty() {
                out.push((id.clone(), json!({"op":"homeBody","seqs":seqs})));
            }
        }
        out
    }
}

impl Desktop {
    pub(super) fn prepare_logs(&mut self, cx: &mut Context<Self>) {
        let v = &mut self.vibe;
        for side in [false, true] {
            if side && v.here.screen != Tasks {
                continue;
            }
            let state = v.log_mut(side);
            state
                .query
                .get_or_insert_with(|| field(t("vibe.log_body"), cx));
        }
        if v.tool >= 2 {
            v.tool = v.log_mut(false).mode;
            if v.here.screen == Home {
                for (id, q) in v.body_requests(cx) {
                    v.home_read(&id, q);
                }
            }
        }
    }

    fn log_events(&self, mut add: impl FnMut(&str, &str, &str, &VibeEvent)) {
        let v = &self.vibe;
        if v.here.screen == Home {
            for (host, s) in &v.hosts {
                if !s.connected {
                    continue;
                }
                let mut seen = HashSet::new();
                for e in &s.home_events {
                    if e.project.is_empty() || e.conversation.is_empty() || !seen.insert(e.seq) {
                        continue;
                    }
                    if let Some(project) = s.projects.iter().find(|p| p.id == e.project) {
                        add(host, &project.id, &project.name, e);
                    }
                }
            }
        } else {
            let s = v.state();
            if s.project == v.here.project && s.conversation == v.here.conversation {
                for e in s.events.iter().rev() {
                    add(
                        &v.here.host,
                        &s.project,
                        s.selected().map_or("", |p| &p.name),
                        e,
                    );
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn home_log_rows(&self, mode: usize, query: &str) -> Vec<LogRow> {
        self.log_rows(
            &LogState {
                mode,
                ..Default::default()
            },
            query,
        )
    }

    pub(super) fn log_rows(&self, state: &LogState, query: &str) -> Vec<LogRow> {
        let home = self.vibe.here.screen == Home;
        let mut rows = vec![];
        self.log_events(|host, project, name, e| {
            if !state.accepts(host, project, e)
                || !in_tab(e, state.mode)
                || (!query.is_empty() && !e.body.to_lowercase().contains(query))
            {
                return;
            }
            let source = if home {
                let chat = if e.conversation_name.is_empty() {
                    &e.conversation
                } else {
                    &e.conversation_name
                };
                format!("{} · {name} · {chat}", self.host_label(host))
            } else {
                String::new()
            };
            rows.push(LogRow {
                host: host.to_owned(),
                project: project.to_owned(),
                conversation: e.conversation.clone(),
                seq: e.seq,
                time: e.time,
                source,
                columns: log_columns(e),
            });
        });
        if home {
            rows.sort_by(|a, b| {
                b.time
                    .partial_cmp(&a.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.host.cmp(&b.host))
                    .then_with(|| b.seq.cmp(&a.seq))
            });
        }
        rows
    }
    fn log_choices(&self, field: usize) -> BTreeMap<String, String> {
        let mut options = BTreeMap::new();
        self.log_events(|host, project, name, e| {
            let option = match field {
                0 => (
                    format!("{host}:{project}"),
                    format!("{} · {name}", self.host_label(host)),
                ),
                1 => (e.agent.clone(), e.agent.clone()),
                2 if !e.task.is_empty() => (
                    format!("{host}:{}", e.task),
                    format!("{} · {}", self.host_label(host), e.task),
                ),
                3 => (e.kind.clone(), e.kind.clone()),
                _ => return,
            };
            if !option.0.is_empty() {
                options.insert(option.0, option.1);
            }
        });
        options.insert(String::new(), t("vibe.all").into());
        options
    }

    fn filter_label(&self, field: usize, value: &str) -> String {
        if matches!(field, 0 | 2)
            && let Some((host, id)) = value.rsplit_once(':')
        {
            let name = if field == 0 {
                self.vibe
                    .hosts
                    .get(host)
                    .and_then(|s| s.projects.iter().find(|p| p.id == id))
                    .map_or(id, |p| p.name.as_str())
            } else {
                id
            };
            format!("{} · {name}", self.host_label(host))
        } else {
            value.into()
        }
    }

    fn log_detail(&mut self, key: &LogKey, side: bool, cx: &mut Context<Self>) -> Div {
        let prefix = if side { "v-side-log" } else { "v-log" };
        let home = self.vibe.here.screen == Home;
        let s = self.vibe.hosts.get(&key.0);
        let event = s.and_then(|s| {
            let rows = if home && s.connected {
                &s.home_events
            } else if !home {
                &s.events
            } else {
                return None;
            };
            rows.iter().find(|e| e.seq == key.1)
        });
        let mut bar = toolbar(self.palette).child(title(t("vibe.log_full")));
        let mut content = t("vibe.stale").to_owned();
        let timing = if !home && let (Some(s), Some(e)) = (s, event) {
            s.log_timing(e).map(|lines| {
                let now = dgl_core::agent::now_ms();
                if lines.iter().any(|line| line.since_ms.is_some()) {
                    self.vibe.progress_due.get_or_insert(now + 1000);
                }
                lines
                    .iter()
                    .map(|line| line.display(now))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        } else {
            None
        };
        if let Some(e) = event {
            if e.truncated {
                content = t("vibe.log_loading").into();
                if let Some(s) = s
                    && !s.home_error.is_empty()
                {
                    content = s.home_error.clone();
                    let (id, seq) = key.clone();
                    bar = bar.child(self.vbtn(
                        format!("{prefix}-retry"),
                        t("vibe.log_retry"),
                        cx,
                        move |s, _, _| {
                            s.vibe.home_read(&id, json!({"op":"homeBody","seqs":[seq]}));
                        },
                    ));
                }
            } else {
                content = e.body.clone();
                let copy = content.clone();
                bar = bar.child(self.vbtn(
                    format!("{prefix}-copy"),
                    t("vibe.copy"),
                    cx,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    },
                ));
            }
        }
        bar = bar.child(self.vbtn(
            format!("{prefix}-close"),
            t("common.close"),
            cx,
            move |s, _, _| {
                s.vibe.log_mut(side).detail = None;
            },
        ));
        column().flex_1().child(bar).child(
            list(SharedString::from(format!(
                "{prefix}-body-{}-{}",
                key.0, key.1
            )))
            .px_2()
            .when_some(timing, |body, text| {
                body.child(
                    div()
                        .debug_selector(|| "v-log-timing".into())
                        .flex_shrink_0()
                        .py_2()
                        .text_size(px(12.))
                        .text_color(rgb(self.palette.muted))
                        .child(text),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(platform::TERMINAL_FONT)
                    .text_size(px(13.))
                    .child(content),
            ),
        )
    }

    pub(super) fn event_view(&mut self, side: bool, wide: bool, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let home = v.here.screen == Home;
        let prefix = if side { "v-side-log" } else { "v-log" };
        let p = self.palette;
        let state = &v.logs[&v.log_key(side)];
        if let Some(key) = &state.detail {
            return self.log_detail(&key.clone(), side, cx);
        }
        let panel = column().flex_1().bg(rgb(p.input));
        let query = state.search(cx);
        let search = state.query.clone().unwrap();
        search.update(cx, |i, _| i.palette = p);
        let mut bar = self
            .vstrip(if side {
                "v-side-log-tools"
            } else {
                "v-log-tools"
            })
            .child(div().w(px(185.)).flex_shrink_0().child(search));
        for (i, field) in FIELDS.iter().enumerate() {
            let selected = &state.filters[i];
            let label = if selected.is_empty() {
                t(field).to_owned()
            } else {
                let name = self.filter_label(i, selected);
                format!("{} · {name}", t(field))
            };
            bar = bar.child(
                self.vbtn(format!("{prefix}-filter-{i}"), label, cx, move |s, _, _| {
                    let log = s.vibe.log_mut(side);
                    log.picking = (log.picking != Some(i)).then_some(i);
                })
                .child(UiIcon::ChevronDown.render(p.muted))
                .max_w(px(185.))
                .when(!selected.is_empty() || state.picking == Some(i), |d| {
                    d.text_color(rgb(p.accent))
                }),
            );
        }
        bar = bar
            .child(self.vbtn(
                format!("{prefix}-reset"),
                t("vibe.log_reset"),
                cx,
                move |s, _, cx| {
                    if !home && !s.vibe.task().is_empty() {
                        s.vibe.select_log_task(String::new());
                    }
                    let log = s.vibe.log_mut(side);
                    log.picking = None;
                    log.filters = Default::default();
                    log.query
                        .as_ref()
                        .unwrap()
                        .update(cx, |i, cx| i.set_content("", cx));
                    log.latest();
                },
            ))
            .child(self.vbtn(
                format!("{prefix}-latest"),
                t("vibe.log_latest"),
                cx,
                move |s, _, _| {
                    s.vibe.log_mut(side).latest();
                },
            ));
        if home {
            let mut earlier = vec![];
            let mut failed = vec![];
            let mut loading = false;
            for (host, s) in &v.hosts {
                let project = &state.filters[0];
                if !s.connected
                    || (!project.is_empty() && !project.starts_with(&format!("{host}:")))
                {
                    continue;
                }
                loading |= s.home_loading;
                if !s.home_error.is_empty() {
                    failed.push(host.clone());
                }
                if s.home_older && !s.busy {
                    earlier.push(host.clone());
                }
            }
            if loading {
                bar = bar.child(t("vibe.log_loading"));
            } else {
                if !failed.is_empty() {
                    bar = bar.child(self.vbtn(
                        "v-log-retry",
                        t("vibe.log_retry"),
                        cx,
                        move |s, _, cx| {
                            for host in &failed {
                                if let Some(st) = s.vibe.hosts.get_mut(host) {
                                    st.home_error.clear();
                                }
                            }
                            let requests = s.vibe.body_requests(cx);
                            for host in &failed {
                                if !requests.iter().any(|(id, _)| id == host)
                                    && s.vibe.hosts.get(host).is_some_and(|h| h.home_older)
                                {
                                    s.vibe.home_read(host, json!({"op":"homeOlder"}));
                                }
                            }
                        },
                    ));
                }
                if !earlier.is_empty() {
                    bar =
                        bar.child(
                            self.vbtn("v-log-older", t("vibe.more"), cx, move |s, _, _| {
                                for id in &earlier {
                                    s.vibe.home_read(id, json!({"op":"homeOlder"}));
                                }
                            }),
                        );
                }
            }
        } else if v.state().older && !v.state().busy {
            bar = bar.child(self.cmd(
                format!("{prefix}-older"),
                t("vibe.more"),
                json!({"op":"older"}),
                cx,
            ));
        }
        let panel = panel.child(bar);
        if let Some(i) = state.picking {
            let mut choices = list(SharedString::from(format!("{prefix}-choices-{i}")));
            for (key, label) in self.log_choices(i) {
                choices = choices.child(
                    self.vrow(
                        format!("{prefix}-choose-{i}-{key}"),
                        label,
                        cx,
                        move |s, _, cx| {
                            if !home && i == 2 {
                                if let Some((_, id)) = key.rsplit_once(':')
                                    && s.vibe.state().tasks.iter().any(|t| t.id == id)
                                {
                                    s.select_task(id, cx);
                                    return;
                                }
                                s.vibe.select_log_task(String::new());
                            }
                            let log = s.vibe.log_mut(side);
                            log.filters[i] = key.clone();
                            log.picking = None;
                            log.latest();
                        },
                    )
                    .w_full(),
                );
            }
            return panel.child(
                choices
                    .flex_initial()
                    .max_h(px(200.))
                    .w(px(320.))
                    .max_w_full()
                    .bg(rgb(p.panel))
                    .shadow_md(),
            );
        }
        let entries = self.log_rows(state, &query);
        let height = if home { 44. } else { 30. };
        state.anchor(&entries, height);
        if entries.is_empty() {
            return panel.child(
                div()
                    .debug_selector(move || {
                        if home {
                            "v-home-logs-empty".into()
                        } else {
                            "v-logs-empty".into()
                        }
                    })
                    .px(px(GUTTER))
                    .py_2()
                    .text_color(rgb(p.muted))
                    .child(t("vibe.logs_empty")),
            );
        }
        panel.child(
            uniform_list(
                (prefix, state.mode),
                entries.len(),
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|i| {
                            let entry = &entries[i];
                            let key = (entry.host.clone(), entry.seq);
                            let mut line = column().flex_1();
                            if home {
                                line = line.child(
                                    div()
                                        .truncate()
                                        .text_color(rgb(p.accent))
                                        .child(entry.source.clone()),
                                );
                            }
                            let text = entry
                                .columns
                                .iter()
                                .filter(|c| !c.is_empty())
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join("  ");
                            line = line.child(if wide {
                                let mut cells =
                                    row().w_full().gap_2().font_family(platform::TERMINAL_FONT);
                                for (value, width) in entry.columns.iter().zip([64., 60., 50., 88.])
                                {
                                    cells = cells.child(
                                        div()
                                            .w(px(width))
                                            .truncate()
                                            .text_color(rgb(p.muted))
                                            .child(value.clone()),
                                    );
                                }
                                cells.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(entry.columns[4].clone()),
                                )
                            } else {
                                div()
                                    .truncate()
                                    .font_family(platform::TERMINAL_FONT)
                                    .child(text.clone())
                            });
                            let target = entry.clone();
                            let id = if home { "v-home-log" } else { prefix };
                            let open = s
                                .vbutton(
                                    format!("{id}-{}-{}", entry.host, entry.seq).into(),
                                    format!("{} {text}", entry.source).into(),
                                    cx,
                                    move |s, _, cx| {
                                        if home {
                                            target.open(s, cx);
                                        } else {
                                            s.vibe.log_mut(side).detail =
                                                Some((target.host.clone(), target.seq));
                                        }
                                    },
                                )
                                .h_full()
                                .text_size(px(12.))
                                .pl(px(GUTTER))
                                .py_0()
                                .flex_1()
                                .min_w_0()
                                .child(line);
                            let full = s.vbtn(
                                format!("{prefix}-full-{}-{}", entry.host, entry.seq),
                                t("vibe.log_full"),
                                cx,
                                move |s, _, _| {
                                    s.vibe.log_mut(side).detail = Some(key.clone());
                                },
                            );
                            row()
                                .w_full()
                                .pr_2()
                                .border_b_1()
                                .border_color(rgb(s.palette.line))
                                .h(px(height))
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .child(open)
                                .child(full.h(px(24.)).text_size(px(12.)))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(state.scroll.clone())
            .size_full(),
        )
    }
}
