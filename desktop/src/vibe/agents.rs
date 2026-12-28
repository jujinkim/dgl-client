//! One connection list and one change review. Host checks can cover several
//! CLIs. A project check and its receipt are always scoped to one agent.
use super::*;
use crate::agent_status_ui::{HookChoices, collection_state};
use dgl_core::agent::Agent;

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Host(&'a Value, u64),
    Project(&'a VibeHostOverview),
}

fn note(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .min_w_0()
        .flex_shrink_0()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(rgb(color))
        .child(label.into())
}

pub(super) fn primary(button: Stateful<Div>, p: theme::Palette) -> Stateful<Div> {
    button
        .bg(rgb(p.accent_fill))
        .text_color(rgb(p.on_accent))
        .font_weight(FontWeight::SEMIBOLD)
}

// Keep the other cards in place during a check. Inactive actions don't
// register with keyboard navigation or the accessibility action list.
pub(super) fn inactive(label: &'static str, p: theme::Palette) -> Div {
    row()
        .h(px(CONTROL_HEIGHT))
        .px(px(9.))
        .rounded_sm()
        .border_1()
        .border_color(rgb(p.control_border))
        .text_size(px(13.))
        .text_color(rgb(p.muted))
        .child(label)
}

impl HookChoices {
    fn review(preview: &Value, token: &str, generation: u64, agent: Agent, install: bool) -> Self {
        let mut review = Self::new(token, preview);
        review.generation = generation;
        review.install = install;
        // The clicked card is the only initial target. Never preselect
        // another CLI just because it already has a hook or a plugin.
        review.changes.push(agent);
        review.configs.retain(|c| {
            c["agent"] == agent.key() || c[if install { "supported" } else { "removable" }] == true
        });
        review.configs.sort_by_key(|c| c["agent"] != agent.key());
        review
    }

    pub(super) fn detail_choice(&self) -> Option<bool> {
        let c = self.configs.first()?;
        let agent = *self.changes.first()?;
        (self.install && c["agent"] == agent.key() && c["status_collection"]["supported"] == true)
            .then(|| self.detailed.contains(&agent))
    }

    fn action(&self) -> Action {
        Action::AgentSetup {
            operation: if self.install { "install" } else { "remove" }.into(),
            token: Some(self.token.clone()),
            status: false,
            status_agents: self
                .detailed
                .iter()
                .copied()
                .filter(|a| self.install && self.changes.contains(a))
                .collect(),
            change_agents: self.changes.clone(),
        }
    }
}

impl Desktop {
    pub(crate) fn inspect_agent_hooks(&mut self, connection: &Arc<Connection>) {
        let hud = &mut self.agents.hud;
        hud.choices = None;
        hud.expanded_agent = None;
        hud.environment = false;
        hud.applying = false;
        self.submit(
            connection,
            Action::AgentSetup {
                operation: "inspect".into(),
                token: None,
                status: false,
                status_agents: vec![],
                change_agents: vec![],
            },
        );
    }

    pub(crate) fn agent_hook_settings(
        &self,
        connection: Arc<Connection>,
        alias: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let state = connection.state();
        let p = self.palette;
        let hud = &self.agents.hud;
        let mut body = column().flex_shrink_0().id("agent-hook-settings").gap_2();
        let mut header = row().child(title(tr!("agent.hooks_named", alias)));
        if let Some(review) = &hud.choices {
            return body
                .child(header)
                .child(self.hook_review(review, false, cx));
        }
        let loading = state.agent_setup.is_none();
        header = header.child(
            self.button("agent-inspect", t("common.refresh"), cx, move |s, _, _| {
                if connection.state().agent_setup.is_some() {
                    s.inspect_agent_hooks(&connection);
                }
            })
            .when(loading, |d| d.opacity(0.45).cursor_default()),
        );
        body = body
            .child(header)
            .child(note(t("agent.install_description"), p.muted));
        let Some(preview) = &state.agent_setup else {
            return body.child(note(
                t(if hud.applying {
                    "agent.saving"
                } else {
                    "agent.inspecting"
                }),
                p.accent,
            ));
        };
        if let Some(error) = preview["error"].as_str() {
            return body.child(note(error.to_owned(), p.danger));
        }
        if !preview["token"].is_string() || !preview["configs"].is_array() {
            return body.child(note(t("agent.error.integration_check_failed"), p.danger));
        }
        body = body
            .child(self.agent_connections(Source::Host(preview, state.generation.connection), cx));
        body = body.child(
            self.button_base("agent-environment", cx, |s, _, _| {
                s.agents.hud.environment = !s.agents.hud.environment;
            })
            .flex()
            .items_center()
            .gap_1()
            .text_sm()
            .child(
                if hud.environment {
                    UiIcon::ChevronDown
                } else {
                    UiIcon::ChevronRight
                }
                .render(p.muted),
            )
            .child(t("agent.environment")),
        );
        if hud.environment {
            body = body
                .child(note(
                    format!(
                        "Python {} · {}",
                        text(&preview["python"]),
                        text(&preview["tmux"])
                    ),
                    p.muted,
                ))
                .child(note(
                    tr!(
                        "agent.helper_observation_storage",
                        text(&preview["helper"]),
                        text(&preview["database"])
                    ),
                    p.muted,
                ));
        }
        body
    }

    pub(crate) fn confirm_agent_hooks(
        &self,
        connection: Arc<Connection>,
        choices: &HookChoices,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let review = choices.clone();
        let (id, label) = if review.install {
            ("agent-install", t("agent.save_hooks"))
        } else {
            ("agent-remove", t("agent.remove_hooks"))
        };
        let button = self.button(id, label, cx, move |s, _, _| {
            let state = connection.state();
            if !matches!(&s.dialog, Some(Dialog::AgentHooks(c, _)) if Arc::ptr_eq(&connection, c))
                || state.generation.connection != review.generation
                || state
                    .agent_setup
                    .as_ref()
                    .is_none_or(|v| v["token"] != review.token)
            {
                s.agents.hud.choices = None;
                s.snackbar.show_snackbar(t("agent.check_again"));
                return;
            }
            s.agents.hud.choices = None;
            s.agents.hud.applying = true;
            s.submit(&connection, review.action());
        });
        if choices.install {
            primary(button, self.palette)
        } else {
            button.text_color(rgb(self.palette.danger))
        }
    }

    // Each surface keeps its own focus ring and escape/back behaviour.
    fn link_button(
        &self,
        project: bool,
        id: String,
        label: String,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
    ) -> Stateful<Div> {
        if project {
            self.vbtn(id, label, cx, action)
        } else {
            self.button(id, label, cx, action).text_size(px(13.))
        }
    }

    pub(super) fn agent_connections(&self, source: Source<'_>, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut list = column().flex_shrink_0().gap_1();
        for agent in Agent::ALL {
            let key = agent.key();
            let (config, info, token, expanded, waiting, locked) = match source {
                Source::Host(preview, _) => {
                    let Some(c) = preview["configs"]
                        .as_array()
                        .and_then(|configs| configs.iter().find(|c| c["agent"] == key))
                    else {
                        continue;
                    };
                    (
                        c,
                        None,
                        preview["token"].as_str(),
                        self.agents.hud.expanded_agent,
                        false,
                        false,
                    )
                }
                Source::Project(s) => {
                    let a = s.agents.iter().find(|a| a.agent == key);
                    let checking = s.checking_agents.iter().any(|name| name == key);
                    (
                        a.map_or(&Value::Null, |a| &a.config),
                        a,
                        a.and_then(|a| a.token.as_deref()),
                        self.vibe.expanded_agent,
                        checking || s.busy && s.busy_agent == key,
                        checking || s.busy || !s.connected,
                    )
                }
            };
            let project = matches!(source, Source::Project(_));
            let installed = config["installed"] == true || info.is_some_and(|a| a.installed);
            let ready = info.is_some_and(VibeAgent::selectable);
            let blocked = info.is_some_and(|a| !a.error.as_deref().unwrap_or_default().is_empty());
            let open = expanded == Some(agent);
            let check = config.is_object();
            let version = info.map_or(text(&config["version"]), |a| &a.version);
            let status = if waiting {
                t("agent.inspecting").to_owned()
            } else if let Some(a) = info.filter(|a| a.selectable()) {
                tr!("vibe.available", a.models.len())
            } else if blocked {
                t("vibe.attention").to_owned()
            } else if check {
                text(&config["hook_status"]).to_owned()
            } else if installed {
                t("agent.hooks_installed").to_owned()
            } else {
                t("agent.unchecked").to_owned()
            };
            let color = if blocked && !waiting {
                p.caution
            } else if waiting || installed || ready {
                p.accent
            } else {
                p.muted
            };
            let identity = row()
                .flex_1()
                .min_w(px(186.))
                .gap_2()
                .child(self.agent_icon(agent, 17.))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(agent.label()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(color))
                        .child(status),
                );
            let mut tools = row().max_w_full().flex_wrap();
            let can_setup = token.is_some() && config["supported"] == true;
            let needs_setup = can_setup && info.map_or(!installed, |a| a.can_install);
            if locked {
                tools = tools.child(inactive(t("vibe.check"), p));
            } else if project {
                let button = self
                    .cmd(
                        format!("v-probe-{key}"),
                        t("vibe.check"),
                        json!({"op":"probe","agent":key}),
                        cx,
                    )
                    .native_tooltip(t("vibe.probe_hint"));
                tools = tools.child(if info.is_none() || !ready && !needs_setup {
                    primary(button, p)
                } else {
                    button
                });
            }
            if needs_setup {
                let label = if installed {
                    t("vibe.repair")
                } else {
                    t("vibe.hook")
                };
                tools = if locked {
                    tools.child(inactive(label, p))
                } else {
                    tools.child(primary(
                        self.review_button(source, agent, true, label, cx),
                        p,
                    ))
                };
            }
            if check
                || ready
                || needs_setup
                || info.is_some_and(|a| {
                    !a.path.is_empty() || a.installer.as_ref().is_some_and(|i| !i.is_empty())
                })
            {
                let label = if open {
                    t("common.collapse")
                } else if installed || config["removable"] == true {
                    t("agent.manage")
                } else {
                    t("agent.details")
                };
                tools = tools.child(self.link_button(
                    project,
                    format!("agent-more-{key}"),
                    label.into(),
                    cx,
                    move |s, _, _| {
                        let value = if open { None } else { Some(agent) };
                        if project {
                            s.vibe.expanded_agent = value;
                        } else {
                            s.agents.hud.expanded_agent = value;
                        }
                    },
                ));
            }
            let header = row().flex_wrap().child(identity).child(tools);
            let mut card = column()
                .flex_shrink_0()
                .py_1()
                .gap_1()
                .when(project, |card| {
                    card.py_3().border_b_1().border_color(rgb(p.line))
                })
                .child(header);
            if !waiting && (open || !project || blocked) {
                let hint = if let Some(a) = info {
                    cli_status(a)
                } else if config["error"].as_str().is_some_and(|e| !e.is_empty()) {
                    text(&config["error"])
                } else if check && !can_setup {
                    text(&config["support_notice"])
                } else if installed && agent == Agent::Codex {
                    t("agent.codex_trust_hooks")
                } else if installed {
                    t("agent.installed_check_activation")
                } else {
                    ""
                };
                if !hint.is_empty() {
                    card = card.child(
                        note(
                            hint.to_owned(),
                            if ready {
                                p.accent
                            } else if info
                                .is_some_and(|a| !a.error.as_deref().unwrap_or_default().is_empty())
                                || !can_setup
                            {
                                p.caution
                            } else {
                                p.muted
                            },
                        )
                        .debug_selector(move || format!("agent-hint-{key}")),
                    );
                }
            }
            if open {
                let path = info.map_or(text(&config["path"]), |a| &a.path);
                let mut details = column()
                    .gap_1()
                    .pt_1()
                    .border_t_1()
                    .border_color(rgb(p.line));
                if !version.is_empty() && version != t("agent.unknown") {
                    details = details.child(note(version.to_owned(), p.muted));
                }
                if !path.is_empty() {
                    details = details.child(
                        note(path.to_owned(), p.fg)
                            .id(SharedString::from(format!("agent-path-{key}")))
                            .truncate()
                            .native_tooltip(path.to_owned()),
                    );
                }
                if let Some(collection) = collection_state(config) {
                    details = details.child(note(collection, p.muted));
                }
                if !text(&config["capability_labels"]).is_empty() {
                    details = details.child(note(
                        tr!(
                            "agent.available_event_types",
                            text(&config["capability_labels"])
                        ),
                        p.muted,
                    ));
                }
                if config["experimental"] == true {
                    details = details.child(note(t("agent.experimental_unverified"), p.caution));
                }
                if !text(&config["limitations"]).is_empty() {
                    details = details.child(note(text(&config["limitations"]).to_owned(), p.muted));
                }
                let mut actions = row().flex_wrap();
                if !locked && can_setup && installed && !needs_setup {
                    actions = actions.child(self.review_button(
                        source,
                        agent,
                        true,
                        t("agent.edit_hooks"),
                        cx,
                    ));
                }
                if !locked
                    && info.is_some_and(|a| a.installer.as_ref().is_some_and(|s| !s.is_empty()))
                {
                    actions = actions.child(self.ask(format!("v-update-{key}"), t("vibe.update"), "",
                        json!({"op":"update","agent":key,"context":tr!("vibe.update_confirm",agent.label())}), cx));
                }
                if !locked && token.is_some() && (installed || config["removable"] == true) {
                    actions = actions.child(
                        self.review_button(source, agent, false, t("agent.remove_hooks"), cx)
                            .text_color(rgb(p.danger)),
                    );
                }
                card = card.child(details.child(actions));
            }
            list = list.child(card);
        }
        list
    }

    fn review_button(
        &self,
        source: Source<'_>,
        agent: Agent,
        install: bool,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = agent.key();
        match source {
            Source::Host(preview, generation) => {
                let review = HookChoices::review(
                    preview,
                    text(&preview["token"]),
                    generation,
                    agent,
                    install,
                );
                self.link_button(
                    false,
                    format!("agent-hook-{key}-{install}"),
                    label.into(),
                    cx,
                    move |s, _, _| {
                        s.agents.hud.choices = Some(review.clone());
                    },
                )
            }
            Source::Project(state) => {
                let info = state.agents.iter().find(|a| a.agent == key).unwrap();
                let config = if info.config.is_object() {
                    info.config.clone()
                } else {
                    // Old cached profiles have a path and token but no detailed preview.
                    json!({"agent":key,"path":info.path,"installed":info.installed})
                };
                let review = HookChoices::review(
                    &json!({"configs":[config]}),
                    info.token.as_deref().unwrap(),
                    0,
                    agent,
                    install,
                );
                let version = state.version;
                let host = self.vibe.target_host().to_owned();
                self.vbtn(format!("v-hook-{key}-{install}"), label, cx, move |s, _, cx| {
                    let current = s.vibe.target_state();
                    if s.vibe.target_host() != host || current.version != version || current.busy {
                        s.snackbar.show_snackbar(t("vibe.stale"));
                        return;
                    }
                    let context = format!("{} · {}\n{}", agent.label(), s.host_label(&host), text(&review.configs[0]["path"]));
                    let confirm = t(if install { "agent.save_hooks" } else { "agent.remove_hooks" });
                    s.form(confirm, "", json!({"op":"hook","agent":key,"token":review.token,"install":install,"context":context}), cx);
                    s.vibe.navigation.reset_scroll("v-hook-review");
                    s.vibe.prompt.as_mut().unwrap().hooks = Some(review.clone());
                })
            }
        }
    }

    pub(super) fn hook_review(
        &self,
        review: &HookChoices,
        project: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let mut body = column().flex_shrink_0().gap_2().child(note(
            t(if review.install {
                "agent.install_scope"
            } else {
                "agent.remove_scope"
            }),
            p.fg,
        ));
        for (index, c) in review.configs.iter().enumerate() {
            let Some(agent) = Agent::from_command(text(&c["agent"])) else {
                continue;
            };
            let selected = review.changes.contains(&agent);
            if index == 1 {
                body = body.child(note(t("agent.also_apply"), p.muted));
            }
            let mut target = group(p).gap_1();
            if index == 0 {
                target = target.child(
                    row()
                        .child(self.agent_icon(agent, 16.))
                        .child(title(agent.label())),
                );
            } else {
                target = target.child(self.hook_checkbox(
                    review,
                    false,
                    agent,
                    false,
                    agent.label(),
                    cx,
                ));
            }
            if selected {
                target = target
                    .child(note(t("agent.config_file"), p.muted))
                    .child(note(text(&c["path"]).to_owned(), p.fg));
                if c["experimental"] == true {
                    target = target.child(note(t("agent.experimental_unverified"), p.caution));
                }
                if review.install {
                    let sc = &c["status_collection"];
                    if sc["supported"] == true {
                        let label = match agent {
                            Agent::Claude => t("agent_status.collect_plugin"),
                            Agent::Agy => t("agent_status.collect_line"),
                            Agent::Codex | Agent::Grok => t("agent_status.collect_limit"),
                        };
                        target = target
                            .child(self.hook_checkbox(review, project, agent, true, label, cx))
                            .child(note(text(&c["detail_notice"]).to_owned(), p.muted));
                        if sc["installed"] == true && !review.detailed.contains(&agent) {
                            target = target
                                .child(note(t("agent_status.collect_description"), p.caution));
                        }
                        if sc["replaced"] == true {
                            target =
                                target.child(note(t("agent_status.collect.replaced"), p.caution));
                        }
                    } else if c["supported"] == true {
                        target =
                            target.child(note(t("agent_status.collect_unavailable"), p.caution));
                    }
                    if agent == Agent::Codex {
                        target = target.child(note(t("agent.codex_trust_hooks"), p.caution));
                    }
                    if let Some(events) = c["events"].as_array().filter(|list| !list.is_empty()) {
                        let open = review.events == Some(agent);
                        let label = tr!("agent.added_hooks", events.len());
                        target = target.child(row().child(self.link_button(
                            project,
                            format!("agent-events-{}", agent.key()),
                            format!("{} {label}", if open { "▾" } else { "▸" }),
                            cx,
                            move |s, _, _| {
                                let current = if project {
                                    s.vibe.prompt.as_mut().and_then(|f| f.hooks.as_mut())
                                } else {
                                    s.agents.hud.choices.as_mut()
                                };
                                if let Some(current) = current {
                                    current.events = (!open).then_some(agent);
                                }
                            },
                        )));
                        if open {
                            let names = events.iter().filter_map(Value::as_str).collect::<Vec<_>>();
                            target = target.child(note(names.join(", "), p.muted));
                        }
                    }
                } else if c["status_collection"]["installed"] == true {
                    target = target.child(note(text(&c["detail_notice"]).to_owned(), p.muted));
                }
            }
            body = body.child(target);
        }
        body
    }

    fn hook_checkbox(
        &self,
        review: &HookChoices,
        project: bool,
        agent: Agent,
        detail: bool,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut next = review.clone();
        let (list, id) = if detail {
            (&mut next.detailed, "agent-status-collect")
        } else {
            (&mut next.changes, "agent-config-consent")
        };
        let checked = list.contains(&agent);
        if checked {
            list.retain(|a| *a != agent);
        } else {
            list.push(agent);
        }
        let id = format!("{id}-{}", agent.key());
        let toggle = move |s: &mut Desktop, _: &mut Window, _: &mut Context<Desktop>| {
            if project {
                if let Some(f) = &mut s.vibe.prompt {
                    f.hooks = Some(next.clone());
                }
            } else {
                s.agents.hud.choices = Some(next.clone());
            }
        };
        let button = if project {
            let state = if checked {
                t("common.on")
            } else {
                t("common.off")
            };
            self.vbutton(
                id.into(),
                format!("{} · {label} · {state}", agent.label()).into(),
                cx,
                toggle,
            )
        } else {
            self.button_base(id, cx, toggle)
        };
        let p = self.palette;
        button
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.))
            .max_w_full()
            .h_auto()
            .min_h(px(CONTROL_HEIGHT))
            .py_1()
            .child(if checked {
                UiIcon::CheckboxChecked.render(p.accent)
            } else {
                UiIcon::Checkbox.render(p.fg)
            })
            .child(div().min_w_0().child(label))
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Agent, HookChoices, json};

    #[test]
    fn host_review_includes_only_explicit_targets_and_their_options() {
        let preview = json!({"configs":[
            {"agent":"Codex","supported":true,"removable":true,"status_collection":{"installed":true}},
            {"agent":"Claude","supported":true,"status_collection":{"supported":true,"installed":false}},
            {"agent":"Grok","supported":false,"removable":true}
        ]});
        let mut review = HookChoices::review(&preview, "checked", 8, Agent::Claude, true);
        assert_eq!(review.configs.len(), 2);
        assert_eq!(review.detail_choice(), Some(false));
        review.detailed.push(Agent::Claude);
        for extra in [false, true] {
            if extra {
                review.changes.push(Agent::Codex);
            }
            let Action::AgentSetup {
                change_agents,
                status_agents,
                token,
                ..
            } = review.action()
            else {
                panic!()
            };
            assert_eq!(token.as_deref(), Some("checked"));
            assert_eq!(change_agents.contains(&Agent::Codex), extra);
            assert_eq!(status_agents.contains(&Agent::Codex), extra);
            assert!(status_agents.contains(&Agent::Claude));
            assert!(!change_agents.contains(&Agent::Grok));
        }
        let removal = HookChoices::review(&preview, "checked", 8, Agent::Grok, false);
        assert_eq!(removal.configs.len(), 2);
        assert_eq!(removal.detail_choice(), None);
        let Action::AgentSetup {
            change_agents,
            status_agents,
            operation,
            ..
        } = removal.action()
        else {
            panic!()
        };
        assert_eq!(operation, "remove");
        assert_eq!(change_agents, [Agent::Grok]);
        assert!(status_agents.is_empty());
    }
}
