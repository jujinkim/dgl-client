//! Codex app-server. Scope approvals to the thread, turn and item that produced them.
use super::*;
use std::process::Command;
mod fast;

pub(super) const QUOTA: &str = "account/rateLimits/read";
pub(super) const REQUESTS: [&str; 4] = [
    "item/commandExecution/requestApproval",
    "item/fileChange/requestApproval",
    "item/permissions/requestApproval",
    "item/tool/requestUserInput",
];
const REST: &str = "All agents you started have ended. Read what they report, check what changed and give the final answer. Do not start new agents for it.";
const HOOK_WAIT: Duration = Duration::from_secs(25);
const COMPACTION_WAIT: Duration = Duration::from_secs(300);

struct InitialCompaction {
    id: String,
    finished: bool,
}

#[derive(Default)]
pub(super) struct State {
    turn: String,
    fast: fast::Settings,
    resumed: bool,
    initial_compaction: Option<InitialCompaction>,
    items: HashMap<(String, String), Value>,
    buckets: Value,
    effort: Option<String>,
    before: HashMap<String, Tokens>,
    threads: HashMap<String, Tokens>,
    ended: HashMap<String, Option<&'static str>>,
    resting: bool,
    rests: usize,
    rest_until: Option<Instant>,
    past: HashSet<String>,
}
impl State {
    pub(super) fn new(opts: &Options) -> Self {
        let effort = opts.profile.s("effort");
        Self {
            resumed: !opts.session.is_empty(),
            effort: (!effort.is_empty()).then(|| effort.to_owned()),
            buckets: json!({}),
            ..Default::default()
        }
    }

    pub(super) fn compacting(&self) -> bool {
        self.initial_compaction
            .as_ref()
            .is_some_and(|c| !c.finished)
    }
}

pub(super) fn arguments(cmd: &mut Command, opts: &Options) {
    if opts.native {
        cmd.args(["app-server", "-c", "agents.enabled=true"]);
    } else {
        cmd.args([
            "app-server",
            "--disable",
            "multi_agent",
            "-c",
            "features.multi_agent_v2=false",
            "-c",
            "agents.enabled=false",
        ]);
    }
}

fn explicit_permissions(profile: &Value) -> bool {
    if !profile.only(&["network", "fileSystem"]) {
        return false;
    }
    let network = &profile["network"];
    let files = &profile["fileSystem"];
    if !network.is_null() && !(network.exact(&["enabled"]) && network.flag("enabled")) {
        return false;
    }
    if files.is_null() {
        return !network.is_null();
    }
    if !files.only(&["read", "write", "entries", "globScanMaxDepth"])
        || !files["globScanMaxDepth"].is_null()
    {
        return false;
    }
    let mut paths = false;
    for mode in ["read", "write"] {
        if files[mode].is_null() {
            continue;
        }
        let Some(values) = files[mode].as_array() else {
            return false;
        };
        if !values.iter().all(|v| v.as_str().is_some_and(nonempty)) {
            return false;
        }
        paths |= !values.is_empty();
    }
    if files["entries"].is_null() {
        return paths;
    }
    let Some(entries) = files["entries"].as_array() else {
        return false;
    };
    entries.iter().all(|entry| {
        let path = &entry["path"];
        entry.exact(&["access", "path"])
            && matches!(entry.s("access"), "read" | "write")
            && path.exact(&["type", "path"])
            && path["type"] == "path"
            && nonempty(path.s("path"))
    }) && (paths || !entries.is_empty())
}

fn limited(info: &Value) -> bool {
    info["responseTooManyFailedAttempts"]["httpStatusCode"] == 429
        || matches!(
            info.as_str(),
            Some(
                "usageLimitExceeded"
                    | "rateLimitExceeded"
                    | "apiKeySpendLimitExceeded"
                    | "projectSpendLimitExceeded"
                    | "organizationSpendLimitExceeded"
                    | "gatewaySpendLimitExceeded"
            )
        )
}
fn ended(state: &str) -> Option<&'static str> {
    match state {
        "completed" => Some("done"),
        "failed" => Some("failed"),
        "declined" => Some("declined"),
        "interrupted" => Some("stopped"),
        _ => None,
    }
}

