//! Headless CLI protocols. Sessions share framing, one-use hook checks, limits,
//! account metering and the journal. The scheduler uses capabilities only.
mod acp;
pub mod check;
mod claude;
mod codex;
mod input;
pub mod quota;
mod rpc;
mod wire;
pub(crate) use wire::parse;

use crate::common::*;
use crate::question::{Choice, QuestionAnswer, QuestionForm};
use quota::Tokens;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const AGENTS: [&str; 4] = ["Codex", "Claude", "Agy", "Grok"];
#[derive(Default)]
pub struct Capabilities {
    pub read_only: bool,
    pub parallel: bool,
    pub forkable: bool,
    pub per_model: bool,
    /// A finished session can take another turn from a new process of the same account.
    pub continuable: bool,
    steerable: bool,
    late_hook: Option<&'static str>,
}
pub fn capabilities(agent: &str) -> Capabilities {
    match agent {
        "Claude" | "Codex" => Capabilities {
            read_only: true,
            parallel: true,
            forkable: true,
            continuable: true,
            steerable: true,
            late_hook: (agent == "Codex").then_some("codex_session"),
            ..Default::default()
        },
        "Agy" => Capabilities {
            per_model: true,
            late_hook: Some("agy_session"),
            ..Default::default()
        },
        _ => Capabilities::default(),
    }
}

fn nonempty(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('\0')
}
pub fn identifier(value: &Value) -> Result<&str> {
    let text = value.as_str().ok_or(Problem("protocol"))?;
    require(
        nonempty(text) && text.chars().count() <= 256 && !text.starts_with('-'),
        "protocol",
    )?;
    Ok(text)
}
fn valid_model(s: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    s.starts_with(word)
        && s.chars().count() <= 160
        && s.chars().all(|c| word(c) || "./:+@-".contains(c))
}
pub fn matching(profile: &Value, models: &Value) -> Result<()> {
    let model = profile.s("model");
    let effort = profile.s("effort");
    require(
        valid_model(model)
            && models[model].is_array()
            && (effort.is_empty()
                || (valid_model(effort) && models[model].list().iter().any(|e| e == effort))),
        "model",
    )
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    #[default]
    Ask,
    Auto,
    Yolo,
    Edits,
    Limited,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Yolo => "yolo",
            Self::Edits => "edits",
            Self::Limited => "limited",
        }
    }
}
#[derive(Default)]
pub struct Options {
    pub profile: Value,
    /// Only supported main turns can read choices and report Fast state.
    /// None still requests normal speed on model calls, including forks.
    pub fast: Option<bool>,
    pub session: String,
    pub read_only: bool,
    /// Only the user's plan request, never orchestration, reviews or /btw.
    pub proposing: bool,
    pub mode: Mode,
    pub fork: bool,
    pub native: bool,
    pub idle: bool,
    pub metered: bool,
    pub inbox: bool,
    /// Continue `session` only for the login that made it, as `identity` returned it.
    pub account: String,
}
impl Options {
    /// Discovery and quota probes do not run a model or override CLI settings.
    fn execution_fast(&self) -> Option<bool> {
        (!self.idle && !self.profile.is_null()).then_some(!self.fork && self.fast == Some(true))
    }

