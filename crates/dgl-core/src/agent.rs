//! Observed facts, never inferred task success or persistent approval/input wait.
use crate::vibe::{self, VibeChat, VibeQuestions, chat_key};
use crate::{Error, Result, command, ssh::Ssh};
use crate::{i18n::t, tr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const HELPER: &str = include_str!("../agent/observer.py");
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Agent {
    Codex,
    Claude,
    Agy,
    Grok,
}
impl Agent {
    pub const ALL: [Self; 4] = [Self::Codex, Self::Claude, Self::Agy, Self::Grok];
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Agy => "Agy",
            Self::Grok => "Grok",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Agy => "AGY",
            Self::Grok => "Grok Build",
            _ => self.key(),
        }
    }
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|agent| agent.key().eq_ignore_ascii_case(name))
    }
    /// A CLI's own executable name, as `ps` or tmux `pane_current_command` reports it.
    pub fn from_command(command: &str) -> Option<Self> {
        let name = command.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "agy" => Some(Self::Agy),
            "grok" => Some(Self::Grok),
            _ => None,
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Codex => "launcher/openai.svg",
            Self::Claude => "launcher/claude.svg",
            Self::Agy => "launcher/agy.svg",
            Self::Grok => "launcher/grok.svg",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Activity,
    Question,
    Approval,
    Response,
    Error,
    Ended,
}
impl Kind {
    pub fn priority(self) -> u8 {
        match self {
            Self::Question | Self::Approval => 0,
            Self::Error => 1,
            Self::Response => 2,
            Self::Activity => 3,
            Self::Ended => 4,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Question => t("agent.question_reported"),
            Self::Approval => t("agent.approval_request_reported"),
            Self::Response => t("agent.response_end_signal_received"),
            Self::Error => t("agent.explicit_error_reported"),
            Self::Activity => t("agent.activity_event_received"),
            Self::Ended => t("agent.run_ended_interrupted"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEvent {
    pub id: String,
    pub seq: u64,
    pub server: String,
    pub run: String,
    pub actor: String,
    pub session: String,
    pub window: String,
    pub pane: String,
    pub agent: Agent,
    pub kind: Kind,
    pub event: String,
    pub at: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LivePhase {
    Idle,
    Working,
    Command,
    Waiting,
    Approval,
    Question,
    Reviewing,
    Error,
    #[default]
    #[serde(other)]
    Unknown,
}
impl LivePhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => t("agent.phase.idle"),
            Self::Working => t("agent.phase.working"),
            Self::Command => t("agent.phase.command"),
            Self::Waiting => t("agent.phase.waiting"),
            Self::Approval => t("agent.phase.approval"),
            Self::Question => t("agent.phase.question"),
            Self::Reviewing => t("agent.phase.reviewing"),
            Self::Error => t("agent.phase.error"),
            Self::Unknown => t("agent.phase.unknown"),
        }
    }
    pub fn icon_kind(self) -> Option<Kind> {
        Some(match self {
            Self::Approval => Kind::Approval,
            Self::Question | Self::Waiting => Kind::Question,
            Self::Error => Kind::Error,
            Self::Idle => Kind::Response,
            Self::Command | Self::Working | Self::Reviewing => Kind::Activity,
            Self::Unknown => return None,
        })
    }
    pub fn known_label(self) -> Option<&'static str> {
        (self != Self::Unknown).then(|| self.label())
    }
    pub fn priority(self) -> u8 {
        match self {
            Self::Approval | Self::Question | Self::Waiting => 0,
            Self::Error => 1,
            Self::Command => 2,
            Self::Reviewing | Self::Working => 3,
            Self::Idle => 4,
            Self::Unknown => 5,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub session: String,
    pub window: String,
    pub pane: String,
    pub run: String,
    pub actor: String,
    pub agent: Agent,
    pub last: Option<AgentEvent>,
    pub supported: Vec<Kind>,
    #[serde(default)]
    pub phase: LivePhase,
    #[serde(default)]
    pub phase_seq: u64,
    /// Account, usage, context and model the helper collected for this run. A status that
    /// does not parse or fails `AgentStatus::is_valid` becomes `None`; the rest of the
    /// snapshot is kept.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_status"
    )]
    pub status: Option<AgentStatus>,
}
fn lenient_status<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<AgentStatus>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|v| serde_json::from_value::<AgentStatus>(v).ok())
        .filter(AgentStatus::is_valid))
}

