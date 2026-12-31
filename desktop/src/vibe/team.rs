//! How far agents work together, what that costs, and what they tell each other.
use super::activity::{section, stamp};
use super::*;
use dgl_core::agent::Agent;

/// Levels in the order of their number, each with its name and explanation.
pub(super) const LEVELS: [(&str, &str); 4] = [
    ("vibe.level_0", "vibe.level_0_hint"),
    ("vibe.level_1", "vibe.level_1_hint"),
    ("vibe.level_2", "vibe.level_2_hint"),
    ("vibe.level_3", "vibe.level_3_hint"),
];

/// What happens to a YOLO request beyond its task cap.
const CAPS: [(&str, &str, &str); 3] = [
    ("warn", "vibe.cap_warn", "vibe.cap_warn_hint"),
    ("block", "vibe.cap_block", "vibe.cap_block_hint"),
    ("off", "vibe.cap_off", "vibe.cap_off_hint"),
];
/// The usual limit asks from 16 tasks on, so a lower cap would never matter.
const CAP_TASKS: [u64; 6] = [16, 32, 48, 96, 192, 384];

pub(super) fn agent_label(name: &str) -> &str {
    Agent::named(name).map_or(name, |agent| agent.label())
}

impl Panel {
    pub(super) fn level(&self) -> u8 {
        self.initial_options()
            .and_then(|v| v["orchestrate"].as_u64())
            .map_or_else(|| self.state().level(), |n| n as u8)
    }
}

impl Desktop {
    /// Always beside the agent's name, so it needs no description of its own.
    pub(super) fn logo(&self, name: &str, size: f32) -> Option<Svg> {
        Agent::named(name).map(|agent| self.agent_icon(agent, size))
    }

    fn agent_name(&self, name: &str, size: f32) -> Div {
        row()
            .gap_1()
            .children(self.logo(name, size))
            .child(div().truncate().child(agent_label(name).to_owned()))
    }

    pub(super) fn team_chip(&self, wide: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let (level, roles) = (self.vibe.level().min(3), self.vibe.state().roles());
        let name = t(LEVELS[level as usize].0);
        // The last level needs no roles, but a main agent that has agents of its own.
        let active = if level == 3 {
            native_agents(self.vibe.composer_profile())
        } else {
            level.min(roles) > 0
        };
        let label = if level == 0 {
            format!("{} {name}", t("vibe.team"))
        } else if roles == 0 && level < 3 {
            format!("{} · {}", t("vibe.team"), t("vibe.no_roles"))
        } else if wide {
            format!("{} {level} · {name}", t("vibe.team"))
        } else {
            format!("{} {level}", t("vibe.team"))
        };
        self.vbtn("v-orch", label, cx, |s, _, _| s.vibe.open_setup(Team))
            .child(UiIcon::ChevronDown.render(p.muted))
            .native_tooltip(t("vibe.orchestrate"))
            .when(active, |d| d.bg(rgb(p.selection)).text_color(rgb(p.accent)))
    }

