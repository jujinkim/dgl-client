use super::activity::{goal, section};
use super::*;

const WIDTH: f32 = 136.;
const HEIGHT: f32 = 48.;
const GAP: f32 = 44.;
const DX: f32 = WIDTH + GAP;
const DY: f32 = HEIGHT + 12.;
const LANE_STEP: f32 = 8.;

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

struct Lane {
    y: f32,
    port: f32,
    bend: f32,
}

// Destinations arrive left to right. Reuse a lane after its last arrow ends.
// Cap the margins so even a dense plan leaves room for the cards.
#[derive(Default)]
struct Lanes {
    above: [f32; 6],
    below: [f32; 6],
    top: f32,
    bottom: f32,
}

impl Lanes {
    fn route(&mut self, from: &Node, to: &Node, grid_height: f32) -> Option<Lane> {
        if to.x - from.x <= DX {
            return None;
        }
        let up = self.above.iter().position(|&end| end <= from.x);
        let down = self.below.iter().position(|&end| end <= from.x);
        let middle = (from.y + to.y + HEIGHT) / 2.;
        let over = match (up, down) {
            (Some(a), Some(b)) => {
                middle + a as f32 * LANE_STEP <= grid_height - middle + b as f32 * LANE_STEP
            }
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => middle <= grid_height / 2.,
        };
        let (ends, margin, next) = if over {
            (&mut self.above, &mut self.top, up)
        } else {
            (&mut self.below, &mut self.bottom, down)
        };
        let index = next.unwrap_or(ends.len() - 1);
        ends[index] = to.x;
        let distance = 12. + index as f32 * LANE_STEP;
        *margin = margin.max(distance + 6.);

        // Keep the center for adjacent arrows. Let the outer curves turn
        // closer to the card so parallel approaches stay apart.
        let offset = if index == 0 { 10. } else { 19. };
        Some(Lane {
            y: if over {
                -distance
            } else {
                grid_height + distance
            },
            port: if over { -offset } else { offset },
            bend: (26. - 6. * index as f32).max(12.),
        })
    }
}

struct Edge {
    active: bool,
    start: Point<f32>,
    end: Point<f32>,
    lane: Option<Lane>,
}

impl Edge {
    fn shaft(&self, origin: Point<Pixels>, width: f32) -> PathBuilder {
        let at = |x, y| origin + point(px(x), px(y));
        let (x, y) = (self.start.x, self.start.y);
        let (end, to) = (self.end.x, self.end.y);
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(at(x, y));
        if let Some(lane) = &self.lane {
            // Bend only in the gaps between cards.
            let (via, bend) = (lane.y, lane.bend);
            path.cubic_bezier_to(at(x + GAP, via), at(x + bend, y), at(x + bend, via));
            path.line_to(at(end - GAP, via));
            path.cubic_bezier_to(at(end - 6., to), at(end - bend, via), at(end - bend, to));
        } else {
            path.cubic_bezier_to(at(end - 6., to), at(x + 22., y), at(end - 22., to));
        }
        path
    }
}

struct TaskGraph<'a> {
    nodes: Vec<Node<'a>>,
    edges: Vec<Edge>,
    top: f32,
    width: f32,
    height: f32,
    viewport: f32,
}

