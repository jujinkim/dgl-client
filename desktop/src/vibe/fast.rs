//! Fast mode of each provider in the open chat. The host says which providers have it and
//! what a turn really uses. Accepting the costs of one provider never covers another one.
use super::team::agent_label;
use super::*;
use dgl_core::agent::Agent;

/// Bills separately, so the first use on a host has to be confirmed.
fn needs_consent(agent: &str) -> bool {
    agent == Agent::Claude.key()
}

/// The bolt beside "Fast". It follows the outline style of the shared UI icons.
pub(crate) mod icon {
    pub(crate) const PATH: &str = "vibe/fast.svg";
    pub(crate) const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M13 3L5 13.5H11L10 21L19 10H13Z"/></svg>"##;
}

/// Everything a cost notice was opened for. The answer only counts while all of it is the same.
/// The version is left out on purpose, as every piece of a streaming answer changes it.
#[derive(Clone, PartialEq)]
pub(super) struct Target {
    host: String,
    page: String,
    /// Another connection can reach another account, even with the same generation number.
    connection: Option<(u64, u64)>,
    /// Names the chat, run and session of an existing chat.
    command: Value,
    used_model: String,
    main_model: String,
    /// The options and the edit of a new chat. All new chats of a project share one page.
    draft_options: Option<Value>,
    draft_edit: Option<(EntityId, u64)>,
}

/// The model of the current turn. Between turns it is the one chosen for the main agent.
fn used_model<'a>(fast: &'a VibeFast, main: &'a str) -> &'a str {
    if fast.model.is_empty() {
        main
    } else {
        &fast.model
    }
}

/// What the saved choice means for the work right now. `model` is the one the main agent
/// uses, or empty for a provider that is not the main agent.
pub(super) fn note(on: bool, fast: &VibeFast, model: &str, running: bool) -> Option<String> {
    let model = used_model(fast, model);
    if fast.models.is_empty() {
        return Some(t("vibe.fast_unavailable").into());
    }
    if on && !model.is_empty() && !fast.supports(model) {
        return Some(tr!("vibe.fast_model", model));
    }
    Some(
        t(match (on, fast.applied) {
            (true, Some(true)) => "vibe.fast_applied",
            (true, _) if fast.cooldown => "vibe.fast_cooldown",
            (true, Some(false)) => "vibe.fast_waiting",
            (true, None) if fast.pending => "vibe.fast_next",
            (true, None) if running && !fast.model.is_empty() => "vibe.fast_checking",
            (true, None) => "vibe.fast_ready",
            (false, applied) if applied == Some(true) || fast.pending => "vibe.fast_ending",
            _ => return None,
        })
        .into(),
    )
}

impl Panel {
    fn fast_on(&self, agent: &str) -> bool {
        if self.here.conversation.is_empty() {
            self.initial_options()
                .is_some_and(|options| options["fast"][agent] == true)
        } else {
            self.state()
                .fast
                .get(agent)
                .is_some_and(|fast| fast.enabled)
        }
    }

    /// Providers with Fast mode, and those that lost it while it was still turned on.
    pub(super) fn fast_agents(&self) -> Vec<(&'static str, VibeFast, bool)> {
        Agent::ALL
            .into_iter()
            .filter_map(|agent| {
                let agent = agent.key();
                let on = self.fast_on(agent);
                let fast = self.state().fast.get(agent).cloned().unwrap_or_default();
                (on || !fast.models.is_empty()).then_some((agent, fast, on))
            })
            .collect()
    }

    /// The model chosen for the main agent, or empty when that is another provider.
    fn fast_main_model(&self, agent: &str) -> &str {
        let main = self.composer_profile();
        if text(&main["agent"]).eq_ignore_ascii_case(agent) {
            text(&main["model"])
        } else {
            ""
        }
    }

    fn fast_command(&self, agent: &str, on: bool) -> Option<Value> {
        if self.here.conversation.is_empty() {
            Some(json!({"op":"fast","agent":agent,"enabled":on}))
        } else {
            self.state().fast_request(agent, on)
        }
    }

