//! Agent Client Protocol, with separate Agy and Grok session options.
use super::*;
use regex::Regex;
use std::process::Command;
use std::sync::LazyLock;
pub(super) const REQUESTS: [&str; 2] = ["session/request_permission", "elicitation/create"];
pub(super) const QUOTA: &str = "_x.ai/billing";

pub(super) fn arguments(cmd: &mut Command, agent: &str, opts: &Options) {
    if agent == "Agy" {
        cmd.args([
            "acp",
            if opts.mode == Mode::Yolo {
                "--dangerously-skip-permissions"
            } else {
                "--sandbox"
            },
        ]);
    } else {
        cmd.args(["--no-auto-update", "agent"]);
        if opts.mode == Mode::Yolo {
            cmd.arg("--always-approve");
        }
        cmd.arg("stdio");
    }
}

pub(super) fn limited(error: &Value) -> bool {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        "(?i-u:RESOURCE_EXHAUSTED|QuotaExhausted|quota (?:limit )?(?:reached|exhausted|exceeded)|",
        "usage[ _]limit|rate[ _-]limit(?:ed|[ _]exceeded|[ _]reached)|rate_limited)")).unwrap()
    });
    error["code"] == 429 || LIMIT.is_match(&json!([error["message"], error["data"]]).to_string())
}

impl Session {
    pub(super) fn acp_hello(&mut self, capabilities: Value, sink: &mut dyn Sink) -> Result<Value> {
        self.rpc(
            "initialize",
            json!({"protocolVersion":1,"clientInfo":{"name":"dgl","title":"DGL","version":"1"},
            "clientCapabilities":capabilities}),
            sink,
        )
    }
    pub(super) fn acp_open(&mut self, sink: &mut dyn Sink) -> Result<Value> {
        let hello = self.acp_hello(json!({"elicitation":{"form":{}}}), sink)?;
        require(
            hello["protocolVersion"] == 1 && hello["agentCapabilities"].flag("loadSession"),
            "protocol",
        )?;
        self.start_meter();
        let mut params = json!({"cwd":self.cwd,"mcpServers":[]});
        if self.agent == "Grok" && (self.opts.mode != Mode::Ask || self.opts.read_only) {
            // Specify both flags, even for a host configured to always approve.
            params["_meta"] = json!({"yoloMode":self.opts.mode==Mode::Yolo,"autoMode":self.opts.mode==Mode::Auto});
        }
        let data = if self.opts.session.is_empty() {
            let data = self.rpc("session/new", params, sink)?;
            self.opts.session = identifier(&data["sessionId"])?.to_owned();
            data
        } else {
            params["sessionId"] = json!(self.opts.session);
            let data = self.rpc("session/load", params, sink)?;
            require(
                data.get("sessionId")
                    .is_none_or(|s| s == &self.opts.session),
                "resume",
            )?;
            data
        };
        if self.agent == "Agy" {
            self.agy_mode(&data, sink)?;
        }
        let config = data["configOptions"]
            .list()
            .iter()
            .find(|c| c["category"] == "model");
        let mut models = json!({});
        if let Some(config) = config {
            for item in config["options"].list() {
                for v in item["options"]
                    .as_array()
                    .map_or(std::slice::from_ref(item), Vec::as_slice)
                {
                    if let Some(id) = v["value"].as_str() {
                        models[id] = json!([]);
                    }
                }
            }
        } else {
            for item in data["models"]["availableModels"].list() {
                if let Some(id) = item["modelId"].as_str() {
                    models[id] = json!([]);
                }
            }
        }
        if !self.opts.profile.is_null() {
            matching(&self.opts.profile, &models)?;
            if let Some(c) = config {
                self.rpc(
                    "session/set_config_option",
                    json!({"sessionId":self.opts.session,
                    "configId":identifier(&c["id"])?,"value":self.opts.profile["model"]}),
                    sink,
                )?;
            } else {
                self.rpc(
                    "session/set_model",
                    json!({"sessionId":self.opts.session,"modelId":self.opts.profile["model"]}),
                    sink,
                )?;
            }
        }
        Ok(models)
    }
    fn agy_mode(&mut self, data: &Value, sink: &mut dyn Sink) -> Result<()> {
        if self.opts.mode != Mode::Auto && !self.opts.read_only {
            return Ok(());
        }
        let modes: &[(&str, Mode)] = if self.opts.read_only {
            &[("plan", Mode::Ask)]
        } else {
            self.effective = Mode::Limited;
            &[("auto", Mode::Auto), ("accept-edits", Mode::Edits)]
        };
        for &(mode, effective) in modes {
            if data["modes"]["availableModes"]
                .list()
                .iter()
                .any(|m| m["id"] == mode)
            {
                match self.rpc(
                    "session/set_mode",
                    json!({"sessionId":self.opts.session,"modeId":mode}),
                    sink,
                ) {
                    Ok(_) => {
                        self.effective = effective;
                        return Ok(());
                    }
                    Err(Problem("provider")) => continue,
                    Err(err) => return Err(err),
                }
            }
        }
        // A loaded session could still be in an editing mode.
        require(!self.opts.read_only, "permission_mode")
    }