/// Status values the helper reported. `None` is unknown and never means zero.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentStatus {
    /// Milliseconds since the epoch of the newest contributing sample.
    pub at: Option<u64>,
    /// Collectors that contributed: `mod`, `statusline`, `hook`, `file`, `command`.
    pub sources: Vec<String>,
    pub model: Option<ModelInfo>,
    pub effort: Option<String>,
    pub thinking: Option<bool>,
    pub context: Option<ContextUsage>,
    pub context_at: Option<u64>,
    pub cache: Option<CacheUsage>,
    pub cost_usd: Option<f64>,
    pub account: Option<AccountInfo>,
    pub limits: Vec<UsageLimit>,
    /// Milliseconds since the epoch when `limits` were sampled; `at` covers every key.
    pub limits_at: Option<u64>,
    /// `rate_limit`, `billing_error` or `authentication_failed` from a failure hook.
    pub alert: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub id: Option<String>,
    pub name: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextUsage {
    pub used: Option<u64>,
    pub size: Option<u64>,
    /// 0..=100; the CLI's own figure when it reports one.
    pub percent: Option<f64>,
    /// Auto-compact threshold in percent, when known.
    pub compact_percent: Option<f64>,
    /// Only from a real per-category source (the Claude Code mod).
    pub breakdown: Vec<ContextPart>,
    pub breakdown_total: Option<u64>,
    pub breakdown_window: Option<u64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextPart {
    /// One of `CONTEXT_CATEGORIES`; anything else is shown as `other` with `name`.
    pub category: String,
    pub name: Option<String>,
    pub tokens: Option<u64>,
    pub kind: Option<String>,
}
/// Provider-side prompt cache of the last request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheUsage {
    /// Uncached input tokens.
    pub input: Option<u64>,
    pub read: Option<u64>,
    pub write: Option<u64>,
    pub output: Option<u64>,
    /// `5m` or `1h` (Claude only).
    pub ttl: Option<String>,
    /// Milliseconds since the epoch when that request completed.
    pub last_at: Option<u64>,
    pub hit_ratio: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountInfo {
    /// `subscription`, `api_key`, `cloud`, `enterprise` or `other`.
    pub kind: Option<String>,
    pub plan: Option<String>,
    /// Hash of non-secret identity; only groups limit samples of one account.
    pub key: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageLimit {
    /// `five_hour`, `seven_day`, `spend_limit` or a CLI's own bucket id.
    pub id: String,
    pub label: Option<String>,
    /// May exceed 100 for an exceeded spend limit.
    pub used_percent: Option<f64>,
    pub remaining_fraction: Option<f64>,
    /// Seconds since the epoch.
    pub resets_at: Option<u64>,
}

pub const CONTEXT_CATEGORIES: [&str; 11] = [
    "system_prompt",
    "system_tools",
    "mcp_tools",
    "custom_agents",
    "memory_files",
    "skills",
    "messages",
    "autocompact_buffer",
    "free",
    "deferred",
    "other",
];
/// A status sample older than this is shown as stale.
pub const STATUS_STALE_MS: u64 = 60 * 60 * 1000;

fn text_ok(value: &str, max: usize) -> bool {
    value.chars().count() <= max && !value.chars().any(char::is_control)
}
fn optional_text(value: &Option<String>, max: usize) -> bool {
    value.as_deref().is_none_or(|v| text_ok(v, max))
}
fn in_range(value: Option<f64>, max: f64) -> bool {
    value.is_none_or(|v| v.is_finite() && (0.0..=max).contains(&v))
}
impl AgentStatus {
    /// Bounds for remote data. A failing status is dropped, never the snapshot.
    pub fn is_valid(&self) -> bool {
        let model = self
            .model
            .as_ref()
            .is_none_or(|m| optional_text(&m.id, 128) && optional_text(&m.name, 64));
        let context = self.context.as_ref().is_none_or(|c| {
            in_range(c.percent, 100.0)
                && in_range(c.compact_percent, 100.0)
                && c.breakdown.len() <= 24
                && c.breakdown.iter().all(|p| {
                    text_ok(&p.category, 32)
                        && optional_text(&p.name, 64)
                        && optional_text(&p.kind, 32)
                })
        });
        let cache = self
            .cache
            .as_ref()
            .is_none_or(|c| optional_text(&c.ttl, 16) && in_range(c.hit_ratio, 1.0));
        let account = self.account.as_ref().is_none_or(|a| {
            optional_text(&a.kind, 32) && optional_text(&a.plan, 64) && optional_text(&a.key, 128)
        });
        let limits = self.limits.len() <= 16
            && self.limits.iter().all(|l| {
                text_ok(&l.id, 128)
                    && optional_text(&l.label, 64)
                    && in_range(l.used_percent, 1000.0)
                    && in_range(l.remaining_fraction, 1.0)
            });
        self.sources.len() <= 8
            && self.sources.iter().all(|s| text_ok(s, 32))
            && optional_text(&self.effort, 32)
            && optional_text(&self.alert, 64)
            && self.cost_usd.is_none_or(|v| v.is_finite() && v >= 0.0)
            && model
            && context
            && cache
            && account
            && limits
    }
    /// The CLI's own percentage, else `used / size`. Unknown stays `None`.
    pub fn context_percent(&self) -> Option<f64> {
        let c = self.context.as_ref()?;
        c.percent.or_else(|| match (c.used, c.size) {
            (Some(used), Some(size)) if size > 0 => {
                Some((used as f64 * 100.0 / size as f64).clamp(0.0, 100.0))
            }
            _ => None,
        })
    }
    /// The reported ratio, else `read / (input + read + write)` when computable.
    pub fn cache_hit_ratio(&self) -> Option<f64> {
        let c = self.cache.as_ref()?;
        c.hit_ratio.or_else(|| {
            let (input, read) = (c.input?, c.read?);
            let total = input + read + c.write.unwrap_or(0);
            (total > 0).then(|| read as f64 / total as f64)
        })
    }
    pub fn account_key(&self) -> Option<&str> {
        self.account.as_ref()?.key.as_deref()
    }
    /// When the limits were sampled: `limits_at`, else the newest sample of any key.
    pub fn limits_sampled_at(&self) -> u64 {
        self.limits_at.or(self.at).unwrap_or(0)
    }
    pub fn is_stale(&self, now_ms: u64) -> bool {
        self.at
            .is_none_or(|at| now_ms.saturating_sub(at) >= STATUS_STALE_MS)
    }
}
impl ContextPart {
    /// The vocabulary key used for the label and colour; unknown categories are `other`.
    pub fn category_key(&self) -> &'static str {
        CONTEXT_CATEGORIES
            .into_iter()
            .find(|c| *c == self.category)
            .unwrap_or("other")
    }
    pub fn label(&self) -> String {
        let key = match self.category_key() {
            "system_prompt" => "agent_status.category.system_prompt",
            "system_tools" => "agent_status.category.system_tools",
            "mcp_tools" => "agent_status.category.mcp_tools",
            "custom_agents" => "agent_status.category.custom_agents",
            "memory_files" => "agent_status.category.memory_files",
            "skills" => "agent_status.category.skills",
            "messages" => "agent_status.category.messages",
            "autocompact_buffer" => "agent_status.category.autocompact_buffer",
            "free" => "agent_status.category.free",
            "deferred" => "agent_status.category.deferred",
            _ => {
                return self
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| t("agent_status.category.other").into());
            }
        };
        t(key).into()
    }
}
impl CacheUsage {
    /// `5m`, `1h`, `30s` style TTLs in milliseconds.
    pub fn ttl_ms(&self) -> Option<u64> {
        let ttl = self.ttl.as_deref()?.trim();
        let unit = ttl.chars().last()?;
        let number: u64 = ttl[..ttl.len() - unit.len_utf8()].parse().ok()?;
        let unit = match unit {
            's' => 1_000,
            'm' => 60_000,
            'h' => 3_600_000,
            _ => return None,
        };
        number.checked_mul(unit)
    }
    /// Estimated: the provider does not report expiry, so this is `last_at + ttl`.
    pub fn estimated_expiry_ms(&self) -> Option<u64> {
        self.last_at?.checked_add(self.ttl_ms()?)
    }
}
impl AccountInfo {
    pub fn kind_label(&self) -> Option<&'static str> {
        Some(match self.kind.as_deref()? {
            "subscription" => t("agent_status.account.subscription"),
            "api_key" => t("agent_status.account.api_key"),
            "cloud" => t("agent_status.account.cloud"),
            "enterprise" => t("agent_status.account.enterprise"),
            _ => t("agent_status.account.other"),
        })
    }
}
impl UsageLimit {
    /// Used percentage, from `remaining_fraction` when only that is reported.
    pub fn used(&self) -> Option<f64> {
        self.used_percent
            .or_else(|| self.remaining_fraction.map(|f| 100.0 * (1.0 - f)))
    }
    pub fn title(&self) -> String {
        match self.id.as_str() {
            "five_hour" => t("agent_status.limit.five_hour").into(),
            "seven_day" => t("agent_status.limit.seven_day").into(),
            "spend_limit" => t("agent_status.limit.spend_limit").into(),
            id => self
                .label
                .clone()
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| id.into()),
        }
    }
    /// Seconds until the reset, computed locally; `None` when unknown.
    pub fn resets_in_s(&self, now_ms: u64) -> Option<u64> {
        Some(self.resets_at?.saturating_sub(now_ms / 1000))
    }
}
pub fn alert_label(alert: &str) -> Option<&'static str> {
    Some(match alert {
        "rate_limit" => t("agent_status.alert.rate_limit"),
        "billing_error" => t("agent_status.alert.billing_error"),
        "authentication_failed" => t("agent_status.alert.authentication_failed"),
        _ => return None,
    })
}
/// Compact token count: `950`, `1.2k`, `84k`, `1.2M`, `12M`.
pub fn format_tokens(n: u64) -> String {
    fn tenths(value: u64, unit: &str) -> String {
        if value.is_multiple_of(10) {
            format!("{}{unit}", value / 10)
        } else {
            format!("{}.{}{unit}", value / 10, value % 10)
        }
    }
    if n < 1_000 {
        return n.to_string();
    }
    let k = (n + 50) / 100;
    if k < 100 {
        return tenths(k, "k");
    }
    let k = (n + 500) / 1_000;
    if k < 1_000 {
        return format!("{k}k");
    }
    let m = (n + 50_000) / 100_000;
    if m < 100 {
        return tenths(m, "M");
    }
    format!("{}M", (n + 500_000) / 1_000_000)
}
/// Compact duration: `45s`, `3m`, `2h 5m`, `4d`, `4d 3h`.
pub fn format_duration_s(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        let (h, m) = (secs / 3_600, secs % 3_600 / 60);
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        let (d, h) = (secs / 86_400, secs % 86_400 / 3_600);
        if h == 0 {
            format!("{d}d")
        } else {
            format!("{d}d {h}h")
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub server: String,
    pub epoch: String,
    pub cursor: u64,
    pub gap: bool,
    pub account_limits: bool,
    pub observations: Vec<Observation>,
    /// Pane ID to the run identified as its foreground TUI in this process poll.
    pub foreground_runs: BTreeMap<String, String>,
    pub events: Vec<AgentEvent>,
    pub valid: bool,
    pub observed_at: u64,
}
impl Snapshot {
    pub fn discard_observations_through(&mut self, sequence: u64) {
        if sequence == 0 {
            return;
        }
        for observation in &mut self.observations {
            if observation.phase_seq != 0 && observation.phase_seq <= sequence {
                observation.phase = LivePhase::Unknown;
                observation.phase_seq = 0;
            }
            if observation.last.as_ref().is_some_and(|e| e.seq <= sequence) {
                observation.last = None;
                observation.supported.clear();
            }
        }
        self.events.retain(|e| e.seq > sequence);
    }
    pub fn invalidate(&mut self) {
        self.valid = false;
        self.events.clear();
    }
    pub fn current(&self, now: u64) -> bool {
        self.has_fresh_poll(now) && !self.gap
    }
    /// Process observations are independent of gaps in the hook event stream.
    pub fn has_fresh_poll(&self, now: u64) -> bool {
        self.valid && now.saturating_sub(self.observed_at) < 10_000
    }
    /// A CLI process found under `pane` in a fresh poll. The CLI launcher must not type
    /// its command into one. An event gap leaves process observations intact, so only
    /// staleness counts; unknown state returns `None` and does not block.
    pub fn agent_in_pane(&self, pane: &str, now: u64) -> Option<Agent> {
        if !self.has_fresh_poll(now) {
            return None;
        }
        self.observations
            .iter()
            .find(|o| o.pane == pane)
            .map(|o| o.agent)
    }
    pub fn phase_of(&self, observation: &Observation, now: u64) -> LivePhase {
        if self.has_fresh_poll(now) && (!self.gap || observation.phase_seq == 0) {
            observation.phase
        } else {
            LivePhase::Unknown
        }
    }
    pub fn has_display_status(&self, observation: &Observation, now: u64) -> bool {
        self.has_fresh_poll(now)
            && (observation.status.is_some()
                || self.phase_of(observation, now) != LivePhase::Unknown)
    }
    pub fn foreground_status(
        &self,
        session: Option<&str>,
        pane: Option<&str>,
        now: u64,
    ) -> Option<&Observation> {
        let (session, pane) = (session?, pane?);
        let run = self.foreground_runs.get(pane)?;
        self.observations.iter().find(|o| {
            o.session == session
                && o.pane == pane
                && o.run == *run
                && o.actor == "parent"
                && self.has_display_status(o, now)
        })
    }
    pub fn has_display_details(&self, observation: &Observation, now: u64) -> bool {
        self.has_display_status(observation, now)
            || (self.current(now) && observation.last.is_some())
    }
    pub fn representative(&self, now: u64) -> Option<&Observation> {
        self.observations
            .iter()
            .filter(|o| self.has_display_details(o, now))
            .min_by_key(|o| (self.phase_of(o, now).priority(), o.actor != "parent"))
    }
    /// Select by event data, independently of translated display text.
    pub fn display_kind(&self, pane: Option<&str>, now: u64) -> Option<Kind> {
        if !self.current(now) {
            return None;
        }
        self.observations
            .iter()
            .filter(|o| pane.is_none_or(|p| p == o.pane))
            .filter_map(|o| o.last.as_ref())
            .filter(|e| e.kind != Kind::Ended)
            .min_by_key(|e| e.kind.priority())
            .map(|e| e.kind)
    }
    pub fn label(&self, pane: Option<&str>, now: u64) -> String {
        let observations: Vec<_> = self
            .observations
            .iter()
            .filter(|o| pane.is_none_or(|p| p == o.pane))
            .collect();
        let agents = Agent::ALL
            .into_iter()
            .filter(|a| observations.iter().any(|o| o.agent == *a))
            .map(|a| a.label())
            .collect::<Vec<_>>()
            .join(" · ");
        if observations.is_empty() {
            return t("agent.terminal_status_unknown").into();
        }
        let last = observations
            .iter()
            .filter_map(|o| o.last.as_ref())
            .filter(|e| e.kind != Kind::Ended)
            .min_by_key(|e| e.kind.priority());
        if !self.current(now) || last.is_none() {
            return tr!("agent.name_status_unknown", agents);
        }
        let last = last.unwrap();
        let count = observations
            .iter()
            .filter_map(|o| o.last.as_ref())
            .filter(|e| e.kind.priority() == last.kind.priority())
            .count();
        format!("{agents} · {} {count}", last.kind.label())
    }
    /// Observations carrying a status, in snapshot order. `filter` is a window (`@ID`),
    /// session (`$ID`) or pane (`%ID`); `None` takes every observation.
    pub fn statuses(&self, filter: Option<&str>) -> Vec<&Observation> {
        self.observations
            .iter()
            .filter(|o| o.status.is_some())
            .filter(|o| match filter {
                None => true,
                Some(f) if f.starts_with('@') => o.window == f,
                Some(f) if f.starts_with('$') => o.session == f,
                Some(f) => o.pane == f,
            })
            .collect()
    }
    /// Usage is per account, so every pane of one account shares the newest sample
    /// (largest `limits_at`, else `at`) that carries limits.
    fn freshest_limit_sample(&self, agent: Agent, key: &str) -> Option<&AgentStatus> {
        self.observations
            .iter()
            .filter(|o| o.agent == agent)
            .filter_map(|o| o.status.as_ref())
            .filter(|s| s.account_key() == Some(key) && !s.limits.is_empty())
            .max_by_key(|s| s.limits_sampled_at())
    }
    pub fn freshest_limits(&self, agent: Agent, key: &str) -> &[UsageLimit] {
        self.freshest_limit_sample(agent, key)
            .map_or(&[], |s| s.limits.as_slice())
    }
    pub fn limit_sample_for<'a>(&'a self, observation: &'a Observation) -> Option<&'a AgentStatus> {
        let status = observation.status.as_ref()?;
        status
            .account_key()
            .and_then(|key| self.freshest_limit_sample(observation.agent, key))
            .or_else(|| (!status.limits.is_empty()).then_some(status))
    }
    /// Limits shown for `observation`: its account's newest sample, else its own.
    pub fn limits_for<'a>(&'a self, observation: &'a Observation) -> &'a [UsageLimit] {
        self.limit_sample_for(observation)
            .map_or(&[], |s| s.limits.as_slice())
    }
    pub fn validate(&self) -> Result<()> {
        if self.observations.len() > 2048
            || self.events.len() > 2048
            || self.foreground_runs.len() > self.observations.len()
        {
            return Err(Error::Protocol);
        }
        for (pane, run) in &self.foreground_runs {
            command::target(pane, '%')?;
            if run.len() > 128 {
                return Err(Error::Protocol);
            }
        }
        for o in &self.observations {
            command::target(&o.session, '$')?;
            command::target(&o.window, '@')?;
            command::target(&o.pane, '%')?;
            if o.run.len() > 128 || o.actor.len() > 128 {
                return Err(Error::Protocol);
            }
        }
        for e in self
            .events
            .iter()
            .chain(self.observations.iter().filter_map(|o| o.last.as_ref()))
        {
            command::target(&e.session, '$')?;
            command::target(&e.window, '@')?;
            command::target(&e.pane, '%')?;
            if e.id.len() > 128 || e.event.len() > 80 || e.server != self.server {
                return Err(Error::Protocol);
            }
        }
        Ok(())
    }
}

const VIBE_BOOTSTRAP: &str = include_str!("../agent/vibe.py");

fn helper_source(args: &[&str]) -> &'static str {
    match args.first().copied() {
        Some("vibe" | "vibe-install") => VIBE_BOOTSTRAP,
        _ => HELPER,
    }
}

