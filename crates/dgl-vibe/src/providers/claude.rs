//! Claude Code stream-json with DGL as the permission prompt host.
use super::*;
use crate::process;
use std::process::Command;
mod fast;

const AGENT_TOOLS: [&str; 3] = ["Agent", "Task", "Workflow"];
const DENIED: [&str; 2] = ["TeamCreate", "EnterWorktree"];
const CREW: [&str; 3] = ["local_agent", "local_workflow", "remote_agent"];

#[derive(Default)]
pub(super) struct State {
    fast: fast::Settings,
    usage: HashMap<String, Tokens>,
    current: String,
    refused: bool,
    calls: HashMap<String, String>,
    background: HashSet<String>,
    unnamed: HashSet<String>,
    status: String,
    speaking: bool,
    reported: bool,
    ledger: Option<Tokens>,
}

fn permission_mode(mode: Mode, root: bool) -> &'static str {
    match mode {
        Mode::Yolo if !root => "bypassPermissions",
        Mode::Yolo | Mode::Auto => "auto",
        _ => "manual",
    }
}

pub(super) fn arguments(cmd: &mut Command, opts: &Options) {
    cmd.args([
        "-p",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
    ]);
    if opts.native {
        cmd.env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
            .env("CLAUDE_CODE_BG_TASKS_REPORT_RUNNING", "1");
    } else {
        cmd.env("CLAUDE_CODE_DISABLE_WORKFLOWS", "1");
    }
    if opts.idle {
        cmd.args([
            "--no-session-persistence",
            "--strict-mcp-config",
            "--tools",
            "",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ]);
        return;
    }
    #[cfg(unix)]
    let root = rustix::process::geteuid().is_root();
    #[cfg(windows)]
    let root = false;
    let denied = if opts.native {
        DENIED.join(",")
    } else {
        [&AGENT_TOOLS[..], &DENIED[..]].concat().join(",")
    };
    cmd.args([
        "--include-partial-messages",
        "--permission-mode",
        if opts.proposing {
            "plan"
        } else {
            permission_mode(opts.mode, root)
        },
        "--permission-prompts",
        "host",
        "--permission-prompt-tool",
        "stdio",
        "--replay-user-messages",
        "--disallowedTools",
        &denied,
    ]);
    let mut settings = json!({});
    if opts.native {
        settings["ultracode"] = json!(true);
    }
    if let Some(enabled) = opts.execution_fast() {
        settings["fastMode"] = json!(enabled);
    }
    if settings != json!({}) {
        cmd.arg("--settings").arg(settings.to_string());
    }
    if opts.read_only {
        let tools = if opts.proposing {
            "Read,Grep,Glob,AskUserQuestion,ExitPlanMode"
        } else {
            "Read,Grep,Glob"
        };
        cmd.args(["--strict-mcp-config", "--tools", tools]);
    }
    if !opts.session.is_empty() {
        cmd.args(["--resume", &opts.session]);
    }
    if opts.fork {
        cmd.arg("--no-session-persistence");
        if !opts.session.is_empty() {
            cmd.arg("--fork-session");
        }
    }
    if !opts.profile.is_null() {
        cmd.args(["--model", opts.profile.s("model")]);
        if nonempty(opts.profile.s("effort")) {
            cmd.args(["--effort", opts.profile.s("effort")]);
        }
    }
}

/// Who is signed in, in the CLI's own words. Compare it, never store or show it.
pub(super) fn account(cwd: &Path) -> Result<String> {
    let exe = process::executable("claude").ok_or(Problem("missing"))?;
    let auth = process::run(
        Command::new(exe)
            .current_dir(cwd)
            .args(["auth", "status", "--json"]),
        None,
        8,
        1024 * 1024,
    )?;
    let mut status = wire::parse(&auth.stdout).map_err(|_| Problem("login"))?;
    require(auth.code == Some(0) && status.flag("loggedIn"), "login")?;
    status.sort_all_objects();
    Ok(status.to_string())
}