impl Session {
    pub(super) fn codex_hello(&mut self, sink: &mut dyn Sink) -> Result<()> {
        self.rpc(
            "initialize",
            json!({"clientInfo":{"name":"dgl","title":"DGL","version":"1"},
            "capabilities":{"experimentalApi":true}}),
            sink,
        )?;
        self.send(json!({"method":"initialized"}))
    }
    pub(super) fn codex_open(&mut self, routes: &Value, sink: &mut dyn Sink) -> Result<Value> {
        self.codex_hello(sink)?;
        let account = self.rpc("account/read", json!({"refreshToken":false}), sink)?;
        require(nonempty(account["account"].s("type")), "login")?;
        self.signed_in(account["account"].to_string())?;
        self.start_meter();
        let entries = self.rpc("hooks/list", json!({"cwds":[self.cwd]}), sink)?;
        require(
            entries["data"].list().len() == 1 && !routes.list().is_empty(),
            "codex_hooks",
        )?;
        let mut enabled = HashSet::new();
        for hook in entries["data"][0]["hooks"].list() {
            if hook["handlerType"] != "command" {
                continue;
            }
            let route = json!([hook["eventName"], hook["command"]]);
            if routes.list().contains(&route) {
                require(
                    hook.flag("enabled") && matches!(hook.s("trustStatus"), "trusted" | "managed"),
                    "codex_hooks",
                )?;
                enabled.insert(route.to_string());
            }
        }
        require(enabled.len() == routes.list().len(), "codex_hooks")?;
        let mut models = json!({});
        let mut selected = Value::Null;
        let mut params = json!({});
        for _ in 0..32 {
            let page = self.rpc("model/list", params, sink)?;
            for item in page["data"].as_array().ok_or(Problem("protocol"))? {
                if item.flag("hidden") {
                    continue;
                }
                let Some(model) = item["model"].as_str() else {
                    continue;
                };
                let levels: Vec<_> = item["supportedReasoningEfforts"]
                    .list()
                    .iter()
                    .filter_map(|e| e["reasoningEffort"].as_str())
                    .collect();
                models[model] = json!(levels);
                if fast::supported(item) {
                    self.fast_models.insert(model.to_owned());
                } else {
                    self.fast_models.remove(model);
                }
                if self.opts.profile["model"] == model {
                    selected = item.clone();
                }
            }
            if page.s("nextCursor").is_empty() {
                break;
            }
            params = json!({"cursor":page["nextCursor"]});
        }
        let mut options = json!({"cwd":self.cwd});
        if !self.opts.profile.is_null() {
            matching(&self.opts.profile, &models)?;
            options["model"] = selected["model"].clone();
            if let Some(enabled) = self.opts.execution_fast()
                && let Some(tier) = fast::protocol(&selected)
            {
                self.codex.fast.tier = Some(tier);
                options["serviceTier"] = tier.value(enabled && fast::supported(&selected));
            }
            if self.opts.native && matches!(selected.s("multiAgentVersion"), "v2" | "v3") {
                options["config"] = json!({"features.multi_agent_v2":true});
            }
            if self.opts.native && models[selected.s("model")].list().contains(&json!("ultra")) {
                self.codex.effort = Some("ultra".into());
            }
        }
        let thread = self.codex_thread(options, sink)?;
        let id = identifier(&thread["thread"]["id"])?;
        require(
            self.opts.session.is_empty() || self.opts.fork || self.opts.session == id,
            "resume",
        )?;
        if !self.opts.profile.is_null()
            && self.codex.effort.is_none()
            && thread["reasoningEffort"] == "ultra"
        {
            self.codex.effort = selected["defaultReasoningEffort"]
                .as_str()
                .map(str::to_owned);
        }
        self.opts.session = id.to_owned();
        self.codex_fast_open(&thread, sink)?;
        Ok(models)
    }

