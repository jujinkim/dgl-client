//! The model picker. A search and one tab per agent narrow the list of every agent's models.
use super::activity::section;
use super::team::agent_label;
use super::*;

impl Prompt {
    pub(super) fn role_error(&self, state: &VibeHostOverview, cx: &App) -> Option<&'static str> {
        let value = self.input.read(cx).content.trim();
        match text(&self.command["op"]) {
            "rolePrompt" => (!valid_role_prompt(value)).then(|| t("vibe.role_prompt_hint")),
            "addRole" | "renameRole" => {
                let roles = state.selected()?.settings["roles"].as_object()?;
                if self.command["op"] == "addRole" && roles.len() >= 32 {
                    Some(t("vibe.role_limit"))
                } else if !value.is_empty() && !valid_role_name(value) {
                    Some(t("vibe.role_invalid"))
                } else if self.command["role"] != value && roles.contains_key(value) {
                    Some(t("vibe.role_duplicate"))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// Every word has to appear in the name of the agent or the model.
fn matching<'a>(agent: &'a VibeAgent, query: &str) -> Vec<(&'a String, &'a Vec<String>)> {
    agent
        .models
        .iter()
        .filter(|(model, _)| {
            let name =
                format!("{} {} {model}", agent.agent, agent_label(&agent.agent)).to_lowercase();
            query.split_whitespace().all(|word| name.contains(word))
        })
        .collect()
}

impl Desktop {
    pub(super) fn role_row(&self, name: &str, role: &Value, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let picker = format!("role:{name}");
        let guidance = text(&role["prompt"]);
        let label = format!("{name}  ·  {}", profile(role));
        group(p)
            .p_2()
            .gap_1()
            .child(
                row().children(self.logo(text(&role["agent"]), 16.)).child(
                    title(label.clone())
                        .id(SharedString::from(format!("v-role-{name}")))
                        .native_tooltip(label),
                ),
            )
            .when(!guidance.is_empty(), |d| {
                d.child(
                    div()
                        .truncate()
                        .text_color(rgb(p.muted))
                        .child(guidance.to_owned()),
                )
            })
            .child(
                row()
                    .flex_wrap()
                    .child(self.ask(
                        format!("v-role-rename-{name}"),
                        t("vibe.rename"),
                        t("vibe.role"),
                        json!({"op":"renameRole","role":name}),
                        cx,
                    ))
                    .child(self.vbtn(
                        format!("v-picker-{picker}"),
                        t("vibe.change_model"),
                        cx,
                        move |s, _, _| {
                            s.vibe.picker = picker.clone();
                            s.vibe.open_setup(Models)
                        },
                    ))
                    .child(self.ask(
                        format!("v-role-prompt-{name}"),
                        t("vibe.role_prompt"),
                        t("vibe.role_prompt_hint"),
                        json!({"op":"rolePrompt","role":name}),
                        cx,
                    ))
                    .child(
                        self.ask(
                            format!("v-drop-{name}"),
                            t("vibe.delete"),
                            "",
                            json!({"op":"removeRole","role":name,"context":name}),
                            cx,
                        )
                        .text_color(rgb(p.danger)),
                    ),
            )
    }

    pub(super) fn model_picker(&self, s: &VibeHostOverview, cx: &mut Context<Self>) -> Div {
        let v = &self.vibe;
        let p = self.palette;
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
        let mut out = v.list("v-models").px(px(24.)).py(px(GUTTER)).gap_2();
        let agents: Vec<_> = s.agents.iter().filter(|a| a.selectable()).collect();
        if agents.is_empty() {
            return column().flex_1().child(
                out.child(t(if s.checking_agents.is_empty() {
                    "vibe.empty_models"
                } else {
                    "vibe.discovering"
                }))
                .child(self.agent_connections(agents::Source::Project(s), cx)),
            );
        }
        let query = v
            .model_query
            .as_ref()
            .map(|q| q.read(cx).content.to_lowercase())
            .unwrap_or_default();
        let found: Vec<_> = agents.iter().map(|a| (*a, matching(a, &query))).collect();
        // A check can take the chosen agent off the list while the picker is open.
        let chosen = Some(v.model_agent.as_str())
            .filter(|name| agents.iter().any(|a| a.agent == *name))
            .unwrap_or_default();
        let mut bar = row()
            .flex_wrap()
            .px(px(24.))
            .py_2()
            .bg(rgb(p.panel))
            .border_b_1()
            .border_color(rgb(p.line));
        if let Some(input) = &v.model_query {
            input.update(cx, |i, _| i.palette = p);
            if v.setup_modal.building {
                v.setup_modal.input(input.focus_handle(cx));
            }
            bar = bar.child(
                div()
                    .debug_selector(|| "v-model-search".into())
                    .flex_1()
                    .min_w(px(160.))
                    .child(input.clone()),
            );
        }
        let total = found.iter().map(|(_, models)| models.len()).sum();
        for (name, label, count) in std::iter::once(("", t("vibe.all"), total)).chain(
            found
                .iter()
                .map(|(a, models)| (a.agent.as_str(), agent_label(&a.agent), models.len())),
        ) {
            let agent = name.to_owned();
            bar = bar.child(
                self.vbtn(
                    format!("v-models-{name}"),
                    format!("{label} {count}"),
                    cx,
                    move |s, _, _| {
                        s.vibe.model_agent = agent.clone();
                        s.vibe.navigation.reset_scroll("v-models");
                    },
                )
                .when(name == chosen, |d| {
                    d.bg(rgb(p.selection))
                        .text_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                }),
            );
        }
        if !s.checking_agents.is_empty() {
            out = out.child(t("agent.inspecting"));
        }
        let mut empty = true;
        for (a, models) in &found {
            if models.is_empty() || !chosen.is_empty() && a.agent != chosen {
                continue;
            }
            empty = false;
            out = out.child(
                section(p, &format!("{}  {}", agent_label(&a.agent), models.len()))
                    .px_0()
                    .gap_2()
                    .children(self.logo(&a.agent, 16.)),
            );
            for (name, levels) in models {
                out = out.child(self.model_row(a, name, levels, assignment, cx));
            }
        }
        if empty {
            out = out.child(
                div()
                    .debug_selector(|| "v-models-none".into())
                    .text_color(rgb(p.muted))
                    .child(t("vibe.model_none")),
            );
        }
        out = out.child(row().child(self.vbtn(
            "v-back-setup",
            t("vibe.agent_connections"),
            cx,
            |s, _, _| {
                s.vibe.category = Some(0);
                s.vibe.navigation.reset_scroll("v-settings");
                s.vibe.open_setup(Settings);
            },
        )));
        column().flex_1().child(bar).child(out)
    }

    fn model_row(
        &self,
        agent: &VibeAgent,
        name: &str,
        levels: &[String],
        assignment: Option<&VibeApproval>,
        cx: &mut Context<Self>,
    ) -> Div {
        let v = &self.vibe;
        let agent = &agent.agent;
        let mut choices = row().max_w_full().flex_wrap();
        for effort in std::iter::once("").chain(levels.iter().map(String::as_str)) {
            let mut q = json!({"op":"model","picker":v.picker,"profile":{"agent":agent,"model":name,"effort":effort}});
            if let Some(role) = v.picker.strip_prefix("add:") {
                q["picker"] = "add".into();
                q["text"] = role.into();
            }
            if let Some(ticket) = assignment {
                q["approval"] = ticket.id.clone().into();
                q["revision"] = ticket.revision.into();
            }
            let id = format!("v-model-{agent}-{name}-{effort}");
            let label = if levels.is_empty() {
                t("vibe.use_model")
            } else if effort.is_empty() {
                t("vibe.default")
            } else {
                effort
            };
            choices = choices.child(self.cmd(id, label.to_string(), q, cx).min_w(px(60.)));
        }
        row()
            .flex_wrap()
            .bg(rgb(self.palette.panel))
            .rounded_sm()
            .px_3()
            .py(px(6.))
            .child(
                title(name.to_owned())
                    .id(SharedString::from(format!("v-name-{agent}-{name}")))
                    .debug_selector(|| format!("v-name-{agent}-{name}"))
                    .min_w(px(184.))
                    .native_tooltip(format!("{agent}  ·  {name}")),
            )
            .child(choices)
    }
}
