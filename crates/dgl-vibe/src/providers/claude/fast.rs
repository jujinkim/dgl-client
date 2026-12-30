//! Claude Code stream-json. The flag layer is local to this process.
use super::*;

#[derive(Default)]
pub(super) struct Settings {
    resolved: String,
    live: bool,
    active: bool,
    standard_turn: bool,
    pending: Option<String>,
    last: Option<FastState>,
}

fn supports_live(version: &str) -> bool {
    // Before 2.1.354 disabling Fast could leave the whole turn at Fast speed.
    let mut parts = version.split('.').map(|part| part.parse::<u32>());
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None)
            if (major, minor, patch) >= (2, 1, 354)
    )
}

fn state(data: &Value) -> FastState {
    if !data["fast_mode_disabled_reason"].is_null() {
        return FastState::Applied(false);
    }
    match data.s("fast_mode_state") {
        "on" => FastState::Applied(true),
        "off" => FastState::Applied(false),
        "cooldown" => FastState::Cooldown,
        _ => FastState::Unknown,
    }
}

impl Session {
    pub(in crate::providers) fn claude_models(&mut self, data: &Value) -> Result<Value> {
        let mut models = json!({});
        // A discovery process has no --settings opt-in and may itself be
        // using a different model. Neither condition rules out the other rows.
        let available = !self.opts.profile.is_null()
            || matches!(
                data.s("fast_mode_disabled_reason"),
                "" | "sdk_opt_in_required" | "model_not_allowed" | "pending"
            );
        for item in data["models"].as_array().ok_or(Problem("protocol"))? {
            if let Some(name) = item["value"].as_str() {
                models[name] = json!(item["supportedEffortLevels"].list());
                if available && item.flag("supportsFastMode") {
                    self.fast_models.insert(name.to_owned());
                    if self.opts.profile["model"] == name {
                        self.claude.fast.resolved = item.s("resolvedModel").to_owned();
                    }
                } else {
                    self.fast_models.remove(name);
                }
            }
        }
        // initialize describes the process. Even on --resume we have not
        // seen the turn's model yet. Wait for the scoped system/init.
        self.claude.fast.live = supports_live(data.s("claude_code_version"));
        Ok(models)
    }

    pub(in crate::providers) fn claude_check_fast(
        &mut self,
        data: &Value,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        let Some(enabled) = self.opts.execution_fast() else {
            return Ok(());
        };
        // The saved catalog used for --settings may be stale. Revoke an
        // unsupported opt-in before sending any input, even on a resume.
        if (enabled && !self.fast_models.contains(self.opts.profile.s("model")))
            || (!enabled && state(data) == FastState::Applied(true))
        {
            let reply = self.control(
                "normal-speed",
                json!({
                    "subtype":"apply_flag_settings","settings":{"fastMode":false}
                }),
                sink,
            )?;
            require(
                reply["subtype"] == "success" && reply.get("error").is_none(),
                "provider",
            )?;
        }
        Ok(())
    }

    fn claude_fast_model(&self, model: &Value) -> bool {
        model == &self.opts.profile["model"]
            || (!self.claude.fast.resolved.is_empty() && model == &self.claude.fast.resolved)
    }

    fn claude_fast_report(&mut self, value: FastState) {
        // The first Unknown must invalidate any existing DB observation too.
        if self.claude.fast.last != Some(value) {
            self.claude.fast.last = Some(value);
            self.fast_applied = Some(value);
        }
    }

    pub(super) fn claude_fast_event(&mut self, m: &Value) {
        if self.opts.fast.is_none()
            || self.opts.session.is_empty()
            || m["session_id"] != self.opts.session
            || nonempty(m.s("parent_tool_use_id"))
            || nonempty(m.s("agent_id"))
        {
            return;
        }
        match (m.s("type"), m.s("subtype")) {
            ("system", "init") => {
                self.claude.fast.pending = None;
                self.fast_control = None;
                self.claude.fast.active = self.claude_fast_model(&m["model"]);
                if !self.claude.fast.active {
                    self.claude_fast_report(FastState::Unknown);
                    return;
                }
                if m.get("claude_code_version").is_some() {
                    self.claude.fast.live = supports_live(m.s("claude_code_version"));
                }
                let initial = state(m);
                self.claude_fast_report(initial);
                // The flag layer can opt in even on a standard turn. Only
                // the next turn can use that opt-in, including in this process.
                self.claude.fast.standard_turn = initial == FastState::Applied(false);
                if self.claude.fast.live
                    && matches!(m.s("fast_mode_state"), "on" | "off" | "cooldown")
                    && matches!(m.s("fast_mode_disabled_reason"), "" | "sdk_opt_in_required")
                {
                    self.fast_control = Some(Self::claude_fast_update);
                }
            }
            _ if !self.claude.fast.active => (),
            ("result", _) => {
                self.claude.fast.active = false;
                self.fast_control = None;
                self.claude.fast.pending = None;
                let final_state = state(m);
                if final_state != FastState::Unknown
                    && (final_state != FastState::Applied(true) || !self.claude.fast.standard_turn)
                {
                    self.claude_fast_report(final_state);
                }
            }
            ("stream_event", _) if m["event"]["type"] == "message_start" => {
                self.claude_fast_speed(&m["event"]["message"]);
            }
            ("assistant", _) => self.claude_fast_speed(&m["message"]),
            _ => (),
        }
    }

    fn claude_fast_speed(&mut self, message: &Value) {
        if message
            .get("model")
            .is_some_and(|model| !self.claude_fast_model(model))
        {
            return;
        }
        match message["usage"].s("speed") {
            "fast" => self.claude_fast_report(FastState::Applied(true)),
            // A standard call is expected during cooldown, not proof it ended.
            "standard" if self.claude.fast.last != Some(FastState::Cooldown) => {
                self.claude_fast_report(FastState::Applied(false));
            }
            _ => (),
        }
    }

    fn claude_fast_update(&mut self, enabled: bool) -> Result<()> {
        let id = format!("fast-{}", uid());
        self.fast_control = None;
        self.claude.fast.pending = Some(id.clone());
        self.send(json!({"type":"control_request","request_id":id,
            "request":{"subtype":"apply_flag_settings","settings":{"fastMode":enabled}}}))
    }

    pub(super) fn claude_fast_reply(&mut self, m: &Value) -> bool {
        let reply = &m["response"];
        let id = reply.s("request_id");
        if !id.strip_prefix("fast-").is_some_and(valid_id) {
            return false;
        }
        if self.claude.fast.pending.as_deref() == Some(id)
            && m.get("session_id").is_none_or(|s| s == &self.opts.session)
        {
            self.claude.fast.pending = None;
            if reply["subtype"] == "success" && reply.get("error").is_none() {
                // Success accepts the overlay. Wait for the next model call
                // or explicit provider state before reporting a speed change.
                self.fast_control = Some(Self::claude_fast_update);
            }
        }
        true
    }
}
