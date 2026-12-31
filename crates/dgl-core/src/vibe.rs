//! Per-connection, opt-in Vibe channel. Chat never enters State, completions or sync.
mod archive;
mod import;
mod markdown;
pub use markdown::{VibeAlignment, VibeBlock, VibeColumn, VibeSpan, preview_link};
mod model;
pub use model::*;
mod notice;
pub use notice::{VibeChat, VibeQuestions, chat_key};
mod preview;
mod progress;
// Both ends validate the same wire format, without linking the host's SQLite runtime.
#[path = "../../dgl-vibe/src/question.rs"]
mod question;
pub use question::{Choice, QuestionAnswer, QuestionForm};
mod request;
pub use request::{MAX_FALLBACKS, aside};
#[path = "../../dgl-vibe/src/role.rs"]
mod role;
pub use role::{valid_name as valid_role_name, valid_prompt as valid_role_prompt};
mod timing;
mod usage;
use crate::i18n::t;

use crate::{
    Error, Result,
    agent::{self, Observer},
    connection::{Action, Connection, State},
    transport::Transport,
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

mod runner;
pub use runner::VibeRunner;

fn error(value: &str) -> &str {
    match value {
        "" => "",
        "missing" => t("vibe.missing"),
        "old" => t("vibe.old"),
        "runner_failed" => t("vibe.runner_failed"),
        "runner_missing" => t("vibe.runner_missing"),
        "runner_unsupported" => t("vibe.runner_unsupported"),
        "version_failed" => t("agent.version_failed"),
        "version_timeout" => t("agent.version_timeout"),
        "version_timeout_macos" => t("agent.version_timeout_macos"),
        "first_launch" => t("vibe.first_launch"),
        "inspection" => t("agent.error.integration_check_failed"),
        "config" | "setup_config" => t("agent.error.config_unreadable"),
        "json" | "setup_json" => t("agent.error.config_json"),
        "symlink" | "setup_symlink" => t("agent.error.config_symlink"),
        "setup_changed" | "setup_unsupported" => t("vibe.setup_changed"),
        "setup_locked" => t("agent.error.setup_locked"),
        "setup_python" => t("agent.error.python_version"),
        "setup_failed" => t("vibe.setup_failed"),
        "installer" => t("vibe.installer"),
        "update_failed" => t("vibe.update_failed"),
        "codex_hooks" => t("vibe.codex_hooks"),
        "codex_session" | "agy_session" => t("vibe.turn_hook"),
        "permission_mode" => t("vibe.permission_mode"),
        "inactive" | "unchecked" => t("vibe.unchecked"),
        "hook" => t("vibe.hook_missing"),
        "repair" => t("vibe.hook_repair"),
        "helper" => t("vibe.helper_repair"),
        "hooks_disabled" => t("vibe.hooks_disabled"),
        "startup_hook" => t("vibe.startup_hook"),
        "login" => t("vibe.login"),
        "model" => t("vibe.model_error"),
        "no_models" => t("vibe.no_models"),
        "path" => t("vibe.path_error"),
        "owner" | "mux" => t("vibe.owner"),
        "conflict" | "git" => t("vibe.conflict"),
        "busy" => t("vibe.busy"),
        "duplicate" => t("vibe.duplicate"),
        "stale" => t("vibe.stale"),
        "interrupted" => t("vibe.interrupted"),
        "uncertain" => t("vibe.uncertain"),
        "protocol" => t("vibe.protocol"),
        "provider" => t("vibe.provider_error"),
        "usage_limit" => t("vibe.usage_limit"),
        "resume" => t("vibe.resume_error"),
        "timeout" => t("vibe.timeout"),
        "review_timeout" => t("vibe.review_timeout"),
        "review_conflict" => t("vibe.review_conflict"),
        "transport" => t("vibe.transport"),
        "plan" => t("vibe.plan_error"),
        "changed" => t("vibe.changed"),
        "unsupported" => t("editor.unsupported"),
        "large" => t("vibe.large"),
        _ => t("vibe.error"),
    }
}

fn localize_agent(agent: &mut VibeAgent) {
    if agent.config.is_object() {
        agent::localize_config(&mut agent.config);
    }
    let code = agent.error.as_deref().unwrap_or_default();
    // A valid preview is required for removal, even if the CLI is now
    // missing. Offer installation or repair only when it can help.
    agent.can_install = !agent.active
        && agent.token.is_some()
        && !agent.version.is_empty()
        && matches!(
            code,
            "" | "hook" | "repair" | "helper" | "startup_hook" | "codex_session" | "agy_session"
        );
    agent.error = agent.error.as_deref().map(|code| {
        if matches!(
            code,
            "version_timeout" | "version_timeout_macos" | "version_failed"
        ) && let Some(cli) = agent::Agent::ALL
            .iter()
            .find(|cli| cli.key() == agent.agent)
        {
            let command = format!("{} --version", cli.key().to_ascii_lowercase());
            return if code == "version_timeout_macos" {
                crate::tr!("vibe.version_check_mac", command)
            } else {
                crate::tr!("vibe.version_check", command)
            };
        }
        match code {
            // Older runners cached "protocol" even before a version was read.
            "protocol" if agent.version.is_empty() && agent.path.is_empty() => error("inspection"),
            "hook" if agent.installed => error("repair"),
            "provider" | "interrupted" => t("vibe.setup_session"),
            _ => error(code),
        }
        .into()
    });
}

pub fn profile_label(v: &Value) -> String {
    ["agent", "model", "effort"]
        .iter()
        .filter_map(|k| v[k].as_str().filter(|s| !s.is_empty()))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn moved(body: &str) -> Option<String> {
    let e: Value = serde_json::from_str(body).ok()?;
    let (from, to) = (e["from"].as_str()?, profile_label(&e["to"]));
    let reason = e["reason"].as_str()?;
    // Nobody takes over. The request goes on without this role.
    if let Some(role) = e["role"].as_str() {
        return Some(crate::tr!("vibe.role_left_out", role, from, error(reason)));
    }
    Some(match reason {
        "usage_limit" => crate::tr!("vibe.fallback_limit", from, to),
        code => crate::tr!("vibe.fallback_skip", from, to, error(code)),
    })
}

/// A plan's approval states its size. Every other approval keeps the text of the agent.
fn localize_approval(kind: &str, body: &mut String) {
    if kind == "proposal" {
        // The plan itself is the message above. Only two CLIs promise not to write while planning.
        let details: Value = serde_json::from_str(body).unwrap_or_default();
        let files: Vec<_> = details["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        *body = if files.is_empty() {
            t("vibe.proposal_ready").into()
        } else {
            crate::tr!("vibe.proposal_changed", files.join(", "))
        };
        return;
    }
    if matches!(kind, "plan" | "limit")
        && let Ok(size) = serde_json::from_str::<Value>(body)
        && let (Some(tasks), Some(total), Some(parallel)) = (
            size["tasks"].as_u64(),
            size["total"].as_u64(),
            size["parallel"].as_u64(),
        )
    {
        *body = crate::tr!("vibe.plan_size", tasks, total, parallel);
        if let Some((mode, tasks)) = model::yolo_cap(&size["cap"]) {
            body.push('\n');
            body.push_str(&match mode {
                "block" => crate::tr!("vibe.cap_over_block", tasks),
                _ => crate::tr!("vibe.cap_over_warn", tasks),
            });
        }
    }
}

// Only localize runner status codes and empty decision receipts on the view
// copy. Provider output and user answers must stay verbatim, even on replay.
fn localize_event(kind: &str, state: &str, body: &mut String) {
    let text = match kind {
        "failed" => error(body),
        "reply" if state == "failed" => error(body),
        // The runner counts the tasks. None means that the main agent does the work itself.
        "plan" => {
            match body.parse::<u32>() {
                Ok(0) => *body = t("vibe.plan_direct").into(),
                Ok(n) => *body = crate::tr!("vibe.plan_split", n),
                Err(_) => (),
            }
            return;
        }
        "fallback" => {
            if let Some(text) = moved(body) {
                *body = text;
            }
            return;
        }
        // The CLI or the host refused the requested permission mode.
        "mode" => t(match body.as_str() {
            "auto" => "vibe.mode_auto",
            "edits" => "vibe.mode_edits",
            _ => "vibe.mode_limited",
        }),
        // Beyond the cap of a YOLO request the runner adds how many tasks it allows.
        "approved" | "declined" if state == "timeout" => {
            *body = match (kind, body.parse::<u32>()) {
                ("approved", Ok(cap)) => crate::tr!("vibe.cap_approved", cap),
                (_, Ok(cap)) => crate::tr!("vibe.cap_declined", cap),
                ("approved", _) => t("vibe.timeout_approved").into(),
                _ => t("vibe.timeout_declined").into(),
            };
            return;
        }
        "approved" if body.is_empty() => t("vibe.approved"),
        "declined" if body.is_empty() => t("vibe.declined"),
        _ => return,
    };
    *body = text.into();
}

/// The runner's codes in what a conversation shows, in the language of this device.
fn localize(state: &mut VibeHostOverview) {
    for task in &mut state.tasks {
        task.error = error(&task.error).into();
        // Keep the durable stopped state for old clients and restart logic.
        // The two views use this label only when the scheduler omitted a job.
        task.skipped = match (task.status.as_str(), task.skipped.as_str()) {
            ("stopped", "blocked") => format!("{} · blocked", t("vibe.parents")),
            ("stopped", "agreement") => format!("{} · agreement", t("vibe.discussion")),
            ("stopped", "dependency_failed") => t("vibe.dependency_failed").into(),
            _ => String::new(),
        };
    }
    for a in &mut state.approvals {
        localize_approval(&a.kind, &mut a.body);
    }
    for event in state.events.iter_mut().chain(&mut state.home_events) {
        localize_event(&event.kind, &event.state, &mut event.body);
        if event.kind == "sequential" {
            let label = t("vibe.sequential");
            let reason = event
                .exchange
                .as_ref()
                .map(|x| x.reason.as_str())
                .unwrap_or_default();
            let reason = if reason.is_empty() {
                String::new()
            } else {
                format!(" · {reason}")
            };
            event.body = format!("{label}{reason}\n{}", event.body);
        }
    }
    for message in &mut state.messages {
        localize_event(&message.role, &message.state, &mut message.body);
    }
}

fn cursor(events: &[VibeEvent]) -> Result<u64> {
    events
        .iter()
        .rev()
        .find(|e| e.more_before)
        .map(|e| e.seq)
        .ok_or(Error::InvalidArgument)
}

// A live page can advance past the old tail between polls. Each unjoined
// range keeps its own exclusive cursor, so paging can also fill those gaps.
fn merge_page(
    old: &[VibeEvent],
    page: &mut Vec<VibeEvent>,
    before: Option<u64>,
    more: bool,
) -> bool {
    let end = before.map_or(old.len(), |n| old.partition_point(|e| e.seq < n));
    page.retain(|e| before.is_none_or(|n| e.seq < n));
    page.sort_by_key(|e| e.seq);
    page.dedup_by_key(|e| e.seq);
    let mut start = 0;
    if more && let Some(first) = page.first() {
        start = old[..end].partition_point(|e| e.seq < first.seq);
    }
    for (i, event) in page.iter_mut().enumerate() {
        let previous = old[start..end]
            .binary_search_by_key(&event.seq, |e| e.seq)
            .ok()
            .map(|j| &old[start + j]);
        event.more_before = i == 0 && more && previous.is_none_or(|e| e.more_before);
        if event.truncated
            && let Some(full) = previous
            && !full.truncated
            && event.project == full.project
            && event.conversation == full.conversation
            && full.body.starts_with(&event.body)
        {
            event.body.clone_from(&full.body);
            event.truncated = false;
        }
    }
    page.splice(..0, old[..start].iter().cloned());
    let boundary = page.len();
    page.extend_from_slice(&old[end..]);
    if let Some(first) = page.get_mut(boundary) {
        first.more_before = false;
    }
    page.iter().any(|e| e.more_before)
}

fn home_read(q: &Value) -> bool {
    matches!(q["op"].as_str(), Some("homeBody" | "homeOlder"))
}

// If the first event of a page was deleted, the next one becomes its cursor.
fn remove_home_events(state: &mut VibeHostOverview, remove: impl Fn(&VibeEvent) -> bool) -> bool {
    let before = state.home_events.len();
    let mut carry = false;
    state.home_events.retain_mut(|e| {
        e.more_before |= carry;
        let removed = remove(e);
        carry = removed && e.more_before;
        !removed
    });
    state.home_older = cursor(&state.home_events).is_ok();
    before != state.home_events.len()
}

#[derive(Default)]
struct Board {
    previews: Vec<preview::Preview>,
    snapshot: VibeHostOverview,
    version: u64,
    generation: Option<u64>,
    runner: Option<VibeRunner>,
    // Keep failures across reconnects. Only a verified start resets automatic eligibility.
    install_attempted: bool,
    requested: Option<Instant>,
    /// A lease of its own: notices need the next question while no workspace is open.
    followed: Option<Instant>,
    questions: Option<Arc<VibeQuestions>>,
    pending: Option<Value>,
    references: Option<VibeReferences>,
    folders: Option<VibeFolders>,
    archived_chats: Option<VibeArchivedChats>,
    summary: bool,
    detail_ready: bool,
    clock_offset_ms: i64,
    reading_home: bool,
    home_error: String,
    busy: bool,
    busy_agent: String,
    busy_op: String,
    error: String,
    selected_tasks: std::collections::BTreeMap<String, String>,
}
impl Board {
    fn changed(&mut self) {
        self.version += 1;
    }
    fn subscribed(&self) -> bool {
        self.requested
            .is_some_and(|t| t.elapsed() < Duration::from_secs(if self.summary { 7 } else { 4 }))
    }
    /// Whether the request was made for what is here now. A streaming answer changes the version
    /// every second, which says nothing about a message to that same chat or about stopping that run.
    fn current(&self, version: u64, input: &Value) -> bool {
        let s = &self.snapshot;
        let recent = self
            .version
            .checked_sub(version)
            .is_some_and(|steps| steps <= 16);
        let named = match input["op"].as_str() {
            Some("send") => {
                input["project"] == s.project
                    && input["conversation"] == s.conversation
                    && !s.conversation.is_empty()
            }
            Some("stop") => input["run"] == s.run,
            _ => false,
        };
        version == self.version || (recent && s.running() && named)
    }
    fn scope(&self) -> Value {
        let s = &self.snapshot;
        let task = self
            .selected_tasks
            .get(&s.conversation)
            .map_or("", String::as_str);
        let mut q = json!({"op":"snapshot","project":s.project,"conversation":s.conversation,"task":task,"summary":self.summary});
        // Terminal measurements are immutable. A new run will opt in on the
        // next poll, and explicit selections always request their own data.
        if !s.timing.as_ref().is_some_and(|timing| timing.complete) {
            timing::request(&mut q);
        }
        q
    }
    fn prepare(&self, input: &Value) -> Result<Value> {
        if input["op"] == "install" {
            return self.prepare_install(input);
        }
        if input["op"] == "archivedChats" {
            // Home and detail both know the projects of this host. Neither
            // needs to select the target or request a chat snapshot.
            if !self.subscribed() || self.generation.is_none() {
                return Err(Error::NotReady);
            }
            return self.snapshot.prepare(input);
        }
        if self.summary
            && matches!(
                input["op"].as_str(),
                Some("autoArchive" | "archive" | "fast")
            )
        {
            return Err(Error::NotReady);
        }
        if input["op"] == "importSession" {
            // Only accept a path offered by this connection's last tmux lookup.
            let page = self
                .folders
                .as_ref()
                .filter(|f| !f.loading && !f.failed && input["preview"] == f.id)
                .ok_or(Error::StaleGeneration)?;
            let tmux = page.tmux.as_ref().ok_or(Error::StaleGeneration)?;
            let path = input["path"].as_str().ok_or(Error::InvalidArgument)?;
            if !self.snapshot.installed
                || self.summary
                || input["confirmed"] != true
                || input.as_object().is_none_or(|q| q.len() != 4)
                || path.is_empty()
                || (path != page.path && path != tmux.root)
            {
                return Err(Error::InvalidArgument);
            }
            return Ok(
                json!({"op":"importSession","tmux":tmux,"cwd":page.path,"discover":true,
                "path":path,"confirmed":true}),
            );
        }
        // A summary can display cached chat rows across a reconnect, but it
        // does not refresh their approvals, revisions or terminal directory.
        if !self.detail_ready
            && !home_read(input)
            && !matches!(
                input["op"].as_str(),
                Some("snapshot" | "install" | "sessionFolder" | "usage")
            )
        {
            return Err(Error::NotReady);
        }
        let mut q = self.snapshot.prepare(input)?;
        // Home refreshes the quota too, but never the selected chat.
        if input["op"] == "usage" && self.summary {
            q["summary"] = true.into();
        }
        // Enable discovery on foreground visits only. Pagination, previews and
        // the periodic subscription use snapshots too and must stay read-only.
        if input["op"] == "register"
            || (input["op"] == "snapshot"
                && input["project"].as_str().is_some_and(|p| !p.is_empty()))
        {
            q["discover"] = true.into();
        }
        // Every action can return a new snapshot. Keep the selected report in
        // that response too, without changing the target of an assignment.
        if q.get("task").is_none()
            && q["latest"] != true
            && let Some(chat) = q["conversation"].as_str()
            && let Some(task) = self.selected_tasks.get(chat)
        {
            q["resultTask"] = task.clone().into();
        }
        timing::request(&mut q);
        Ok(q)
    }
    fn invalidate(&mut self) {
        self.previews.clear();
        self.generation = None;
        self.runner = None;
        self.detail_ready = false;
        self.snapshot.timing = None;
        self.snapshot.fast.clear();
        self.snapshot.ack.clear();
        self.snapshot.checking_agents.clear();
        self.snapshot.checking_usage.clear();
        if self.busy {
            self.error = "uncertain".into();
        }
        self.busy = false;
        self.reading_home = false;
        self.home_error.clear();
        self.pending = None;
        self.references = None;
        self.folders = None;
        self.archived_chats = None;
        self.changed();
    }
    fn accept_folders(&mut self, reply: Value, request: &Value, generation: u64) {
        let Some(result) = &mut self.folders else {
            return;
        };
        if !result.loading
            || request["id"] != result.id
            || self.generation != Some(generation)
            || self.summary
        {
            return;
        }
        result.loading = false;
        result.failed = true;
        if reply["installed"] == true
            && reply.get("error").is_none()
            && reply["page"].as_u64() == Some(request["page"].as_u64().unwrap_or_default())
            && reply["entries"]
                .as_array()
                .is_some_and(|items| items.len() <= 100)
            && let Ok(page) = serde_json::from_value::<VibeFolders>(reply)
            && !page.path.is_empty()
            && !page.path.contains(char::is_control)
            && !page.parent.contains(char::is_control)
            && match &page.tmux {
                Some(target) => {
                    request["op"] == "sessionFolder"
                        && request["session"] == target.session
                        && request["name"] == target.name
                        && !target.token.is_empty()
                        && !target.root.contains(char::is_control)
                }
                None => request["op"] == "folders",
            }
            && page.entries.iter().all(|e| {
                !e.name.is_empty()
                    && !e.path.is_empty()
                    && !e.name.contains(char::is_control)
                    && !e.path.contains(char::is_control)
            })
        {
            *result = VibeFolders {
                id: result.id.clone(),
                loading: false,
                failed: false,
                ..page
            };
        }
        self.changed();
    }
    fn accept_references(&mut self, reply: Value, request: &Value, generation: u64) {
        let Some(result) = &mut self.references else {
            return;
        };
        if !result.loading
            || request["id"] != result.id
            || self.generation != Some(generation)
            || request["project"] != self.snapshot.project
            || self.summary
        {
            return;
        }
        result.loading = false;
        result.failed = true;
        if reply["installed"] == true
            && reply["project"] == self.snapshot.project
            && reply.get("error").is_none()
            && let Some(paths) = reply["paths"].as_array()
            && paths.len() <= 20_000
        {
            result.paths = paths
                .iter()
                .filter_map(Value::as_str)
                .filter(|p| *p != "." && model::valid_path(p))
                .map(str::to_owned)
                .collect();
            result.truncated = reply["truncated"] == true;
            result.failed = false;
        }
        self.changed();
    }
    fn accept_home(&mut self, reply: Value, request: &Value) -> Result<()> {
        let state = &mut self.snapshot;
        self.reading_home = false;
        self.home_error = reply["error"].as_str().unwrap_or_default().into();
        if reply["installed"] != true {
            self.home_error = "runner_missing".into();
        } else if self.home_error.is_empty() {
            let mut events: Vec<VibeEvent> =
                serde_json::from_value(reply["events"].clone()).map_err(|_| Error::Protocol)?;
            if request["op"] == "homeOlder" {
                state.home_older = merge_page(
                    &state.home_events,
                    &mut events,
                    request["before"].as_u64(),
                    reply["homeOlder"] == true,
                );
                state.home_events = events;
            } else {
                let requested = request["seqs"].as_array().ok_or(Error::Protocol)?;
                let missing = reply["missing"].as_array().ok_or(Error::Protocol)?;
                let mut progress = false;
                for full in events {
                    if requested.iter().any(|n| *n == full.seq)
                        && let Ok(i) = state.home_events.binary_search_by_key(&full.seq, |e| e.seq)
                    {
                        let e = &mut state.home_events[i];
                        if e.truncated
                            && e.project == full.project
                            && e.conversation == full.conversation
                            && full.body.starts_with(&e.body)
                        {
                            e.body = full.body;
                            e.truncated = false;
                            progress = true;
                        }
                    }
                }
                if !missing.is_empty() {
                    progress |= remove_home_events(state, |e| {
                        missing.iter().any(|n| *n == e.seq && requested.contains(n))
                    });
                }
                if !progress {
                    self.home_error = "stale".into();
                }
            }
        }
        self.changed();
        Ok(())
    }
    // Only an unsolicited snapshot can establish a generation. A queued command
    // must come back on its own channel with the runner's matching receipt.
    fn receive(&mut self, reply: Value, request: &Value, generation: u64) -> Result<()> {
        if self.generation.is_some_and(|g| g != generation)
            || (self.generation.is_none() && request.get("id").is_some())
        {
            return Err(Error::StaleGeneration);
        }
        if request["op"] == "archivedChats" {
            // A bad receipt fails only this read. It cannot invalidate a draft's ack.
            self.accept_archived_chats(reply, request);
            return Ok(());
        }
        if reply.get("requestId") != request.get("id") {
            return Err(Error::Protocol);
        }
        if request["op"] == "fast"
            && reply["error"].as_str().unwrap_or_default().is_empty()
            && (reply["project"] != request["project"]
                || reply["conversation"] != request["conversation"]
                || reply["fast"][request["agent"].as_str().ok_or(Error::Protocol)?]["enabled"]
                    != request["enabled"])
        {
            return Err(Error::Protocol);
        }
        if request["op"] == "save" && reply["error"].as_str().unwrap_or_default().is_empty() {
            let doc = &reply["detail"]["document"];
            if reply["project"] != request["project"]
                || doc["file"] != request["name"]
                || doc["text"] != request["text"]
                || doc["revision"].as_str().is_none_or(str::is_empty)
            {
                return Err(Error::Protocol);
            }
        }
        self.accept(reply, request, generation)
    }
    fn accept(&mut self, mut reply: Value, request: &Value, generation: u64) -> Result<()> {
        if matches!(request["op"].as_str(), Some("folders" | "sessionFolder")) {
            self.accept_folders(reply, request, generation);
            return Ok(());
        }
        if request["op"] == "references" {
            self.accept_references(reply, request, generation);
            return Ok(());
        }
        if !reply["installed"].is_boolean() {
            return Err(Error::Protocol);
        }
        if home_read(request) {
            return self.accept_home(reply, request);
        }
        // A quota refresh has a receipt but, like a poll, it changes nothing.
        let action = request["id"].is_string() && request["op"] != "usage";
        let fail = reply["error"].as_str().unwrap_or_default();
        if !fail.is_empty() && request["op"] == "questions" {
            // Nobody asked for this read, so nobody is told that it failed.
            return Ok(());
        }
        if !fail.is_empty() {
            self.error = fail.into();
            if reply.get("projects").is_none() {
                if action {
                    self.busy = false;
                }
                self.changed();
                return Ok(());
            }
        } else if action || matches!(self.error.as_str(), "transport" | "owner") {
            self.error.clear();
        }
        // The optional extension must never make a valid chat fail to decode.
        let metrics = reply.as_object_mut().and_then(|r| r.remove("metrics"));
        let workspaces_known = reply["workspaces"].is_array();
        let mut state: VibeHostOverview =
            serde_json::from_value(reply).map_err(|_| Error::Protocol)?;
        if state.installed {
            self.questions = Some(Arc::new(state.questions()));
        }
        // The workspace is closed. Its snapshot stays invalid until it asks for a new one.
        if request["op"] == "questions" {
            return Ok(());
        }
        state.ack.clear();
        let moved = self.snapshot.project != state.project
            || self.snapshot.conversation != state.conversation;
        if !moved && state.seq < self.snapshot.seq && state.installed {
            return Err(Error::StaleGeneration);
        }
        let detail_ready = request["summary"] != true && state.installed;
        let preview = if detail_ready {
            self.take_preview(&state)?
        } else {
            None
        };
        if self.archived_chats.as_ref().is_some_and(|page| {
            !state.installed
                || !state.projects.iter().any(|p| p.id == page.project)
                || (request["project"] == page.project
                    && matches!(request["op"].as_str(), Some("archive" | "delete")))
        }) {
            self.clear_archived_chats();
        }
        let prior = &self.snapshot;
        if detail_ready {
            if request["metrics"] == true {
                if let Some(metrics) = metrics {
                    state.timing = timing::project(&state, &metrics, workspaces_known);
                    self.clock_offset_ms = timing::clock_offset(&metrics);
                }
            } else if !moved
                && prior.run == state.run
                && prior.status == state.status
                && prior.tasks.len() == state.tasks.len()
                && prior
                    .tasks
                    .iter()
                    .zip(&state.tasks)
                    .all(|(a, b)| a.id == b.id && a.status == b.status)
                && prior.workspaces == state.workspaces
            {
                state.timing.clone_from(&prior.timing);
            }
        }
        if !state.installed {
            self.selected_tasks.clear();
        } else if detail_ready {
            if request["op"] == "delete" && state.error.is_empty() {
                self.selected_tasks.remove(&prior.conversation);
            }
            if self
                .selected_tasks
                .get(&state.conversation)
                .is_some_and(|id| !state.tasks.iter().any(|task| task.id == *id))
            {
                self.selected_tasks.remove(&state.conversation);
            }
        }
        if moved || !state.installed || self.generation != Some(generation) {
            self.references = None;
        }
        if !state.installed {
            self.folders = None;
        }
        if action {
            self.busy = false;
            if state.error.is_empty() && state.installed {
                state.ack = request["id"].as_str().unwrap().to_owned();
            }
            if let Some(task) = request["task"].as_str()
                && state.error.is_empty()
            {
                if task.is_empty() {
                    self.selected_tasks.remove(&state.conversation);
                } else if state.tasks.iter().any(|t| t.id == task) {
                    self.selected_tasks
                        .insert(state.conversation.clone(), task.to_owned());
                }
            }
        } else if !moved {
            state.ack = prior.ack.clone();
        }
        if request["summary"] == true && state.installed {
            // Keep seq for rejecting stale runner replies. Only a detail read
            // can advance the sequence of the cached chat, including while busy.
            state.cached_detail_seq = Some(if moved { 0 } else { prior.detail_seq() });
            // A project can disappear while Home is open. Its replacement's
            // cross-project previews must never be interpreted as chat messages.
            state.home_events = std::mem::take(&mut state.events);
            state.home_older = merge_page(
                &prior.home_events,
                &mut state.home_events,
                None,
                state.home_older,
            );
            if !moved {
                state.events = prior.events.clone();
                state.older = prior.older;
                state.target = prior.target.clone();
                state.messages = prior.messages.clone();
                state.conversations = prior.conversations.clone();
                state.agents = prior.agents.clone();
                state.checking_agents = prior.checking_agents.clone();
                state.tasks = prior.tasks.clone();
                state.approvals = prior.approvals.clone();
                state.decision = prior.decision.clone();
                state.review_task = prior.review_task.clone();
                state.review_reason = prior.review_reason.clone();
                state.applying = prior.applying;
                state.workspaces = prior.workspaces.clone();
                state.git = prior.git.clone();
                state.run = prior.run.clone();
                state.status = prior.status.clone();
            }
        } else {
            if state.installed {
                state.home_events = prior.home_events.clone();
                state.home_older = prior.home_older;
                if request["op"] == "delete" && state.error.is_empty() {
                    remove_home_events(&mut state, |e| e.conversation == prior.conversation);
                }
            }
            // A preview can also have continued the same conversation while on Home.
            let known = preview.as_ref().or_else(|| (!moved).then_some(prior));
            let (events, messages) = known.map_or((&[][..], &[][..]), |s| (&s.events, &s.messages));
            if state.installed {
                state.older = merge_page(
                    events,
                    &mut state.events,
                    request["before"].as_u64(),
                    state.older,
                );
            }
            state.rebuild_messages(messages);
        }
        if let Some(d) = &mut state.detail {
            if !d.file.is_empty() {
                d.lines = diff_lines(&d.text);
                d.text.clear();
            }
        } else if !moved && !action {
            state.detail = self.snapshot.detail.clone();
        }
        // The runner cannot set client-side connectivity, version or operation state.
        state.version = 0;
        state.references = None;
        state.folders = None;
        state.archived_chats = None;
        state.imports.clear();
        state.connected = false;
        state.busy = false;
        state.progress = None;
        state.home_loading = false;
        state.home_error.clear();
        state.error.clear();
        if action
            || self.generation != Some(generation)
            || self.snapshot != state
            || self.detail_ready != detail_ready
        {
            self.detail_ready = detail_ready;
            if moved {
                self.leave_open();
            }
            self.snapshot = state;
            self.generation = Some(generation);
            self.changed();
        }
        Ok(())
    }
}

pub struct Client {
    board: Mutex<Board>,
    wake: Notify,
}

/// Supplies runner replies to an isolated desktop fixture, one read at a time.
#[cfg(feature = "vibe-test-support")]
pub struct TestRunner(pub(crate) Arc<Connection>);

#[cfg(feature = "vibe-test-support")]
impl TestRunner {
    pub fn reply(&self, reply: Value) -> Value {
        self.respond(reply, None)
    }
    pub fn runner_offer(&self, installed: &str) -> Value {
        self.respond(
            json!({"installed":false}),
            Some(VibeRunner::offer("fixture", &json!(installed))),
        )
    }
    fn respond(&self, mut reply: Value, offer: Option<VibeRunner>) -> Value {
        let mut board = self.0.vibe().board.lock().unwrap();
        let request = board.pending.take().unwrap_or_else(|| board.scope());
        if let Some(id) = request.get("id") {
            reply["requestId"] = id.clone();
        }
        board
            .receive_with_runner(reply, &request, self.0.state().generation.connection, offer)
            .unwrap();
        request
    }
}

impl Default for Client {
    fn default() -> Self {
        // A native connection replacement must never accept requests from an old Android snapshot.
        let version = rand::random::<u64>() >> 16 | 1;
        Self {
            board: Mutex::new(Board {
                version,
                ..Board::default()
            }),
            wake: Notify::new(),
        }
    }
}

impl Client {
    pub(crate) fn disconnect(&self) {
        self.board.lock().unwrap().invalidate();
    }

    /// A short subscription lease. Hidden workspaces have no client helper.
    pub fn overview(&self, after: u64, summary: bool) -> Option<VibeHostOverview> {
        let mut b = self.board.lock().unwrap();
        if b.summary != summary || !b.subscribed() {
            b.clear_archived_chats();
        }
        if b.requested.replace(Instant::now()).is_none() || b.summary != summary {
            b.summary = summary;
            if summary {
                let folders = b.folders.take();
                if b.references.take().is_some() || folders.is_some() {
                    b.changed();
                }
            }
            self.wake.notify_one();
        }
        if after != 0 && b.version == after {
            return None;
        }
        let mut state = b.snapshot.clone();
        state.references = b.references.clone();
        state.folders = b.folders.clone();
        state.archived_chats = b.archived_chats.clone();
        state.version = b.version;
        state.runner = b.runner.clone();
        if let Some(offer) = &mut state.runner {
            offer.can_auto_update &= !b.install_attempted;
        }
        state.busy = b.busy;
        state.busy_agent = if b.busy {
            b.busy_agent.clone()
        } else {
            String::new()
        };
        state.home_loading = b.reading_home;
        state.home_error = error(&b.home_error).into();
        state.connected = b.generation.is_some();
        state.error = error(&b.error).into();
        if !summary && b.detail_ready {
            state.prepare_timing(b.clock_offset_ms);
            state.update_progress(&b.busy_op);
        } else {
            state.timing = None;
        }
        for agent in &mut state.agents {
            localize_agent(agent);
        }
        if !summary && b.detail_ready {
            state.build_imports();
        }
        localize(&mut state);
        Some(state)
    }

    pub(crate) async fn serve(&self, transport: &Transport, state: impl Fn() -> Arc<State>) {
        let mut pipe: Option<Observer> = None;
        let mut plain_snapshots = false;
        let mut absent = false;
        let interval = Duration::from_secs(5);
        let mut last_summary = Instant::now();
        loop {
            let current = state();
            let generation = current.generation.connection;
            let request = {
                let mut b = self.board.lock().unwrap();
                let visible = b.subscribed();
                if !visible {
                    b.clear_archived_chats();
                }
                let hidden = !visible && b.pending.is_none();
                if hidden {
                    b.requested = None;
                }
                if hidden && !b.followed() {
                    None
                } else if !current.browses_sessions()
                    || current.checking
                    || b.generation.is_some_and(|g| g != generation)
                {
                    if b.generation.is_some() || b.pending.is_some() {
                        b.invalidate();
                    }
                    None
                } else if absent && (hidden || b.generation.is_some()) && b.pending.is_none() {
                    None
                } else if hidden {
                    // Returning to the workspace starts from a new snapshot, as without this lease.
                    if b.generation.is_some() {
                        b.invalidate();
                    }
                    Some(json!({"op":"questions"}))
                } else if b.summary && b.reading_home && last_summary.elapsed() >= interval {
                    Some(b.scope())
                } else {
                    Some(b.pending.take().unwrap_or_else(|| b.scope()))
                }
            };
            if let Some(request) = request {
                if request["summary"] == true {
                    last_summary = Instant::now();
                }
                let install = request["op"] == "install";
                let current = || {
                    let latest = state();
                    latest.generation.connection == generation
                        && latest.browses_sessions()
                        && !latest.checking
                };
                let mut offer = None;
                let reply = tokio::time::timeout(Duration::from_secs(145), async {
                    if pipe.is_none() || install {
                        plain_snapshots = false;
                        pipe = match runner::open(transport, &request, current).await {
                            Ok(runner::Startup::Ready(client)) => Some(client),
                            Ok(runner::Startup::Missing(found)) => {
                                offer = Some(found);
                                None
                            }
                            Err(Error::LocalToolUnsupported) => None,
                            Err(e) => return Err(e),
                        };
                    }
                    let Some(client) = &mut pipe else {
                        absent = true;
                        let mut result = json!({"installed":false, "projects":[]});
                        if offer.is_none() {
                            result["error"] = "runner_unsupported".into();
                        } else if install {
                            result["error"] = "stale".into();
                        }
                        if let Some(id) = request.get("id") {
                            result["requestId"] = id.clone();
                        }
                        return Ok(result);
                    };
                    absent = false;
                    if !current() {
                        return Err(Error::StaleGeneration);
                    }
                    if install {
                        client
                            .exchange(&json!({"op":"snapshot","id":request["id"]}))
                            .await
                    } else if request["metrics"] == true {
                        if !plain_snapshots {
                            let reply = client.exchange(&request).await?;
                            if !timing::rejected(&request, &reply) {
                                return Ok(reply);
                            }
                            // Older helpers may reject a new option. A large
                            // response must not prevent access to the chat.
                            if !current() {
                                return Err(Error::StaleGeneration);
                            }
                            plain_snapshots = true;
                        }
                        let mut plain = request.clone();
                        plain.as_object_mut().unwrap().remove("metrics");
                        client.exchange(&plain).await
                    } else {
                        client.exchange(&request).await
                    }
                })
                .await;
                let latest = state();
                let success = match reply {
                    Ok(Ok(value))
                        if latest.generation.connection == generation
                            && latest.browses_sessions()
                            && !latest.checking =>
                    {
                        self.board
                            .lock()
                            .unwrap()
                            .receive_with_runner(value, &request, generation, offer)
                            .is_ok()
                    }
                    _ => false,
                };
                if success && let Some(client) = &mut pipe {
                    let request = self.board.lock().unwrap().next_preview();
                    if let Some(request) = request {
                        match tokio::time::timeout(
                            Duration::from_secs(5),
                            client.exchange(&request),
                        )
                        .await
                        {
                            Ok(Ok(reply)) => {
                                let latest = state();
                                if latest.generation.connection == generation
                                    && latest.browses_sessions()
                                    && !latest.checking
                                {
                                    self.board
                                        .lock()
                                        .unwrap()
                                        .accept_preview(generation, &request, reply);
                                }
                            }
                            // The stream may have an unread reply. Reopen on the next
                            // foreground poll, without altering the primary receipt.
                            _ => pipe = None,
                        }
                    }
                }
                if !success {
                    pipe = None;
                    absent = false;
                    let mut b = self.board.lock().unwrap();
                    b.invalidate();
                    if install {
                        b.error = "runner_failed".into();
                    } else if b.error.is_empty() {
                        b.error = "transport".into();
                    }
                }
            } else if self.board.lock().unwrap().unused() {
                if let Some(p) = pipe.take() {
                    self.disconnect();
                    p.close().await;
                }
                absent = false;
                self.wake.notified().await;
                continue;
            }
            let delay = {
                let board = self.board.lock().unwrap();
                if board.pending.is_some() {
                    0
                } else if board.requested.is_none() {
                    5000
                } else if board.generation.is_none() && board.error.is_empty() {
                    200
                } else if board.summary
                    && !absent
                    && board.generation.is_some()
                    && current.browses_sessions()
                    && !current.checking
                {
                    interval.saturating_sub(last_summary.elapsed()).as_millis() as u64
                } else if board.summary {
                    5000
                } else {
                    900
                }
            };
            tokio::select! {
                _ = self.wake.notified() => (),
                _ = tokio::time::sleep(Duration::from_millis(delay)) => (),
            }
        }
    }
}

impl Connection {
    /// The returned ID is a submission receipt. Only the matching ack in a later
    /// snapshot confirms completion. A transport failure discards the pending operation.
    pub fn vibe_request(&self, version: u64, input: Value) -> Result<String> {
        let client = self.vibe();
        let mut b = client.board.lock().unwrap();
        if self.is_closed() {
            return Err(Error::Closed);
        }
        let state = self.state();
        if !b.current(version, &input) || b.generation != Some(state.generation.connection) {
            return Err(Error::StaleGeneration);
        }
        if !state.browses_sessions() || state.checking || b.busy {
            return Err(Error::NotReady);
        }
        let mut q = b.prepare(&input)?;
        let session = match q["op"].as_str() {
            Some("sessionFolder") => Some(&q),
            Some("importSession") => Some(&q["tmux"]),
            _ => None,
        };
        if let Some(target) = session
            && !state
                .remote
                .sessions
                .iter()
                .any(|s| s.id == target["session"] && s.name == target["name"])
        {
            return Err(Error::StaleGeneration);
        }
        let id = format!("{:032x}", rand::random::<u128>());
        if q["op"] == "terminal" {
            let directory = b.snapshot.selected().ok_or(Error::NotReady)?.path.clone();
            drop(b);
            self.action(Action::ProjectTerminal {
                name: format!("dgl-project-{id}"),
                directory,
                generation: state.generation.connection,
            })?;
            return Ok(id);
        }
        q["id"] = id.clone().into();
        if q["op"] == "archivedChats" {
            b.start_archived_chats(&q, &id)?;
        } else if matches!(
            q["op"].as_str(),
            Some("references" | "folders" | "sessionFolder")
        ) {
            // A pending selection or send can supersede this read. It must never
            // set busy, consume a draft receipt or acknowledge an action.
            if b.summary || b.reading_home {
                return Err(Error::NotReady);
            }
            if q["op"] != "references" {
                b.references = None;
                b.folders = Some(VibeFolders {
                    id: id.clone(),
                    loading: true,
                    path: q["path"].as_str().unwrap_or_default().into(),
                    page: q["page"].as_u64().unwrap_or_default() as u32,
                    ..Default::default()
                });
            } else {
                b.folders = None;
                b.references = Some(VibeReferences {
                    id: id.clone(),
                    loading: true,
                    ..Default::default()
                });
            }
        } else if q["op"] == "usage" {
            // Any other request may replace it. It never replaces one itself.
            if b.pending.is_some() {
                return Err(Error::NotReady);
            }
        } else if home_read(&q) {
            if !b.summary || b.reading_home {
                return Err(Error::NotReady);
            }
            b.reading_home = true;
            b.home_error.clear();
        } else {
            // Navigation can supersede a queued read. An in-flight read only
            // updates the home cache and never acknowledges a chat action.
            if b.pending.as_ref().is_some_and(home_read) {
                b.reading_home = false;
            }
            if input["op"] == "snapshot"
                || b.pending.as_ref().is_some_and(|r| r["op"] == "references")
            {
                b.references = None;
            }
            b.folders = None;
            b.error.clear();
            b.busy = true;
            b.busy_agent = q["agent"].as_str().unwrap_or_default().to_owned();
            b.busy_op = input["op"].as_str().unwrap_or_default().to_owned();
        }
        // A foreground action or another read may replace a queued lookup.
        if q["op"] != "archivedChats"
            && b.pending
                .as_ref()
                .is_some_and(|r| r["op"] == "archivedChats")
        {
            b.archived_chats = None;
        }
        if q["op"] == "install" {
            b.install_attempted = true;
        }
        b.pending = Some(q);
        b.changed();
        client.wake.notify_one();
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_choices_are_checked_at_the_first_send_and_never_attached_to_notes() {
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true,"project":"p","projects":[{"id":"p","revision":1}]
        }))
        .unwrap();
        let mut send =
            json!({"op":"send","text":"/fast on","initial":{"fast":{"Claude":false,"Codex":true}}});
        assert!(state.fast.is_empty() && state.prepare(&send).is_err());
        state.fast = serde_json::from_value(json!({
            "Codex":{"models":["a"]},"Claude":{"models":["b"]},"Grok":{}
        }))
        .unwrap();
        assert!(state.fast["Codex"].supports("a"));
        assert!(!state.fast["Codex"].supports("b"));
        assert!(!state.fast["Codex"].enabled);
        assert_eq!(state.fast["Codex"].applied, None);
        // Runners before the field never report a cooldown.
        assert!(!state.fast["Codex"].cooldown);
        assert!(state.fast_request("Codex", true).is_none());
        let first = state.prepare(&send).unwrap();
        assert_eq!(first["initial"], send["initial"]);
        assert_eq!(first["text"], "/fast on");
        for invalid in [
            json!(null),
            json!({}),
            json!({"Claude":"yes"}),
            json!({"Grok":true}),
            json!({"codex":true}),
        ] {
            send["initial"]["fast"] = invalid;
            assert_eq!(state.prepare(&send), Err(Error::InvalidArgument));
        }
        state.conversation = "c".into();
        state.conversations.push(VibeConversation {
            id: "c".into(),
            ..Default::default()
        });
        state.run = "run".into();
        state.status = "running".into();
        assert!(state.prepare(&first).is_err());
        for fields in ["fast", "enabled"] {
            let mut note = json!({"op":"send","text":"keep going"});
            assert_eq!(state.prepare(&note).unwrap()["op"], "send");
            note[fields] = true.into();
            assert!(state.prepare(&note).is_err());
        }
        assert!(state.fast_request("Grok", true).is_none());
        state.conversations[0].archived = 1;
        assert!(state.fast_request("Codex", false).is_none());
    }

    #[test]
    fn fast_targets_and_receipts_cannot_cross_sessions_or_reconnects() {
        let mut b = Board::default();
        let page = json!({"installed":true,"project":"p","projects":[{"id":"p","revision":3}],
            "conversation":"c","conversations":[{"id":"c","revision":4}],"run":"r","status":"running",
            "fast":{"Codex":{"models":["m"],"session":"current","model":"m","enabled":true,"applied":true}}});
        b.receive(page.clone(), &b.scope(), 1).unwrap();
        let cmd = b.snapshot.fast_request("Codex", false).unwrap();
        for (field, value) in [
            ("project", json!("other")),
            ("conversation", json!("other")),
            ("run", json!("old")),
            ("agent", json!("Claude")),
            ("session", json!("old")),
            ("enabled", json!(0)),
            ("text", json!("note")),
            ("initial", json!({"fast":{"Codex":false}})),
        ] {
            let mut invalid = cmd.clone();
            invalid[field] = value;
            assert!(b.prepare(&invalid).is_err(), "{field}");
        }
        let mut request = b.prepare(&cmd).unwrap();
        assert_eq!(request["conversationRevision"], 4);
        assert!(!b.current(b.version - 1, &cmd));
        request["id"] = json!("receipt");
        let mut reply = page.clone();
        reply["requestId"] = json!("receipt");
        reply["fast"]["Codex"]["enabled"] = json!(false);
        reply["fast"]["Codex"]["pending"] = json!(true);
        reply["conversation"] = json!("other");
        assert_eq!(b.receive(reply.clone(), &request, 1), Err(Error::Protocol));
        b.pending = Some(request.clone());
        b.busy = true;
        b.invalidate();
        assert!(b.pending.is_none() && b.snapshot.fast.is_empty());
        assert_eq!(b.error, "uncertain");
        reply["conversation"] = json!("c");
        assert_eq!(b.receive(reply, &request, 1), Err(Error::StaleGeneration));
        b.receive(page.clone(), &json!({"op":"snapshot","summary":true}), 2)
            .unwrap();
        assert_eq!(b.prepare(&cmd), Err(Error::NotReady));
        b.receive(page, &b.scope(), 2).unwrap();
        assert!(b.snapshot.ack.is_empty());
        assert_eq!(b.scope()["op"], "snapshot");
        assert_eq!(b.prepare(&cmd).unwrap()["op"], "fast");
    }

    #[test]
    fn scheduler_reasons_survive_the_desktop_and_mobile_view_conversion() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        let reply = json!({"installed":true,"project":"p","conversation":"c","run":"r",
            "tasks":[{"id":"b","status":"stopped","skipped":"blocked"},
                {"id":"d","status":"stopped","skipped":"agreement"},
                {"id":"s","status":"stopped"},
                {"id":"f","status":"stopped","skipped":"dependency_failed"}],
            "events":[{"seq":1,"kind":"sequential","exchange":{"reason":"sensitive"},"body":"/repo"},
                      {"seq":2,"kind":"sequential","body":"/old"}]});
        board.accept(reply, &json!({"op":"snapshot"}), 1).unwrap();
        board.snapshot.home_events = board.snapshot.events.clone();
        drop(board);
        let view = client.overview(0, false).unwrap();
        let wire = serde_json::to_value(&view).unwrap();
        assert!(view.tasks[0].skipped.ends_with("blocked"));
        assert_eq!(wire["tasks"][0]["skipped"], view.tasks[0].skipped);
        assert!(view.tasks[1].skipped.ends_with("agreement"));
        assert!(view.tasks[2].skipped.is_empty());
        assert_eq!(view.tasks[3].skipped, t("vibe.dependency_failed"));
        assert_eq!(wire["tasks"][3]["skipped"], view.tasks[3].skipped);
        assert!(view.tasks.iter().all(|t| t.status == "stopped"));
        assert!(view.events[0].body.ends_with("sensitive\n/repo"));
        assert_eq!(wire["homeEvents"][0]["body"], view.events[0].body);
        assert_eq!(
            view.events[1].body,
            format!("{}\n/old", t("vibe.sequential"))
        );
        assert_eq!(
            client.board.lock().unwrap().snapshot.events[0].body,
            "/repo"
        );
    }

    #[test]
    fn handoff_answers_and_decisions_keep_the_user_as_author_and_the_task_agent_in_logs() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        let reply = json!({"installed":true,"project":"p","conversation":"c","events":[
            {"seq":1,"kind":"answer","agent":"Codex","body":"approved"},
            {"seq":2,"kind":"approved","agent":"Codex","body":""},
            {"seq":3,"kind":"declined","agent":"Codex","body":""},
            {"seq":4,"kind":"assistant","agent":"Codex","body":"declined"},
            {"seq":5,"kind":"mode","agent":"Codex","body":"auto"},
            {"seq":6,"kind":"mode","agent":"Codex","body":"limited"},
            {"seq":7,"kind":"approved","agent":"Codex","body":"","state":"timeout"},
            {"seq":8,"kind":"declined","agent":"Codex","body":"","state":"timeout"}
        ]});
        board.accept(reply, &json!({"op":"snapshot"}), 5).unwrap();
        board.snapshot.home_events = board.snapshot.events.clone();
        drop(board);
        let view = client.overview(0, false).unwrap();
        assert_eq!(view.messages.len(), 6);
        for (i, key) in ["vibe.timeout_approved", "vibe.timeout_declined"]
            .iter()
            .enumerate()
        {
            let message = &view.messages[4 + i];
            assert!(!message.is_user_action());
            assert_eq!(message.body, t(key));
            assert_eq!(view.events[6 + i].body, message.body);
        }
        for (i, expected) in [
            "approved",
            t("vibe.approved"),
            t("vibe.declined"),
            "declined",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(view.messages[i].is_user_action(), i < 3);
            assert_eq!(view.messages[i].body, expected);
            assert_eq!(view.events[i].body, expected);
            assert_eq!(view.home_events[i].body, expected);
            assert_eq!(view.events[i].agent, "Codex");
        }
        // A refused permission mode is only a log entry, in the user's language.
        assert_eq!(view.events[4].body, t("vibe.mode_auto"));
        assert_eq!(view.home_events[5].body, t("vibe.mode_limited"));
        let board = client.board.lock().unwrap();
        assert_eq!(board.snapshot.messages[1].role, "approved");
        assert!(board.snapshot.messages[1].body.is_empty());
        assert!(board.snapshot.events[2].body.is_empty());
    }

    #[test]
    fn hook_review_pins_the_agent_and_rejects_unavailable_collection() {
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p", "projects":[{"id":"p"}],
            "agents":[{"agent":"Claude","token":"checked","version":"2.1.358","error":"hook",
                "config":{"agent":"Claude","path":"settings.json","detail_path":"settings.json",
                "version":"2.1.358","supported":true,"installed":false,"events":["SessionStart"],
                "status_collection":{"supported":true,"installed":false,"kind":"mod"}}}]
        }))
        .unwrap();
        let mut view = state.agents[0].clone();
        localize_agent(&mut view);
        assert!(view.can_install);
        assert_eq!(view.config["hook_status"], t("agent.not_installed"));
        assert!(
            view.config["detail_notice"]
                .as_str()
                .unwrap()
                .contains("settings.json")
        );
        let mut q =
            json!({"op":"hook","agent":"Claude","install":true,"confirmed":true,"token":"checked"});
        assert!(state.prepare(&q).unwrap().get("detailed").is_none());
        for value in [true, false] {
            q["detailed"] = value.into();
            assert_eq!(state.prepare(&q).unwrap()["detailed"], value);
        }
        for (key, value) in [
            ("token", json!("stale")),
            ("confirmed", json!(false)),
            ("install", json!(false)),
            ("agent", json!("Agy")),
            ("detailed", json!("true")),
        ] {
            let mut invalid = q.clone();
            invalid[key] = value;
            assert!(state.prepare(&invalid).is_err(), "{key}");
        }
        state.agents[0].config["status_collection"]["supported"] = false.into();
        assert!(state.prepare(&q).is_err());
    }

    #[test]
    fn hook_actions_and_messages_match_the_connection_check() {
        for (code, installed, key, can_install) in [
            ("hook", false, "vibe.hook_missing", true),
            ("hook", true, "vibe.hook_repair", true), // cached by an older runner
            ("repair", true, "vibe.hook_repair", true),
            ("helper", true, "vibe.helper_repair", true),
            ("hooks_disabled", true, "vibe.hooks_disabled", false),
            ("startup_hook", true, "vibe.startup_hook", true),
            ("codex_hooks", true, "vibe.codex_hooks", false),
            ("login", true, "vibe.login", false),
            ("old", false, "vibe.old", false),
            ("provider", true, "vibe.setup_session", false),
            ("no_models", true, "vibe.no_models", false),
            ("permission_mode", true, "vibe.permission_mode", false),
        ] {
            let mut agent = VibeAgent {
                installed,
                token: Some("preview".into()),
                version: "1.0".into(),
                error: Some(code.into()),
                ..Default::default()
            };
            localize_agent(&mut agent);
            assert_eq!(agent.error.as_deref(), Some(t(key)), "{code}");
            assert_eq!(agent.can_install, can_install, "{code}");
        }
        assert_ne!(error("provider"), t("vibe.setup_session"));
        assert_ne!(error("missing"), error("runner_missing"));
        assert_ne!(error("setup_changed"), error("stale"));
        assert_ne!(error("startup_hook"), error("agy_session"));
        assert_eq!(error("agy_session"), t("vibe.turn_hook"));
        let mut grok = VibeAgent {
            agent: "Grok".into(),
            installed: true,
            token: Some("preview".into()),
            error: Some("version_timeout_macos".into()),
            ..Default::default()
        };
        localize_agent(&mut grok);
        assert!(!grok.can_install);
        assert_eq!(
            grok.error,
            Some(crate::tr!("vibe.version_check_mac", "grok --version"))
        );
    }

    #[test]
    fn failures_are_localized_in_chat_tasks_and_logs_and_only_the_confirmed_run_can_restart() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        let reply = json!({"installed":true,"project":"p","projects":[{"id":"p"}],
            "conversation":"c","conversations":[{"id":"c","revision":3}],"status":"failed","run":"last",
            "agents":[{"agent":"Grok","error":"login"},{"agent":"Claude","error":"protocol"},
                      {"agent":"Codex","version":"0.180.0","error":"protocol"}],
            "tasks":[{"id":"t","status":"failed","error":"protocol"}],
            "events":[{"seq":1,"kind":"failed","body":"protocol","agent":"Grok"}],
            "approvals":[{"id":"a","kind":"unknown","revision":1}]});
        board.accept(reply, &json!({"op":"snapshot"}), 5).unwrap();
        board.snapshot.home_events = board.snapshot.events.clone();
        let decision = json!({"op":"decide","approval":"a","revision":1,"answer":true});
        assert_eq!(board.prepare(&decision), Err(Error::InvalidArgument));
        let mut restart = json!({"op":"restart","run":"last"});
        assert_eq!(board.prepare(&restart), Err(Error::InvalidArgument));
        restart["confirmed"] = true.into();
        let request = board.prepare(&restart).unwrap();
        assert_eq!(request["run"], "last");
        assert_eq!(request["conversationRevision"], 3);
        board.snapshot.run = "newer".into();
        assert_eq!(board.prepare(&restart), Err(Error::InvalidArgument));
        board.snapshot.run = "last".into();
        board.snapshot.status = "done".into();
        assert_eq!(board.prepare(&restart), Err(Error::InvalidArgument));
        drop(board);
        let view = client.overview(0, false).unwrap();
        assert_eq!(view.agents[0].error.as_deref(), Some(t("vibe.login")));
        assert_eq!(
            view.agents[1].error.as_deref(),
            Some(t("agent.error.integration_check_failed"))
        );
        assert_eq!(view.agents[2].error.as_deref(), Some(t("vibe.protocol")));
        assert_eq!(view.tasks[0].error, t("vibe.protocol"));
        assert_eq!(view.messages[0].role, "failed");
        assert!(view.messages[0].blocks.is_empty() && view.messages[0].links.is_empty());
        assert_eq!(view.messages[0].body, view.tasks[0].error);
        assert_eq!(view.home_events[0].body, view.messages[0].body);
        assert_eq!(view.events[0].body, view.messages[0].body);
        assert_eq!(
            client.board.lock().unwrap().snapshot.events[0].body,
            "protocol"
        );
        for code in [
            "interrupted",
            "timeout",
            "version_failed",
            "version_timeout",
            "version_timeout_macos",
            "inspection",
            "config",
            "json",
            "symlink",
            "resume",
            "provider",
            "login",
            "inactive",
            "codex_hooks",
            "codex_session",
            "protocol",
        ] {
            assert_ne!(error(code), t("vibe.error"));
        }
    }

    #[test]
    fn a_lost_answer_or_restart_is_never_sent_again_after_reconnect() {
        for op in ["decide", "restart"] {
            let mut b = Board::default();
            let state = json!({"installed":true,"project":"p","conversation":"c"});
            b.receive(state.clone(), &b.scope(), 8).unwrap();
            let request = json!({"op":op,"id":"action","answer":"once"});
            b.pending = Some(request.clone());
            b.busy = true;
            b.invalidate();
            assert_eq!(b.scope()["op"], "snapshot");
            b.receive(state, &b.scope(), 9).unwrap();
            assert_eq!(
                b.receive(json!({"installed":true,"requestId":"action"}), &request, 8),
                Err(Error::StaleGeneration)
            );
            assert_eq!(b.error, "uncertain");
            assert!(b.pending.is_none() && !b.busy && b.snapshot.ack.is_empty());
        }
    }

    #[test]
    fn a_reconnected_home_summary_cannot_authorize_cached_chat_actions() {
        let mut b = Board::default();
        let chat = json!({"installed":true,"project":"p","conversation":"c",
            "projects":[{"id":"p"}],"conversations":[{"id":"c"}],
            "approvals":[{"id":"tool","kind":"permission","revision":2}]});
        let decision = json!({"op":"decide","approval":"tool","revision":2,"answer":true});
        b.receive(chat.clone(), &b.scope(), 1).unwrap();
        assert!(b.prepare(&decision).is_ok());
        b.invalidate();
        b.receive(
            json!({"installed":true,"project":"p","conversation":"c","projects":[{"id":"p"}]}),
            &json!({"op":"snapshot","summary":true}),
            2,
        )
        .unwrap();
        assert_eq!(b.snapshot.approvals.len(), 1);
        assert_eq!(b.prepare(&decision), Err(Error::NotReady));
        assert_eq!(b.prepare(&json!({"op":"terminal"})), Err(Error::NotReady));
        assert!(b.prepare(&b.scope()).is_ok());
        b.receive(chat, &b.scope(), 2).unwrap();
        assert!(b.prepare(&decision).is_ok());
    }

    #[test]
    fn only_matching_live_receipts_can_confirm_a_save() {
        let mut b = Board::default();
        let snapshot = json!({"installed":true,"project":"p","ack":"unsolicited"});
        b.receive(snapshot.clone(), &b.scope(), 7).unwrap();
        assert!(b.snapshot.ack.is_empty());
        let q = json!({"op":"save","id":"edit","project":"p","name":"f","text":"mine"});
        let reply = json!({"installed":true,"requestId":"edit","project":"p",
            "detail":{"document":{"file":"f","text":"mine","revision":"new"}}});
        b.busy = true;
        assert_eq!(b.receive(snapshot.clone(), &q, 7), Err(Error::Protocol));
        let mut wrong = reply.clone();
        wrong["requestId"] = "prior".into();
        assert_eq!(b.receive(wrong, &q, 7), Err(Error::Protocol));
        let mut replaced = reply.clone();
        replaced["detail"]["document"]["text"] = "external".into();
        assert_eq!(b.receive(replaced, &q, 7), Err(Error::Protocol));
        assert!(b.busy && b.snapshot.ack.is_empty());
        b.receive(reply.clone(), &q, 7).unwrap();
        assert_eq!(b.snapshot.ack, "edit");
        b.busy = true;
        b.invalidate();
        assert_eq!(b.receive(reply.clone(), &q, 7), Err(Error::StaleGeneration));
        b.receive(snapshot, &b.scope(), 8).unwrap();
        assert_eq!(b.receive(reply, &q, 7), Err(Error::StaleGeneration));
        assert!(b.snapshot.ack.is_empty() && b.pending.is_none() && !b.busy);
        assert_eq!(b.error, "uncertain");
        assert_eq!(b.generation, Some(8));
    }

    #[test]
    fn full_task_report_follows_the_chat_through_file_reads_and_navigation() {
        let mut b = Board::default();
        let a = json!({"installed":true,"project":"p","conversation":"first","run":"r",
            "projects":[{"id":"p"}],"tasks":[{"id":"job"}]});
        let mut other = a.clone();
        other["conversation"] = "second".into();
        other["tasks"] = json!([]);
        b.accept(a.clone(), &b.scope(), 1).unwrap();
        let select = json!({"op":"snapshot","task":"job","id":"accepted"});
        b.accept(a.clone(), &select, 1).unwrap();
        let file = json!({"op":"file","name":"file.rs"});
        assert_eq!(b.prepare(&file).unwrap()["resultTask"], "job");
        assert!(
            b.prepare(&json!({"op":"references"}))
                .unwrap()
                .get("resultTask")
                .is_none()
        );
        b.accept(other, &json!({"op":"snapshot","id":"next"}), 1)
            .unwrap();
        assert_eq!(b.scope()["task"], "");
        assert!(b.prepare(&file).unwrap().get("resultTask").is_none());
        let back = b
            .prepare(&json!({"op":"snapshot","project":"p","conversation":"first"}))
            .unwrap();
        assert_eq!(back["resultTask"], "job");
        assert_eq!(back["discover"], true);
        assert_eq!(
            b.prepare(&json!({"op":"register","text":"/tmp"})).unwrap()["discover"],
            true
        );
        assert!(b.scope().get("discover").is_none());
        b.accept(a.clone(), &back, 1).unwrap();
        assert_eq!(b.scope()["task"], "job");
        let clear = b.prepare(&json!({"op":"task","task":""})).unwrap();
        assert!(clear.get("resultTask").is_none());
        b.accept(a, &json!({"op":"snapshot","task":"","id":"clear"}), 1)
            .unwrap();
        assert_eq!(b.scope()["task"], "");
    }

    #[test]
    fn questions_use_only_the_current_forms_choices_and_keep_legacy_text_compatible() {
        let state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true,"project":"p","conversation":"c",
            "projects":[{"id":"p","settings":{}}],"run":"r","status":"running",
            "approvals":[{"id":"pick","kind":"question","revision":7,
                "form":{"question":"pick","options":[{"label":"A"},{"label":"B"}],"index":1,"total":1}},
                {"id":"legacy","kind":"question","revision":7}]
        })).unwrap();
        let mut cmd =
            json!({"op":"decide","approval":"pick","revision":7,"answer":{"selected":[1]}});
        assert_eq!(state.prepare(&cmd).unwrap()["answer"], cmd["answer"]);
        cmd["revision"] = 6.into();
        assert_eq!(state.prepare(&cmd), Err(Error::StaleGeneration));
        cmd["revision"] = 7.into();
        for answer in [
            json!({"selected":[0,1]}),
            json!({"selected":[2]}),
            json!({"text":"other"}),
        ] {
            cmd["answer"] = answer;
            assert_eq!(state.prepare(&cmd), Err(Error::InvalidArgument));
        }
        cmd["answer"] = true.into();
        cmd["text"] = "B".into();
        assert_eq!(state.prepare(&cmd).unwrap()["answer"], "B");
        cmd["approval"] = "legacy".into();
        assert_eq!(state.prepare(&cmd).unwrap()["answer"], "B");
        cmd["answer"] = json!({"selected":[1]});
        assert_eq!(state.prepare(&cmd), Err(Error::InvalidArgument));
        cmd["answer"] = false.into();
        assert_eq!(state.prepare(&cmd).unwrap()["answer"], false);
    }

    #[test]
    fn task_picker_and_decisions_are_bound_to_the_displayed_plan_revision() {
        let mut b = Board::default();
        let mut snapshot = json!({"installed":true,"project":"p","conversation":"c",
            "projects":[{"id":"p","settings":{}}],"run":"r","status":"waiting",
            "agents":[{"agent":"Codex","active":true,"models":{"test":[]}}],
            "tasks":[{"id":"real","round":2,"stage":1,"kind":"work","status":"proposed",
                      "spec":{"id":"a","depends":["root"]}}],
            "approvals":[{"id":"tool","kind":"permission","revision":7},
                         {"id":"limit","kind":"limit","revision":7}]});
        b.accept(snapshot.clone(), &b.scope(), 1).unwrap();
        let model = json!({"op":"model","picker":"task:real","approval":"limit","revision":7,
                           "profile":{"agent":"Codex","model":"test","effort":""}});
        let mut q = b.snapshot.prepare(&model).unwrap();
        assert_eq!(q["op"], "assign");
        assert_eq!(q["task"], "real");
        assert_eq!(q["approval"], "limit");
        assert_eq!(q["revision"], 7);
        for (key, wrong) in [
            ("picker", json!("task:a")),
            ("revision", Value::Null),
            ("approval", json!("tool")),
        ] {
            let mut stale = model.clone();
            stale[key] = wrong;
            assert!(b.snapshot.prepare(&stale).is_err());
        }
        q["id"] = "sent".into();
        snapshot["approvals"][1]["revision"] = 8.into();
        b.accept(snapshot.clone(), &q, 1).unwrap();
        assert_eq!(b.scope()["task"], "real");
        let approve = json!({"op":"decide","approval":"limit","revision":7,"answer":true});
        let revise = json!({"op":"revise","approval":"limit","revision":7,"text":"update"});
        for mut action in [model, approve, revise] {
            assert_eq!(b.snapshot.prepare(&action), Err(Error::StaleGeneration));
            action["revision"] = 8.into();
            assert!(b.snapshot.prepare(&action).is_ok());
        }
        snapshot["run"] = "replacement".into();
        snapshot["tasks"] = json!([]);
        snapshot["approvals"] = json!([]);
        b.accept(snapshot, &b.scope(), 1).unwrap();
        assert_eq!(b.scope()["task"], "");
    }

    #[test]
    fn a_yolo_cap_is_named_on_the_card_and_in_the_receipt() {
        let size = |cap: Value| {
            let mut body = json!({"tasks":2,"total":50,"parallel":1,"cap":cap}).to_string();
            localize_approval("limit", &mut body);
            body
        };
        let plain = crate::tr!("vibe.plan_size", 2, 50, 1);
        assert_eq!(size(Value::Null), plain);
        assert_eq!(
            size(json!({"mode":"warn","tasks":48})),
            format!("{plain}\n{}", crate::tr!("vibe.cap_over_warn", 48))
        );
        assert_eq!(
            size(json!({"mode":"block","tasks":48})),
            format!("{plain}\n{}", crate::tr!("vibe.cap_over_block", 48))
        );
        for (kind, body, shown) in [
            ("approved", "48", crate::tr!("vibe.cap_approved", 48)),
            ("declined", "48", crate::tr!("vibe.cap_declined", 48)),
            ("approved", "", t("vibe.timeout_approved").into()),
            ("declined", "", t("vibe.timeout_declined").into()),
        ] {
            let mut text = body.to_owned();
            localize_event(kind, "timeout", &mut text);
            assert_eq!(text, shown);
        }
    }

    #[test]
    fn project_toggles_need_no_confirmation_but_removing_a_role_does() {
        let settings = json!({
            "orchestrate":true, "isolate":false, "autoPlan":false, "autoApply":true,
            "roles":{"reviewer":{"agent":"Codex"}}
        });
        let state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p",
            "projects":[{"id":"p","revision":3,"settings":settings}]
        }))
        .unwrap();
        for (field, next) in [("isolate", true), ("autoPlan", true), ("autoApply", false)] {
            let request = state
                .prepare(&json!({"op":"toggle","field":field}))
                .unwrap();
            let mut expected = settings.clone();
            expected[field] = next.into();
            assert_eq!(request["op"], "settings");
            assert_eq!(request["projectRevision"], 3);
            assert_eq!(request["settings"], expected);
            assert!(request.get("confirmed").is_none());
        }
        // The levels replace the old switch, which would leave discussions behind.
        assert_eq!(
            state.prepare(&json!({"op":"toggle","field":"orchestrate"})),
            Err(Error::InvalidArgument)
        );
        for level in 0..=3 {
            let request = state
                .prepare(&json!({"op":"collaborate","level":level}))
                .unwrap();
            let mut expected = settings.clone();
            expected["orchestrate"] = (level == 1 || level == 2).into();
            expected["discuss"] = (level == 2).into();
            expected["native"] = (level == 3).into();
            assert_eq!(request["op"], "settings");
            assert_eq!(request["settings"], expected);
            assert_eq!(collaboration_level(&request["settings"]), level);
        }
        for level in [json!(4), json!(-1), json!(true), Value::Null] {
            assert_eq!(
                state.prepare(&json!({"op":"collaborate","level":level})),
                Err(Error::InvalidArgument)
            );
        }
        let mut remove = json!({"op":"removeRole","role":"reviewer"});
        assert_eq!(state.prepare(&remove), Err(Error::InvalidArgument));
        remove["confirmed"] = true.into();
        let request = state.prepare(&remove).unwrap();
        assert_eq!(request["confirmed"], true);
        assert_eq!(request["settings"]["roles"], json!({}));
    }

    #[test]
    fn role_edits_preserve_other_fields_and_cannot_overwrite_or_recreate_roles() {
        let model = json!({"agent":"Codex","model":"test","effort":"high"});
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p",
            "projects":[{"id":"p","revision":3,"settings":{"main":model,"roles":{"QA":model}}}],
            "agents":[{"agent":"Codex","active":true,"models":{"test":["high"]}}]
        }))
        .unwrap();
        let add = |name: &str| json!({"op":"model","picker":"add","profile":model,"text":name});
        for name in [" QA ", " ", "a\nb", &"글".repeat(49)] {
            assert_eq!(state.prepare(&add(name)), Err(Error::InvalidArgument));
        }
        let edit = |op: &str, name: &str, text: &str| json!({"op":op,"role":name,"text":text});
        let replace = |name: &str| {
            json!({"op":"model","picker":format!("role:{name}"),
            "profile":{"agent":"Codex","model":"test","effort":""}})
        };
        let apply = |s: &mut VibeHostOverview, input: Value| {
            let next = s.prepare(&input).unwrap();
            assert_eq!(next["op"], "settings");
            assert_eq!(next["projectRevision"], 3);
            assert_eq!(next["settings"]["main"], model);
            s.projects[0].settings = next["settings"].clone();
        };
        apply(&mut state, add(" Review "));
        assert_eq!(
            state.prepare(&edit("renameRole", "Review", "QA")),
            Err(Error::InvalidArgument)
        );
        assert!(
            state
                .prepare(&edit("rolePrompt", "Review", &"a".repeat(257)))
                .is_err()
        );
        apply(
            &mut state,
            edit("rolePrompt", "Review", "  Check retries  "),
        );
        apply(&mut state, edit("renameRole", "Review", " 검토 "));
        assert_eq!(
            state.prepare(&replace("Review")),
            Err(Error::StaleGeneration)
        );
        assert_eq!(
            state.prepare(&edit("rolePrompt", "Review", "x")),
            Err(Error::StaleGeneration)
        );
        let mut expected = model.clone();
        expected["prompt"] = "Check retries".into();
        assert_eq!(state.projects[0].settings["roles"]["검토"], expected);
        apply(&mut state, replace("검토"));
        expected["effort"] = "".into();
        assert_eq!(state.projects[0].settings["roles"]["검토"], expected);
        apply(&mut state, edit("rolePrompt", "검토", "  "));
        assert_eq!(
            state.projects[0].settings["roles"],
            json!({"QA":model,"검토":replace("검토")["profile"]})
        );
    }

    #[test]
    fn fallbacks_are_ordered_by_the_user_and_only_take_checked_models() {
        let (a, b) = (
            json!({"agent":"Codex","model":"gpt-test","effort":""}),
            json!({"agent":"Claude","model":"sonnet","effort":"high"}),
        );
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p",
            "projects":[{"id":"p","revision":3,"settings":{"main":a,"roles":{},"fallback":[a]}}],
            "agents":[{"agent":"Codex","active":true,"models":{"gpt-test":["high"]}},
                      {"agent":"Claude","active":true,"models":{"sonnet":["high"]}}]
        }))
        .unwrap();
        let add =
            |profile: &Value| json!({"op":"model","picker":"fallback","profile":profile.clone()});
        let request = state.prepare(&add(&b)).unwrap();
        assert_eq!(request["op"], "settings");
        assert_eq!(request["projectRevision"], 3);
        assert_eq!(request["settings"]["fallback"], json!([a, b]));
        assert_eq!(request["settings"]["main"], a);
        state.projects[0].settings = request["settings"].clone();
        // Choosing a listed model again changes its place, never its count.
        let request = state.prepare(&add(&a)).unwrap();
        assert_eq!(request["settings"]["fallback"], json!([b, a]));
        let request = state
            .prepare(&json!({"op":"raiseFallback","index":1}))
            .unwrap();
        assert_eq!(request["settings"]["fallback"], json!([b, a]));
        let request = state
            .prepare(&json!({"op":"removeFallback","index":0}))
            .unwrap();
        assert_eq!(request["settings"]["fallback"], json!([b]));
        for invalid in [
            json!({"op":"raiseFallback","index":0}),
            json!({"op":"removeFallback","index":2}),
            json!({"op":"removeFallback","index":-1}),
            json!({"op":"removeFallback"}),
            add(&json!({"agent":"Claude","model":"unknown","effort":""})),
        ] {
            assert_eq!(state.prepare(&invalid), Err(Error::InvalidArgument));
        }
        state.projects[0].settings["fallback"] = json!(vec![json!({}); MAX_FALLBACKS]);
        assert_eq!(state.prepare(&add(&b)), Err(Error::InvalidArgument));
    }

    #[test]
    fn a_change_of_agent_is_explained_in_chat_and_logs() {
        let client = Client::default();
        let to = json!({"agent":"Claude","model":"sonnet","effort":"high"});
        let limit = json!({"from":"Codex","to":to,"reason":"usage_limit","until":1.}).to_string();
        let skip = json!({"from":"Grok","to":to,"reason":"login","until":0}).to_string();
        let left_out = json!({"from":"Grok","role":"ux","reason":"login"}).to_string();
        let reply = json!({"installed":true,"project":"p","conversation":"c","events":[
            {"seq":1,"kind":"fallback","agent":"Claude","body":limit},
            {"seq":2,"kind":"fallback","agent":"Claude","body":skip},
            {"seq":3,"kind":"fallback","agent":"Claude","body":"{}"},
            {"seq":4,"kind":"failed","agent":"Claude","body":"usage_limit"},
            {"seq":5,"kind":"fallback","agent":"Grok","body":left_out}
        ]});
        let mut board = client.board.lock().unwrap();
        board.accept(reply, &json!({"op":"snapshot"}), 5).unwrap();
        board.snapshot.home_events = board.snapshot.events.clone();
        drop(board);
        let view = client.overview(0, false).unwrap();
        let name = "Claude · sonnet · high";
        for (i, expected) in [
            crate::tr!("vibe.fallback_limit", "Codex", name),
            crate::tr!("vibe.fallback_skip", "Grok", name, t("vibe.login")),
            "{}".into(),
            t("vibe.usage_limit").into(),
            crate::tr!("vibe.role_left_out", "ux", "Grok", t("vibe.login")),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(view.events[i].body, expected);
            assert_eq!(view.home_events[i].body, expected);
            assert_eq!(view.messages[i].body, expected);
            assert!(!view.messages[i].is_user_action() && view.messages[i].blocks.is_empty());
        }
    }

    #[test]
    fn a_quota_refresh_is_a_reading_that_never_confirms_or_ends_an_action() {
        let mut b = Board::default();
        let reply = json!({"installed":true,"project":"p","conversation":"c","seq":1,
            "projects":[{"id":"p"}],"conversations":[{"id":"c"}],"usage":[{"agent":"Codex"}]});
        b.accept(reply.clone(), &b.scope(), 1).unwrap();
        b.snapshot.ack = "earlier".into();
        b.busy = true;
        b.error = "stale".into();
        let mut request = b.prepare(&json!({"op":"usage"})).unwrap();
        assert!(request.get("summary").is_none());
        request["id"] = "reading".into();
        let mut fresh = reply.clone();
        fresh["requestId"] = "reading".into();
        fresh["checkingUsage"] = json!(["Codex"]);
        b.receive(fresh.clone(), &request, 1).unwrap();
        assert_eq!(b.snapshot.checking_usage, ["Codex"]);
        assert_eq!(b.snapshot.ack, "earlier");
        assert!(b.busy && b.error == "stale");
        // Home has no current approvals or revisions, but it can still ask.
        b.summary = true;
        b.accept(reply, &b.scope(), 1).unwrap();
        assert!(!b.detail_ready);
        let request = b.prepare(&json!({"op":"usage"})).unwrap();
        assert_eq!(request["summary"], true);
        assert_eq!(b.prepare(&json!({"op":"probe"})), Err(Error::NotReady));
        b.accept(fresh, &request, 1).unwrap();
        assert!(!b.detail_ready);
        b.invalidate();
        assert!(b.snapshot.checking_usage.is_empty());
        assert_eq!(b.snapshot.usage.len(), 1);
    }

    #[test]
    fn initial_preferences_only_apply_to_valid_first_messages() {
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p", "projects":[{"id":"p","revision":3,"settings":{"main":null}}],
            "agents":[{"agent":"Codex","active":true,"models":{"gpt-test":["high"]}}]
        })).unwrap();
        let profile = json!({"agent":"Codex","model":"gpt-test","effort":"high"});
        let send = json!({"op":"send","project":"wrong","projectRevision":0,"text":"hello",
                          "initial":{"profile":profile,"orchestrate":2}});
        let request = state.prepare(&send).unwrap();
        assert_eq!(request["projectRevision"], 3);
        assert_eq!(request["project"], "p");
        assert_eq!(request["initial"], send["initial"]);
        for invalid in [
            json!({}),
            json!({"orchestrate":4}),
            json!({"orchestrate":true}),
            json!({"autoApply":true}),
            json!({"profile":{"agent":"Codex","model":"gpt-test","effort":"unknown"}}),
        ] {
            let mut bad = send.clone();
            bad["initial"] = invalid;
            assert_eq!(state.prepare(&bad), Err(Error::InvalidArgument));
        }
        let picker = json!({"op":"model","picker":"chat","profile":profile});
        assert_eq!(state.prepare(&picker), Err(Error::InvalidArgument));
        let main = json!({"op":"model","picker":"main","profile":profile});
        assert_eq!(state.prepare(&main).unwrap()["op"], "settings");
        state.agents[0].active = false;
        assert_eq!(state.prepare(&send), Err(Error::InvalidArgument));
        state.agents[0].active = true;
        state.conversation = "c".into();
        state.conversations.push(VibeConversation {
            id: "c".into(),
            ..Default::default()
        });
        assert_eq!(state.prepare(&send), Err(Error::InvalidArgument));
        assert_eq!(state.prepare(&picker).unwrap()["op"], "profile");
        let level = |level: Value| state.prepare(&json!({"op":"orchestrate","level":level}));
        assert_eq!(level(json!(3)).unwrap()["level"], 3);
        assert_eq!(level(json!(4)), Err(Error::InvalidArgument));
        assert_eq!(level(Value::Null), Err(Error::InvalidArgument));
        assert!(
            state
                .prepare(&json!({"op":"send","text":"follow up"}))
                .is_ok()
        );
    }

    #[test]
    fn what_is_sent_during_a_request_joins_it_and_a_side_question_never_does() {
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p", "projects":[{"id":"p","revision":3,"settings":{}}],
            "conversation":"c", "conversations":[{"id":"c","revision":5}], "run":"r"
        }))
        .unwrap();
        let send = |text: &str| json!({"op":"send","text":text,"yolo":true});
        let plan = |on: Value| json!({"op":"send","text":"go","plan":on});
        assert_eq!(state.prepare(&plan(json!(true))).unwrap()["plan"], true);
        assert!(
            state
                .prepare(&plan(json!(false)))
                .unwrap()
                .get("plan")
                .is_none()
        );
        assert!(state.prepare(&plan(json!(1))).is_err());
        assert!(state.prepare(&json!({"op":"restart","plan":true})).is_err());
        for status in ["running", "waiting"] {
            state.status = status.into();
            // The host needs the mode if the request has just ended and this becomes the next one.
            let q = state.prepare(&send("more")).unwrap();
            assert_eq!((&q["op"], &q["yolo"]), (&json!("send"), &json!(true)));
            assert!(state.prepare(&plan(json!(true))).is_err());
            assert!(state.prepare(&plan(json!(false))).is_ok());
            assert!(
                state
                    .prepare(&json!({"op":"send","text":"x","target":"module"}))
                    .is_err()
            );
        }
        for status in ["", "running", "waiting", "stopping", "done", "failed"] {
            state.status = status.into();
            assert_eq!(state.prepare(&send("more")).is_ok(), status != "stopping");
            let mut q = send(" /btw  why\nso? ");
            q["plan"] = (status == "done").into();
            let q = state.prepare(&q).unwrap();
            assert_eq!(
                (&q["op"], &q["text"]),
                (&json!("aside"), &json!("why\nso?"))
            );
            assert_eq!(q["conversationRevision"], 5);
            assert!(q.get("yolo").is_none() && q.get("plan").is_none());
        }
        assert!(state.prepare(&send("/btw ")).is_err());
        assert_eq!(state.prepare(&send("/btween")).unwrap()["op"], "send");
        assert_eq!(aside("see /btw"), None);
        // Nobody can answer beside a chat that has not started.
        state.conversation.clear();
        assert!(state.prepare(&send("/btw why?")).is_err());
        assert!(state.prepare(&send("why?")).is_ok());
    }

    #[test]
    fn a_streaming_answer_does_not_make_a_message_to_the_same_chat_stale() {
        let mut b = Board {
            version: 1000,
            ..Default::default()
        };
        b.snapshot = serde_json::from_value(
            json!({"project":"p","conversation":"c","run":"r","status":"running"}),
        )
        .unwrap();
        let send = json!({"op":"send","text":"more","project":"p","conversation":"c"});
        let stop = json!({"op":"stop","run":"r"});
        for (version, ok) in [(1000, true), (990, true), (900, false), (1001, false)] {
            assert_eq!(b.current(version, &send), ok);
            assert_eq!(b.current(version, &stop), ok);
        }
        for (key, value) in [("conversation", json!("other")), ("project", Value::Null)] {
            let mut other = send.clone();
            other[key] = value;
            assert!(!b.current(990, &other), "{key}");
        }
        assert!(!b.current(990, &json!({"op":"stop","run":"old"})));
        assert!(!b.current(990, &json!({"op":"decide","run":"r"})));
        // A finished request is something the user has to see first.
        b.snapshot.status = "done".into();
        assert!(!b.current(990, &send));
        b.snapshot.status = "running".into();
        b.snapshot.conversation.clear();
        assert!(!b.current(990, &json!({"op":"send","project":"p","conversation":""})));
    }

    #[test]
    fn added_messages_side_answers_and_a_plan_show_where_they_stand() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        let reply = json!({"installed":true,"project":"p","conversation":"c","status":"running","run":"r",
            "projects":[{"id":"p"}],"conversations":[{"id":"c"}],
            "events":[
                {"seq":1,"kind":"user","body":"goal"},
                {"seq":2,"kind":"note","state":"queued","body":"usage_limit"},
                {"seq":3,"kind":"aside","state":"running","body":"why?"},
                {"seq":4,"kind":"reply","agent":"Codex","model":"gpt","body":"**because**","exchange":{"question":"why?"}},
                {"seq":5,"kind":"reply","agent":"Codex","state":"failed","body":"usage_limit","exchange":{"question":"and?"}}],
            "tasks":[{"id":"a","kind":"propose","status":"running","result":"step one","profile":{"agent":"Codex"}}],
            "approvals":[{"id":"x","kind":"proposal","body":"{\"files\":[]}"},
                         {"id":"y","kind":"proposal","body":"{\"files\":[\"a.rs\",\"b.rs\"]}"}]});
        board.accept(reply, &json!({"op":"snapshot"}), 5).unwrap();
        board.snapshot.home_events = board.snapshot.events.clone();
        drop(board);
        let view = client.overview(0, false).unwrap();
        let roles: Vec<_> = view.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(
            roles,
            ["user", "note", "aside", "reply", "reply", "assistant"]
        );
        let mine: Vec<_> = view
            .messages
            .iter()
            .map(VibeMessage::is_user_action)
            .collect();
        assert_eq!(mine, [true, true, true, false, false, false]);
        // The user's words stay as they are. Only the runner's own code is translated.
        assert_eq!(view.messages[1].body, "usage_limit");
        for body in [
            &view.messages[4].body,
            &view.events[4].body,
            &view.home_events[4].body,
        ] {
            assert_eq!(body, t("vibe.usage_limit"));
        }
        assert!(view.messages[4].blocks.is_empty() && !view.messages[3].blocks.is_empty());
        assert_eq!(view.messages[3].exchange.as_ref().unwrap().question, "why?");
        assert!(view.messages[5].streaming);
        assert_eq!(view.approvals[0].body, t("vibe.proposal_ready"));
        assert_eq!(
            view.approvals[1].body,
            crate::tr!("vibe.proposal_changed", "a.rs, b.rs")
        );
        assert!(view.approvals.iter().all(VibeApproval::is_plan));
        for (role, state, online, offline) in [
            ("note", "queued", "vibe.note_queued", ""),
            ("note", "sending", "vibe.note_queued", ""),
            ("note", "sent", "vibe.note_sent", "vibe.note_sent"),
            ("note", "unsent", "vibe.note_unsent", "vibe.note_unsent"),
            ("note", "unsure", "vibe.note_unsure", "vibe.note_unsure"),
            ("aside", "queued", "vibe.aside_running", ""),
            ("aside", "running", "vibe.aside_running", ""),
            ("aside", "done", "", ""),
            ("tool", "running", "", ""),
        ] {
            let m = VibeMessage {
                role: role.into(),
                state: state.into(),
                ..Default::default()
            };
            assert_eq!(
                (m.delivery(true), m.delivery(false)),
                (online, offline),
                "{role} {state}"
            );
        }
    }

    #[test]
    fn agents_messages_keep_their_sender_receiver_and_a_short_preview() {
        let long = format!("**Decision**\n\n{}", "word ".repeat(200));
        let mut b = Board::default();
        b.accept(
            json!({"installed":true,"project":"p","conversation":"c","status":"waiting","run":"r",
            "projects":[{"id":"p","settings":{"orchestrate":true,"discuss":true,"roles":{"ux":{},"core":{}}}}],
            "conversations":[{"id":"c","orchestrate":2}],
            "events":[
                {"seq":1,"kind":"plan","agent":"Codex","body":"0"},
                {"seq":2,"kind":"plan","agent":"Codex","body":"2"},
                {"seq":3,"kind":"discuss","agent":"Codex","body":"Tabs?",
                 "exchange":{"members":[{"role":"ux","agent":"Claude"},{"role":"core","agent":"Grok"}]}},
                {"seq":4,"kind":"statement","agent":"Claude","task":"a","body":long,
                 "exchange":{"name":"ux 1","role":"ux","turn":1}},
                {"seq":5,"kind":"delegate","agent":"Codex","task":"b","body":"Fix it",
                 "exchange":{"peer":"Claude","name":"b","role":"ux","done":"tests","depends":["a"]}},
                {"seq":6,"kind":"report","agent":"Claude","task":"b","body":"Fixed",
                 "exchange":{"peer":"Codex","name":"b","role":"ux"}}],
            "approvals":[{"id":"x","kind":"limit","revision":1,"body":"{\"tasks\":4,\"total\":18,\"parallel\":3}"},
                         {"id":"y","kind":"permission","revision":1,"body":"{\"tasks\":4}"}]}),
            &b.scope(),
            1,
        )
        .unwrap();
        let state = &b.snapshot;
        let shown: Vec<_> = state.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(
            shown,
            ["plan", "plan", "discuss", "statement", "delegate", "report"]
        );
        let read = |i: usize| {
            let mut body = state.messages[i].body.clone();
            localize_event(&state.messages[i].role, "", &mut body);
            body
        };
        assert_eq!(read(0), t("vibe.plan_direct"));
        assert_eq!(read(1), crate::tr!("vibe.plan_split", 2));
        assert_eq!(read(4), "Fix it");
        let exchange = |i: usize| state.messages[i].exchange.as_ref().unwrap();
        assert!(state.messages[0].exchange.is_none());
        assert_eq!(exchange(2).members[1].agent, "Grok");
        assert_eq!(exchange(3).turn, 1);
        assert_eq!(state.messages[3].task, "a");
        assert!(exchange(3).excerpt.starts_with("Decision"));
        assert!(exchange(3).excerpt.len() < long.len() / 2);
        assert_eq!(exchange(4).depends, ["a"]);
        assert_eq!(
            (exchange(5).peer.as_str(), exchange(5).excerpt.as_str()),
            ("Codex", "")
        );
        let ask = |i: usize| {
            let mut body = state.approvals[i].body.clone();
            localize_approval(&state.approvals[i].kind, &mut body);
            body
        };
        assert_eq!(ask(0), crate::tr!("vibe.plan_size", 4, 18, 3));
        assert_eq!(ask(1), "{\"tasks\":4}");
        assert_eq!((state.level(), state.roles()), (2, 2));
    }

    #[test]
    fn yolo_is_only_forwarded_as_a_boolean_with_a_new_run() {
        let state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p", "conversation":"c", "status":"failed", "run":"r",
            "projects":[{"id":"p","settings":{"orchestrate":false}}], "conversations":[{"id":"c"}]
        }))
        .unwrap();
        let send = json!({"op":"send","text":"hello"});
        let restart = json!({"op":"restart","run":"r","confirmed":true});
        for request in [&send, &restart] {
            assert!(state.prepare(request).unwrap().get("yolo").is_none());
            for yolo in [true, false] {
                let mut q = request.clone();
                q["yolo"] = yolo.into();
                assert_eq!(state.prepare(&q).unwrap()["yolo"], yolo);
            }
            let mut q = request.clone();
            q["yolo"] = "true".into();
            assert_eq!(state.prepare(&q), Err(Error::InvalidArgument));
        }
        let toggle = json!({"op":"toggle","field":"isolate","yolo":true});
        assert_eq!(state.prepare(&toggle), Err(Error::InvalidArgument));
        let field = json!({"op":"toggle","field":"yolo"});
        assert_eq!(state.prepare(&field), Err(Error::InvalidArgument));
    }

    #[test]
    fn folder_reads_work_before_registration_and_preserve_selection_and_receipts() {
        let mut b = Board::default();
        let input = json!({"op":"folders","path":"","page":0});
        assert!(b.prepare(&input).is_err());
        b.accept(json!({"installed":true}), &b.scope(), 7).unwrap();
        assert_eq!(b.prepare(&input).unwrap(), input);
        for invalid in [
            json!({"op":"folders","path":"bad\nname","page":0}),
            json!({"op":"folders","path":"","page":-1}),
            json!({"op":"folders","path":"","page":0,"text":"draft"}),
        ] {
            assert!(b.prepare(&invalid).is_err());
        }
        b.accept(
            json!({"installed":true,"project":"p","conversation":"c","detail":{"folder":"src"}}),
            &b.scope(),
            7,
        )
        .unwrap();
        b.snapshot.ack = "sent".into();
        let snapshot = b.snapshot.clone();
        let mut request = b.prepare(&input).unwrap();
        assert_eq!(request, input);
        request["id"] = "read".into();
        b.folders = Some(VibeFolders {
            id: "read".into(),
            loading: true,
            ..Default::default()
        });
        let reply = json!({"installed":true,"requestId":"read","path":"C:\\Users","parent":"C:\\",
            "page":0,"entries":[{"name":"한 글","path":"C:\\Users\\한 글"}]});
        assert_eq!(
            b.receive(reply.clone(), &request, 6),
            Err(Error::StaleGeneration)
        );
        b.accept(reply.clone(), &json!({"op":"folders","id":"older"}), 7)
            .unwrap();
        assert!(b.folders.as_ref().unwrap().loading);
        b.receive(reply, &request, 7).unwrap();
        let page = b.folders.as_ref().unwrap();
        assert!(!page.loading && !page.failed && !b.busy);
        assert_eq!(page.entries[0].path, "C:\\Users\\한 글");
        assert_eq!(b.snapshot, snapshot);
        b.folders.as_mut().unwrap().loading = true;
        b.receive(
            json!({"installed":true,"requestId":"read","error":"path"}),
            &request,
            7,
        )
        .unwrap();
        assert!(b.folders.as_ref().unwrap().failed);
        assert_eq!(b.snapshot, snapshot);
        assert!(b.error.is_empty());
        b.invalidate();
        assert!(b.folders.is_none());
    }

    #[test]
    fn importing_only_uses_paths_from_the_latest_verified_session_on_this_connection() {
        let mut b = Board::default();
        b.accept(json!({"installed":true}), &b.scope(), 7).unwrap();
        let input = json!({"op":"sessionFolder","session":"$9","name":"work"});
        for invalid in [
            json!({"op":"sessionFolder","session":"-a","name":"work"}),
            json!({"op":"sessionFolder","session":"$9","name":"dgl-vibe-0123456789abcdef0123456789abcdef"}),
            json!({"op":"sessionFolder","session":"$9","name":"work","path":"/etc"}),
        ] {
            assert!(b.prepare(&invalid).is_err());
        }
        let mut request = b.prepare(&input).unwrap();
        request["id"] = "preview".into();
        let import =
            json!({"op":"importSession","preview":"preview","path":"/repo","confirmed":true});
        assert!(b.prepare(&import).is_err());
        let target = json!({"session":"$9","name":"work","token":"12:7:%2","root":"/repo"});
        let mut reply = json!({"installed":true,"requestId":"preview","page":0,
            "path":"/repo/src","entries":[],"tmux":target});
        for id in ["$8", "$9"] {
            b.folders = Some(VibeFolders {
                id: "preview".into(),
                loading: true,
                ..Default::default()
            });
            reply["tmux"]["session"] = id.into();
            b.receive(reply.clone(), &request, 7).unwrap();
            assert_eq!(b.prepare(&import).is_ok(), id == "$9");
        }
        assert_eq!(
            b.prepare(&import).unwrap(),
            json!({"op":"importSession","tmux":target,"discover":true,
            "path":"/repo","cwd":"/repo/src","confirmed":true})
        );
        for (key, value) in [
            ("path", json!("/etc")),
            ("preview", json!("old")),
            ("confirmed", json!(false)),
            ("tmux", target),
        ] {
            let mut invalid = import.clone();
            invalid[key] = value;
            assert!(b.prepare(&invalid).is_err());
        }
        b.invalidate();
        assert!(b.prepare(&import).is_err());
    }

    #[test]
    fn reference_reads_never_send_the_query_or_replace_a_newer_selection_or_receipt() {
        let mut b = Board::default();
        let snapshot =
            json!({"installed":true,"project":"p","projects":[{"id":"p"}],"conversation":"c"});
        b.accept(snapshot.clone(), &b.scope(), 4).unwrap();
        b.snapshot.ack = "sent".into();
        let mut request = b.snapshot.prepare(&json!({"op":"references"})).unwrap();
        assert_eq!(request, json!({"op":"references","project":"p"}));
        for field in [
            "project",
            "target",
            "name",
            "query",
            "text",
            "workspace",
            "initial",
        ] {
            assert!(
                b.snapshot
                    .prepare(&json!({"op":"references",(field):"secret"}))
                    .is_err()
            );
        }
        request["id"] = "read".into();
        b.references = Some(VibeReferences {
            id: "read".into(),
            loading: true,
            ..Default::default()
        });
        let result = json!({"installed":true,"project":"p","paths":["src/한 글.rs","/bad","..",".",
            "src/./a","a\nb",".Git/config","a/.dgl-edit-1","a\\b","C:/outside"]});
        b.busy = true;
        b.accept(result.clone(), &request, 3).unwrap();
        b.accept(
            result.clone(),
            &json!({"op":"references","project":"p","id":"old"}),
            4,
        )
        .unwrap();
        assert!(b.references.as_ref().unwrap().loading);
        b.accept(result.clone(), &request, 4).unwrap();
        assert_eq!(b.references.as_ref().unwrap().paths, ["src/한 글.rs"]);
        assert_eq!(b.snapshot.ack, "sent");
        assert!(b.busy);
        b.references.as_mut().unwrap().loading = true;
        b.accept(json!({"installed":true,"project":"other"}), &b.scope(), 4)
            .unwrap();
        b.accept(result.clone(), &request, 4).unwrap();
        assert!(b.references.is_none());
        b.accept(snapshot, &b.scope(), 4).unwrap();
        b.references = Some(VibeReferences {
            id: "read".into(),
            loading: true,
            ..Default::default()
        });
        b.invalidate();
        b.accept(result, &request, 4).unwrap();
        assert!(b.references.is_none());
    }

    #[test]
    fn disconnect_discards_mutations_and_requires_new_snapshot() {
        let mut b = Board::default();
        let snapshot =
            json!({"installed":true,"project":"host-project","conversation":"chat","seq":42});
        b.accept(snapshot.clone(), &b.scope(), 3).unwrap();
        b.pending = Some(json!({"op":"send","text":"sensitive goal"}));
        b.busy = true;
        b.invalidate();
        assert!(b.pending.is_none() && b.generation.is_none());
        assert_eq!(b.error, "uncertain");
        assert_eq!(b.scope()["op"], "snapshot");
        assert!(!b.scope().to_string().contains("sensitive"));
        b.accept(snapshot, &b.scope(), 4).unwrap();
        let old = json!({"installed":true,"project":"host-project","conversation":"chat","seq":41});
        assert_eq!(b.accept(old, &b.scope(), 4), Err(Error::StaleGeneration));
        assert_eq!(b.snapshot.seq, 42);
        assert_eq!(b.accept(json!([]), &b.scope(), 4), Err(Error::Protocol));
    }

    #[test]
    fn approval_actions_have_scope_and_message_links_cannot_issue_commands() {
        let mut state:VibeHostOverview=serde_json::from_value(json!({"installed":true,"project":"p","conversation":"c",
            "projects":[{"id":"p","name":"Project","settings":{}}],
            "conversations":[{"id":"c","name":"Chat","revision":4}],
            "events":[{"kind":"assistant","body":"[read](src/main.rs) [unsafe](../secret) [run](command:delete)"}],
            "approvals":[{"id":"q","kind":"permission","revision":2,"task":"a","body":"test"}]})).unwrap();
        state.build_messages();
        assert_eq!(state.messages[0].links, ["src/main.rs"]);
        let mut decision =
            json!({"op":"decide","approval":"q","answer":false,"revision":1,"project":"other"});
        assert_eq!(state.prepare(&decision), Err(Error::StaleGeneration));
        decision["revision"] = 2.into();
        for answer in [true, false] {
            decision["answer"] = answer.into();
            let request = state.prepare(&decision).unwrap();
            assert_eq!(request["project"], "p");
            assert_eq!(request["conversation"], "c");
            assert_eq!(request["answer"], answer);
        }
        for name in [
            "/outside",
            "../secret",
            "nested/.git/info",
            "a\\..\\secret",
            "a:b",
        ] {
            assert_eq!(
                state.prepare(&json!({"op":"file","name":name})),
                Err(Error::InvalidArgument)
            );
        }
        assert!(state.prepare(&json!({"op":"save","revision":"0".repeat(64),"name":"ok","text":"😀".repeat(65536),"newline":"CRLF","bom":true})).is_err());
        assert!(state.prepare(&json!({"op":"save","revision":"0".repeat(64),"name":"ok","text":"hello","newline":"LF","workspace":"w"})).is_err());
    }
    #[test]
    fn home_reads_preserve_selection_receipts_and_full_bodies_across_live_gaps() {
        let mut b = Board::default();
        let summary = json!({"summary":true});
        let page = |seqs: &[u64], more: bool| {
            json!({"installed":true,"project":"p","conversation":"chat","seq":20,
            "homeOlder":more, "events":seqs.iter().map(|n| json!({"seq":n,"project":"other","conversation":"c",
            "truncated":true,"body":"첫 줄"})).collect::<Vec<_>>()})
        };
        b.accept(json!({"installed":true,"project":"p","conversation":"chat","events":[{"seq":2,"kind":"user","body":"draft"}]}),
            &json!({"op":"snapshot","id":"receipt"}),1).unwrap();
        b.accept(page(&[4, 3, 4], true), &summary, 1).unwrap();
        let older = json!({"op":"homeOlder","before":999});
        let q = b.snapshot.prepare(&older).unwrap();
        assert_eq!(q, json!({"op":"homeOlder","before":3}));
        b.accept(page(&[1, 2, 3], false), &q, 1).unwrap();
        assert!(b.snapshot.prepare(&older).is_err());
        let body = json!({"op":"homeBody","seqs":[4],"query":"private"});
        let q = b.snapshot.prepare(&body).unwrap();
        assert_eq!(q, json!({"op":"homeBody","seqs":[4]}));
        b.accept(json!({"installed":true,"events":[{"seq":4,"project":"other","conversation":"c","body":"첫 줄\nneedle"}],"missing":[]}),&q,1).unwrap();
        b.accept(page(&[3, 4, 5], true), &summary, 1).unwrap();
        assert!(!b.snapshot.home_older);
        assert!(b.snapshot.prepare(&body).is_err());
        b.accept(page(&[8, 9], true), &summary, 1).unwrap();
        let q = b.snapshot.prepare(&older).unwrap();
        assert_eq!(q["before"], 8);
        for _ in 0..2 {
            b.accept(page(&[7, 8, 5, 6, 6], true), &q, 1).unwrap();
        }
        assert!(!b.snapshot.home_older);
        assert_eq!(
            b.snapshot
                .home_events
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            (1..=9).collect::<Vec<_>>()
        );
        assert_eq!(b.snapshot.home_events[3].body, "첫 줄\nneedle");
        assert_eq!(b.snapshot.ack, "receipt");
        assert_eq!(b.snapshot.conversation, "chat");
        assert_eq!(b.snapshot.messages[0].body, "draft");
        b.reading_home = true;
        b.invalidate();
        assert!(b.error.is_empty() && !b.reading_home);
    }

    #[test]
    fn disappearing_preview_moves_its_cursor_and_wrong_scope_never_replaces_the_body() {
        let mut b = Board::default();
        let summary = json!({"summary": true});
        b.accept(
            json!({"installed":true,"homeOlder":true,"events":[
                {"seq":7,"project":"p","conversation":"a","body":"start","truncated":true},
                {"seq":8,"project":"p","conversation":"b","body":"start","truncated":true}
            ]}),
            &summary,
            5,
        )
        .unwrap();
        let read = b
            .snapshot
            .prepare(&json!({"op":"homeBody","seqs":[7,8]}))
            .unwrap();
        b.accept(
            json!({"installed":true,"missing":[7],"events":[
                {"seq":8,"project":"p","conversation":"a","body":"start - other chat"}
            ]}),
            &read,
            5,
        )
        .unwrap();
        assert_eq!(b.snapshot.home_events.len(), 1);
        assert_eq!(b.snapshot.home_events[0].body, "start");
        assert!(b.snapshot.home_events[0].truncated);
        let older = b.snapshot.prepare(&json!({"op":"homeOlder"})).unwrap();
        assert_eq!(older["before"], 8);
        b.accept(json!({"installed":true,"error":"large"}), &older, 5)
            .unwrap();
        assert_eq!(b.home_error, "large");
        assert!(b.error.is_empty() && b.snapshot.home_older);
        b.accept(
            json!({"installed":true,"events":[],"homeOlder":false}),
            &older,
            5,
        )
        .unwrap();
        assert!(b.home_error.is_empty() && !b.snapshot.home_older);
    }

    #[test]
    fn home_and_older_pages_keep_the_live_conversation_isolated() {
        let mut b = Board::default();
        let snapshot = |a: u64, c: u64, older: bool| {
            json!({"installed":true,"project":"p","conversation":"c",
            "events":[{"seq":a,"kind":"user"},{"seq":c,"kind":"assistant"}],"older":older})
        };
        b.accept(snapshot(3, 4, true), &b.scope(), 1).unwrap();
        b.accept(snapshot(1, 2, false), &json!({"before":3,"id":"read"}), 1)
            .unwrap();
        b.accept(snapshot(11, 12, false), &json!({"summary":true}), 1)
            .unwrap();
        assert_eq!(b.snapshot.messages.len(), 4);
        assert_eq!(b.snapshot.home_events[0].seq, 11);
        b.accept(snapshot(4, 5, true), &b.scope(), 1).unwrap();
        assert_eq!(
            b.snapshot.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5]
        );
        assert!(!b.snapshot.older);
    }
    #[test]
    fn questions_are_read_with_every_snapshot_and_never_revive_a_closed_workspace() {
        let client = Client::default();
        let ask = |id: &str| json!([{"id":id,"kind":"permission","agent":"Claude"}]);
        let detail = |asks: Value| {
            json!({"installed":true,"project":"p","conversation":"c","seq":1,
                "projects":[{"id":"p","name":"app"}],
                "summaries":[{"project":"p","conversation":"c","name":"Fix","status":"waiting","asks":asks}]})
        };
        assert!(client.questions(false).is_none());
        {
            let mut b = client.board.lock().unwrap();
            assert!(b.unused());
            b.receive(detail(json!([])), &json!({"op":"snapshot"}), 1)
                .unwrap();
        }
        let read = client.questions(false).unwrap();
        assert!(read.running && read.open.is_empty());
        // The inbox has its own lease. It neither renews nor replaces the workspace's.
        client.questions(true);
        {
            let mut b = client.board.lock().unwrap();
            assert!(b.requested.is_none() && b.followed() && !b.unused());
        }
        client.disconnect();
        let closed = client.overview(0, false).unwrap();
        assert!(!closed.connected);
        {
            let mut b = client.board.lock().unwrap();
            b.receive(detail(ask("a")), &json!({"op":"questions"}), 1)
                .unwrap();
            assert!(b.generation.is_none() && !b.detail_ready);
        }
        assert!(client.overview(closed.version, false).is_none());
        let read = client.questions(false).unwrap();
        let (chat, open) = &read.open[0];
        assert_eq!(
            (chat.project_name.as_str(), chat.name.as_str()),
            ("app", "Fix")
        );
        assert_eq!((open.id.as_str(), open.agent.as_str()), ("a", "Claude"));
        // A failed read takes nothing back and leaves no message for the workspace.
        client
            .board
            .lock()
            .unwrap()
            .receive(
                json!({"installed":true,"error":"invalid"}),
                &json!({"op":"questions"}),
                1,
            )
            .unwrap();
        assert_eq!(client.questions(false).unwrap(), read);
        assert!(client.board.lock().unwrap().error.is_empty());
    }
    #[test]
    fn summary_replaces_previews_without_leaking_into_chat_on_refresh_or_reconnect() {
        let client = Client::default();
        let summary = json!({"op":"snapshot","summary":true});
        let detail = json!({"installed":true,"project":"p","conversation":"c","seq":1,
            "status":"waiting","reviewTask":"tabs","reviewReason":"scope",
            "decision":{"deadline":120,"action":"stop"},
            "events":[{"seq":1,"kind":"user","body":"chat only"}]});
        let home = json!({"installed":true,"project":"p","conversation":"c","seq":2,
            "events":[{"seq":2,"project":"other","conversation":"archived","conversationName":"보관",
                "time":null,"kind":"user","body":"preview"}]});
        {
            let mut b = client.board.lock().unwrap();
            b.accept(detail, &json!({"op":"snapshot"}), 1).unwrap();
            b.accept(home.clone(), &summary, 1).unwrap();
        }
        let first = client.overview(0, true).unwrap();
        assert_eq!(first.messages[0].body, "chat only");
        assert_eq!(first.review_task, "tabs");
        assert_eq!(first.decision.as_ref().unwrap().action, "stop");
        assert!(first.progress.is_none());
        assert_eq!((first.seq, first.detail_seq()), (2, 1));
        let wire = serde_json::to_value(&first).unwrap();
        assert!(wire.get("cachedDetailSeq").is_none());
        for key in ["seq", "project", "conversation", "conversationName", "time"] {
            assert_eq!(wire["homeEvents"][0][key], home["events"][0][key]);
        }
        {
            let mut b = client.board.lock().unwrap();
            b.accept(home.clone(), &summary, 1).unwrap();
        }
        assert!(client.overview(first.version, true).is_none());
        client.disconnect();
        let offline = client.overview(first.version, true).unwrap();
        assert!(!offline.connected);
        client
            .board
            .lock()
            .unwrap()
            .accept(home.clone(), &summary, 2)
            .unwrap();
        let restored = client.overview(offline.version, true).unwrap();
        assert!(restored.connected);
        assert_eq!(restored.detail_seq(), 1);
        assert_eq!(restored.home_events, first.home_events);
        let mut b = client.board.lock().unwrap();
        let mut empty = home.clone();
        empty["events"] = json!([]);
        b.accept(empty, &summary, 2).unwrap();
        assert!(b.snapshot.home_events.is_empty());
        assert_eq!(b.snapshot.events, first.events);
        let mut moved = home;
        moved["project"] = "".into();
        moved["conversation"] = "".into();
        b.accept(moved, &summary, 2).unwrap();
        assert_eq!(b.snapshot.home_events, first.home_events);
        assert_eq!(b.snapshot.detail_seq(), 0);
        assert!(b.snapshot.decision.is_none() && b.snapshot.review_task.is_empty());
        assert!(b.snapshot.events.is_empty() && b.snapshot.messages.is_empty());
    }
    #[test]
    fn file_review_keeps_old_and_new_line_numbers_separate() {
        let rows = diff_lines(
            "--- a/file\n+++ b/file\n@@ -4,2 +7,2 @@\n same\n-old\n+new\n@@ -12 +14 @@\n+more",
        );
        assert_eq!((rows[3].old, rows[3].new), (Some(4), Some(7)));
        assert_eq!((rows[4].old, rows[4].new), (Some(5), None));
        assert_eq!((rows[5].old, rows[5].new), (None, Some(8)));
        assert_eq!(rows[7].new, Some(14));
    }
}
