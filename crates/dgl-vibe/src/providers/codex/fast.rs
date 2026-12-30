//! App Server v2. Select the wire format from the model row, never the
//! model's display name or the version of a different installed executable.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Tier {
    Legacy,
    Priority,
    WithDefault { null_is_standard: bool },
}

// A server may accept a tier override even when this particular model has
// no Fast option. Clear inherited settings without advertising a control.
pub(super) fn protocol(row: &Value) -> Option<Tier> {
    if row["serviceTiers"].is_array() {
        return Some(match row.get("defaultServiceTier") {
            Some(default) => Tier::WithDefault {
                null_is_standard: default.is_null() || default == "default",
            },
            None => Tier::Priority,
        });
    }
    row["additionalSpeedTiers"]
        .is_array()
        .then_some(Tier::Legacy)
}

pub(super) fn supported(row: &Value) -> bool {
    // Before 0.129 the enum on the wire was "fast". Modern servers also
    // expose that deprecated list, even when their catalog has changed.
    if let Some(tiers) = row.get("serviceTiers") {
        return tiers.list().iter().any(|t| t["id"] == "priority");
    }
    row["additionalSpeedTiers"]
        .list()
        .iter()
        .any(|t| t == "fast")
}

impl Tier {
    pub(super) fn value(self, enabled: bool) -> Value {
        match (self, enabled) {
            (Self::Legacy, true) => json!("fast"),
            (_, true) => json!("priority"),
            // Since 0.133 the catalog default itself can be priority.
            (Self::WithDefault { .. }, false) => json!("default"),
            (_, false) => Value::Null,
        }
    }

