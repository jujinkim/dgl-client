//! The runner, native clients and isolated fixtures share this data contract.
//! UI state (including unsent content) never enters the connection state stream.
use super::VibeBlock;
use crate::agent::Agent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

macro_rules! record {
    ($name:ident { $($(#[$attr:meta])* $key:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
        #[serde(default, rename_all="camelCase")]
        pub struct $name { $($(#[$attr])* pub $key: $ty,)* }
    };
}
record!(VibeHostOverview {
    version:u64, connected:bool, installed:bool, busy:bool, busy_agent:String, error:String, ack:String,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    runner:Option<super::VibeRunner>,
    projects:Vec<VibeProject>, project:String, summaries:Vec<VibeSummary>,
    conversations:Vec<VibeConversation>, conversation:String, agents:Vec<VibeAgent>, checking_agents:Vec<String>,
    /// Per provider, only for the selected chat (or the new chat's available models).
    fast:BTreeMap<String,VibeFast>,
    usage:Vec<VibeUsage>, checking_usage:Vec<String>,
    home_older:bool, home_loading:bool, home_error:String,
    home_events:Vec<VibeEvent>, events:Vec<VibeEvent>, messages:Vec<VibeMessage>, tasks:Vec<VibeTask>, approvals:Vec<VibeApproval>,
    workspaces:Vec<VibeChanges>, run:String, status:String, progress:Option<VibeProgress>, target:String, seq:u64,
    #[serde(skip_serializing)] decision:Option<VibeDecision>,
    #[serde(skip_serializing)] review_task:String,
    #[serde(skip_serializing)] review_reason:String,
    #[serde(skip_serializing)] applying:bool,
    /// Derived locally from the runner's optional, versioned observations.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    timing:Option<VibeTiming>,
    /// A Home summary carries forward the last detail at its original sequence.
    #[serde(skip)] cached_detail_seq:Option<u64>,
    git:Value, detail:Option<VibeDetail>, older:bool, references:Option<VibeReferences>,
    folders:Option<VibeFolders>, imports:Vec<VibeImport>,
    archived_chats:Option<VibeArchivedChats>
});
record!(VibeFast {
    /// Checked models. An empty list means the provider is currently unavailable.
    models: Vec<String>,
    /// The saved choice. Missing preferences are off.
    enabled: bool,
    /// Only a provider confirmation for this turn can supply a value.
    applied: Option<bool>,
    pending: bool,
    /// The provider paused it for now. Older runners never say so.
    cooldown: bool,
    /// Actual main worker's model and opaque target, never a provider session ID.
    model: String,
    session: String
});
impl VibeFast {
    pub fn supports(&self, model: &str) -> bool {
        self.models.iter().any(|m| m == model)
    }
}
record!(VibeTiming {
    #[serde(skip)] complete:bool,
    run:String, user_seq:Option<u64>, summary:VibeTimeLine,
    steps:Vec<VibeTimeLine>, tasks:BTreeMap<String,Vec<VibeTimeLine>>
});
record!(VibeTimeLine { text:String, since_ms:Option<i64> });
record!(VibeDecision {
    deadline: f64,
    action: String
});
record!(VibeProgress {
    phase:String, agents:String, detail:String, started:Option<f64>, animated:bool,
    #[serde(skip_serializing_if = "Option::is_none")] deadline:Option<f64>
});
// Input includes the cached part.
record!(VibeTokens {
    input: u64,
    cached: u64,
    output: u64
});
record!(VibeLimit { window:String, used:f64, resets_at:Option<f64>, scope:String });
record!(VibeUsage { agent:String, limits:Vec<VibeLimit>, sampled:f64, blocked:f64, blocked_models:Vec<String>,
    chat:Option<VibeTokens>, hours:Option<VibeTokens>, week:Option<VibeTokens> });
record!(VibeFolders {
    id: String,
    loading: bool,
    failed: bool,
    path: String,
    parent: String,
    entries: Vec<VibeFolder>,
    page: u32,
    more: bool,
    tmux: Option<VibeSession>
});
record!(VibeSession {
    session: String,
    name: String,
    token: String,
    root: String
});
pub fn manager_session(name: &str) -> bool {
    name.strip_prefix("dgl-vibe-").is_some_and(|id| {
        id.len() == 32 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    })
}
record!(VibeFolder {
    name: String,
    path: String
});
record!(VibeReferences {
    id: String,
    loading: bool,
    failed: bool,
    paths: Vec<String>,
    truncated: bool
});
record!(VibeArchivedChats {
    id: String,
    project: String,
    loading: bool,
    failed: bool,
    conversations: Vec<VibeConversation>
});
record!(VibeProject {
    id: String,
    name: String,
    path: String,
    revision: u64,
    settings: Value
});
impl VibeProject {
    /// Older projects without this setting have automatic archiving turned off.
    pub fn auto_archive_days(&self) -> u8 {
        archive_days(&self.settings["autoArchiveDays"]).unwrap_or_default()
    }
}

impl VibeProject {
    /// The ceiling for tasks of one YOLO request: what happens beyond it and their
    /// number. None if the runner is too old to know it.
    pub fn yolo_cap(&self) -> Option<(&str, u64)> {
        yolo_cap(&self.settings["yoloCap"])
    }
}

pub(super) fn yolo_cap(value: &Value) -> Option<(&str, u64)> {
    let mode = value["mode"]
        .as_str()
        .filter(|m| matches!(*m, "warn" | "block" | "off"))?;
    let tasks = value["tasks"].as_u64().filter(|n| (16..=512).contains(n))?;
    Some((mode, tasks))
}

pub(super) fn archive_days(value: &Value) -> Option<u8> {
    value
        .as_u64()
        .filter(|&days| days <= 15)
        .map(|days| days as u8)
}
// What the open project would take over from another project of this host account.
// `token` names the compared state of both, `ready` allows to apply it and `notice` says why not.
record!(VibeImport { project:String, name:String, path:String, token:String, ready:bool, notice:String,
    items:Vec<VibeImportItem> });
// `kind` is main, role, fallback or level, `name` the role or the place in the list and `state`
// added, changed, removed or kept. Both values are a profile or null, or the level as a number.
record!(VibeImportItem {
    kind: String,
    name: String,
    state: String,
    current: Value,
    next: Value,
    error: String
});
// One question or approval request that waits for the user. `agent` is the one that asked.
record!(VibeAsk {
    id: String,
    kind: String,
    agent: String
});
record!(VibeSummary { project:String, conversation:String, name:String, agent:String,
    status:String, approvals:u32, reviews:u32, previous_reviews:u32, applying:u32, applied:u32,
    original_changed:bool, total:u32, done:u32, time:Option<f64>, started:Option<f64>, asks:Vec<VibeAsk> });
impl VibeSummary {
    /// Older runners only report the total. Keep those reviews visible.
    pub fn pending_reviews(&self) -> u32 {
        self.reviews
            .saturating_sub(self.previous_reviews)
            .saturating_sub(self.applying)
    }
    pub fn running(&self) -> bool {
        running(&self.status)
    }
}
record!(VibeConversation { id:String, name:String, archived:u8, revision:u64, orchestrate:u8,
    status:Option<String>, profile:Value,
    /// Unix seconds of the last completed response, if known to the runner.
    last_completed_at:Option<f64> });
record!(VibeAgent { agent:String, active:bool, version:String, path:String, installed:bool,
    config:Value, can_install:bool, token:Option<String>, installer:Option<String>, error:Option<String>, models:BTreeMap<String,Vec<String>> });
impl VibeAgent {
    pub fn selectable(&self) -> bool {
        self.active && !self.models.is_empty()
    }
}
record!(VibePlan { id:String, role:String, goal:String, depends:Vec<String>, paths:Vec<String>,
    access:String, target:String, done:String, turn:u32 });
record!(VibeTask { id:String, round:u32, stage:u32, kind:String, spec:VibePlan, profile:Value, origin:Value, access:String, status:String, error:String,
    #[serde(skip_serializing_if = "String::is_empty")]
    skipped:String,
    /// The host points out a running task without output. It goes into `progress`.
    #[serde(skip_serializing)] quiet:Option<VibeQuiet>,
    files:Vec<String>, cwd:String, result:String, wait:String, crew:u32, blocks:Vec<VibeBlock>, links:Vec<String> });
impl VibeTask {
    /// Its words go straight to the chat. The other steps of the main agent only write JSON.
    pub fn writes_reply(&self) -> bool {
        matches!(self.kind.as_str(), "main" | "propose")
    }
}
record!(VibeQuiet {
    /// Unix seconds of the last output, by the host's clock until `prepare_timing`.
    since: f64,
    /// A tool or an agent of the CLI is still running, which is often silent.
    tool: bool,
    /// Whether the CLI answers other requests. None if it cannot be asked.
    alive: Option<bool>
});
record!(VibeMember {
    role: String,
    agent: String
});
// What agents tell each other: an instruction, a report, or a discussion with
// its members and their statements. The event's agent is the sender.
// The answer to a side question repeats that question.
record!(VibeExchange { peer:String, name:String, role:String, done:String, depends:Vec<String>, turn:u32,
    members:Vec<VibeMember>, excerpt:String, question:String,
    #[serde(skip_serializing_if = "String::is_empty")]
    reason:String });
record!(VibeEvent { seq:u64, task:String, kind:String, body:String, time:Option<f64>, agent:String, model:String, state:String,
    exchange:Option<VibeExchange>, truncated:bool, more_before:bool,
    project:String, conversation:String, conversation_name:String });
record!(VibeMessage { seq:u64, role:String, body:String, agent:String, model:String, state:String, time:Option<f64>, streaming:bool, blocks:Vec<VibeBlock>, links:Vec<String>,
    task:String, exchange:Option<VibeExchange> });
/// Who did something, as every view names it. Entries of older runners lack the model.
pub fn agent_model(agent: &str, model: &str) -> String {
    let agent = Agent::named(agent).map_or(agent, |a| a.label());
    [agent, model]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
impl VibeMessage {
    pub fn author(&self) -> String {
        agent_model(&self.agent, &self.model)
    }
    /// How far a tool is. Without a connection nobody knows whether it still runs.
    pub fn tool_state(&self, connected: bool) -> &str {
        match self.state.as_str() {
            "running" | "waiting" if !connected => "",
            state => state,
        }
    }
    pub fn is_user_action(&self) -> bool {
        self.state != "timeout"
            && matches!(
                self.role.as_str(),
                "user" | "note" | "aside" | "answer" | "approved" | "declined"
            )
    }
    /// What became of a message sent beside a request, as a translation key.
    /// Without a connection nobody knows whether it still waits.
    pub fn delivery(&self, connected: bool) -> &'static str {
        match (self.role.as_str(), self.state.as_str()) {
            ("note", "queued" | "sending") if connected => "vibe.note_queued",
            ("note", "sent") => "vibe.note_sent",
            ("note", "unsent") => "vibe.note_unsent",
            ("note", "unsure") => "vibe.note_unsure",
            ("aside", "queued" | "running") if connected => "vibe.aside_running",
            _ => "",
        }
    }
}
record!(VibeApproval {
    id: String,
    task: String,
    kind: String,
    body: String,
    revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    form: Option<super::QuestionForm>
});
impl VibeApproval {
    /// Something to agree with before the work goes on. It can also be sent back with changes.
    pub fn is_plan(&self) -> bool {
        matches!(self.kind.as_str(), "plan" | "limit" | "proposal")
    }
}
record!(VibeChanges {
    id: String,
    task: String,
    path: String,
    status: String,
    digest: String,
    source: String,
    base: String
});
record!(VibeEntry {
    name: String,
    directory: bool
});
record!(VibeDocument {
    file: String,
    text: String,
    revision: String,
    newline: String,
    bom: bool,
    editable: bool
});
record!(VibeFileChange {
    name: String,
    status: String,
    added: u32,
    removed: u32
});
record!(VibeDiffLine { old:Option<u32>, new:Option<u32>, text:String, kind:String });
record!(VibeDetail { folder:String, parent:String, entries:Vec<VibeEntry>, document:Option<VibeDocument>,
    git:bool, base:String, files:Vec<String>, changes:Vec<VibeFileChange>, modules:Vec<Value>,
    workspace:String, target:String, file:String, digest:String, lines:Vec<VibeDiffLine>, text:String });
record!(VibeReviewComment {
    workspace: String,
    task: String,
    file: String,
    digest: String,
    side: String,
    start: u32,
    end: u32,
    context: String,
    body: String
});

/// Whether this CLI can work with agents of its own inside one request.
pub fn native_agents(profile: &Value) -> bool {
    matches!(profile["agent"].as_str(), Some("Claude" | "Codex"))
}

fn running(status: &str) -> bool {
    matches!(status, "running" | "waiting" | "stopping")
}

pub fn collaboration_level(settings: &Value) -> u8 {
    match (settings["orchestrate"] == true, settings["discuss"] == true) {
        (false, _) if settings["native"] == true => 3,
        (false, _) => 0,
        (_, false) => 1,
        _ => 2,
    }
}

impl VibeHostOverview {
    /// Use the snapshot which opened the control, including its version when submitting.
    pub fn fast_request(&self, agent: &str, enabled: bool) -> Option<Value> {
        let state = self.fast.get(agent)?;
        let chat = self.chat()?;
        if chat.archived != 0
            || self.status == "stopping"
            || !Agent::ALL.iter().any(|a| a.key() == agent)
            || (state.models.is_empty() && (enabled || !state.enabled))
            || (self.running() && self.run.is_empty())
        {
            return None;
        }
        Some(serde_json::json!({
            "op":"fast","project":self.project,"conversation":self.conversation,
            "agent":agent,"enabled":enabled,"run":if self.running() { &self.run } else { "" },
            "session":state.session
        }))
    }

    /// Sequence of the chat data even when a more recent host summary has arrived.
    pub fn detail_seq(&self) -> u64 {
        self.cached_detail_seq.unwrap_or(self.seq)
    }

    pub fn selected(&self) -> Option<&VibeProject> {
        self.projects.iter().find(|p| p.id == self.project)
    }
    pub fn chat(&self) -> Option<&VibeConversation> {
        self.conversations
            .iter()
            .find(|c| c.id == self.conversation)
    }
    /// The chosen collaboration level of the open chat, or of the project for a new one.
    pub fn level(&self) -> u8 {
        self.chat().map(|c| c.orchestrate).unwrap_or_else(|| {
            self.selected()
                .map_or(0, |p| collaboration_level(&p.settings))
        })
    }
    /// Without roles the main agent works alone, and a discussion needs two of them.
    pub fn roles(&self) -> u8 {
        self.selected()
            .and_then(|p| p.settings["roles"].as_object())
            .map_or(0, |roles| roles.len().min(2) as u8)
    }
    pub fn running(&self) -> bool {
        running(&self.status)
    }
    pub fn profile(&self) -> &Value {
        self.chat()
            .map(|c| &c.profile)
            .filter(|p| p.is_object())
            .or_else(|| self.selected().map(|p| &p.settings["main"]))
            .unwrap_or(&Value::Null)
    }
    /// A tool runs only while its task does, whatever an older page still says,
    /// and it pauses with its task until the user has answered.
    fn tool_state<'a>(&self, event: &'a VibeEvent) -> &'a str {
        if event.state != "running" || event.kind != "tool" {
            return &event.state;
        }
        let running = |task: &VibeTask| task.id == event.task && task.status == "running";
        if !self.tasks.iter().any(running) {
            ""
        } else if self.approvals.iter().any(|a| a.task == event.task) {
            "waiting"
        } else {
            "running"
        }
    }
    pub fn build_messages(&mut self) {
        self.rebuild_messages(&[]);
    }
    pub(super) fn rebuild_messages(&mut self, prior: &[VibeMessage]) {
        // Both histories are ordered by event number. Reuse parsed messages on
        // every stream tick and when an older page is inserted before them.
        let mut history = prior.iter().take_while(|m| !m.streaming).peekable();
        self.messages = self
            .events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind.as_str(),
                    "assistant"
                        | "user"
                        | "note"
                        | "aside"
                        | "reply"
                        | "tool"
                        | "failed"
                        | "conflict"
                        | "fallback"
                        | "plan"
                        | "delegate"
                        | "report"
                        | "discuss"
                        | "statement"
                        | "answer"
                        | "approved"
                        | "declined"
                )
            })
            .map(|e| {
                while history.next_if(|m| m.seq < e.seq).is_some() {}
                let state = self.tool_state(e);
                if let Some(old) = history.next_if(|m| m.seq == e.seq)
                    && old.body == e.body
                    && old.role == e.kind
                    && old.agent == e.agent
                    && old.model == e.model
                    && old.state == state
                    && old.time == e.time
                    && old.exchange.is_some() == e.exchange.is_some()
                {
                    return old.clone();
                }
                let (blocks, links) =
                    if matches!(e.kind.as_str(), "tool" | "failed" | "fallback" | "plan")
                        || (e.kind == "reply" && e.state == "failed")
                    {
                        Default::default()
                    } else {
                        super::markdown::parse(&e.body)
                    };
                let mut exchange = e.exchange.clone();
                if let Some(x) = &mut exchange {
                    x.excerpt = super::markdown::excerpt(&blocks);
                }
                VibeMessage {
                    role: e.kind.clone(),
                    body: e.body.clone(),
                    agent: e.agent.clone(),
                    model: e.model.clone(),
                    state: state.into(),
                    seq: e.seq,
                    time: e.time,
                    blocks,
                    links,
                    streaming: false,
                    task: e.task.clone(),
                    exchange,
                }
            })
            .collect();
        for task in &mut self.tasks {
            (task.blocks, task.links) = super::markdown::parse(&task.result);
            if task.writes_reply() && task.status == "running" && !task.result.is_empty() {
                self.messages.push(VibeMessage {
                    role: "assistant".into(),
                    streaming: true,
                    agent: task.profile["agent"].as_str().unwrap_or_default().into(),
                    model: task.profile["model"].as_str().unwrap_or_default().into(),
                    body: task.result.clone(),
                    blocks: task.blocks.clone(),
                    links: task.links.clone(),
                    ..Default::default()
                });
            }
        }
    }
}
pub(super) fn valid_path(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 4096
        && !name.starts_with('/')
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && (name == "."
            || name.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && !part
                        .trim_end_matches([' ', '.'])
                        .eq_ignore_ascii_case(".git")
                    && !part.starts_with(".dgl-edit-")
            }))
}
pub fn diff_lines(text: &str) -> Vec<VibeDiffLine> {
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    text.lines()
        .map(|line| {
            let mut row = VibeDiffLine {
                text: line.into(),
                kind: "meta".into(),
                ..Default::default()
            };
            if line.starts_with("@@ ") {
                let mut fields = line
                    .split_whitespace()
                    .skip(1)
                    .filter_map(|f| f.get(1..)?.split(',').next()?.parse().ok());
                if let (Some(a), Some(b)) = (fields.next(), fields.next()) {
                    old = a;
                    new = b;
                    in_hunk = true;
                }
            } else if in_hunk && line.starts_with(['+', '-', ' ']) {
                if !line.starts_with('+') {
                    row.old = Some(old);
                    old = old.saturating_add(1);
                }
                if !line.starts_with('-') {
                    row.new = Some(new);
                    new = new.saturating_add(1);
                }
                row.kind = line[..1].into();
            }
            row
        })
        .collect()
}