fn layout<'a>(tasks: &'a [VibeTask], round: u32, current: &str) -> TaskGraph<'a> {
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
                y: (offset + j as f32) * DY,
            });
        }
    }
    let width = nodes.last().map_or(0., |node| node.x + WIDTH + 8.);
    let grid_height = HEIGHT + rows.saturating_sub(1) as f32 * DY;
    let by_name: HashMap<_, _> = nodes.iter().map(|n| (n.task.spec.id.as_str(), n)).collect();
    let mut lanes = Lanes::default();
    let mut edges = Vec::new();
    for node in &nodes {
        let mut parents: Vec<_> = node
            .task
            .spec
            .depends
            .iter()
            .filter_map(|name| by_name.get(name.as_str()).copied())
            .collect();
        // Route the innermost span first when several arrows end together.
        parents.sort_by_key(|from| std::cmp::Reverse(from.task.stage));
        for from in parents {
            let lane = lanes.route(from, node, grid_height);
            let center = HEIGHT / 2. + lane.as_ref().map_or(0., |l| l.port);
            edges.push(Edge {
                active: current == node.task.id || current == from.task.id,
                start: point(from.x + WIDTH, from.y + center),
                end: point(node.x, node.y + center),
                lane,
            });
        }
    }
    edges.sort_by_key(|edge| (edge.active, edge.lane.is_some()));
    let top = lanes.top.max(16.);
    let padding = top + lanes.bottom.max(8.);
    // Keep three rows and their outermost curves visible before scrolling.
    TaskGraph {
        nodes,
        edges,
        top,
        width,
        height: padding + grid_height,
        viewport: (padding + HEIGHT + 2. * DY).max(218.),
    }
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
        let current = self.vibe.task();
        let graph = layout(&self.vibe.state().tasks, round, current);
        let lines = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let origin = bounds.origin + point(px(0.), px(graph.top));
                let at = |x, y| origin + point(px(x), px(y));
                for edge in graph.edges {
                    // A small break in the line underneath distinguishes a crossing from a join.
                    if edge.lane.is_some()
                        && let Ok(path) = edge.shaft(origin, 5.).build()
                    {
                        window.paint_path(path, rgb(p.bg));
                    }
                    let mut path = edge.shaft(origin, if edge.active { 2. } else { 1.25 });
                    let (end, to) = (edge.end.x, edge.end.y);
                    path.line_to(at(end - 2., to));
                    path.move_to(at(end - 7., to - 4.));
                    path.line_to(at(end - 2., to));
                    path.line_to(at(end - 7., to + 4.));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(if edge.active { p.accent } else { p.muted }));
                    }
                }
            },
        );
        let mut body = div()
            .relative()
            .flex_shrink_0()
            .w(px(graph.width))
            .h(px(graph.height))
            .child(lines.absolute().size_full());
        for node in graph.nodes {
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
                .top(px(graph.top + node.y))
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
            .h(px(graph.height.min(graph.viewport)))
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
                    && !v.archived()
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

#[::core::prelude::v1::test]
fn task_graph_separates_long_arrows_and_reuses_clear_lanes() {
    fn job(id: &str, stage: u32, parents: &[&str]) -> VibeTask {
        VibeTask {
            id: id.into(),
            kind: "work".into(),
            round: 1,
            stage,
            spec: VibePlan {
                id: id.into(),
                depends: parents.iter().map(|name| name.to_string()).collect(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
    let tasks = [
        job("a", 0, &[]),
        job("b", 0, &[]),
        job("c", 0, &[]),
        job("d", 1, &["b"]),
        job("e", 2, &["a", "b", "c", "d"]),
        job("f", 3, &["a", "c", "e"]),
        job("g", 4, &["e", "f"]),
    ];
    let graph = layout(&tasks, 1, "e");
    assert_eq!(graph.edges.len(), 10);
    assert!(graph.edges.is_sorted_by_key(|e| e.active));
    assert!(graph.height <= graph.viewport);
    let mut occupied = Vec::new();
    let mut reused = None;
    let mut incoming = Vec::new();
    for edge in &graph.edges {
        assert!(edge.shaft(point(px(0.), px(graph.top)), 2.).build().is_ok());
        if edge.end.x == graph.nodes[4].x {
            assert!(edge.active);
            assert!(!incoming.contains(&edge.end.y));
            incoming.push(edge.end.y);
        }
        if let Some(lane) = &edge.lane {
            assert!(lane.y < 0. || lane.y > 2. * DY + HEIGHT);
            assert!((0.0..graph.height).contains(&(graph.top + lane.y)));
            if edge.end.x == graph.nodes[6].x {
                reused = Some(lane.y);
            } else {
                // The five shortcuts to e and f all overlap.
                assert!(!occupied.contains(&lane.y));
                occupied.push(lane.y);
            }
        } else {
            assert_eq!(edge.end.x - edge.start.x, GAP);
        }
    }
    assert_eq!(incoming.len(), 4);
    assert_eq!(occupied.len(), 5);
    // e -> g can reuse the lane of a -> e.
    assert!(graph.edges.iter().any(|edge| {
        edge.end.x == graph.nodes[4].x && edge.lane.as_ref().is_some_and(|l| Some(l.y) == reused)
    }));
}