    fn applied(self, value: &Value) -> Option<bool> {
        match value.as_str() {
            Some("priority" | "fast") => Some(true),
            Some("default") => Some(false),
            // Null clears the override. A nonstandard catalog default
            // doesn't tell us which tier the server actually used.
            _ if value.is_null() => match self {
                Self::WithDefault { null_is_standard } => null_is_standard.then_some(false),
                _ => Some(false),
            },
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Settings {
    pub(super) tier: Option<Tier>,
    live: bool,
    // A thread settings notification describes the baseline, never a live patch.
    baseline: Option<bool>,
    confirming: bool,
    pending: Option<Patch>,
}

struct Patch {
    id: String,
    params: Value,
    enabled: bool,
}

impl Session {
    pub(super) fn codex_fast_open(&mut self, reply: &Value, sink: &mut dyn Sink) -> Result<()> {
        if self.fast_models.is_empty()
            || (!self.opts.profile.is_null()
                && (self.opts.fast.is_none()
                    || !self.fast_models.contains(self.opts.profile.s("model"))))
        {
            return Ok(());
        }
        if !self.opts.profile.is_null()
            && reply
                .get("model")
                .is_some_and(|m| m != &self.opts.profile["model"])
        {
            self.fast_models.remove(self.opts.profile.s("model"));
            return Ok(());
        }

        // Read the effective features of this loaded thread. Older servers
        // ignore the names filter. Never enable any experimental feature.
        let mut params = json!({"threadId":self.opts.session, "limit":500,
            "names":["fast_mode","step_model_switching"]});
        let mut step = None;
        for _ in 0..32 {
            let page = match self.rpc("experimentalFeature/list", params.clone(), sink) {
                Ok(page) => page,
                Err(Problem("provider")) => break,
                Err(e) => return Err(e),
            };
            for flag in page["data"].list() {
                match flag.s("name") {
                    "fast_mode" if !flag.flag("enabled") => {
                        self.fast_models.clear();
                        return Ok(());
                    }
                    "step_model_switching" => {
                        step = Some(step.is_none() && flag.flag("enabled"));
                    }
                    _ => (),
                }
            }
            if page.s("nextCursor").is_empty() {
                self.codex.fast.live = step == Some(true)
                    && matches!(
                        self.codex.fast.tier,
                        Some(Tier::Priority | Tier::WithDefault { .. })
                    );
                break;
            }
            params["cursor"] = page["nextCursor"].clone();
        }
        if let Some(tier) = self.codex.fast.tier
            && reply["model"] == self.opts.profile["model"]
        {
            let baseline = reply.get("serviceTier").and_then(|v| tier.applied(v));
            self.codex.fast.baseline = baseline;
            self.fast_applied = baseline.map(FastState::Applied);
        }
        Ok(())
    }

    pub(super) fn codex_fast_settings(&mut self, reply: &Value) {
        if let Some(tier) = self.codex.fast.tier
            && let Some(enabled) = self.opts.fast
            && reply["model"] == self.opts.profile["model"]
            && let Some(value) = reply.get("serviceTier")
        {
            let observed = tier.applied(value);
            // A settings notice may precede or follow the turn/start reply.
            // It cannot confirm a live patch or a different selection.
            if self.codex.fast.confirming && observed == Some(enabled) {
                self.codex.fast.baseline = observed;
                self.fast_applied = Some(FastState::Applied(enabled));
                self.codex.fast.confirming = false;
            } else if observed != self.codex.fast.baseline {
                // A delayed or ambiguous notice is not a safe reason to
                // skip a fresh patch on a server-initiated follow-up.
                self.codex.fast.baseline = None;
                if self.codex.fast.confirming {
                    self.fast_applied = Some(FastState::Unknown);
                }
            }
        }
    }

    pub(super) fn codex_fast_begin(
        &mut self,
        params: &mut Value,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        if let Some(tier) = self.codex.fast.tier {
            if let Some(enabled) = self.opts.fast {
                let change = sink.take_fast(&self.opts.session)?;
                self.opts.fast = Some(change.unwrap_or(enabled));
                if self.opts.fast != self.codex.fast.baseline {
                    self.codex.fast.baseline = None;
                }
                if !self.codex.turn.is_empty() || change.is_some() {
                    self.fast_applied = Some(FastState::Unknown);
                }
                self.codex.fast.confirming = true;
            }
            if let Some(enabled) = self.opts.execution_fast() {
                params["serviceTier"] = tier.value(enabled);
            }
        }
        Ok(())
    }

    pub(super) fn codex_fast_ready(&mut self) {
        if self.codex.fast.live {
            self.fast_control = Some(Self::codex_fast_update);
        }
    }

    pub(super) fn codex_fast_end(&mut self) {
        self.fast_control = None;
        self.codex.fast.confirming = false;
        self.codex.fast.pending = None;
    }

    pub(super) fn codex_fast_follow(&mut self, sink: &mut dyn Sink) -> Result<()> {
        // App Server may start a follow-up itself while we wait for agents.
        // A patch to the previous turn expired. Never send another turn/start.
        let Some(requested) = self.opts.fast else {
            return Ok(());
        };
        self.codex_fast_ready();
        self.fast_applied = Some(FastState::Unknown);
        if self.codex.fast.live {
            let enabled = sink.take_fast(&self.opts.session)?.unwrap_or(requested);
            self.opts.fast = Some(enabled);
            if self.codex.fast.baseline != Some(enabled) {
                return self.codex_fast_update(enabled);
            }
        }
        // Without a patch, only a fresh settings notice can confirm this turn.
        self.codex.fast.confirming = true;
        Ok(())
    }

    fn codex_fast_update(&mut self, enabled: bool) -> Result<()> {
        let tier = self.codex.fast.tier.ok_or(Problem("protocol"))?;
        let id = format!("fast-{}", uid());
        // Serialize changes. A refusal or a lost acknowledgement leaves the
        // latest choice for begin(), without waiting for a reply to finish.
        self.fast_control = None;
        self.codex.fast.confirming = false;
        self.opts.fast = Some(enabled);
        let params = json!({"threadId":self.opts.session,"turnId":self.codex.turn,
            "serviceTier":tier.value(enabled)});
        self.send(json!({"id":id,"method":"turn/settings/update","params":params}))?;
        self.codex.fast.pending = Some(Patch {
            id,
            params,
            enabled,
        });
        Ok(())
    }

    pub(in crate::providers) fn codex_fast_reply(
        &mut self,
        m: &Value,
        sink: &mut dyn Sink,
    ) -> Result<bool> {
        let id = m.s("id");
        if m.get("method").is_some() || !id.strip_prefix("fast-").is_some_and(valid_id) {
            return Ok(false);
        }
        // The standard response echoes only the RPC id and status. The id
        // expires at turn/completed, including when a native follow-up starts.
        let Some(patch) = self.codex.fast.pending.take_if(|patch| patch.id == id) else {
            return Ok(true);
        };
        let result = &m["result"];
        if m.get("error").is_none()
            && result["status"] == "applied"
            && patch.params["threadId"] == self.opts.session
            && patch.params["turnId"] == self.codex.turn
            && ["threadId", "turnId", "serviceTier"]
                .iter()
                .all(|key| result.get(*key).is_none_or(|v| v == &patch.params[*key]))
        {
            sink.fast_applied(&self.opts.session, patch.enabled)?;
            self.codex_fast_ready();
        } else if result["status"] != "targetUnavailable" {
            self.codex.fast.live = false;
        }
        Ok(true)
    }
}