    fn codex_thread(&mut self, mut options: Value, sink: &mut dyn Sink) -> Result<Value> {
        let method = if self.opts.session.is_empty() {
            options["ephemeral"] = json!(self.opts.fork || self.opts.profile.is_null());
            "thread/start"
        } else {
            options["threadId"] = json!(self.opts.session);
            if self.opts.fork {
                options.merge(json!({"ephemeral":true,"excludeTurns":true}));
                "thread/fork"
            } else {
                "thread/resume"
            }
        };
        let modes: &[Mode] = match self.opts.mode {
            Mode::Yolo => &[Mode::Yolo, Mode::Auto, Mode::Ask],
            Mode::Auto => &[Mode::Auto, Mode::Ask],
            _ => &[Mode::Ask],
        };
        for &mode in modes {
            let sandbox = if self.opts.read_only {
                "read-only"
            } else if mode == Mode::Yolo {
                "danger-full-access"
            } else {
                "workspace-write"
            };
            options.merge(json!({"sandbox":sandbox,"approvalPolicy":if mode==Mode::Yolo {"never"}else{"on-request"},
                "approvalsReviewer":if mode==Mode::Auto {"auto_review"}else{"user"}}));
            let thread = match self.rpc(method, options.clone(), sink) {
                Ok(t) => t,
                Err(Problem("provider" | "resume")) if mode != Mode::Ask => continue,
                Err(err) => return Err(err),
            };
            let policy = thread.s("approvalPolicy");
            let reviewer = thread.s("approvalsReviewer");
            let sandbox = thread["sandbox"].s("type");
            if self.opts.read_only {
                require(sandbox == "readOnly", "permission_mode")?;
            }
            if self.opts.mode != Mode::Ask {
                self.effective = if policy == "never" && sandbox == "dangerFullAccess" {
                    require(mode == Mode::Yolo, "permission_mode")?;
                    Mode::Yolo
                } else if policy == "on-request" && reviewer == "auto_review" {
                    Mode::Auto
                } else {
                    Mode::Limited
                };
            }
            return Ok(thread);
        }
        Err(Problem("permission_mode"))
    }