    fn restrict(&mut self, caps: &Capabilities) {
        if self.fork || self.idle || self.profile.is_null() {
            self.fast = None;
        }
        self.proposing &= !self.fork && !self.idle;
        self.read_only |= self.proposing;
        if self.read_only || self.fork {
            self.mode = Mode::Ask;
        }
        self.native &= caps.parallel && !self.read_only && !self.fork;
        self.inbox &= caps.steerable;
    }
}
pub enum Effect<'a> {
    Delta(&'a str),
    Tool(&'a str, &'a str),
    End(&'a str, Option<&'static str>),
    Crew(usize),
    Mode(Mode),
}
pub enum Inquiry<'a> {
    Permission(&'a Value),
    Question(&'a QuestionForm),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FastState {
    #[default]
    Unknown,
    Applied(bool),
    Cooldown,
}
impl FastState {
    pub fn applied(self) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Applied(enabled) => Some(enabled),
            Self::Cooldown => Some(false),
        }
    }
}
/// Signs of life while a turn is open. Only `Output` says something about the turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pulse {
    Output,
    /// The CLI was asked for its account limits. It answers even while a tool runs.
    Asked,
    Replied,
    /// It has no limits to tell and is not asked again.
    Unsupported,
}
pub trait Sink {
    fn tick(&mut self, _force: bool) -> Result<()> {
        Ok(())
    }
    /// Must not write by itself. It is called for every message.
    fn pulse(&mut self, _sign: Pulse) {}
    fn emit(&mut self, _e: Effect<'_>) -> Result<()> {
        Ok(())
    }
    fn ask(
        &mut self,
        _request: Inquiry<'_>,
        _open: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        Ok(Value::Null)
    }
    fn save_session(&mut self, _session: &str) -> Result<()> {
        Ok(())
    }
    /// A setting is never a user message. Take a change once, immediately before
    /// a supported live control or the next turn in the same provider session.
    fn take_fast(&mut self, _session: &str) -> Result<Option<bool>> {
        Ok(None)
    }
    /// Only after a scoped provider acknowledgement, including an explicit OFF.
    fn fast_applied(&mut self, _session: &str, _enabled: bool) -> Result<()> {
        Ok(())
    }
    /// Replace applied and cooldown together, including invalidation on a new turn.
    fn fast_state(&mut self, session: &str, state: FastState) -> Result<()> {
        if let Some(enabled) = state.applied() {
            self.fast_applied(session, enabled)?;
        }
        Ok(())
    }
    fn take(&mut self) -> Result<Option<(i64, String)>> {
        Ok(None)
    }
    fn settle(&mut self, _seq: i64, _taken: bool) -> Result<()> {
        Ok(())
    }
    fn limits(&mut self, _limits: &Value) -> Result<()> {
        Ok(())
    }
    fn tokens(&mut self, _spent: Tokens) -> Result<()> {
        Ok(())
    }
}
impl Sink for () {}

trait Peer {
    fn send(&mut self, m: &Value) -> Result<()>;
    fn take(&self) -> Result<Option<Value>>;
    fn consume(&self, agent: &str) -> Result<bool>;
    fn check_open(&mut self) -> Result<()>;
}
pub struct Session {
    agent: &'static str,
    cwd: PathBuf,
    opts: Options,
    wire: Box<dyn Peer>,
    pub effective: Mode,
    /// Adapters populate these from verified model and startup replies.
    pub fast_models: BTreeSet<String>,
    fast_applied: Option<FastState>,
    /// Opt in only for a nonblocking, session-scoped live control. Its reply
    /// goes to Sink::fast_applied. Other providers wait for their next turn.
    fast_control: Option<fn(&mut Self, bool) -> Result<()>>,
    next_fast: Option<Instant>,
    deadline: Option<Instant>,
    hook_deadline: Option<Instant>,
    started: bool,
    listening: bool,
    done: bool,
    text: String,
    proposal: Option<String>,
    text_length: usize,
    pub answers: Vec<String>,
    pub calls: usize,
    pub steers: usize,
    seen: HashMap<(String, String), [u8; 32]>,
    crew: HashSet<String>,
    outbox: HashMap<String, i64>,
    next_reading: Option<Instant>,
    reading: Option<String>,
    spent: Tokens,
    pub resets: f64,
    /// Size of the last request with its answer. 0 if the CLI never reported one.
    pub context: i64,
    account: String,
    serial: i64,
    claude: claude::State,
    codex: codex::State,
    commands: HashSet<String>,
}

