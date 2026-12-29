use super::activity::{goal, section};
use super::*;

const WIDTH: f32 = 136.;
const HEIGHT: f32 = 48.;
const DX: f32 = WIDTH + 44.;
const DY: f32 = HEIGHT + 12.;

pub(super) fn task_name(task: &VibeTask) -> String {
    if task.spec.id.is_empty() {
        goal(task)
    } else {
        format!("{}  {}", task.spec.id, goal(task))
    }
}

// Keys in depends are local to one plan. Only task.id can select details,
// assign a model or identify an event.
struct Node<'a> {
    task: &'a VibeTask,
    x: f32,
    y: f32,
}

fn layout(tasks: &[VibeTask], round: u32) -> Vec<Node<'_>> {
    let mut stages = BTreeMap::new();
    for task in tasks
        .iter()
        .filter(|t| t.kind == "work" && t.round == round)
    {
        stages.entry(task.stage).or_insert_with(Vec::new).push(task);
    }
    let rows = stages.values().map(Vec::len).max().unwrap_or(0);
    let mut nodes = Vec::new();
    for (i, stage) in stages.values().enumerate() {
        let offset = (rows - stage.len()) as f32 * 0.5;
        for (j, task) in stage.iter().enumerate() {
            nodes.push(Node {
                task,
                x: 8. + i as f32 * DX,
                y: 16. + (offset + j as f32) * DY,
            });
        }
    }
    nodes
}

fn task_status(p: theme::Palette, job: &VibeTask) -> (&'static str, &str, u32) {
    if job.skipped.is_empty() {
        status_style(p, &job.status)
    } else {
        ("↷", &job.skipped, p.muted)
    }
}

fn task_fields(task: &VibeTask, target: &str, successors: &[&str]) -> (String, String) {
    let spec = &task.spec;
    let mut info = Vec::new();
    let mut details = Vec::new();
    if task.kind == "work" {
        info.push(format!("{} {}", t("vibe.round"), task.round));
    }
    info.push(format!("{}  {}", t("vibe.model"), profile(&task.profile)));
    if task.origin.is_object() {
        info.push(tr!("vibe.fallback_from", profile(&task.origin)));
    }
    if !spec.role.is_empty() {
        info.push(format!("{}  {}", t("vibe.role"), spec.role));
    }
    let access = if task.access.is_empty() {
        &spec.access
    } else {
        &task.access
    };
    if !access.is_empty() {
        info.push(format!(
            "{}  {}",
            t("vibe.access"),
            t(if access == "read" {
                "vibe.read"
            } else {
                "vibe.write"
            })
        ));
    }
    let mut summary = vec![info.join("  ·  ")];
    if !spec.depends.is_empty() {
        summary.push(format!(
            "{}  {}",
            t("vibe.parents"),
            spec.depends.join(", ")
        ));
    }
    if !successors.is_empty() {
        summary.push(format!("{}  {}", t("vibe.children"), successors.join(", ")));
    }
    if !spec.paths.is_empty() {
        let paths = [target, spec.target.as_str()]
            .into_iter()
            .filter(|s| !matches!(*s, "" | "."))
            .chain(std::iter::once(spec.paths.join(", ").as_str()))
            .collect::<Vec<_>>()
            .join(" / ");
        details.push(format!("{}  {}", t("vibe.paths"), paths));
    }
    if !task.cwd.is_empty() {
        details.push(task.cwd.clone());
    }
    if !spec.done.is_empty() {
        details.push(format!("{}  {}", t("vibe.criteria"), spec.done));
    }
    if !task.files.is_empty() {
        details.push(format!("{}  {}", t("vibe.changes"), task.files.join(", ")));
    }
    (summary.join("\n"), details.join("\n"))
}

impl Desktop {
    pub(super) fn select_task(&mut self, id: &str, cx: &mut Context<Self>) {
        let state = self.vibe.state();
        let Some(index) = state.tasks.iter().position(|task| task.id == id) else {
            return;
        };
        if self.vibe.here.screen == Home {
            self.vibe.go(Tasks);
        }
        if self
            .dispatch(
                self.vibe.state().version,
                json!({"op":"task","task":id}),
                cx,
            )
            .is_some()
        {
            self.vibe.select_log_task(id.to_owned());
            let scroll = self.vibe.task_scroll();
            // Approvals and the graph share the first list item.
            if scroll.bounds_for_item(index + 1).is_none_or(|bounds| {
                let top = bounds.top() + scroll.offset().y;
                top < scroll.bounds().top() || top + px(130.) > scroll.bounds().bottom()
            }) {
                scroll.scroll_to_top_of_item(index + 1);
            }
        }
    }