// Send the bundled source on stdin. Windows command lines and Unix single-argument
// sizes are both too small for an inlined observer; the following bytes remain the poll lane.
fn helper_args(tmux: &str, extra: &[String], args: &[&str]) -> Vec<String> {
    let bootstrap = format!(
        "import sys;print(chr(30)+'true',flush=True);s=sys.stdin.buffer.read({}).decode('utf-8');g={{'__name__':'dgl_observer'}};exec(compile(s,'dgl-observer','exec'),g);g['main'](s)",
        helper_source(args).len()
    );
    let mut argv = vec![
        "-X".into(),
        "utf8".into(),
        "-u".into(),
        "-c".into(),
        bootstrap,
    ];
    if matches!(args.first().copied(), Some("vibe" | "vibe-install")) {
        argv.splice(..0, ["-I".into(), "-S".into()]);
    }
    argv.extend(args.iter().map(|v| (*v).to_owned()));
    argv.extend(["--framed".into(), "--tmux".into(), tmux.into()]);
    if !extra.is_empty() {
        argv.extend(["--tmux-args".into(), serde_json::to_string(extra).unwrap()]);
    }
    argv
}

fn posix_helper(args: &[String]) -> Result<String> {
    let argv = args
        .iter()
        .map(|v| command::quote(v))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    Ok(format!("exec python3 {argv}"))
}

async fn ssh_helper(ssh: &Ssh, args: &[&str]) -> Result<crate::transport::Stream> {
    let argv = helper_args(ssh.tmux.as_deref().ok_or(Error::NotReady)?, &[], args);
    let command = if ssh.windows_host {
        crate::ssh::windows_process("python.exe", &argv, None)?
    } else {
        let inner = posix_helper(&argv)?;
        format!(
            "exec \"${{SHELL:-/bin/sh}}\" -lc '{}'",
            inner.replace('\'', "'\\''")
        )
    };
    Ok(ssh.process(&command).await?.into())
}

async fn helper(
    transport: &crate::transport::Transport,
    args: &[&str],
) -> Result<crate::transport::Stream> {
    match transport {
        crate::transport::Transport::Ssh(ssh) => ssh_helper(ssh, args).await,
        crate::transport::Transport::Local(local) => {
            let path = local
                .config
                .executable
                .to_str()
                .ok_or(Error::InvalidArgument)?;
            let argv = helper_args(path, &local.config.arguments, args);
            let mut cmd = if cfg!(windows) {
                let mut cmd = crate::local::host_command(std::path::Path::new("python.exe"));
                cmd.args(argv);
                cmd
            } else {
                let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
                let mut cmd = crate::local::host_command(std::path::Path::new(&shell));
                cmd.args(["-lc", &posix_helper(&argv)?]);
                cmd
            };
            cmd.kill_on_drop(true);
            Ok(crate::transport::Stream::Local(
                crate::local::Process::start(cmd)?,
            ))
        }
    }
}

pub(crate) async fn setup(
    transport: &crate::transport::Transport,
    args: &[&str],
) -> Result<serde_json::Value> {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        let stream = helper(transport, args).await?;
        let mut o = Observer::bootstrap(stream, helper_source(args)).await?;
        let reply = o.reply().await;
        o.close().await;
        reply.map(localize_setup)
    })
    .await
    .map_err(|_| Error::Network)?
}
/// Common setup arguments. Mutations also require an explicit CLI scope.
pub fn setup_args<'a>(operation: &'a str, token: Option<&'a str>, status: bool) -> Vec<&'a str> {
    let mut args = vec![operation];
    if let Some(token) = token {
        args.extend(["--token", token]);
    }
    if status && operation == "install" {
        args.push("--status");
    }
    args
}

pub(crate) fn selected_setup_args<'a>(
    operation: &'a str,
    token: Option<&'a str>,
    status: bool,
    selected: &[Agent],
    changes: &[Agent],
) -> Vec<&'a str> {
    let mut args = setup_args(operation, token, status);
    if operation != "inspect" {
        for agent in Agent::ALL.into_iter().filter(|a| changes.contains(a)) {
            args.extend(["--change-agent", agent.key()]);
        }
    }
    if operation == "install" && !status {
        for agent in Agent::ALL.into_iter().filter(|a| selected.contains(a)) {
            args.extend(["--status-agent", agent.key()]);
        }
    }
    args
}

fn limitations(agent: &str) -> &'static str {
    match agent {
        "Codex" => t("agent.limit.questions_not_collected"),
        "Agy" => t("agent.limit.approval_ask_permission"),
        "Grok" => t("agent.limit.idle_prompt_not_collected"),
        _ => "",
    }
}
/// Why a setup produced no reply at all: the helper never started, or did not finish.
pub(crate) fn setup_error(error: &Error) -> &'static str {
    match error {
        Error::NotReady | Error::LocalToolMissing => t("agent.error.helper_not_started"),
        Error::Network => t("agent.error.setup_timeout"),
        _ => t("agent.error.integration_check_failed"),
    }
}
fn support_notice(config: &serde_json::Value) -> String {
    if config["supported"].as_bool() == Some(true) {
        return t("agent.supported_version").into();
    }
    match config["unsupported"].as_str() {
        Some("missing") => t("agent.unsupported.missing").into(),
        Some("failed") => t("agent.unsupported.version_failed").into(),
        Some("version_timeout") => t("agent.version_timeout").into(),
        Some("version_timeout_macos") => t("agent.version_timeout_macos").into(),
        Some("old") => tr!(
            "agent.unsupported.old",
            config["minimum"].as_str().unwrap_or("")
        ),
        _ => t("agent.unsupported.config").into(),
    }
}
/// The helper reports codes; the wording and its translations stay in the app.
fn localize_setup(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(code) = value.get("error") {
        value["error"] = match code.as_str() {
            Some("changed") => t("agent.error.setup_changed"),
            Some("locked") => t("agent.error.setup_locked"),
            Some("python") => t("agent.error.python_version"),
            _ => t("agent.error.integration_failed"),
        }
        .into();
    }
    if let Some(configs) = value.get_mut("configs").and_then(|v| v.as_array_mut()) {
        for c in configs.iter_mut().filter(|c| c.is_object()) {
            localize_config(c);
        }
    }
    value
}