    /// Where Fast mode of a separately billed provider would be turned on right now, or why it can't be.
    fn fast_target(&self, agent: &str, cx: &App) -> Result<Target, String> {
        let stale = || t("vibe.stale").to_owned();
        let state = self.state();
        if !state.connected
            || state.busy
            || self.requested.is_some()
            || self.selecting.is_some()
            || state.selected().is_none()
            || state.project != self.here.project
            || state.conversation != self.here.conversation
        {
            return Err(stale());
        }
        let fast = state
            .fast
            .get(agent)
            .filter(|fast| !fast.models.is_empty())
            .ok_or_else(|| t("vibe.fast_unavailable").to_owned())?;
        let main = self.fast_main_model(agent);
        let used = used_model(fast, main);
        if !used.is_empty() && !fast.supports(used) {
            return Err(tr!("vibe.fast_model", used));
        }
        let page = self.key();
        Ok(Target {
            host: self.here.host.clone(),
            connection: self.connections.get(&self.here.host).map(|c| {
                let state = c.state();
                (state.handle, state.generation.connection)
            }),
            command: self.fast_command(agent, true).ok_or_else(stale)?,
            used_model: used.into(),
            main_model: main.into(),
            draft_options: self.initial_options().cloned(),
            draft_edit: self
                .here
                .conversation
                .is_empty()
                .then(|| self.draft_revision(&page, cx))
                .flatten(),
            page,
        })
    }

    pub(super) fn choose_draft_fast(&mut self, agent: &str, on: bool) {
        let key = self.key();
        self.mark_options_edited(&key);
        let options = self.initial.entry(key.clone()).or_insert_with(|| json!({}));
        if on {
            options["fast"][agent] = true.into();
        } else if let Some(fields) = options.as_object_mut() {
            if let Some(agents) = fields.get_mut("fast").and_then(Value::as_object_mut) {
                agents.remove(agent);
                if agents.is_empty() {
                    fields.remove("fast");
                }
            }
            if fields.is_empty() {
                self.initial.remove(&key);
            }
        }
    }

    /// The choices of a first message. A provider that lost Fast mode must not block sending.
    pub(super) fn initial_request(&self) -> Option<Value> {
        let mut options = self.initial_options()?.clone();
        let fields = options.as_object_mut()?;
        if let Some(agents) = fields.get_mut("fast").and_then(Value::as_object_mut) {
            let known = &self.state().fast;
            agents.retain(|agent, on| {
                on == true && known.get(agent).is_some_and(|f| !f.models.is_empty())
            });
            if agents.is_empty() {
                fields.remove("fast");
            }
        }
        (!fields.is_empty()).then_some(options)
    }
}

impl Desktop {
    /// Hidden until a provider with Fast mode has been found.
    pub(super) fn fast_chip(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let agents = self.vibe.fast_agents();
        if agents.is_empty() {
            return None;
        }
        let p = self.palette;
        let any = agents.iter().any(|(_, _, on)| *on);
        let states: Vec<_> = agents
            .iter()
            .map(|(agent, _, on)| format!("{} {}", agent_label(agent), on_off(*on)))
            .collect();
        let spoken = format!("{} · {}", t("vibe.fast_mode"), states.join(" · "));
        Some(
            self.vbutton("v-fast".into(), spoken.clone().into(), cx, |s, _, _| {
                s.vibe.open_setup(Fast)
            })
            .flex_shrink_0()
            .px(px(9.))
            .gap_1()
            .rounded_sm()
            .native_tooltip(spoken)
            .child(
                svg()
                    .path(icon::PATH)
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(rgb(if any { p.accent } else { p.fg })),
            )
            .child(div().whitespace_nowrap().child(t("vibe.fast")))
            .child(UiIcon::ChevronDown.render(p.muted))
            .when(any, |d| d.bg(rgb(p.selection)).text_color(rgb(p.accent))),
        )
    }

    pub(super) fn fast_choices(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let small = |key| {
            div()
                .text_size(px(12.))
                .text_color(rgb(p.muted))
                .child(t(key))
        };
        let mut out = self
            .vibe
            .list("v-fast-list")
            .p(px(GUTTER))
            .gap_2()
            .child(row().child(title(t("vibe.fast_mode"))))
            .child(t("vibe.fast_hint"));
        for (agent, fast, on) in self.vibe.fast_agents() {
            out = out.child(self.fast_row(agent, &fast, on, cx));
        }
        out.child(small("vibe.fast_cost"))
            .child(small("vibe.fast_scope"))
    }