    fn task_graph(&self, round: u32, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let nodes = layout(&self.vibe.state().tasks, round);
        let current = self.vibe.task();
        let by_name: HashMap<_, _> = nodes.iter().map(|n| (n.task.spec.id.as_str(), n)).collect();
        let mut edges = Vec::new();
        let mut width = 0f32;
        let mut height = 0f32;
        for node in &nodes {
            width = width.max(node.x + WIDTH + 8.);
            height = height.max(node.y + HEIGHT + 8.);
            for parent in &node.task.spec.depends {
                if let Some(from) = by_name.get(parent.as_str()) {
                    let active = current == node.task.id || current == from.task.id;
                    edges.push((
                        active,
                        from.x + WIDTH,
                        from.y + HEIGHT / 2.,
                        node.x,
                        node.y + HEIGHT / 2.,
                    ));
                }
            }
        }
        edges.sort_by_key(|e| e.0);
        let lines = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let at = |x, y| bounds.origin + point(px(x), px(y));
                for (active, x, y, end, to) in edges {
                    let mut path = PathBuilder::stroke(px(if active { 2. } else { 1.25 }));
                    path.move_to(at(x, y));
                    if end - x > DX {
                        // A shortcut must pass above intervening columns.
                        for (a, b) in [
                            (x + 10., y),
                            (x + 10., 6.),
                            (end - 14., 6.),
                            (end - 14., to),
                        ] {
                            path.line_to(at(a, b));
                        }
                    } else {
                        path.cubic_bezier_to(at(end - 6., to), at(x + 22., y), at(end - 22., to));
                    }
                    path.line_to(at(end - 2., to));
                    path.move_to(at(end - 7., to - 4.));
                    path.line_to(at(end - 2., to));
                    path.line_to(at(end - 7., to + 4.));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(if active { p.accent } else { p.muted }));
                    }
                }
            },
        );
        let mut body = div()
            .relative()
            .flex_shrink_0()
            .w(px(width))
            .h(px(height))
            .child(lines.absolute().size_full());
        for node in nodes {
            let job = node.task;
            let id = job.id.clone();
            let selected = current == id;
            let (mark, status, color) = task_status(p, job);
            body = body.child(
                self.vbutton(
                    format!("v-node-{id}").into(),
                    format!("{} · {} · {status}", t("vibe.graph"), task_name(job)).into(),
                    cx,
                    move |s, _, cx| s.select_task(&id, cx),
                )
                .absolute()
                .left(px(node.x))
                .top(px(node.y))
                .w(px(WIDTH))
                .h(px(HEIGHT))
                .flex_col()
                .items_start()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .bg(rgb(if selected { p.selection } else { p.panel }))
                .child(
                    row()
                        .w_full()
                        .children(self.logo(text(&job.profile["agent"]), 14.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(rgb(color))
                                .child(format!("{mark} {}  ·  {status}", job.spec.id)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(goal(job)),
                ),
            );
        }
        div()
            .id(SharedString::from(format!(
                "v-graph-{}-{round}",
                self.vibe.state().run
            )))
            .w_full()
            .h(px(height.min(218.)))
            .flex_shrink_0()
            .overflow_scroll()
            .child(body)
    }

    pub(super) fn task_view(&mut self, compact: bool, wide: bool, cx: &mut Context<Self>) -> Div {
        let now = dgl_core::agent::now_ms();
        // Reuse the foreground clock. A hidden/read-only panel never wakes
        // the window, and a chat animation may already have an earlier tick.
        if self.vibe.navigation.still.get().is_none()
            && self
                .vibe
                .state()
                .run_timing()
                .is_some_and(|m| m.summary.since_ms.is_some())
        {
            self.vibe.progress_due.get_or_insert(now + 1000);
        }
        let v = &self.vibe;
        let state = v.state();
        let timing = state.run_timing();
        let current = v.task();
        let p = self.palette;
        let mut header = column().flex_shrink_0().when(!compact, |h| {
            h.child(section(
                p,
                &format!(
                    "{}    {}/{}",
                    t("vibe.tasks"),
                    state.tasks.iter().filter(|x| x.status == "done").count(),
                    state.tasks.len()
                ),
            ))
        });
        if let Some(m) = timing {
            let label = m.summary.display(now);
            if m.steps.is_empty() {
                header = header.child(section(p, &label));
            } else {
                let run = state.run.clone();
                let open = v.timing_open.as_ref() == Some(&run);
                let detail = if open {
                    m.steps
                        .iter()
                        .map(|s| s.display(now))
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    String::new()
                };
                header = header.child(
                    self.vbutton(
                        "v-timing-toggle".into(),
                        format!("{label}\n{detail}").into(),
                        cx,
                        move |s, _, _| s.vibe.timing_open = (!open).then(|| run.clone()),
                    )
                    .w_full()
                    .h_auto()
                    .min_h(px(36.))
                    .px(px(GUTTER))
                    .text_color(rgb(p.accent))
                    .child(format!("{} {label}", if open { "▾" } else { "▸" })),
                );
                if open {
                    header = header.child(
                        div()
                            .debug_selector(|| "v-timing-steps".into())
                            .px(px(GUTTER))
                            .pb_2()
                            .text_size(px(12.))
                            .child(detail),
                    );
                }
            }
        }
        let mut next = HashMap::<_, Vec<&str>>::new();
        for task in &state.tasks {
            for name in &task.spec.depends {
                next.entry((task.round, name.as_str()))
                    .or_default()
                    .push(&task.spec.id);
            }
        }
        if !compact {
            for a in &state.approvals {
                header = header.child(
                    column()
                        .flex_shrink_0()
                        .px(px(GUTTER))
                        .pt_2()
                        .child(self.approval(a, cx)),
                );
            }
            let mut work = state.tasks.iter().filter(|t| t.kind == "work");
            if let Some(active) = work
                .clone()
                .find(|t| t.id == current)
                .or_else(|| work.next_back())
            {
                let open = v.graph_open.unwrap_or(wide);
                header = header.child(
                    self.vrow(
                        "v-graph-toggle",
                        format!(
                            "{} {}  ·  {} {}",
                            if open { "▾" } else { "▸" },
                            t("vibe.graph"),
                            t("vibe.round"),
                            active.round
                        ),
                        cx,
                        move |s, _, _| s.vibe.graph_open = Some(!open),
                    )
                    .w_full()
                    .h(px(36.))
                    .text_color(rgb(p.accent)),
                );
                if open {
                    header = header.child(self.task_graph(active.round, cx));
                }
            }
        }
        // The graph and approvals are above the jobs. If their height changes
        // while a result is being read, keep the same point within that job.
        let scroll = v.task_scroll();
        let handle = scroll.clone();
        let (top, inset) = scroll.logical_scroll_top();
        let previous = scroll.offset();
        let reading = top > 0 && state.tasks.get(top - 1).is_some_and(|t| t.id == current);
        let mut tasks = column()
            .flex_1()
            .when(reading, |d| {
                d.on_children_prepainted(move |_, window, _| {
                    if let Some(job) = scroll.bounds_for_item(top)
                        && scroll.offset() == previous
                    {
                        let y = (scroll.bounds().top() + inset - job.top())
                            .clamp(-scroll.max_offset().height, px(0.));
                        if y != previous.y {
                            scroll.set_offset(point(previous.x, y));
                            window.refresh();
                        }
                    }
                })
            })
            .id("v-tasks-list")
            .overflow_y_scroll()
            .track_scroll(&handle)
            .child(header);
        let mut files = std::collections::BTreeSet::new();
        for task in &state.tasks {
            let id = task.id.clone();
            let selected = current == id;
            let successors = next
                .get(&(task.round, task.spec.id.as_str()))
                .map_or(&[][..], Vec::as_slice);
            let (mut summary, detail) = task_fields(task, &state.target, successors);
            if selected && let Some(lines) = timing.and_then(|m| m.tasks.get(&id)) {
                for line in lines {
                    summary.push('\n');
                    summary.push_str(&line.display(now));
                }
            }
            let wait = match task.wait.as_str() {
                _ if !state.connected => "",
                "depends" => t("vibe.depends"),
                "writer" => t("vibe.writer"),
                "review" => t("vibe.wait_review"),
                "slots" => t("vibe.slots"),
                "approval" => t("vibe.waiting"),
                "question" => t("vibe.question"),
                "permission" => t("vibe.permission"),
                _ => &task.wait,
            };
            let label = task_name(task);
            let (mark, status, color) = task_status(p, task);
            let mut spoken = vec![label.clone(), status.into(), summary.clone(), wait.into()];
            if selected {
                spoken.extend([
                    t("vibe.selected").into(),
                    detail.clone(),
                    task.error.clone(),
                    task.result.clone(),
                ]);
            }
            let mut block = column().flex_shrink_0().bg(rgb(p.bg)).child(
                self.vbutton(
                    format!("v-job-{id}").into(),
                    spoken.join("\n").into(),
                    cx,
                    move |s, _, cx| s.select_task(&id, cx),
                )
                .w_full()
                .h_auto()
                .min_h(px(36.))
                .flex_col()
                .items_start()
                .gap_1()
                .py_2()
                .px(px(GUTTER))
                .when(selected, |d| d.bg(rgb(p.selection)))
                .child(
                    row()
                        .w_full()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .truncate()
                                .text_color(rgb(color))
                                .child(format!("{mark} {status}"))
                                .max_w(relative(0.55)),
                        )
                        .children(self.logo(text(&task.profile["agent"]), 16.))
                        .child(title(label)),
                )
                .when(selected, |d| {
                    d.child(div().w_full().text_size(px(12.)).child(summary))
                })
                .when(selected && !wait.is_empty(), |d| {
                    d.child(div().text_color(rgb(p.caution)).child(wait.to_owned()))
                }),
            );
            if selected {
                let mut actions = row().px(px(GUTTER)).py_2().flex_wrap().child(self.vbtn(
                    format!("v-job-logs-{}", task.id),
                    t("vibe.logs"),
                    cx,
                    |s, w, cx| {
                        s.vibe.select_log_task(s.vibe.task().to_owned());
                        s.vibe.open_tool(2, w, cx);
                        s.vibe.log_mut(false).mode = 2;
                    },
                ));
                if task.status == "proposed"
                    && let Some(a) = state
                        .approvals
                        .iter()
                        .find(|a| matches!(a.kind.as_str(), "plan" | "limit"))
                {
                    let id = task.id.clone();
                    let ticket = a.clone();
                    actions = actions.child(self.vbtn(
                        format!("v-assign-{id}"),
                        t("vibe.choose"),
                        cx,
                        move |s, _, _| {
                            s.vibe.picker = format!("task:{id}");
                            s.vibe.assignment = Some(ticket.clone());
                            s.vibe.open_setup(Models);
                        },
                    ));
                }
                block = block.child(actions).child(
                    div()
                        .px(px(GUTTER))
                        .pb_2()
                        .text_size(px(13.))
                        .child(format!("{}\n{}", goal(task), detail)),
                );
                if !task.result.is_empty() {
                    block = block.child(section(p, t("vibe.result"))).child(
                        column().flex_shrink_0().p(px(GUTTER)).child(self.markdown(
                            &format!("v-result-{}", task.id),
                            &task.result,
                            &task.blocks,
                            &task.links,
                            cx,
                        )),
                    );
                }
                if !task.error.is_empty() {
                    block = block.child(div().text_color(rgb(p.danger)).child(task.error.clone()));
                }
            }
            files.extend(&task.files);
            tasks = tasks.child(block);
        }
        tasks = tasks.child(section(p, t("vibe.changes")));
        for w in &state.workspaces {
            let id = w.id.clone();
            tasks = tasks.child(
                row()
                    .px(px(GUTTER))
                    .py_1()
                    .child(badge(p, &w.status))
                    .child(self.vbtn(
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
                    )),
            );
        }
        for (i, file) in files.into_iter().enumerate() {
            let name: String = file.clone();
            tasks = tasks.child(self.vrow(
                format!("v-mod-{i}"),
                name.clone(),
                cx,
                move |s, _, cx| s.open_document(&name, cx),
            ));
        }
        column().flex_1().child(tasks).child(
            row()
                .h(px(TOOLBAR_HEIGHT))
                .px(px(GUTTER))
                .border_t_1()
                .border_color(rgb(p.line))
                .bg(rgb(p.panel))
                .child(
                    self.vbtn("v-diff", t("vibe.changes"), cx, |s, _, cx| {
                        s.navigate(Changes, cx)
                    })
                    .bg(rgb(p.selection))
                    .text_color(rgb(p.accent)),
                ),
        )
    }
}