    pub(super) fn acp_quota(&mut self, sink: &mut dyn Sink) -> Result<Value> {
        if self.agent == "Grok" {
            return Ok(quota::grok(&self.rpc(QUOTA, json!({}), sink)?));
        }
        // Only invoke the CLI's advertised built-in. Never send /usage as
        // ordinary chat to a model that may not implement that command.
        self.commands.clear();
        let data = self.rpc("session/new", json!({"cwd":self.cwd,"mcpServers":[]}), sink)?;
        self.opts.session = identifier(&data["sessionId"])?.to_owned();
        while !self.commands.contains("usage") {
            let m = self.receive(sink)?.ok_or(Problem("protocol"))?;
            self.rpc_handle(&m, sink)?;
        }
        self.text.clear();
        self.text_length = 0;
        self.started = true;
        self.opts.idle = true;
        self.rpc(
            "session/prompt",
            json!({"sessionId":self.opts.session,"prompt":[{"type":"text","text":"/usage"}]}),
            &mut (),
        )?;
        Ok(quota::agy(&self.text))
    }

    pub(super) fn acp_submit(&mut self, prompt: &str, sink: &mut dyn Sink) -> Result<()> {
        let turns = if self.agent == "Grok" && self.opts.metered {
            Some(grok_turns(&self.opts.session).len())
        } else {
            None
        };
        if self.agent == "Agy" {
            self.hook_deadline = Some(Instant::now() + Duration::from_secs(25));
        }
        let result = self
            .rpc(
                "session/prompt",
                json!({"sessionId":self.opts.session,"prompt":[{"type":"text","text":prompt}]}),
                sink,
            )
            .and_then(|m| {
                self.check_hook(true)?;
                require(m["stopReason"] == "end_turn", "provider")?;
                Ok(m)
            });
        match result {
            Ok(m) => self.acp_tokens(&m, sink)?,
            Err(Problem("provider")) if self.opts.metered => {
                self.deadline = Some(Instant::now() + Duration::from_secs(15));
                self.hook_deadline = None;
                if let Ok(limits) = self.acp_quota(sink)
                    && !limits.list().is_empty()
                {
                    sink.limits(&limits)?;
                    if let Some(reset) = quota::exhausted(&limits, self.opts.profile.s("model")) {
                        self.resets = reset;
                        return Err(Problem("usage_limit"));
                    }
                }
                return Err(Problem("provider"));
            }
            Err(e) => return Err(e),
        }
        if let Some(n) = turns {
            let since = grok_turns(&self.opts.session);
            self.count(Tokens::sum(since.into_iter().skip(n)), sink)?;
        }
        self.done = true;
        Ok(())
    }