    fn begin(&mut self, prompt: &str, sink: &mut dyn Sink) -> Result<()> {
        let mut params = json!({"threadId":self.opts.session,
            "input":[{"type":"text","text":prompt,"text_elements":[]}],"effort":self.codex.effort});
        self.codex_fast_begin(&mut params, sink)?;
        // A thread can resume in Plan mode. Explicitly leave it for execution,
        // orchestration or a later ordinary request, even after a rejected plan.
        if self.opts.proposing || self.codex.resumed {
            params["collaborationMode"] = json!({
                "mode": if self.opts.proposing {"plan"} else {"default"},
                "settings":{"model": self.opts.profile["model"],
                    "reasoning_effort": self.codex.effort, "developer_instructions":null}
            });
        }
        let result = self.rpc("turn/start", params, sink)?;
        let turn = identifier(&result["turn"]["id"])?;
        require(
            !self.codex.past.contains(turn)
                && result
                    .get("threadId")
                    .is_none_or(|id| id == &self.opts.session),
            "protocol",
        )?;
        self.codex.turn = turn.to_owned();
        self.codex_fast_ready();
        self.publish_fast(sink)?;
        Ok(())
    }
    pub(super) fn codex_submit(&mut self, prompt: &str, sink: &mut dyn Sink) -> Result<()> {
        self.begin(prompt, sink)?;
        self.hook_deadline = Some(Instant::now() + HOOK_WAIT);
        Ok(())
    }
    pub(super) fn codex_steer(&mut self, seq: i64, text: &str) -> Result<()> {
        let id = format!("note-{}", uid());
        self.outbox.insert(id.clone(), seq);
        self.send(json!({"id":id,"method":"turn/steer","params":{"threadId":self.opts.session,"expectedTurnId":self.codex.turn,
            "input":[{"type":"text","text":text,"text_elements":[]}]}}))
    }
    pub(super) fn codex_quota(&mut self, data: &Value) -> Value {
        self.codex.buckets = if data["rateLimitsByLimitId"]
            .as_object()
            .is_some_and(|m| !m.is_empty())
        {
            data["rateLimitsByLimitId"].clone()
        } else {
            json!({"codex":data["rateLimits"]})
        };
        quota::codex(&self.codex.buckets)
    }
    fn scope(&self, p: &Value, completed: bool) -> Result<()> {
        let turn = if completed {
            p["turn"].s("id")
        } else {
            p.s("turnId")
        };
        require(
            !self.codex.turn.is_empty()
                && p["threadId"] == self.opts.session
                && turn == self.codex.turn,
            "protocol",
        )
    }
    // On resume Codex may need a model call to compact history before it runs
    // SessionStart. Keep waiting for proof without publishing any of these events.
    fn initial_compaction(&mut self, method: &str, p: &Value) -> Result<bool> {
        if self.hook_deadline.is_none() || !self.codex.resumed {
            return Ok(false);
        }
        if self.codex.compacting() {
            match method {
                // On a failed compact Codex may echo the input before reporting
                // the failure. Never treat this as a refusal permitting replay.
                "item/started" | "item/completed" if p["item"]["type"] == "userMessage" => {
                    return Ok(true);
                }
                "error" if p.flag("willRetry") => return Ok(true),
                "error" => return Err(Problem("provider")),
                "turn/completed" if p["turn"]["status"] == "failed" => {
                    return Err(Problem("provider"));
                }
                _ => (),
            }
        }
        if !matches!(method, "item/started" | "item/completed")
            || p["item"]["type"] != "contextCompaction"
        {
            return Ok(false);
        }
        let id = identifier(&p["item"]["id"])?;
        if let Some(first) = &mut self.codex.initial_compaction {
            require(first.id == id, "protocol")?;
            // Duplicates must never extend either deadline.
            if method == "item/completed" && !first.finished {
                first.finished = true;
                self.hook_deadline = Some(Instant::now() + HOOK_WAIT);
            }
        } else {
            require(method == "item/started", "protocol")?;
            self.codex.initial_compaction = Some(InitialCompaction {
                id: id.to_owned(),
                finished: false,
            });
            self.hook_deadline = Some(Instant::now() + COMPACTION_WAIT);
        }
        Ok(true)
    }
    fn foreign(&self, p: &Value) -> bool {
        nonempty(p.s("threadId")) && p["threadId"] != self.opts.session
    }