fn model_tokens(usage: &Value) -> Tokens {
    Tokens::sum(
        usage
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .map(|row| {
                let mut spent =
                    Tokens::read(row, ["inputTokens", "cacheReadInputTokens", "outputTokens"]);
                spent.input += spent.cached + quota::count(&row["cacheCreationInputTokens"]);
                spent
            }),
    )
}

impl Session {
    fn control(&mut self, key: &str, request: Value, sink: &mut dyn Sink) -> Result<Value> {
        self.send(json!({"type":"control_request","request_id":key,"request":request}))?;
        loop {
            let mut m = self.receive(sink)?.ok_or(Problem("protocol"))?;
            if m["type"] == "control_response" && m["response"]["request_id"] == key {
                return Ok(m["response"].take());
            }
            self.claude_handle(&m, sink)?;
        }
    }
    fn claude_init(&mut self, sink: &mut dyn Sink) -> Result<Value> {
        let reply = self.control("init", json!({"subtype":"initialize","hooks":{}}), sink)?;
        require(reply["subtype"] == "success", "protocol")?;
        Ok(reply)
    }
    pub(super) fn claude_open(&mut self, sink: &mut dyn Sink) -> Result<Value> {
        // The session process is already starting. Ask for the login beside it.
        let cwd = self.cwd.clone();
        let (login, reply) = std::thread::scope(|scope| {
            let login = scope.spawn(|| account(&cwd));
            let reply = self.claude_init(sink);
            (login.join().unwrap_or(Err(Problem("login"))), reply)
        });
        if reply == Err(Problem("stale")) {
            return reply;
        }
        // Without a login, that is the reason for whatever else went wrong.
        self.signed_in(login?)?;
        let reply = reply?;
        self.start_meter();
        if self.opts.native && self.opts.metered {
            let ledger = self.control(
                "ledger",
                json!({"subtype":"get_usage","skip_behaviors":true}),
                sink,
            )?;
            if ledger["subtype"] == "success" {
                self.claude.ledger =
                    Some(model_tokens(&ledger["response"]["session"]["model_usage"]));
            }
        }
        let data = &reply["response"];
        let current = data["current_permission_mode"].as_str().unwrap_or("manual");
        if self.opts.proposing {
            require(
                matches!(current, "plan" | "manual" | "default"),
                "permission_mode",
            )?;
        } else if self.opts.mode == Mode::Ask {
            require(matches!(current, "manual" | "default"), "permission_mode")?;
        } else if self.opts.mode == Mode::Auto || current != "bypassPermissions" {
            // Only a successful explicit reply is evidence for auto mode.
            let mut accepted = None;
            for (mode, effective) in [("auto", Mode::Auto), ("default", Mode::Limited)] {
                let result = self.control(
                    &format!("mode-{mode}"),
                    json!({"subtype":"set_permission_mode","mode":mode}),
                    sink,
                )?;
                if result["subtype"] == "success" {
                    accepted = Some(effective);
                    break;
                }
            }
            self.effective = accepted.ok_or(Problem("permission_mode"))?;
        }
        let models = self.claude_models(data)?;
        self.claude_check_fast(data, sink)?;
        Ok(models)
    }
    pub(super) fn claude_submit(&mut self, prompt: &str) -> Result<()> {
        self.claude.status.clear();
        self.send(json!({"type":"user","message":{"role":"user","content":prompt}}))
    }
    pub(super) fn claude_quota(&mut self) -> Result<Value> {
        self.claude_init(&mut ())?;
        let data = self.control(
            "usage",
            json!({"subtype":"get_usage","skip_behaviors":true}),
            &mut (),
        )?;
        Ok(quota::claude(&data["response"]))
    }
    fn claude_tokens(&mut self, event: &Value, sink: &mut dyn Sink) -> Result<()> {
        let message = &event["message"];
        if event["type"] == "message_start" && message.is_object() {
            let usage = &message["usage"];
            let cached = quota::count(&usage["cache_read_input_tokens"]);
            let input = cached
                + quota::count(&usage["input_tokens"])
                + quota::count(&usage["cache_creation_input_tokens"]);
            self.claude.current = message["id"].to_string();
            self.claude.usage.insert(
                self.claude.current.clone(),
                Tokens {
                    input,
                    cached,
                    output: 0,
                },
            );
            self.context = input;
        } else if event["type"] == "message_delta"
            && let Some(total) = self.claude.usage.get_mut(&self.claude.current)
        {
            total.output = quota::count(&event["usage"]["output_tokens"]);
            self.context = total.input + total.output;
            let spent = Tokens::sum(self.claude.usage.values().copied());
            self.count(
                if self.opts.native {
                    spent.zip(self.spent, i64::max)
                } else {
                    spent
                },
                sink,
            )?;
        }
        Ok(())
    }
    fn check_limit(&mut self, m: &Value) -> Result<()> {
        match m.s("type") {
            "rate_limit_event" => {
                let info = &m["rate_limit_info"];
                self.claude.refused = info["status"] == "rejected";
                self.resets = if self.claude.refused {
                    quota::epoch(&info["resetsAt"]).unwrap_or(0.)
                } else {
                    0.
                };
            }
            "assistant" => {
                self.claude.refused = matches!(m.s("error"), "rate_limit" | "billing_error")
            }
            "result" if m.flag("is_error") => require(
                !self.claude.refused && m["api_error_status"] != 429,
                "usage_limit",
            )?,
            _ => (),
        }
        Ok(())
    }
    pub(super) fn claude_handle(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        let kind = m["type"].as_str().ok_or(Problem("protocol"))?;
        require(m["error"] != "authentication_failed", "login")?;
        if self.opts.native
            && kind != "control_request"
            && (nonempty(m.s("parent_tool_use_id")) || nonempty(m.s("agent_id")))
        {
            if self.started && kind == "user" {
                self.returned(m, sink)?;
            }
            return Ok(());
        }
        if kind == "control_response" && self.claude_fast_reply(m) {
            return Ok(());
        }
        self.check_limit(m)?;
        if let Some(value) = m.get("session_id") {
            let id = identifier(value)?;
            require(
                self.opts.session.is_empty() || self.opts.fork || self.opts.session == id,
                "resume",
            )?;
            if self.opts.session.is_empty() && self.started {
                sink.save_session(id)?;
            }
            self.opts.session = id.to_owned();
        }
        if kind == "control_request" {
            return self.approve(m, sink);
        }
        if !self.started {
            return Ok(());
        }
        self.claude_fast_event(m);
        if self.opts.native && matches!(kind, "stream_event" | "assistant") {
            self.claude.speaking = true;
            self.done = false;
            self.deadline = None;
        }
        match kind {
            "system" if self.opts.native => self.claude_follow(m, sink)?,
            "stream_event" => {
                let event = &m["event"];
                if self.opts.metered {
                    self.claude_tokens(event, sink)?;
                }
                if let Some(delta) = event["delta"].get("text") {
                    self.delta(delta, sink)?;
                }
            }
            "assistant" => {
                for item in m["message"]["content"]
                    .list()
                    .iter()
                    .filter(|v| v["type"] == "tool_use")
                {
                    let mut name = item.s("name").to_owned();
                    if self.opts.native && AGENT_TOOLS.contains(&name.as_str()) {
                        let title = item["input"].s(if name == "Workflow" {
                            "name"
                        } else {
                            "description"
                        });
                        if name == "Workflow" && !nonempty(title) {
                            self.claude
                                .unnamed
                                .insert(identifier(&item["id"])?.to_owned());
                            continue;
                        }
                        if nonempty(title) {
                            name = format!("{name}: {title}");
                        }
                    }
                    self.tool(&item["id"], &name, sink)?;
                }
            }
            "user" => self.returned(m, sink)?,
            "result" => self.finish(m, sink)?,
            _ => (),
        }
        Ok(())
    }