    fn fast_row(
        &self,
        agent: &'static str,
        fast: &VibeFast,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let state = self.vibe.state();
        let note = note(on, fast, self.vibe.fast_main_model(agent), state.running());
        let request = self.vibe.fast_command(agent, !on);
        let usable = request.is_some() && state.connected && !state.busy;
        let version = state.version;
        let action = move |s: &mut Self, _: &mut Window, cx: &mut Context<Self>| match &request {
            Some(q) => s.set_fast(version, q.clone(), cx),
            None => s.snackbar.show_snackbar(t("vibe.stale")),
        };
        let words = column()
            .flex_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(agent_label(agent).to_owned()),
            )
            .children(note.clone().map(|note| {
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(note)
            }));
        let card = |d: Stateful<Div>| {
            d.w_full()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(if on { p.accent } else { p.line }))
                .children(self.logo(agent, 16.))
                .child(words)
        };
        // Without support there is nothing to turn on, only a leftover choice to take back.
        if fast.models.is_empty() {
            return card(div().id(SharedString::from(format!("v-fast-gone-{agent}")))).child(
                self.vbtn(
                    format!("v-fast-off-{agent}"),
                    t("vibe.fast_off"),
                    cx,
                    action,
                )
                .flex_shrink_0()
                .when(!usable, |d| d.opacity(0.6)),
            );
        }
        let spoken = format!(
            "{} {} · {}  {}",
            agent_label(agent),
            t("vibe.fast_mode"),
            on_off(on),
            note.unwrap_or_default()
        );
        card(
            self.vbutton(format!("v-fast-{agent}").into(), spoken.into(), cx, action)
                .h_auto(),
        )
        .when(on, |d| d.bg(rgb(p.selection)))
        .when(!usable, |d| d.opacity(0.6))
        .child(checked_state(p, on))
        .child(if on {
            UiIcon::CheckboxChecked.render(p.accent)
        } else {
            UiIcon::Checkbox.render(p.fg)
        })
    }

    fn set_fast(&mut self, version: u64, q: Value, cx: &mut Context<Self>) {
        let agent = text(&q["agent"]);
        if q["enabled"] == true && needs_consent(agent) {
            let target = match self.vibe.fast_target(agent, cx) {
                Ok(target) if target.command == q => target,
                Ok(_) => return self.snackbar.show_snackbar(t("vibe.stale")),
                Err(reason) => return self.snackbar.show_snackbar(reason),
            };
            let agreed = &self.local.preferences.vibe_fast_consent;
            if !agreed
                .get(&target.host)
                .is_some_and(|agents| agents.iter().any(|a| a == agent))
            {
                self.form(t("vibe.fast_claude_on"), "", q, cx);
                if let Some(prompt) = &mut self.vibe.prompt {
                    prompt.fast = Some(target);
                }
                return;
            }
        }
        self.dispatch(version, q, cx);
    }

    /// Nothing is saved or sent unless the notice still belongs to what is open now. A refused
    /// request is never kept for later.
    pub(super) fn confirm_fast(&mut self, target: Target, cx: &mut Context<Self>) {
        let agent = text(&target.command["agent"]);
        match self.vibe.fast_target(agent, cx) {
            Ok(now) if now == target => (),
            Ok(_) => return self.snackbar.show_snackbar(t("vibe.stale")),
            Err(reason) => return self.snackbar.show_snackbar(reason),
        }
        if self.agree_fast(&target.host, agent) {
            self.dispatch(self.vibe.state().version, target.command, cx);
        }
    }

    /// Accepted costs only count once they are saved. A failed save says so itself.
    fn agree_fast(&mut self, host: &str, agent: &str) -> bool {
        let agreed = &mut self.local.preferences.vibe_fast_consent;
        let before = agreed.clone();
        let agents = agreed.entry(host.to_owned()).or_default();
        if agents.iter().any(|a| a == agent) {
            return true;
        }
        agents.push(agent.to_owned());
        let saved = self.save();
        if !saved {
            self.local.preferences.vibe_fast_consent = before;
        }
        saved
    }
}

#[cfg(test)]
mod tests;