impl Session {
    pub fn new(agent: &str, path: &Path, mut opts: Options) -> Result<Self> {
        let agent = AGENTS
            .into_iter()
            .find(|a| *a == agent)
            .ok_or(Problem("invalid"))?;
        opts.restrict(&capabilities(agent));
        if !opts.session.is_empty() {
            identifier(&json!(opts.session))?;
        }
        if !opts.profile.is_null() {
            require(
                valid_model(opts.profile.s("model"))
                    && (opts.profile.s("effort").is_empty()
                        || valid_model(opts.profile.s("effort"))),
                "model",
            )?;
        }
        // Claude receives --resume at process launch. Check the login before
        // handing it a worker's session ID, then verify again during startup.
        if agent == "Claude" && !opts.account.is_empty() {
            let login = claude::account(path)?;
            require(
                opts.account == digest(format!("{}\n{login}", opts.session)),
                "resume",
            )?;
        }
        let wire = wire::Wire::new(agent, path, &opts)?;
        Ok(Self::connected(agent, path, opts, Box::new(wire)))
    }
    fn connected(agent: &'static str, path: &Path, opts: Options, wire: Box<dyn Peer>) -> Self {
        let codex = codex::State::new(&opts);
        Self {
            agent,
            cwd: path.to_owned(),
            effective: opts.mode,
            fast_models: BTreeSet::new(),
            fast_applied: None,
            fast_control: None,
            next_fast: None,
            opts,
            wire,
            deadline: Some(Instant::now() + Duration::from_secs(25)),
            hook_deadline: None,
            started: false,
            listening: false,
            done: false,
            text: String::new(),
            proposal: None,
            text_length: 0,
            answers: Vec::new(),
            calls: 0,
            steers: 0,
            seen: HashMap::new(),
            crew: HashSet::new(),
            outbox: HashMap::new(),
            next_reading: None,
            reading: None,
            spent: Tokens::default(),
            resets: 0.,
            context: 0,
            account: String::new(),
            serial: 0,
            claude: Default::default(),
            codex,
            commands: HashSet::new(),
        }
    }
    fn signed_in(&mut self, account: String) -> Result<()> {
        self.account = account;
        require(
            self.opts.account.is_empty() || self.opts.account == self.identity(),
            "resume",
        )
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    /// Ties a session to its login without saying whose login it is.
    pub fn identity(&self) -> String {
        if self.account.is_empty() || self.opts.session.is_empty() {
            return String::new();
        }
        digest(format!("{}\n{}", self.opts.session, self.account))
    }
    fn acp(&self) -> bool {
        matches!(self.agent, "Agy" | "Grok")
    }
    fn send(&mut self, mut message: Value) -> Result<()> {
        if self.acp() {
            message["jsonrpc"] = json!("2.0");
        }
        self.wire.send(&message)?;
        // A completed pipe write counts even when the CLI subsequently refuses.
        // ACP can issue a separate /usage query after the one submitted prompt.
        if self.started {
            match (self.agent, message.s("method"), message.s("type")) {
                ("Codex", "turn/start", _) => self.calls += 1,
                ("Agy" | "Grok", "session/prompt", _) if self.calls == 0 => self.calls += 1,
                ("Claude", _, "user") if self.calls == 0 => self.calls += 1,
                ("Codex", "turn/steer", _) | ("Claude", _, "user") => self.steers += 1,
                _ => (),
            }
        }
        Ok(())
    }
    fn first(&mut self, channel: &str, key: &Value, message: &Value) -> Result<bool> {
        require(
            key.is_i64() || key.is_u64() || key.as_str().is_some_and(nonempty),
            "protocol",
        )?;
        let token = (channel.to_owned(), key.to_string());
        let mut canonical = message.clone();
        canonical.sort_all_objects();
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&canonical)?).into();
        if let Some(previous) = self.seen.get(&token) {
            require(previous == &digest, "protocol")?;
            return Ok(false);
        }
        require(self.seen.len() < 32768, "large")?;
        self.seen.insert(token, digest);
        Ok(true)
    }
    fn seen(&self, channel: &str, key: &str) -> bool {
        self.seen
            .contains_key(&(channel.to_owned(), json!(key).to_string()))
    }
    fn check_hook(&mut self, required: bool) -> Result<()> {
        if let Some(end) = self.hook_deadline {
            if self.wire.consume(self.agent)? {
                self.hook_deadline = None;
            } else if !required && self.codex.compacting() {
                require(Instant::now() < end, "timeout")?;
            } else {
                require(
                    !required && Instant::now() < end,
                    capabilities(self.agent).late_hook.unwrap_or("startup_hook"),
                )?;
            }
        }
        Ok(())
    }
    pub fn start(&mut self, routes: &Value, sink: &mut dyn Sink) -> Result<Value> {
        let mut models = match self.agent {
            "Codex" => self.codex_open(routes, sink)?,
            "Claude" => self.claude_open(sink)?,
            _ => self.acp_open(sink)?,
        };
        if capabilities(self.agent).late_hook.is_none() {
            let end = Instant::now() + Duration::from_secs(5);
            while !self.wire.consume(self.agent)? {
                self.wire.check_open()?;
                require(Instant::now() < end, "startup_hook")?;
                sink.tick(false)?;
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let map = models.as_object_mut().ok_or(Problem("protocol"))?;
        map.retain(|k, v| {
            if let Some(levels) = v.as_array_mut() {
                levels.retain(|e| e.as_str().is_some_and(valid_model));
            }
            valid_model(k) && v.is_array()
        });
        require(!map.is_empty(), "no_models")?;
        self.fast_models.retain(|name| map.contains_key(name));
        if !self.opts.profile.is_null() {
            matching(&self.opts.profile, &models)?;
            if !self.fast_models.contains(self.opts.profile.s("model")) {
                self.opts.fast = None;
            }
        }
        Ok(models)
    }
    // A new provider session may not identify itself until after submission.
    fn publish_fast(&mut self, sink: &mut dyn Sink) -> Result<()> {
        if self.opts.fast.is_some()
            && !self.opts.session.is_empty()
            && let Some(applied) = self.fast_applied.take()
        {
            sink.fast_state(&self.opts.session, applied)?;
        }
        Ok(())
    }
    pub fn prompt(&mut self, prompt: &str, sink: &mut dyn Sink) -> Result<String> {
        require(!self.started, "stale")?;
        self.started = true;
        self.deadline = None;
        if !self.opts.session.is_empty() {
            sink.save_session(&self.opts.session)?;
            self.publish_fast(sink)?;
        }
        match self.agent {
            "Codex" => self.codex_submit(prompt, sink)?,
            "Claude" => self.claude_submit(prompt)?,
            _ => self.acp_submit(prompt, sink)?,
        }
        self.listening = self.opts.inbox;
        self.next_fast = Some(Instant::now());
        while !self.done || !self.outbox.is_empty() {
            let result = self.receive(sink).and_then(|m| match m {
                Some(m) => self.handle(&m, sink),
                None => Ok(()),
            });
            if result == Err(Problem("timeout")) && (self.done || !self.answers.is_empty()) {
                break;
            }
            result?;
            self.publish_fast(sink)?;
        }
        if let Some(plan) = self.proposal.take() {
            self.text = plan;
        }
        require(
            nonempty(&self.text) && !self.opts.session.is_empty(),
            "provider",
        )?;
        require(self.text.chars().count() <= 131072, "large")?;
        if self.answers.is_empty() {
            self.answers.push(self.text.clone());
        }
        Ok(self.text.clone())
    }
    fn handle(&mut self, m: &Value, sink: &mut dyn Sink) -> Result<()> {
        if self.agent == "Claude" {
            self.claude_handle(m, sink)
        } else {
            self.rpc_handle(m, sink)
        }
    }
    fn delta(&mut self, value: &Value, sink: &mut dyn Sink) -> Result<()> {
        let text = value.as_str().ok_or(Problem("protocol"))?;
        if !text.is_empty() {
            self.text_length += text.chars().count();
            require(self.text_length <= 131072, "large")?;
            self.text.push_str(text);
            sink.emit(Effect::Delta(text))?;
        }
        Ok(())
    }
    fn replace_text(&mut self, value: &Value) -> Result<()> {
        let text = value.as_str().ok_or(Problem("protocol"))?;
        self.text_length = text.chars().count();
        require(self.text_length <= 131072, "large")?;
        self.text = text.to_owned();
        Ok(())
    }
    fn tool(&mut self, key: &Value, name: &str, sink: &mut dyn Sink) -> Result<()> {
        let id = identifier(key)?;
        if self.first("tool", key, &json!(name))? {
            require(nonempty(name), "protocol")?;
            sink.emit(Effect::Tool(id, prefix(name, 512)))?;
        }
        Ok(())
    }
    fn end_tool(
        &mut self,
        id: &str,
        state: Option<&'static str>,
        sink: &mut dyn Sink,
    ) -> Result<()> {
        if nonempty(id) && self.seen("tool", id) && !self.seen("end", id) {
            self.first("end", &json!(id), &json!(state))?;
            sink.emit(Effect::End(id, state))?;
        }
        Ok(())
    }
    fn staff(&mut self, key: &str, working: bool, sink: &mut dyn Sink) -> Result<()> {
        let changed = if working {
            self.crew.insert(key.to_owned())
        } else {
            self.crew.remove(key)
        };
        if changed {
            sink.emit(Effect::Crew(self.crew.len()))?;
        }
        Ok(())
    }
    fn submit_plan(&mut self, plan: &Value) -> Result<()> {
        require(
            self.opts.proposing && self.opts.read_only,
            "permission_mode",
        )?;
        let plan = label(plan, 131072)?;
        self.proposal = Some(plan.to_owned());
        Ok(())
    }
    fn permission(&mut self, details: &Value, sink: &mut dyn Sink) -> Result<bool> {
        require(self.started && !self.opts.idle, "inactive")?;
        if self.opts.read_only {
            return Ok(false);
        }
        // Agy can still ask for tools such as manage_task even with the bypass flag.
        // ACP has verified a unique allow_once. Recheck ownership and the CLI here
        // because there will be no approval card to perform those checks.
        if self.agent == "Agy" && self.effective == Mode::Yolo {
            sink.tick(true)?;
            self.wire.check_open()?;
            return Ok(true);
        }
        Ok(sink.ask(Inquiry::Permission(details), &mut || self.wire.check_open())? == true)
    }
}

#[cfg(test)]
mod tests;