    fn returned(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        for item in m["message"]["content"]
            .list()
            .iter()
            .filter(|v| v["type"] == "tool_result")
        {
            let id = item.s("tool_use_id");
            let failed = item.flag("is_error");
            let tasks: Vec<_> = self
                .claude
                .calls
                .iter()
                .filter(|(_, call)| call.as_str() == id)
                .map(|(t, _)| t.clone())
                .collect();
            if !failed && tasks.iter().any(|t| self.claude.background.contains(t)) {
                continue;
            }
            for task in tasks {
                self.staff(&task, false, sink)?;
            }
            if self.claude.unnamed.contains(id) && !self.seen("tool", id) {
                self.tool(&json!(id), "Workflow", sink)?;
            }
            self.end_tool(id, Some(if failed { "failed" } else { "done" }), sink)?;
        }
        Ok(())
    }

    fn claude_follow(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        let id = m.s("task_id");
        match m.s("subtype") {
            "session_state_changed" => {
                self.claude.status = m.s("state").to_owned();
                if self.claude.status == "running" {
                    self.deadline = None;
                } else if self.claude.status == "idle" {
                    let gone: Vec<_> = self
                        .crew
                        .difference(&self.claude.background)
                        .cloned()
                        .collect();
                    for key in gone {
                        self.staff(&key, false, sink)?;
                    }
                }
                self.conclude();
            }
            "background_tasks_changed" => {
                let mut live = HashSet::new();
                for item in m["tasks"].as_array().ok_or(Problem("protocol"))? {
                    if CREW.contains(&item.s("task_type")) && !item.flag("ambient") {
                        live.insert(identifier(&item["task_id"])?.to_owned());
                    }
                }
                let gone: Vec<_> = self.claude.background.difference(&live).cloned().collect();
                for key in gone {
                    self.staff(&key, false, sink)?;
                }
                for key in &live {
                    self.staff(key, true, sink)?;
                }
                self.claude.background = live;
                self.conclude();
            }
            "task_started" if CREW.contains(&m.s("task_type")) && !m.flag("ambient") => {
                let call = m.s("tool_use_id");
                self.claude
                    .calls
                    .insert(identifier(&m["task_id"])?.to_owned(), call.to_owned());
                if m["is_backgrounded"] != false {
                    self.claude.background.insert(id.to_owned());
                }
                if m["task_type"] == "local_workflow" && nonempty(call) && !self.seen("tool", call)
                {
                    let title = m["workflow_name"]
                        .as_str()
                        .filter(|s| nonempty(s))
                        .unwrap_or(m.s("description"));
                    let name = if nonempty(title) {
                        format!("Workflow: {title}")
                    } else {
                        "Workflow".into()
                    };
                    self.tool(&m["tool_use_id"], &name, sink)?;
                }
                self.staff(id, true, sink)?;
            }
            "task_updated"
                if self.claude.calls.contains_key(id) && m["patch"].flag("is_backgrounded") =>
            {
                self.claude.background.insert(id.to_owned());
            }
            "task_notification" if self.claude.calls.contains_key(id) => {
                self.claude.reported |= self.claude.background.remove(id);
                self.staff(id, false, sink)?;
                let end = match m.s("status") {
                    "completed" => Some("done"),
                    "failed" => Some("failed"),
                    "stopped" => Some("stopped"),
                    _ => None,
                };
                self.end_tool(&self.claude.calls[id].clone(), end, sink)?;
            }
            _ => (),
        }
        Ok(())
    }
    fn conclude(&mut self) {
        if self.claude.speaking
            || self.answers.is_empty()
            || self.claude.status != "idle"
            || !self.claude.background.is_empty()
        {
            return;
        }
        self.done = !self.claude.reported && self.outbox.is_empty();
        if !self.done {
            self.deadline = Some(
                Instant::now() + Duration::from_secs(if self.outbox.is_empty() { 10 } else { 30 }),
            );
        }
    }