    /// The project's default in settings, or the open chat's own level above the composer.
    pub(super) fn team_choices(&self, project: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let v = &self.vibe;
        let state = if project { v.target_state() } else { v.state() };
        let settings = state.selected().map_or(&Value::Null, |p| &p.settings);
        let (level, main, op, prefix) = if project {
            (
                collaboration_level(settings),
                &settings["main"],
                "collaborate",
                "v-level",
            )
        } else {
            (
                v.level(),
                v.composer_profile(),
                "orchestrate",
                "v-chat-level",
            )
        };
        let mut out = column().flex_shrink_0().gap_1();
        for (n, (name, hint)) in LEVELS.into_iter().enumerate() {
            let selected = n == level as usize;
            if n == 3 && !selected && !native_agents(main) {
                continue;
            }
            let choose = self.cmd_action(json!({"op":op,"level":n}));
            let mut spoken = format!("{n}  {}  {}", t(name), t(hint));
            if selected {
                spoken = format!("{spoken}  {}", t("vibe.selected"));
            }
            out = out.child(
                self.vbutton(
                    format!("{prefix}-{n}").into(),
                    spoken.into(),
                    cx,
                    move |s, w, cx| {
                        if !selected {
                            choose(s, w, cx)
                        }
                    },
                )
                .w_full()
                .h_auto()
                .items_start()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .when(selected, |d| d.bg(rgb(p.selection)))
                .when(state.busy || !state.connected, |d| d.opacity(0.6))
                .child(if selected {
                    UiIcon::RadioSelected.render(p.accent)
                } else {
                    UiIcon::Radio.render(p.muted)
                })
                .child(
                    column()
                        .flex_1()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{n}  {}", t(name))),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.muted))
                                .child(t(hint)),
                        ),
                ),
            );
        }
        if level > 0 {
            out = out.child(self.team_note(level, state, main, cx));
        }
        out
    }

    /// The project's ceiling for tasks that one YOLO request adds by itself.
    pub(super) fn cap_choices(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let state = self.vibe.target_state();
        let (mode, tasks) = state.selected()?.yolo_cap()?;
        let dim = state.busy || !state.connected;
        let small = |key| {
            div()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(t(key))
        };
        let mut out = column()
            .flex_shrink_0()
            .gap_1()
            .child(section(p, t("vibe.cap")).px_0())
            .child(small("vibe.cap_note"));
        for (key, name, hint) in CAPS {
            let selected = key == mode;
            let choose = self.cmd_action(json!({"op":"yoloCap","mode":key,"tasks":tasks}));
            let mut spoken = format!("{}  {}", t(name), t(hint));
            if selected {
                spoken = format!("{spoken}  {}", t("vibe.selected"));
            }
            out = out.child(
                self.vbutton(
                    format!("v-cap-{key}").into(),
                    spoken.into(),
                    cx,
                    move |s, w, cx| {
                        if !selected {
                            choose(s, w, cx)
                        }
                    },
                )
                .w_full()
                .h_auto()
                .items_start()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .when(selected, |d| d.bg(rgb(p.selection)))
                .when(dim, |d| d.opacity(0.6))
                .child(if selected {
                    UiIcon::RadioSelected.render(p.accent)
                } else {
                    UiIcon::Radio.render(p.muted)
                })
                .child(
                    column()
                        .flex_1()
                        .gap_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(name)))
                        .child(small(hint)),
                ),
            );
        }
        if mode != "off" {
            let mut counts = CAP_TASKS.to_vec();
            if !counts.contains(&tasks) {
                counts.push(tasks);
                counts.sort_unstable();
            }
            let mut choices = row().flex_shrink_0().flex_wrap().gap_1();
            for n in counts {
                let chosen = n == tasks;
                let label = tr!("vibe.cap_tasks", n);
                let choose = self.cmd_action(json!({"op":"yoloCap","mode":mode,"tasks":n}));
                let spoken = if chosen {
                    format!("{label} · {}", t("vibe.selected"))
                } else {
                    label.clone()
                };
                choices = choices.child(
                    self.vbutton(
                        format!("v-cap-tasks-{n}").into(),
                        spoken.into(),
                        cx,
                        move |s, w, cx| {
                            if !chosen {
                                choose(s, w, cx)
                            }
                        },
                    )
                    .rounded_sm()
                    .border_color(rgb(if chosen { p.accent } else { p.line }))
                    .when(chosen, |d| {
                        d.bg(rgb(p.selection)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(dim, |d| d.opacity(0.6))
                    .child(label),
                );
            }
            out = out.child(choices);
        }
        Some(out)
    }

    /// Say what a level costs and whose limits it uses where it is chosen.
    fn team_note(
        &self,
        level: u8,
        state: &VibeHostOverview,
        main: &Value,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let roles = state.roles();
        let settings = state.selected().map_or(&Value::Null, |p| &p.settings);
        let native = level == 3;
        let mut lines = Vec::new();
        match roles {
            _ if native => (),
            0 => lines.push("vibe.team_empty"),
            1 if level > 1 => lines.push("vibe.team_single"),
            _ => (),
        }
        let missing = !lines.is_empty();
        if native && native_agents(main) {
            lines.extend(["vibe.team_native", "vibe.team_native_cost"]);
        } else if native {
            lines.push("vibe.team_native_missing");
        } else if roles > 0 {
            lines.push("vibe.team_cost");
            if level.min(roles) > 1 {
                lines.push("vibe.team_cost_talk");
            }
            lines.push(if self.yolo() || settings["autoPlan"] == true {
                "vibe.team_auto"
            } else {
                "vibe.team_ask"
            });
        }
        let mut text = column()
            .flex_1()
            .gap_1()
            .text_size(px(12.))
            .children(lines.into_iter().map(|key| div().child(t(key))));
        if roles > 0 && !native {
            let member = |role: &str, profile: &Value| {
                row()
                    .gap_1()
                    .max_w_full()
                    .children(self.logo(self::text(&profile["agent"]), 14.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(role.to_owned()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(p.muted))
                            .child(agent_label(self::text(&profile["agent"])).to_owned()),
                    )
            };
            text = text.child(
                row()
                    .debug_selector(|| "v-team-members".into())
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .pt_1()
                    .child(member(t("vibe.main"), main))
                    .children(
                        settings["roles"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(role, profile)| member(role, profile)),
                    ),
            );
        }
        if missing {
            text = text.child(
                row().pt_1().child(
                    self.vbtn("v-team-roles", t("vibe.models_roles"), cx, |s, _, _| {
                        s.vibe.open_setup(Settings);
                        s.vibe.category = Some(1);
                    })
                    .bg(rgb(p.selection)),
                ),
            );
        }
        group(p)
            .debug_selector(|| "v-team-note".into())
            .mt_1()
            .p_2()
            .border_l_2()
            .border_color(rgb(p.caution))
            .child(
                row()
                    .items_start()
                    .gap_2()
                    .child(UiIcon::Info.render(p.caution))
                    .child(text),
            )
    }

    /// One card for each instruction, report, topic and statement. Answers are indented below.
    fn exchange(&self, m: &VibeMessage, x: &VibeExchange, body: Div) -> Div {
        let p = self.palette;
        let tag = t(match m.role.as_str() {
            "delegate" => "vibe.delegated",
            "report" => "vibe.reported",
            "discuss" => "vibe.discussion",
            _ if x.turn > 1 => "vibe.reply",
            _ => "vibe.opinion",
        });
        let answer = matches!(m.role.as_str(), "report" | "statement");
        let mut who = row()
            .flex_1()
            .gap_2()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.agent_name(&m.agent, 18.))
            .when(!m.model.is_empty(), |d| {
                d.child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(rgb(p.muted))
                        .child(m.model.clone()),
                )
            });
        if !x.peer.is_empty() {
            who = who
                .child(UiIcon::ArrowRight.render(p.muted))
                .child(self.agent_name(&x.peer, 18.));
        }
        if !x.role.is_empty() {
            who = who.child(
                div()
                    .truncate()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(p.muted))
                    .child(x.role.clone()),
            );
        }
        let muted = |label: &str, value: String| {
            div()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(format!("{label}  {value}"))
        };
        group(p)
            .rounded_md()
            .gap_1()
            .p_2()
            .border_l_2()
            .border_color(rgb(if answer { p.line } else { p.accent }))
            .when(answer, |d| d.ml(px(20.)))
            .child(
                row()
                    .gap_2()
                    .child(who)
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(p.selection))
                            .text_size(px(12.))
                            .text_color(rgb(if answer { p.fg } else { p.accent }))
                            .child(tag),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(stamp(m.time)),
                    ),
            )
            .child(body)
            .when(!x.members.is_empty(), |d| {
                d.child(
                    row()
                        .flex_wrap()
                        .gap_x_3()
                        .gap_y_1()
                        .text_size(px(12.))
                        .children(x.members.iter().map(|member| {
                            row()
                                .gap_1()
                                .children(self.logo(&member.agent, 14.))
                                .child(member.role.clone())
                                .child(
                                    div()
                                        .text_color(rgb(p.muted))
                                        .child(agent_label(&member.agent).to_owned()),
                                )
                        })),
                )
            })
            .when(!x.depends.is_empty(), |d| {
                d.child(muted(t("vibe.parents"), x.depends.join(", ")))
            })
            .when(!x.done.is_empty(), |d| {
                d.child(muted(t("vibe.criteria"), x.done.clone()))
            })
    }

    pub(super) fn exchange_row(
        &self,
        key: &str,
        m: &VibeMessage,
        x: &VibeExchange,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let seq = m.seq;
        let long = !x.excerpt.is_empty();
        let body = if long && !expanded {
            div().text_size(px(14.)).child(x.excerpt.clone())
        } else {
            self.markdown(&format!("v-msg-{seq}"), &m.body, &m.blocks, &m.links, cx)
        };
        let mut actions = row().gap_1();
        if long {
            let target = key.to_owned();
            actions = actions.child(
                self.vbtn(
                    format!("v-exchange-{seq}"),
                    t(if expanded {
                        "common.collapse"
                    } else {
                        "common.expand"
                    }),
                    cx,
                    move |s, _, _| s.vibe.toggle_row(&target, seq),
                )
                .text_color(rgb(self.palette.accent)),
            );
        }
        // Tasks of earlier requests are no longer part of the snapshot.
        let task = (m.role != "discuss" && self.vibe.state().tasks.iter().any(|t| t.id == m.task))
            .then(|| m.task.clone());
        let any = long || task.is_some();
        if let Some(id) = task {
            actions = actions.child(self.vbtn(
                format!("v-exchange-task-{seq}"),
                t("vibe.open_task"),
                cx,
                move |s, _, cx| {
                    s.navigate(Tasks, cx);
                    s.select_task(&id, cx);
                },
            ));
        }
        self.exchange(m, x, body)
            .debug_selector(move || format!("v-exchange-card-{seq}"))
            .when(any, |d| d.child(actions))
    }
}