    pub(super) fn codex_request(
        &mut self,
        method: &str,
        p: &Value,
        sink: &mut dyn Sink,
    ) -> Result<Value> {
        if self.foreign(p) {
            require(
                self.opts.native && self.crew.contains(p.s("threadId")),
                "protocol",
            )?;
        } else {
            self.scope(p, false)?;
        }
        self.check_hook(true)?;
        let key = identifier(&p["itemId"])?;
        if method == "item/tool/requestUserInput" {
            let items = input::forms(p, input::Format::Codex)?;
            require(
                self.first("question", &p["itemId"], &p["questions"])?,
                "protocol",
            )?;
            let mut answers = json!({});
            for (form, q) in items.iter().zip(p["questions"].list()) {
                let answer = self.question(form, sink)?;
                let values = answer.as_ref().map(|a| form.labels(a)).unwrap_or_default();
                answers[q.s("id")] = json!({"answers":values});
            }
            return Ok(json!({"answers":answers}));
        }
        if method == "item/permissions/requestApproval" {
            let permissions = &p["permissions"];
            let allow = explicit_permissions(permissions)
                && self.first(method, &p["itemId"], p)?
                && self.permission(p, sink)?;
            return Ok(
                json!({"permissions":if allow {permissions.clone()}else{json!({})},"scope":"turn"}),
            );
        }
        let item = self
            .codex
            .items
            .get(&(p.s("threadId").to_owned(), key.to_owned()))
            .unwrap_or(&Value::Null);
        let mut details = p.clone();
        let mut valid = if method == "item/fileChange/requestApproval" {
            let changes = item["changes"].list();
            details["changes"] = item["changes"].clone();
            item["type"] == "fileChange"
                && !changes.is_empty()
                && changes.iter().all(|c| nonempty(c.s("path")))
        } else {
            let command = if p.s("command").is_empty() {
                item.s("command")
            } else {
                p.s("command")
            };
            details["command"] = json!(command);
            let network = &p["networkApprovalContext"];
            let concrete = if network.is_null() {
                nonempty(command) && item.get("command").is_none_or(|c| c == command)
            } else {
                nonempty(network.s("host")) && nonempty(network.s("protocol"))
            };
            concrete
                && item.get("type").is_none_or(|t| t == "commandExecution")
                && p.get("kind").is_none_or(|t| t == "command")
                && (p["additionalPermissions"].is_null()
                    || explicit_permissions(&p["additionalPermissions"]))
        };
        if !p["availableDecisions"].is_null() {
            valid &= p["availableDecisions"].list().contains(&json!("accept"));
        }
        let id = p
            .get("approvalId")
            .filter(|id| !id.is_null())
            .unwrap_or(&p["itemId"]);
        let allow = valid && self.first(method, id, p)? && self.permission(&details, sink)?;
        Ok(json!({"decision":if allow {"accept"}else{"decline"}}))
    }

    pub(super) fn codex_notice(
        &mut self,
        method: &str,
        p: &Value,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        if !self.started {
            return Ok(());
        }
        if matches!(
            method,
            "thread/tokenUsage/updated" | "account/rateLimits/updated"
        ) {
            if self.opts.metered {
                self.codex_meter(method, p, sink)?;
            }
        } else if self.foreign(p) {
            if self.opts.native {
                self.follow(method, p, sink)?;
            }
        } else if method == "thread/settings/updated" && p["threadId"] == self.opts.session {
            if p.get("turnId").is_none_or(|id| {
                id == &self.codex.turn && !self.codex.past.contains(self.codex.turn.as_str())
            }) {
                self.codex_fast_settings(&p["threadSettings"]);
            }
        } else if method == "turn/started" && self.codex.resting {
            require(p["threadId"] == self.opts.session, "protocol")?;
            let next = identifier(&p["turn"]["id"])?;
            if next == self.codex.turn || self.codex.past.contains(next) {
                return Ok(());
            }
            self.codex.past.insert(self.codex.turn.clone());
            self.codex.turn = next.to_owned();
            self.codex.resting = false;
            self.codex_fast_follow(sink)?;
            self.listening = self.opts.inbox;
        } else if !self.codex.past.contains(p.s("turnId"))
            && matches!(
                method,
                "item/agentMessage/delta"
                    | "item/plan/delta"
                    | "item/started"
                    | "item/completed"
                    | "turn/completed"
                    | "error"
            )
        {
            self.scope(p, method == "turn/completed")?;
            if self.initial_compaction(method, p)? {
                return Ok(());
            }
            self.check_hook(true)?;
            self.codex_event(method, p, sink)?;
        }
        Ok(())
    }
    fn remember(&mut self, p: &Value) -> Result<()> {
        let item = &p["item"];
        let key = (
            p.s("threadId").to_owned(),
            identifier(&item["id"])?.to_owned(),
        );
        require(
            self.codex.items.get(&key).is_none_or(|seen| seen == item),
            "protocol",
        )?;
        self.codex.items.insert(key, item.clone());
        Ok(())
    }
    fn follow(&mut self, method: &str, p: &Value, sink: &mut dyn Sink) -> Result<()> {
        let thread = identifier(&p["threadId"])?;
        match method {
            "item/started" if matches!(p["item"].s("type"), "fileChange" | "commandExecution") => {
                self.remember(p)?
            }
            "turn/started" => {
                self.codex.ended.remove(thread);
                self.staff(thread, true, sink)?;
            }
            "turn/completed" | "thread/closed" => {
                self.dismiss(thread, ended(p["turn"].s("status")), sink)?
            }
            _ => (),
        }
        Ok(())
    }
    fn recruit(&mut self, id: &Value, title: &str, sink: &mut dyn Sink) -> Result<()> {
        let thread = identifier(id)?;
        let key = format!("agent:{thread}");
        let name = if nonempty(title) {
            format!("Agent: {title}")
        } else {
            "Agent".into()
        };
        self.tool(&json!(key), &name, sink)?;
        if let Some(state) = self.codex.ended.get(thread) {
            self.end_tool(&key, *state, sink)
        } else {
            self.staff(thread, true, sink)
        }
    }
    fn dismiss(
        &mut self,
        thread: &str,
        state: Option<&'static str>,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        self.codex.ended.insert(thread.to_owned(), state);
        self.end_tool(&format!("agent:{thread}"), state, sink)?;
        self.staff(thread, false, sink)?;
        self.codex.rest_until = Some(Instant::now() + Duration::from_secs(1));
        Ok(())
    }
    pub(super) fn codex_forward(&mut self, sink: &mut dyn Sink) -> Result<()> {
        if self.codex.resting
            && self.crew.is_empty()
            && self.codex.rest_until.is_none_or(|t| Instant::now() >= t)
        {
            self.codex.resting = false;
            self.codex.rests += 1;
            self.codex.past.insert(self.codex.turn.clone());
            self.begin(REST, sink)?;
            self.listening = self.opts.inbox;
        }
        Ok(())
    }