    fn approve(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        let req = &m["request"];
        let id = identifier(&m["request_id"])?;
        if !self.first("request", &m["request_id"], req)? {
            return Ok(());
        }
        require(self.started && !self.opts.session.is_empty(), "inactive")?;
        let mut allow = false;
        let mut values = req["input"].clone();
        if req["subtype"] == "can_use_tool" && values.is_object() {
            let tool = req.s("tool_name");
            if let Some(key) = req.get("tool_use_id") {
                identifier(key)?;
                require(self.first("control", key, req)?, "protocol")?;
            }
            if tool == "AskUserQuestion" {
                let items = input::forms(&values, input::Format::Claude)?;
                let mut replies = json!({});
                allow = true;
                for form in &items {
                    let Some(answer) = self.question(form, sink)? else {
                        allow = false;
                        break;
                    };
                    replies[&form.question] = json!(form.labels(&answer).join(", "));
                }
                values["answers"] = replies;
            } else if tool == "ExitPlanMode" && self.opts.proposing {
                // The CLI cannot grant itself write access. Only a new job
                // started by the user's DGL proposal decision can execute.
                if nonempty(values.s("plan")) {
                    self.submit_plan(&values["plan"])?;
                }
            } else if nonempty(tool)
                && values.as_object().is_some_and(|m| !m.is_empty())
                && !DENIED.contains(&tool)
            {
                allow = if AGENT_TOOLS.contains(&tool) {
                    self.opts.native
                } else {
                    self.permission(&json!({"tool":tool,"input":values}), sink)?
                };
            }
        }
        if !allow {
            self.end_tool(req.s("tool_use_id"), Some("declined"), sink)?;
        }
        let result = if allow {
            json!({"behavior":"allow","updatedInput":values})
        } else {
            json!({"behavior":"deny","message":"Declined"})
        };
        self.send(json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":result}}))?;
        if self.proposal.is_some() {
            self.done = true;
            self.listening = false;
            self.deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        Ok(())
    }
    fn finish(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        if self.opts.native {
            if let Some(before) = self.claude.ledger
                && m["modelUsage"].is_object()
            {
                self.count(model_tokens(&m["modelUsage"]).since(before), sink)?;
            }
        } else if self.opts.metered && m["usage"].is_object() && self.answers.is_empty() {
            let mut spent = Tokens::read(
                &m["usage"],
                ["input_tokens", "cache_read_input_tokens", "output_tokens"],
            );
            spent.input += spent.cached + quota::count(&m["usage"]["cache_creation_input_tokens"]);
            if self.context == 0 {
                // The sum of all requests is at least as large as the last one.
                self.context = spent.input + spent.output;
            }
            self.count(spent, sink)?;
        }
        require(!m.flag("is_error") && m["subtype"] == "success", "provider")?;
        if self.opts.native && m["num_turns"] == 0 && m.s("result").is_empty() {
            return Ok(());
        }
        if !m.s("result").is_empty() || !self.opts.native || self.answers.is_empty() {
            if !m.s("result").is_empty() {
                self.replace_text(&m["result"])?;
            }
            if nonempty(&self.text) {
                self.answers.push(self.text.clone());
            }
        }
        if self.opts.native && !self.claude.status.is_empty() {
            self.claude.speaking = false;
            self.claude.reported = false;
            self.conclude();
        } else {
            self.done = self.outbox.is_empty();
            if !self.done {
                self.deadline = Some(Instant::now() + Duration::from_secs(30));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_and_read_only_jobs_do_not_bypass_permissions() {
        assert_eq!(permission_mode(Mode::Yolo, true), "auto");
        assert_eq!(permission_mode(Mode::Yolo, false), "bypassPermissions");
        let mut opts = Options {
            mode: Mode::Yolo,
            read_only: true,
            native: true,
            ..Default::default()
        };
        opts.restrict(&capabilities("Claude"));
        assert_eq!(permission_mode(opts.mode, false), "manual");
        assert!(!opts.native);
    }
}