/// One review model for the host inspector and the per-project CLI check.
pub(crate) fn localize_config(c: &mut serde_json::Value) {
    let detail_path = c["detail_path"].as_str().unwrap_or("");
    let notice = match c["agent"].as_str() {
        Some("Claude") => tr!("agent.changes.claude", detail_path),
        Some("Agy") => tr!("agent.changes.agy", detail_path),
        Some("Codex" | "Grok") => t("agent.changes.quota").to_owned(),
        _ => String::new(),
    };
    c["detail_notice"] = notice.into();
    let limitations = limitations(c["agent"].as_str().unwrap_or(""));
    c["limitations"] = limitations.into();
    c["support_notice"] = support_notice(c).into();
    if c["version"].as_str().is_none_or(str::is_empty) {
        c["version"] = t("agent.unknown").into();
    }
    if let Some(code) = c["error"].as_str().filter(|e| !e.is_empty()) {
        c["error"] = match code {
            "symlink" => t("agent.error.config_symlink"),
            "json" => t("agent.error.config_json"),
            _ => t("agent.error.config_unreadable"),
        }
        .into();
    }
    let installed = c["installed"] == true;
    let status = &c["status_collection"];
    c["removable"] =
        (installed || status["installed"] == true || status["replaced"] == true).into();
    c["hook_status"] = t(if installed {
        if c["status_collection"]["installed"] == true {
            "agent.hooks_detailed"
        } else {
            "agent.hooks_installed"
        }
    } else if c["supported"] == true {
        "agent.not_installed"
    } else {
        "agent.unavailable"
    })
    .into();
    let capabilities = c["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kind| serde_json::from_value::<Kind>(kind.clone()).ok())
        .map(|kind| {
            t(match kind {
                Kind::Activity => "agent.event_activity",
                Kind::Approval => "vibe.approval",
                Kind::Question => "vibe.question",
                Kind::Response => "agent.response_end_signals",
                Kind::Error => "common.error",
                Kind::Ended => "agent.event_end",
            })
        })
        .collect::<Vec<_>>();
    c["capability_labels"] = capabilities.join(" · ").into();
}

/// The helper started once per connection; each poll is one request line and one reply.
pub struct Observer {
    stream: crate::transport::Stream,
    buffer: Vec<u8>,
}
impl Observer {
    pub async fn start(ssh: &Ssh) -> Result<Self> {
        Self::bootstrap(ssh_helper(ssh, &["serve"]).await?, HELPER).await
    }
    pub(crate) async fn for_transport(transport: &crate::transport::Transport) -> Result<Self> {
        Self::for_action(transport, "serve").await
    }
    pub(crate) async fn for_action(
        transport: &crate::transport::Transport,
        action: &str,
    ) -> Result<Self> {
        Self::bootstrap(
            helper(transport, &[action]).await?,
            helper_source(&[action]),
        )
        .await
    }
    async fn bootstrap(stream: crate::transport::Stream, source: &str) -> Result<Self> {
        let mut observer = Self {
            stream,
            buffer: Vec::new(),
        };
        // OpenSSH initially advertises a zero exec-channel window. Drain startup
        // banners and the exec acknowledgement before uploading the helper.
        let ready = tokio::time::timeout(std::time::Duration::from_secs(8), observer.reply())
            .await
            .map_err(|_| Error::Network)??;
        if ready.as_bool() != Some(true) {
            return Err(Error::Protocol);
        }
        observer.stream.write(source.as_bytes()).await?;
        Ok(observer)
    }
    /// A helper that is missing or exits ends its stream: `NotReady`. Every session of
    /// the tmux server is observed, so the sidebar shows CLIs outside the attached one.
    pub async fn poll(&mut self, after: u64, epoch: &str) -> Result<serde_json::Value> {
        let request = serde_json::json!({"session": "", "after": after, "epoch": epoch});
        self.exchange(&request).await
    }
    pub(crate) async fn upload(&self, bytes: &[u8], current: impl Fn() -> bool) -> Result<()> {
        // A partial upload is discarded by the bootstrap. Never resume it on another generation.
        for chunk in bytes.chunks(64 * 1024) {
            if !current() {
                return Err(Error::StaleGeneration);
            }
            self.stream.write(chunk).await?;
        }
        Ok(())
    }

    pub(crate) async fn exchange(
        &mut self,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.stream
            .write(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| Error::NotReady)?;
        self.reply().await
    }
    pub(crate) async fn reply(&mut self) -> Result<serde_json::Value> {
        loop {
            while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                // Replies start with RS; shell start-up output, even without its own
                // line break, is skipped.
                if let Some(at) = line.iter().position(|b| *b == 0x1e) {
                    return serde_json::from_slice(&line[at + 1..]).map_err(|_| Error::Protocol);
                }
            }
            self.read().await?;
        }
    }
    /// Reads until the helper goes away. The SSH session holds one message per channel,
    /// so a stream left unread between polls would stop every other channel.
    pub async fn drain(&mut self) -> Error {
        loop {
            if let Err(error) = self.read().await {
                return error;
            }
        }
    }
    async fn read(&mut self) -> Result<()> {
        match self.stream.wait().await {
            Some(russh::ChannelMsg::Data { data }) => {
                if self.buffer.len() + data.len() > 4 * 1024 * 1024 {
                    return Err(Error::Protocol);
                }
                self.buffer.extend_from_slice(&data);
                Ok(())
            }
            Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close)
            | Some(russh::ChannelMsg::ExitStatus { .. })
            | None => Err(Error::NotReady),
            Some(_) => Ok(()),
        }
    }
    /// Bounded: the session may itself be waiting for this channel to be read.
    pub async fn close(self) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), self.stream.close()).await;
    }
}

/// PIDs of `codex app-server ...` processes in `ps -o pid=,args=` output. Matched on the
/// raw text (like the helper's `APP_SERVER`) so an install path with spaces still counts.
fn codex_daemons(ps: &str) -> HashSet<u32> {
    ps.lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let (pid, rest) = line.split_once(char::is_whitespace)?;
            let pid = pid.parse().ok()?;
            ["codex app-server", "codex.js app-server"]
                .iter()
                .any(|needle| {
                    rest.match_indices(needle).any(|(at, _)| {
                        let before = rest[..at].chars().next_back();
                        let after = rest[at + needle.len()..].chars().next();
                        before.is_none_or(|c| c == '/') && after.is_none_or(char::is_whitespace)
                    })
                })
                .then_some(pid)
        })
        .collect()
}

/// Python is optional for basic process identification. No screen, spinner, CPU or
/// generic `node` heuristics are used by this conservative POSIX fallback. Like the
/// helper, it covers every session of the tmux server.
pub async fn basic_snapshot(ssh: &Ssh) -> Result<Snapshot> {
    let tmux = command::quote(ssh.tmux.as_deref().ok_or(Error::NotReady)?)?;
    let (code, panes) = ssh
        .execute(&format!(
            "{tmux} list-panes -a -F '#{{session_id}}|#{{window_id}}|#{{pane_id}}|#{{pane_pid}}'"
        ))
        .await?;
    if code != 0 {
        return Err(Error::NotReady);
    }
    // Non-login SSH can have an empty PATH even after login-shell tmux discovery.
    // Ask the POSIX shell for the system ps without loading a profile or its banner.
    let (code, ps) = ssh
        .execute("/bin/sh -c 'LC_ALL=C command -p ps -ww -axo pid=,ppid=,lstart=,comm='")
        .await?;
    if code != 0 {
        return Err(Error::NotReady);
    }
    // `codex app-server` (0.171+) serves every Codex TUI of a CODEX_HOME. It is not a CLI
    // in the pane it happens to descend from; Linux `comm` would still name it `codex`.
    let (code, args) = ssh
        .execute("/bin/sh -c 'LC_ALL=C command -p ps -ww -axo pid=,args='")
        .await?;
    if code != 0 {
        return Err(Error::NotReady);
    }
    let daemons = codex_daemons(&String::from_utf8_lossy(&args));
    let procs: HashMap<u32, (u32, String, Option<Agent>)> = String::from_utf8_lossy(&ps)
        .lines()
        .filter_map(|line| {
            let p: Vec<_> = line.split_whitespace().collect();
            if p.len() != 8 {
                return None;
            }
            let pid: u32 = p[0].parse().ok()?;
            let agent = Agent::from_command(p[7]).filter(|_| !daemons.contains(&pid));
            Some((pid, (p[1].parse().ok()?, p[2..7].join("-"), agent)))
        })
        .collect();
    let mut snapshot = Snapshot::default();
    for line in String::from_utf8_lossy(&panes).lines() {
        let p: Vec<_> = line.split('|').collect();
        if p.len() != 4 {
            continue;
        }
        let root: u32 = p[3].parse().map_err(|_| Error::Protocol)?;
        for (pid, (_, start, agent)) in &procs {
            let Some(agent) = agent else {
                continue;
            };
            let mut at = *pid;
            let mut seen = HashSet::new();
            while let Some((parent, _, _)) = procs.get(&at) {
                if at == root {
                    snapshot.observations.push(Observation {
                        session: p[0].into(),
                        window: p[1].into(),
                        pane: p[2].into(),
                        run: format!("basic:{pid}:{start}"),
                        actor: "parent".into(),
                        agent: *agent,
                        last: None,
                        phase: Default::default(),
                        phase_seq: 0,
                        supported: vec![],
                        status: None,
                    });
                    break;
                }
                if !seen.insert(at) {
                    break;
                }
                at = *parent;
            }
        }
    }
    snapshot.validate()?;
    Ok(snapshot)
}

pub(crate) async fn basic_for_transport(
    transport: &crate::transport::Transport,
) -> Result<Snapshot> {
    if let Some(ssh) = transport.as_ssh()
        && !transport.psmux()
    {
        return basic_snapshot(ssh).await;
    }
    // Without Python the verified multiplexer inventory still supplies the pane's current command.
    let data = transport.inventory().await?;
    let rows = data
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| line.to_vec())
        .collect::<Vec<_>>();
    let remote = crate::model::inventory(&rows)?;
    let mut snapshot = Snapshot::default();
    for window in &remote.windows {
        for pane in remote.panes.iter().filter(|p| p.window == window.id) {
            if let Some(agent) = Agent::from_command(&pane.command) {
                snapshot.observations.push(Observation {
                    session: window.session.clone(),
                    window: window.id.clone(),
                    pane: pane.id.clone(),
                    actor: "parent".into(),
                    run: format!("basic:{}", pane.id),
                    agent,
                    last: None,
                    phase: Default::default(),
                    phase_seq: 0,
                    supported: vec![],
                    status: None,
                });
            }
        }
    }
    Ok(snapshot)
}