    fn acp_tokens(&mut self, data: &Value, sink: &mut dyn Sink) -> Result<()> {
        let usage = &data["_meta"]["antigravity"]["turnUsage"];
        let usage = if usage.is_object() {
            usage
        } else {
            &data["usage"]
        };
        if self.opts.metered && usage.is_object() {
            let mut spent =
                Tokens::read(usage, ["inputTokens", "cachedReadTokens", "outputTokens"]);
            let total = quota::count(&usage["totalTokens"]);
            let thought = quota::count(&usage["thoughtTokens"]);
            if total >= spent.input + spent.output + thought {
                spent.output += thought;
            }
            spent.input = spent.input.max(total - spent.output);
            self.count(spent, sink)?;
        }
        Ok(())
    }
    pub(super) fn acp_notice(
        &mut self,
        method: &str,
        p: &Value,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        if method != "session/update" {
            return Ok(());
        }
        let update = &p["update"];
        let kind = update.s("sessionUpdate");
        if kind == "available_commands_update" {
            self.commands = update["availableCommands"]
                .list()
                .iter()
                .map(|cmd| cmd.s("name").to_owned())
                .collect();
            return Ok(());
        }
        // session/load may replay an entire conversation before the reply.
        if !self.started {
            return Ok(());
        }
        require(
            p["sessionId"] == self.opts.session && !kind.is_empty(),
            "protocol",
        )?;
        if matches!(
            kind,
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update"
        ) {
            self.check_hook(true)?;
        }
        match kind {
            "agent_message_chunk" if update["content"]["type"] == "text" => {
                self.delta(&update["content"]["text"], sink)?
            }
            "tool_call" | "tool_call_update" => {
                if kind == "tool_call" {
                    self.tool(&update["toolCallId"], update.s("title"), sink)?;
                }
                if matches!(update.s("status"), "completed" | "failed") {
                    self.end_tool(
                        update.s("toolCallId"),
                        Some(if update["status"] == "completed" {
                            "done"
                        } else {
                            "failed"
                        }),
                        sink,
                    )?;
                }
            }
            "usage_update" => self.acp_tokens(update, sink)?,
            _ => (),
        }
        Ok(())
    }
    pub(super) fn acp_request(
        &mut self,
        method: &str,
        p: &Value,
        sink: &mut dyn Sink,
    ) -> Result<Value> {
        require(
            p["sessionId"] == self.opts.session && !self.opts.session.is_empty(),
            "protocol",
        )?;
        self.check_hook(true)?;
        if method == "elicitation/create" {
            let decline = json!({"action":"decline"});
            let schema = &p["requestedSchema"];
            let Some(fields) = schema["properties"].as_object() else {
                return Ok(decline);
            };
            if p["mode"] != "form"
                || !nonempty(p.s("message"))
                || p.get("requestId").is_some()
                || schema["type"] != "object"
                || fields.len() != 1
            {
                return Ok(decline);
            }
            let (name, field) = fields.iter().next().unwrap();
            let choices = &field["enum"];
            if !nonempty(name)
                || field["type"] != "string"
                || !field.only(&["type", "title", "description", "enum"])
                || schema
                    .get("required")
                    .is_some_and(|req| *req != json!([name]))
                || (!choices.is_null()
                    && (choices.list().is_empty()
                        || !choices
                            .list()
                            .iter()
                            .all(|c| c.as_str().is_some_and(nonempty))))
            {
                return Ok(decline);
            }
            let answer = self.ask(
                "question",
                &json!({"question":p["message"],"field":name,"schema":field}),
                sink,
            )?;
            if !answer.is_null() && (choices.is_null() || choices.list().contains(&answer)) {
                return Ok(json!({"action":"accept","content":{(name):answer}}));
            }
            return Ok(decline);
        }
        let call = &p["toolCall"];
        let options = p["options"].as_array().ok_or(Problem("protocol"))?;
        require(call.is_object(), "protocol")?;
        let mut allow = options.iter().filter(|o| o["kind"] == "allow_once");
        let mut ids = HashSet::new();
        if let Some(one) = allow.next()
            && allow.next().is_none()
            && options.iter().all(|o| {
                nonempty(o.s("optionId"))
                    && ids.insert(o.s("optionId"))
                    && matches!(
                        o.s("kind"),
                        "allow_once" | "allow_always" | "reject_once" | "reject_always"
                    )
            })
            && nonempty(call.s("title"))
            && nonempty(call.s("toolCallId"))
            && self.first("permission", &call["toolCallId"], call)?
            && self.ask("permission", call, sink)? == true
        {
            return Ok(json!({"outcome":{"outcome":"selected","optionId":one["optionId"]}}));
        }
        self.end_tool(call.s("toolCallId"), Some("declined"), sink)?;
        Ok(json!({"outcome":{"outcome":"cancelled"}}))
    }
}

fn grok_turns(id: &str) -> Vec<Tokens> {
    if !(1..=128).contains(&id.len())
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return vec![];
    }
    let root = std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| HOME.join(".grok"));
    let entries = root
        .join("sessions")
        .read_dir()
        .into_iter()
        .flatten()
        .flatten();
    let newest = entries
        .filter_map(|dir| {
            let path = dir.path().join(id);
            Some((
                path.join("signals.json")
                    .symlink_metadata()
                    .ok()?
                    .modified()
                    .ok()?,
                path,
            ))
        })
        .take(64)
        .max();
    let Some((_, folder)) = newest else {
        return vec![];
    };
    let file = folder.join("usage.json");
    if !file
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !linked(&m) && m.len() <= 1024 * 1024)
    {
        return vec![];
    }
    let Some(data) = std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return vec![];
    };
    data["turns"]
        .list()
        .iter()
        .filter(|t| t.is_object())
        .map(|t| Tokens::read(t, ["inputTokens", "cachedReadTokens", "outputTokens"]))
        .collect()
}