    fn codex_meter(&mut self, method: &str, p: &Value, sink: &mut dyn Sink) -> Result<()> {
        if method == "account/rateLimits/updated" {
            let Some(data) = p["rateLimits"].as_object() else {
                return Ok(());
            };
            let key = p["rateLimits"]["limitId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("codex");
            if !self.codex.buckets[key].is_object() {
                self.codex.buckets[key] = json!({});
            }
            for (k, v) in data {
                if !v.is_null() {
                    self.codex.buckets[key][k] = v.clone();
                }
            }
            let limits = quota::codex(&self.codex.buckets);
            if !limits.list().is_empty() {
                sink.limits(&limits)?;
            }
        } else if let Ok(thread) = identifier(&p["threadId"])
            && (self.foreign(p) || p["turnId"] == self.codex.turn)
            && p["tokenUsage"]["total"].is_object()
            && p["tokenUsage"]["last"].is_object()
        {
            // Thread totals include every earlier turn of a resumed session.
            let [total, last] = ["total", "last"].map(|item| {
                Tokens::read(
                    &p["tokenUsage"][item],
                    ["inputTokens", "cachedInputTokens", "outputTokens"],
                )
            });
            if !self.foreign(p) {
                self.context = last.input + last.output;
            }
            let before = self
                .codex
                .before
                .entry(thread.to_owned())
                .or_insert_with(|| total.zip(last, i64::saturating_sub));
            self.codex
                .threads
                .insert(thread.to_owned(), total.since(*before));
            self.count(Tokens::sum(self.codex.threads.values().copied()), sink)?;
        }
        Ok(())
    }
    fn codex_event(&mut self, method: &str, p: &Value, sink: &mut dyn Sink) -> Result<()> {
        let item = &p["item"];
        match method {
            "item/agentMessage/delta" => self.delta(&p["delta"], sink)?,
            "item/plan/delta" if self.opts.proposing => self.delta(&p["delta"], sink)?,
            "item/started" => match item.s("type") {
                "subAgentActivity" => match item.s("kind") {
                    "started" => self.recruit(
                        &item["agentThreadId"],
                        item.s("agentPath").rsplit('/').next().unwrap_or_default(),
                        sink,
                    )?,
                    "interrupted" => {
                        self.dismiss(identifier(&item["agentThreadId"])?, Some("stopped"), sink)?
                    }
                    _ => (),
                },
                "collabAgentToolCall" => self.tool(
                    &item["id"],
                    item["tool"].as_str().unwrap_or("collabAgentToolCall"),
                    sink,
                )?,
                "agentMessage" | "userMessage" | "reasoning" | "plan" => (),
                name => {
                    if matches!(name, "fileChange" | "commandExecution") {
                        self.remember(p)?;
                    }
                    self.tool(&item["id"], item["command"].as_str().unwrap_or(name), sink)?;
                }
            },
            "item/completed" if self.opts.proposing && item["type"] == "plan" => {
                // A completed plan is authoritative, even if deltas or commentary differ.
                self.submit_plan(&item["text"])?;
            }
            "item/completed" if item["type"] == "agentMessage" => {
                let final_answer = item["phase"] == "final_answer";
                if final_answer || self.text.is_empty() {
                    self.replace_text(&item["text"])?;
                    if final_answer
                        && nonempty(&self.text)
                        && self.answers.last() != Some(&self.text)
                    {
                        self.answers.push(self.text.clone());
                    }
                }
            }
            "item/completed" => {
                if item["type"] == "collabAgentToolCall" && item["tool"] == "spawnAgent" {
                    let title = item
                        .s("prompt")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    for thread in item["receiverThreadIds"].list() {
                        self.recruit(thread, prefix(&title, 80), sink)?;
                    }
                }
                self.end_tool(item.s("id"), ended(item.s("status")).or(Some("done")), sink)?;
            }
            "error" => {
                let info = &p["error"]["codexErrorInfo"];
                require(info != "unauthorized", "login")?;
                require(p["willRetry"] != false || !limited(info), "usage_limit")?;
            }
            "turn/completed" => {
                self.codex_fast_end();
                let turn = &p["turn"];
                let info = &turn["error"]["codexErrorInfo"];
                require(info != "unauthorized", "login")?;
                require(
                    turn["status"] == "completed" || !limited(info),
                    "usage_limit",
                )?;
                require(turn["status"] == "completed", "provider")?;
                if !self.crew.is_empty() && self.codex.rests < 3 {
                    self.codex.resting = true;
                    self.listening = false;
                } else {
                    self.done = true;
                    if !self.outbox.is_empty() {
                        self.deadline = Some(Instant::now() + Duration::from_secs(10));
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permissions_must_show_concrete_scope_even_with_nullable_fields() {
        let path = json!({"type":"path","path":"/project/new.txt"});
        for p in [
            json!({}),
            json!({"network":{"enabled":1}}),
            json!({"fileSystem":{"write":"root"}}),
            json!({"network":null,"fileSystem":null}),
            json!({"fileSystem":{"entries":[{}]}}),
            json!({"fileSystem":{"entries":null,"globScanMaxDepth":null}}),
            json!({"fileSystem":{"entries":false,"write":["file"]}}),
            json!({"fileSystem":{"globScanMaxDepth":2,"write":["file"]}}),
            json!({"fileSystem":{"entries":[{"access":"write","path":path,"extra":true}]}}),
            json!({"fileSystem":{"entries":[{"access":"read","path":{"path":"f","type":"path","extra":true}}]}}),
        ] {
            assert!(!explicit_permissions(&p));
        }
        for p in [
            json!({"network":{"enabled":true},"fileSystem":null}),
            json!({"fileSystem":{"read":null,"write":["/project/new.txt"],"entries":null}}),
            json!({"fileSystem":{"entries":[{"access":"read","path":path}],"globScanMaxDepth":null}}),
        ] {
            assert!(explicit_permissions(&p));
        }
    }
}