/// Which agent status parts the app shows. Stays on this device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentStatusSettings {
    pub status_bar: bool,
    pub sidebar: bool,
    /// Desktop only: the panel has a sidebar of its own on the right instead of the
    /// space under the host list.
    pub right_sidebar: bool,
    /// User-selected share of sidebar height. An unset value fits the panel to its contents.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_height_percent: Option<u8>,
    pub account: bool,
    pub usage: bool,
    pub context: bool,
    pub breakdown: bool,
    pub cache: bool,
    pub model: bool,
    pub effort: bool,
    pub cost: bool,
}
impl Default for AgentStatusSettings {
    fn default() -> Self {
        Self {
            status_bar: true,
            sidebar: true,
            right_sidebar: true,
            sidebar_height_percent: None,
            account: true,
            usage: true,
            context: true,
            breakdown: true,
            cache: true,
            model: true,
            effort: true,
            cost: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationSettings {
    pub questions: bool,
    pub responses: bool,
    pub errors: bool,
    pub os: bool,
}
impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            questions: true,
            responses: true,
            errors: true,
            os: false,
        }
    }
}
impl NotificationSettings {
    pub fn allows(&self, kind: Kind) -> bool {
        match kind {
            Kind::Question | Kind::Approval => self.questions,
            Kind::Response => self.responses,
            Kind::Error => self.errors,
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notice {
    pub endpoint: String,
    pub event: AgentEvent,
    pub read: bool,
    /// A question of a Vibe request. `endpoint` is the host's ID and the event has no pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<VibeChat>,
}
impl Notice {
    pub fn key(&self) -> String {
        match &self.chat {
            Some(chat) => chat_key(&chat.conversation),
            None => pane_key(&self.endpoint, &self.event.server, &self.event.pane),
        }
    }
    pub fn id(&self) -> String {
        format!("{}:{}", self.endpoint, self.event.id)
    }
}
/// Identifies a visible pane for `Inbox::tick`; notices for it are read and never delivered.
pub fn pane_key(endpoint: &str, server: &str, pane: &str) -> String {
    format!("{endpoint}:{server}:{pane}")
}
fn asks(questions: &VibeQuestions, id: &str) -> bool {
    questions.open.iter().any(|(_, ask)| ask.id == id)
}
fn run_key(endpoint: &str, server: &str, run: &str) -> String {
    format!("{endpoint}:{server}:{run}")
}
#[derive(Default)]
pub struct Inbox {
    pub recent: VecDeque<Notice>,
    seen: HashSet<String>,
    order: VecDeque<String>,
    pending: HashMap<String, (u64, Notice)>,
    vibe: HashMap<String, Arc<VibeQuestions>>,
}
impl Inbox {
    /// Reads the open Vibe questions of one host before `tick`. While a request runs there and
    /// questions are wanted, this also keeps them coming with the workspace closed. Returns
    /// whether it does, so that the caller keeps the connection.
    pub fn follow_vibe(
        &mut self,
        host: &str,
        client: &vibe::Client,
        settings: &NotificationSettings,
        now: u64,
    ) -> bool {
        let follow = settings.questions && self.vibe.get(host).is_some_and(|q| q.running);
        if let Some(questions) = client.questions(follow) {
            self.ingest_vibe(host, questions, settings, now);
        }
        follow
    }
    pub fn ingest_vibe(
        &mut self,
        host: &str,
        questions: Arc<VibeQuestions>,
        settings: &NotificationSettings,
        now: u64,
    ) {
        let known = self.vibe.get(host);
        if known.is_some_and(|q| Arc::ptr_eq(q, &questions)) {
            return;
        }
        // Whatever was open before this app first saw the host is not news.
        let first = known.is_none();
        for (chat, ask) in &questions.open {
            // One account can be open under two hosts. Its question is still one question.
            let new = self.see(chat_key(&ask.id));
            let Some(agent) = Agent::named(&ask.agent) else {
                continue;
            };
            if !new || first || !settings.questions {
                continue;
            }
            self.push(
                Notice {
                    endpoint: host.into(),
                    event: AgentEvent {
                        id: ask.id.clone(),
                        seq: 0,
                        server: String::new(),
                        run: String::new(),
                        actor: "parent".into(),
                        session: String::new(),
                        window: String::new(),
                        pane: String::new(),
                        agent,
                        kind: if ask.kind == "question" {
                            Kind::Question
                        } else {
                            Kind::Approval
                        },
                        event: ask.kind.clone(),
                        at: now,
                    },
                    read: false,
                    chat: Some(chat.clone()),
                },
                now,
            );
        }
        // Answered here or on another device, or its request ended.
        for n in &mut self.recent {
            if n.chat.is_some() && n.endpoint == host && !asks(&questions, &n.event.id) {
                n.read = true;
            }
        }
        self.vibe.insert(host.into(), questions);
    }
    /// Whether an event is new. Remembers a bounded number of them.
    fn see(&mut self, id: String) -> bool {
        if !self.seen.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > 8192 {
            if let Some(id) = self.order.pop_front() {
                self.seen.remove(&id);
            }
        }
        true
    }
    fn push(&mut self, notice: Notice, now: u64) {
        // Coalesce only the same pane or chat within a bounded window. Never use
        // remote wall-clock time for local notification deadlines.
        let key = notice.key();
        let due = self.pending.get(&key).map(|p| p.0).unwrap_or(now + 2000);
        self.pending.insert(key, (due, notice.clone()));
        self.recent.push_front(notice);
        self.recent.truncate(100);
    }
    /// One notification pass shared by every platform. `sources` are the endpoints whose
    /// connection is observing agents (`State::observing_agents`) with that snapshot; a
    /// coalesced notice is delivered only while its run is still observed and current.
    pub fn tick<'a>(
        &mut self,
        sources: impl IntoIterator<Item = (&'a str, &'a Snapshot)>,
        visible: &HashSet<String>,
        settings: &NotificationSettings,
        now: u64,
    ) -> Vec<Notice> {
        let mut live = HashSet::new();
        for (endpoint, snapshot) in sources {
            if snapshot.current(now) {
                live.extend(
                    snapshot
                        .observations
                        .iter()
                        .map(|o| run_key(endpoint, &snapshot.server, &o.run)),
                );
            }
            self.ingest(endpoint, snapshot, settings, now);
        }
        self.read_visible(visible);
        self.ready(now, visible, &live, settings)
    }
    pub fn ingest(
        &mut self,
        endpoint: &str,
        snapshot: &Snapshot,
        settings: &NotificationSettings,
        now: u64,
    ) {
        if !snapshot.current(now) {
            return;
        }
        for event in &snapshot.events {
            let notice = Notice {
                endpoint: endpoint.into(),
                event: event.clone(),
                read: false,
                chat: None,
            };
            if self.see(notice.id()) && settings.allows(event.kind) {
                self.push(notice, now);
            }
        }
    }
    pub fn read_visible(&mut self, visible: &HashSet<String>) {
        for n in &mut self.recent {
            if visible.contains(&n.key()) {
                n.read = true;
            }
        }
        for (_, n) in self.pending.values_mut() {
            if visible.contains(&n.key()) {
                n.read = true;
            }
        }
    }
    pub fn mark_read(&mut self, id: &str) {
        for (_, n) in self.pending.values_mut() {
            if n.id() == id {
                n.read = true;
            }
        }
        for n in &mut self.recent {
            if n.id() == id {
                n.read = true;
            }
        }
    }
    pub fn ready(
        &mut self,
        now: u64,
        visible: &HashSet<String>,
        live: &HashSet<String>,
        settings: &NotificationSettings,
    ) -> Vec<Notice> {
        let keys: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, (due, _))| *due <= now)
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|key| {
                let (_, n) = self.pending.remove(&key)?;
                let current = match n.chat {
                    Some(_) => {
                        let questions = self.vibe.get(&n.endpoint);
                        questions.is_some_and(|q| asks(q, &n.event.id))
                    }
                    None => live.contains(&run_key(&n.endpoint, &n.event.server, &n.event.run)),
                };
                (settings.os
                    && !n.read
                    && settings.allows(n.event.kind)
                    && !visible.contains(&key)
                    && current)
                    .then_some(n)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(id: &str, kind: Kind) -> AgentEvent {
        AgentEvent {
            id: id.into(),
            seq: 1,
            server: "server".into(),
            run: "run".into(),
            actor: "parent".into(),
            session: "$1".into(),
            window: "@1".into(),
            pane: "%1".into(),
            agent: Agent::Codex,
            kind,
            event: "Stop".into(),
            at: 1,
        }
    }
    #[test]
    fn observations_are_independent_of_read_and_never_mean_success() {
        let e = event("a", Kind::Response);
        let mut snapshot = Snapshot {
            valid: true,
            observed_at: 100,
            server: "server".into(),
            observations: vec![Observation {
                session: "$1".into(),
                window: "@1".into(),
                pane: "%1".into(),
                run: "run".into(),
                actor: "parent".into(),
                agent: Agent::Codex,
                last: Some(e.clone()),
                phase: Default::default(),
                phase_seq: 0,
                supported: vec![Kind::Response],
                status: None,
            }],
            events: vec![e],
            ..Default::default()
        };
        let settings = NotificationSettings {
            os: true,
            ..Default::default()
        };
        let mut inbox = Inbox::default();
        inbox.ingest("host", &snapshot, &settings, 100);
        inbox.ingest("host", &snapshot, &settings, 101);
        assert_eq!(inbox.recent.len(), 1);
        let visible = HashSet::from(["host:server:%1".into()]);
        inbox.read_visible(&visible);
        assert!(inbox.recent[0].read);
        assert!(snapshot.label(None, 100).contains("응답 종료 신호"));
        assert!(
            inbox
                .ready(
                    2100,
                    &HashSet::new(), // Changing tabs after reading must not send a delayed alert.
                    &HashSet::from(["host:server:run".into()]),
                    &settings
                )
                .is_empty()
        );
        assert!(snapshot.label(None, 10100).contains("상태 미확인"));
        assert_eq!(snapshot.display_kind(None, 100), Some(Kind::Response));
        assert_eq!(snapshot.display_kind(None, 10100), None);
        assert_eq!(snapshot.display_kind(Some("%2"), 100), None);
        for kind in [
            Kind::Question,
            Kind::Approval,
            Kind::Error,
            Kind::Response,
            Kind::Activity,
            Kind::Ended,
        ] {
            snapshot.observations[0].last.as_mut().unwrap().kind = kind;
            assert_eq!(
                snapshot.display_kind(None, 100),
                (kind != Kind::Ended).then_some(kind)
            );
        }
        snapshot.gap = true;
        assert_eq!(snapshot.display_kind(None, 100), None);
        snapshot.gap = false;

        // Missing events must not revive an earlier observation on the next successful poll.
        snapshot.discard_observations_through(1);
        assert!(snapshot.label(None, 100).contains("상태 미확인"));
        let mut fresh = event("after-gap", Kind::Activity);
        fresh.seq = 2;
        snapshot.observations[0].last = Some(fresh);
        snapshot.discard_observations_through(1);
        assert!(snapshot.label(None, 100).contains("작업 이벤트"));
        snapshot.invalidate();
        assert!(snapshot.events.is_empty());
    }
    #[test]
    fn launcher_sees_only_a_fresh_cli_process_in_the_target_pane() {
        let mut snapshot = Snapshot {
            valid: true,
            observed_at: 100,
            observations: vec![Observation {
                session: "$1".into(),
                window: "@1".into(),
                pane: "%1".into(),
                run: "run".into(),
                actor: "parent".into(),
                agent: Agent::Claude,
                // A process without any received hook still counts.
                last: None,
                phase: Default::default(),
                phase_seq: 0,
                supported: vec![],
                status: None,
            }],
            ..Default::default()
        };
        assert_eq!(snapshot.agent_in_pane("%1", 100), Some(Agent::Claude));
        assert_eq!(snapshot.agent_in_pane("%2", 100), None);
        snapshot.gap = true;
        assert_eq!(snapshot.agent_in_pane("%1", 100), Some(Agent::Claude));
        assert_eq!(snapshot.agent_in_pane("%1", 10_100), None);
        snapshot.invalidate();
        assert_eq!(snapshot.agent_in_pane("%1", 100), None);
    }
    #[test]
    fn coalesces_cross_tab_events_filters_dead_runs_and_bounds_history() {
        let settings = NotificationSettings {
            os: true,
            ..Default::default()
        };
        let mut s = Snapshot {
            valid: true,
            observed_at: 1,
            ..Default::default()
        };
        let mut inbox = Inbox::default();
        for i in 0..110 {
            s.events = vec![event(&i.to_string(), Kind::Approval)];
            inbox.ingest("host", &s, &settings, 1 + i);
        }
        assert_eq!(inbox.recent.len(), 100);
        assert!(
            inbox
                .ready(2000, &HashSet::new(), &HashSet::new(), &settings)
                .is_empty()
        );
        let ready = inbox.ready(
            2001,
            &HashSet::new(),
            &HashSet::from(["host:server:run".into()]),
            &settings,
        );
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].event.id, "109");
        s.events = vec![event("dead", Kind::Error)];
        inbox.ingest("host", &s, &settings, 3000);
        assert!(
            inbox
                .ready(6000, &HashSet::new(), &HashSet::new(), &settings)
                .is_empty()
        );
    }
    #[test]
    fn setup_codes_become_app_copy() {
        let value = localize_setup(serde_json::json!({
            "token": "t",
            "configs": [
                {"agent": "Codex", "error": "config"},
                {"agent": "Claude", "detail_path": "/custom/claude.json", "error": ""},
                {"agent": "Agy", "detail_path": "/custom/agy.json", "error": ""},
            ],
        }));
        assert_eq!(value["configs"][0]["limitations"], limitations("Codex"));
        assert!(!limitations("Codex").is_empty());
        assert_ne!(value["configs"][0]["error"], "config");
        assert_eq!(value["configs"][1]["limitations"], "");
        assert_eq!(value["configs"][1]["error"], "");
        assert_eq!(
            value["configs"][0]["detail_notice"],
            t("agent.changes.quota")
        );
        assert_eq!(
            value["configs"][1]["detail_notice"],
            tr!("agent.changes.claude", "/custom/claude.json")
        );
        assert_eq!(
            value["configs"][2]["detail_notice"],
            tr!("agent.changes.agy", "/custom/agy.json")
        );
        assert!(value.get("error").is_none());
        // Each reason a CLI is left out has its own wording.
        let reasons = localize_setup(serde_json::json!({"configs": [
            {"supported": true, "version": "2.1.330", "error": ""},
            {"supported": false, "unsupported": "missing", "version": "", "error": ""},
            {"supported": false, "unsupported": "failed", "version": "", "error": ""},
            {"supported": false, "unsupported": "old", "minimum": "2.1.310", "version": "2.1.200", "error": ""},
            {"supported": false, "unsupported": "", "version": "2.1.330", "error": "symlink"},
            {"supported": false, "unsupported": "", "version": "2.1.330", "error": "json"},
            {"supported": false, "unsupported": "version_timeout", "version": "", "error": ""},
            {"supported": false, "unsupported": "version_timeout_macos", "version": "", "error": ""},
        ]}));
        let configs = reasons["configs"].as_array().unwrap();
        let notices: Vec<_> = configs
            .iter()
            .map(|c| c["support_notice"].clone())
            .collect();
        assert_eq!(
            notices,
            [
                t("agent.supported_version").to_owned(),
                t("agent.unsupported.missing").to_owned(),
                t("agent.unsupported.version_failed").to_owned(),
                tr!("agent.unsupported.old", "2.1.310"),
                t("agent.unsupported.config").to_owned(),
                t("agent.unsupported.config").to_owned(),
                t("agent.version_timeout").to_owned(),
                t("agent.version_timeout_macos").to_owned(),
            ]
        );
        assert_eq!(configs[1]["version"], t("agent.unknown"));
        assert_eq!(configs[3]["version"], "2.1.200");
        assert_eq!(configs[4]["error"], t("agent.error.config_symlink"));
        assert_eq!(configs[5]["error"], t("agent.error.config_json"));
        let failed = localize_setup(serde_json::json!({"error": "failed"}));
        assert_eq!(failed["error"], t("agent.error.integration_failed"));
        for (code, key) in [
            ("changed", "agent.error.setup_changed"),
            ("locked", "agent.error.setup_locked"),
            ("python", "agent.error.python_version"),
        ] {
            let failed = localize_setup(serde_json::json!({"error": code}));
            assert_eq!(failed["error"], t(key));
        }
        assert_eq!(
            setup_error(&Error::NotReady),
            t("agent.error.helper_not_started")
        );
        assert_eq!(setup_error(&Error::Network), t("agent.error.setup_timeout"));
        // Remote output: an odd entry is left alone rather than ending the connection.
        let odd = localize_setup(serde_json::json!({"configs": [1, null, "x"]}));
        assert_eq!(odd["configs"], serde_json::json!([1, null, "x"]));
    }
    #[test]
    fn tick_delivers_only_observed_runs_and_reads_visible_panes() {
        let settings = NotificationSettings {
            os: true,
            ..Default::default()
        };
        let observation = Observation {
            session: "$1".into(),
            window: "@1".into(),
            pane: "%1".into(),
            run: "run".into(),
            actor: "parent".into(),
            agent: Agent::Codex,
            last: None,
            phase: Default::default(),
            phase_seq: 0,
            supported: vec![],
            status: None,
        };
        let snapshot = |id: &str| Snapshot {
            server: "server".into(),
            valid: true,
            observed_at: 1,
            observations: vec![observation.clone()],
            events: vec![event(id, Kind::Approval)],
            ..Default::default()
        };
        let none = HashSet::new();
        let mut inbox = Inbox::default();
        let first = snapshot("observed");
        assert!(
            inbox
                .tick([("host", &first)], &none, &settings, 1)
                .is_empty()
        );
        let delivered = inbox.tick([("host", &first)], &none, &settings, 2001);
        assert_eq!(delivered.len(), 1);
        // A connection that stops observing is omitted: its pending notice is dropped.
        let second = snapshot("unobserved");
        inbox.tick([("host", &second)], &none, &settings, 3000);
        assert!(inbox.tick([], &none, &settings, 5001).is_empty());
        // A visible pane reads the notice instead of delivering it.
        let third = snapshot("visible");
        let visible = HashSet::from([pane_key("host", "server", "%1")]);
        assert!(
            inbox
                .tick([("host", &third)], &visible, &settings, 6000)
                .is_empty()
        );
        assert!(
            inbox
                .recent
                .iter()
                .find(|n| n.event.id == "visible")
                .unwrap()
                .read
        );
        assert!(
            inbox
                .tick([("host", &third)], &none, &settings, 8001)
                .is_empty()
        );
    }
    fn asked(status: &str, asks: &[(&str, &str, &str)]) -> Arc<VibeQuestions> {
        let chat = VibeChat {
            project: "p".into(),
            conversation: "c".into(),
            project_name: "app".into(),
            name: "Fix login".into(),
        };
        Arc::new(VibeQuestions {
            running: status == "running",
            open: asks
                .iter()
                .map(|(id, kind, agent)| {
                    let ask = vibe::VibeAsk {
                        id: (*id).into(),
                        kind: (*kind).into(),
                        agent: (*agent).into(),
                    };
                    (chat.clone(), ask)
                })
                .collect(),
        })
    }
    #[test]
    fn vibe_questions_notify_once_until_seen_answered_or_switched_off() {
        let on = NotificationSettings {
            os: true,
            ..Default::default()
        };
        let none = HashSet::new();
        let old = ("old", "plan", "Codex");
        let mut inbox = Inbox::default();
        // Open since before this app started: Home shows it, but it is no news.
        inbox.ingest_vibe("host", asked("running", &[old]), &on, 0);
        assert!(inbox.recent.is_empty());

        let first = asked("running", &[old, ("a", "permission", "Claude")]);
        inbox.ingest_vibe("host", first.clone(), &on, 1000);
        inbox.ingest_vibe("host", first, &on, 1250);
        inbox.ingest_vibe(
            "host",
            asked("running", &[old, ("a", "permission", "Claude")]),
            &on,
            1500,
        );
        assert_eq!(inbox.recent.len(), 1);
        let notice = inbox.recent[0].clone();
        assert_eq!(
            (notice.event.agent, notice.event.kind),
            (Agent::Claude, Kind::Approval)
        );
        assert_eq!(notice.key(), chat_key("c"));
        assert_eq!(notice.id(), "host:a");
        assert!(inbox.tick([], &none, &on, 2999).is_empty());
        let sent = inbox.tick([], &none, &on, 3000);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].chat.as_ref().unwrap().project_name, "app");
        assert!(inbox.tick([], &none, &on, 9000).is_empty());
        assert!(!inbox.recent[0].read);

        // The same account under another host repeats no question that is already known.
        inbox.ingest_vibe("twin", asked("running", &[]), &on, 9000);
        inbox.ingest_vibe(
            "twin",
            asked("running", &[("a", "permission", "Claude")]),
            &on,
            9001,
        );
        assert_eq!(inbox.recent.len(), 1);

        // Answered, here or on another device.
        inbox.ingest_vibe("host", asked("running", &[old]), &on, 10_000);
        assert!(inbox.recent[0].read);

        // Answered before the notice was due.
        inbox.ingest_vibe(
            "host",
            asked("running", &[("b", "question", "Grok")]),
            &on,
            11_000,
        );
        assert_eq!(inbox.recent[0].event.kind, Kind::Question);
        inbox.ingest_vibe("host", asked("running", &[]), &on, 12_000);
        assert!(inbox.tick([], &none, &on, 14_000).is_empty());

        // The chat is on screen, so its question needs no notice, not even after leaving it.
        inbox.ingest_vibe(
            "host",
            asked("running", &[("d", "question", "Agy")]),
            &on,
            15_000,
        );
        let visible = HashSet::from([chat_key("c")]);
        assert!(inbox.tick([], &visible, &on, 15_000).is_empty());
        assert!(inbox.recent[0].read);
        assert!(inbox.tick([], &none, &on, 18_000).is_empty());

        // Two questions of one chat within two seconds are one system notification.
        let pair = [("e", "question", "Codex"), ("f", "permission", "Codex")];
        inbox.ingest_vibe("host", asked("running", &pair), &on, 20_000);
        assert_eq!(inbox.recent.iter().filter(|n| !n.read).count(), 2);
        let sent = inbox.tick([], &none, &on, 22_000);
        assert_eq!(
            sent.iter().map(|n| n.id()).collect::<Vec<_>>(),
            ["host:f".to_owned()]
        );

        // Switched off, a question is neither listed nor announced later.
        let off = NotificationSettings {
            questions: false,
            ..on.clone()
        };
        let count = inbox.recent.len();
        let late = asked("running", &[("g", "question", "Codex")]);
        inbox.ingest_vibe("host", late.clone(), &off, 30_000);
        inbox.ingest_vibe("host", late, &on, 30_250);
        assert!(inbox.tick([], &none, &on, 40_000).is_empty());
        assert_eq!(inbox.recent.len(), count);
    }
    #[test]
    fn vibe_is_followed_only_while_a_request_runs_and_questions_are_wanted() {
        let client = vibe::Client::default();
        let on = NotificationSettings::default();
        let off = NotificationSettings {
            questions: false,
            ..on.clone()
        };
        let mut inbox = Inbox::default();
        assert!(!inbox.follow_vibe("host", &client, &on, 0));
        inbox.ingest_vibe("host", asked("running", &[]), &on, 0);
        assert!(inbox.follow_vibe("host", &client, &on, 1));
        assert!(!inbox.follow_vibe("host", &client, &off, 2));
        assert!(!inbox.follow_vibe("other", &client, &on, 3));
        inbox.ingest_vibe("host", asked("done", &[]), &on, 4);
        assert!(!inbox.follow_vibe("host", &client, &on, 5));
    }
    #[test]
    fn a_vibe_notice_survives_the_android_bridge_and_older_notices_stay_readable() {
        let mut notice = Notice {
            endpoint: "host".into(),
            event: event("a", Kind::Question),
            read: false,
            chat: None,
        };
        let plain = serde_json::to_value(&notice).unwrap();
        assert!(plain.get("chat").is_none());
        let old: Notice = serde_json::from_value(plain).unwrap();
        assert_eq!(old.key(), pane_key("host", "server", "%1"));
        notice.chat = Some(
            asked("running", &[("a", "question", "Codex")]).open[0]
                .0
                .clone(),
        );
        let wire = serde_json::to_value(&notice).unwrap();
        assert_eq!(
            wire["chat"],
            serde_json::json!({"project":"p","conversation":"c","projectName":"app","name":"Fix login"})
        );
        let back: Notice = serde_json::from_value(wire).unwrap();
        assert_eq!(back.key(), chat_key("c"));
    }
    #[test]
    fn basic_fallback_skips_the_codex_app_server_daemon() {
        let ps = "  2 /opt/bin/codex\n  3 /home/u/.codex/packages/app-server-daemon/bin/codex app-server --listen unix://\n  4 codex app-server daemon pid-update-loop\n  5 /opt/bin/codex --model app-server\n  6 /opt/bin/claude app-server\n  7 /Users/a b/.codex/bin/codex app-server --managed-daemon\n  8 node /npm/@openai/codex/bin/codex.js app-server\n  9 /opt/bin/codex exec fix-mycodex app-server\n 10 /opt/bin/codex app-servers\n";
        assert_eq!(codex_daemons(ps), HashSet::from([3, 4, 7, 8]));
    }
    #[test]
    fn all_agents_keep_wire_identity_and_share_notification_routes() {
        for (agent, wire) in Agent::ALL
            .into_iter()
            .zip(["Codex", "Claude", "Agy", "Grok"])
        {
            assert_eq!(
                serde_json::to_string(&agent).unwrap(),
                format!("\"{wire}\"")
            );
            for kind in [Kind::Question, Kind::Approval, Kind::Response, Kind::Error] {
                let mut e = event(wire, kind);
                e.agent = agent;
                let snapshot = Snapshot {
                    valid: true,
                    events: vec![e],
                    ..Default::default()
                };
                let settings = NotificationSettings {
                    os: true,
                    ..Default::default()
                };
                let mut inbox = Inbox::default();
                inbox.ingest("host", &snapshot, &settings, 1);
                inbox.ingest("host", &snapshot, &settings, 2);
                assert_eq!(inbox.recent.len(), 1);
                let deliver = inbox.ready(
                    2100,
                    &HashSet::new(),
                    &HashSet::from(["host:server:run".into()]),
                    &settings,
                );
                assert_eq!(deliver.len(), 1);
                assert_eq!(deliver[0].event.agent, agent);
                assert_eq!(deliver[0].event.kind, kind);
            }
        }
    }

    fn status_observation(
        pane: &str,
        agent: Agent,
        status: serde_json::Value,
    ) -> serde_json::Value {
        serde_json::json!({
            "session": "$1", "window": "@1", "pane": pane, "run": format!("run{pane}"),
            "actor": "parent", "agent": agent, "last": null, "supported": [],
            "status": status,
        })
    }
    #[test]
    fn status_parses_every_field_and_keeps_unknown_as_none() {
        let full = serde_json::json!({
            "at": 1_763_790_000_000u64,
            "sources": ["mod", "hook"],
            "model": {"id": "claude-opus-4-x", "name": "Opus 4.x"},
            "effort": "high",
            "thinking": true,
            "context": {
                "used": 84000, "size": 200000, "percent": 42.0, "compact_percent": 85.0,
                "breakdown": [
                    {"category": "messages", "name": "Messages", "tokens": 30000, "kind": "used"},
                    {"category": "future_kind", "name": "Plugin data", "tokens": 10},
                ],
                "breakdown_total": 120000, "breakdown_window": 200000,
                "future_field": 1,
            },
            "cache": {"input": 1200, "read": 80000, "write": 2800, "output": 900,
                      "ttl": "5m", "last_at": 1_763_790_000_000u64},
            "cost_usd": 1.23,
            "account": {"kind": "subscription", "plan": "max", "key": "abc"},
            "limits": [{"id": "five_hour", "used_percent": 63.0, "resets_at": 1_763_795_000u64},
                       {"id": "gemini-pro", "label": "Gemini Pro", "remaining_fraction": 0.25}],
            "alert": "rate_limit",
            "unknown_top_level": {"x": 1},
        });
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
            "server": "s", "valid": true,
            "observations": [status_observation("%1", Agent::Claude, full),
                             status_observation("%2", Agent::Codex, serde_json::json!({}))],
        }))
        .unwrap();
        snapshot.validate().unwrap();
        let status = snapshot.observations[0].status.as_ref().unwrap();
        assert_eq!(
            status.model.as_ref().unwrap().name.as_deref(),
            Some("Opus 4.x")
        );
        assert_eq!(status.context_percent(), Some(42.0));
        let ratio = status.cache_hit_ratio().unwrap();
        assert!((ratio - 80000.0 / 84000.0).abs() < 1e-9);
        let cache = status.cache.as_ref().unwrap();
        assert_eq!(cache.ttl_ms(), Some(300_000));
        assert_eq!(cache.estimated_expiry_ms(), Some(1_763_790_300_000));
        let parts = &status.context.as_ref().unwrap().breakdown;
        assert_eq!(parts[0].category_key(), "messages");
        assert_eq!(parts[0].label(), t("agent_status.category.messages"));
        assert_eq!(parts[1].category_key(), "other");
        assert_eq!(parts[1].label(), "Plugin data");
        assert_eq!(status.limits[0].used(), Some(63.0));
        assert_eq!(status.limits[0].title(), t("agent_status.limit.five_hour"));
        assert_eq!(status.limits[0].resets_in_s(1_763_794_000_000), Some(1000));
        assert_eq!(status.limits[1].used(), Some(75.0));
        assert_eq!(status.limits[1].title(), "Gemini Pro");
        assert_eq!(
            status.account.as_ref().unwrap().kind_label(),
            Some(t("agent_status.account.subscription"))
        );
        assert_eq!(
            alert_label("rate_limit"),
            Some(t("agent_status.alert.rate_limit"))
        );
        assert_eq!(alert_label("x"), None);
        assert!(!status.is_stale(1_763_790_000_000 + 1000));
        assert!(status.is_stale(1_763_790_000_000 + STATUS_STALE_MS));
        // An empty status is all unknown: nothing becomes zero.
        let empty = snapshot.observations[1].status.as_ref().unwrap();
        assert_eq!(empty, &AgentStatus::default());
        assert_eq!(empty.context_percent(), None);
        assert_eq!(empty.cache_hit_ratio(), None);
        assert!(empty.is_stale(0));
        // Round trip keeps wire names; an observation without status omits the key.
        let wire = serde_json::to_value(&snapshot.observations[0]).unwrap();
        assert_eq!(wire["status"]["context"]["compact_percent"], 85.0);
        assert_eq!(wire["status"]["limits"][0]["resets_at"], 1_763_795_000u64);
        let mut bare = snapshot.observations[0].clone();
        bare.status = None;
        assert!(serde_json::to_value(&bare).unwrap().get("status").is_none());
    }
    #[test]
    fn invalid_status_is_dropped_without_rejecting_the_snapshot() {
        let long = "x".repeat(129);
        for bad in [
            serde_json::json!({"context": {"percent": 101.0}}),
            serde_json::json!({"context": {"percent": -1.0}}),
            serde_json::json!({"context": {"compact_percent": 200.0}}),
            serde_json::json!({"context": {"breakdown": vec![serde_json::json!({"category": "free"}); 25]}}),
            serde_json::json!({"context": {"breakdown": [{"category": "other", "name": "n".repeat(65)}]}}),
            serde_json::json!({"cache": {"hit_ratio": 1.5}}),
            serde_json::json!({"limits": vec![serde_json::json!({"id": "a"}); 17]}),
            serde_json::json!({"limits": [{"id": "a", "used_percent": 1001.0}]}),
            serde_json::json!({"limits": [{"id": "a", "remaining_fraction": 2.0}]}),
            serde_json::json!({"limits": [{"id": long}]}),
            serde_json::json!({"effort": "e".repeat(33)}),
            serde_json::json!({"model": {"id": "a\nb"}}),
            serde_json::json!({"sources": ["a", "b", "c", "d", "e", "f", "g", "h", "i"]}),
            serde_json::json!({"cost_usd": -1.0}),
            // Wrong types fail to parse and are dropped the same way.
            serde_json::json!({"context": {"used": "many"}}),
            serde_json::json!({"limits": {"id": "a"}}),
            serde_json::json!("status"),
        ] {
            let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
                "server": "s", "valid": true,
                "observations": [status_observation("%1", Agent::Claude, bad.clone())],
            }))
            .unwrap();
            snapshot.validate().unwrap();
            assert_eq!(snapshot.observations.len(), 1, "{bad}");
            assert!(snapshot.observations[0].status.is_none(), "{bad}");
        }
        // Exceeded spend limits may report more than 100 %.
        let ok: Snapshot = serde_json::from_value(serde_json::json!({
            "observations": [status_observation("%1", Agent::Claude,
                serde_json::json!({"limits": [{"id": "spend_limit", "used_percent": 140.0}]}))],
        }))
        .unwrap();
        assert!(ok.observations[0].status.is_some());
        // Absent and null status are both none.
        let none: Snapshot = serde_json::from_value(serde_json::json!({
            "observations": [status_observation("%1", Agent::Claude, serde_json::Value::Null),
                {"session": "$1", "window": "@1", "pane": "%2", "run": "r", "actor": "parent",
                 "agent": "Codex", "last": null, "supported": []}],
        }))
        .unwrap();
        assert!(none.observations.iter().all(|o| o.status.is_none()));
    }
    #[test]
    fn statuses_filter_by_target_and_limits_follow_the_newest_account_sample() {
        let mut first = status_observation(
            "%1",
            Agent::Claude,
            // A newer hook moves `at`, but its limits are older than the other pane's.
            serde_json::json!({"at": 50, "limits_at": 10, "account": {"key": "k"},
                "limits": [{"id": "five_hour", "used_percent": 10.0}],
                "context": {"used": 50, "size": 200}}),
        );
        first["window"] = "@1".into();
        let mut second = status_observation(
            "%2",
            Agent::Claude,
            serde_json::json!({"at": 20, "account": {"key": "k"},
                "limits": [{"id": "five_hour", "used_percent": 30.0}]}),
        );
        second["window"] = "@2".into();
        let other_account = status_observation(
            "%3",
            Agent::Claude,
            serde_json::json!({"at": 30, "account": {"key": "other"},
                "limits": [{"id": "five_hour", "used_percent": 90.0}]}),
        );
        let no_key = status_observation(
            "%4",
            Agent::Codex,
            serde_json::json!({"at": 40, "limits": [{"id": "x", "used_percent": 5.0}]}),
        );
        let mut without = status_observation("%5", Agent::Claude, serde_json::Value::Null);
        without["window"] = "@2".into();
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
            "observations": [first, second, other_account, no_key, without],
        }))
        .unwrap();
        let panes = |f: Option<&str>| {
            snapshot
                .statuses(f)
                .into_iter()
                .map(|o| o.pane.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(panes(None), ["%1", "%2", "%3", "%4"]);
        assert_eq!(panes(Some("@2")), ["%2"]);
        assert_eq!(panes(Some("%3")), ["%3"]);
        assert_eq!(panes(Some("$1")), ["%1", "%2", "%3", "%4"]);
        assert!(panes(Some("%5")).is_empty());
        assert_eq!(
            snapshot.freshest_limits(Agent::Claude, "k")[0].used_percent,
            Some(30.0)
        );
        assert!(snapshot.freshest_limits(Agent::Codex, "k").is_empty());
        let o = &snapshot.observations;
        assert_eq!(snapshot.limits_for(&o[0])[0].used_percent, Some(30.0));
        assert_eq!(snapshot.limits_for(&o[2])[0].used_percent, Some(90.0));
        assert_eq!(snapshot.limits_for(&o[3])[0].used_percent, Some(5.0));
        assert!(snapshot.limits_for(&o[4]).is_empty());
        assert_eq!(o[0].status.as_ref().unwrap().context_percent(), Some(25.0));
    }
    #[test]
    fn token_and_duration_formats_are_compact() {
        for (n, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1k"),
            (1_250, "1.3k"),
            (9_949, "9.9k"),
            (9_950, "10k"),
            (84_000, "84k"),
            (999_499, "999k"),
            (999_500, "1M"),
            (1_200_000, "1.2M"),
            (9_960_000, "10M"),
            (12_400_000, "12M"),
        ] {
            assert_eq!(format_tokens(n), text, "{n}");
        }
        for (s, text) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (180, "3m"),
            (3_600, "1h"),
            (7_500, "2h 5m"),
            (86_400, "1d"),
            (4 * 86_400, "4d"),
            (4 * 86_400 + 3 * 3_600 + 59, "4d 3h"),
        ] {
            assert_eq!(format_duration_s(s), text, "{s}");
        }
        let ttl = |v: &str| {
            CacheUsage {
                ttl: Some(v.into()),
                ..Default::default()
            }
            .ttl_ms()
        };
        assert_eq!(ttl("1h"), Some(3_600_000));
        assert_eq!(ttl("5분"), None);
        assert_eq!(ttl("m"), None);
    }
    #[test]
    fn setup_adds_status_collection_to_install_only() {
        assert_eq!(setup_args("inspect", None, true), ["inspect"]);
        assert_eq!(
            setup_args("install", Some("t"), true),
            ["install", "--token", "t", "--status"]
        );
        assert_eq!(
            setup_args("install", Some("t"), false),
            ["install", "--token", "t"]
        );
        assert_eq!(
            selected_setup_args("remove", Some("t"), false, &[], &[Agent::Grok]),
            ["remove", "--token", "t", "--change-agent", "Grok"]
        );
        assert_eq!(
            selected_setup_args(
                "install",
                Some("t"),
                false,
                &[Agent::Claude, Agent::Grok],
                &[Agent::Claude, Agent::Grok]
            ),
            [
                "install",
                "--token",
                "t",
                "--change-agent",
                "Claude",
                "--change-agent",
                "Grok",
                "--status-agent",
                "Claude",
                "--status-agent",
                "Grok"
            ]
        );
        use crate::connection::Action;
        let Action::AgentSetup { status, .. } = serde_json::from_value(
            serde_json::json!({"action": "agentSetup", "operation": "inspect"}),
        )
        .unwrap() else {
            panic!("agentSetup action");
        };
        assert!(!status);
        let Action::AgentSetup { status, .. } = serde_json::from_value(serde_json::json!(
            {"action": "agentSetup", "operation": "install", "token": "t", "status": true}
        ))
        .unwrap() else {
            panic!("agentSetup action");
        };
        assert!(status);
        let Action::AgentSetup {
            status,
            status_agents,
            ..
        } = serde_json::from_value(serde_json::json!(
            {"action": "agentSetup", "operation": "install", "token": "t", "statusAgents": ["Grok"]}
        ))
        .unwrap()
        else {
            panic!("agentSetup action")
        };
        assert!(!status);
        assert_eq!(status_agents, [Agent::Grok]);
    }
}
