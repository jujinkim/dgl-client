//! Provider-independent file synchronization. The shared document is an allowlist,
//! never a serialized LocalState. An append-only causal journal survives delayed
//! cloud writes; concurrent values remain explicit until the user resolves them.
use crate::agent::Agent;
use crate::{
    Error, Result,
    launcher::{AgentLaunch, LAUNCH_AGENTS, LaunchOption, OptionKind},
    model::{AuthKind, HostProfile, LocalState},
};
use crate::{i18n::t, tr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHANGES: usize = 20_000;
pub const FILE_NAME: &str = "dgl-sync.json";
fn identity() -> String {
    format!("{:032x}", rand::random::<u128>())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharedHost {
    pub id: String,
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthKind,
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_presets: BTreeMap<String, String>,
}
impl SharedHost {
    fn from_local(h: &HostProfile) -> Self {
        Self {
            id: h.id.clone(),
            alias: h.alias.clone(),
            hostname: h.hostname.clone(),
            port: h.port,
            username: h.username.clone(),
            auth: h.auth.clone(),
            favorite: h.favorite,
            session_presets: Default::default(),
        }
    }
    fn local(&self, previous: Option<&HostProfile>) -> HostProfile {
        let compatible = previous.filter(|h| {
            h.hostname == self.hostname
                && h.port == self.port
                && h.username == self.username
                && h.auth == self.auth
        });
        HostProfile {
            id: self.id.clone(),
            alias: self.alias.clone(),
            hostname: self.hostname.clone(),
            port: self.port,
            username: self.username.clone(),
            auth: self.auth.clone(),
            favorite: self.favorite,
            credential_ref: compatible
                .map(|h| h.credential_ref.clone())
                .unwrap_or_else(|| format!("sync-{}", identity())),
            last_connected: compatible.map_or(0, |h| h.last_connected),
            last_session: compatible.and_then(|h| h.last_session.clone()),
            last_pane: compatible.and_then(|h| h.last_pane.clone()),
        }
    }
}

/// Launch option definitions shared per agent. Check states, including Bypass, stay on
/// each device: a shared file must never enable an argument on another device by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedOption {
    pub name: String,
    pub description: String,
    pub kind: OptionKind,
    pub value: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedLaunch {
    pub bypass: String,
    pub options: Vec<SharedOption>,
}
impl SharedLaunch {
    fn from_local(launch: &AgentLaunch) -> Self {
        // Hand-edited invalid entries are never launched; do not let them stop syncing.
        Self {
            bypass: if crate::launcher::single_line(&launch.bypass) {
                launch.bypass.clone()
            } else {
                String::new()
            },
            options: launch
                .options
                .iter()
                .filter(|o| o.valid())
                .map(|o| SharedOption {
                    name: o.name.clone(),
                    description: o.description.clone(),
                    kind: o.kind,
                    value: o.value.clone(),
                })
                .collect(),
        }
    }
    fn local(&self, previous: Option<&AgentLaunch>) -> AgentLaunch {
        let checked = |o: &SharedOption| {
            previous.is_some_and(|p| {
                p.options.iter().any(|l| {
                    l.checked && l.name == o.name && l.kind == o.kind && l.value == o.value
                })
            })
        };
        AgentLaunch {
            // A shared definition is the complete option list, including any deletions.
            defaults_version: AgentLaunch::DEFAULTS_VERSION,
            bypass: self.bypass.clone(),
            bypass_checked: previous.is_some_and(|p| p.bypass_checked),
            options: self
                .options
                .iter()
                .map(|o| LaunchOption {
                    name: o.name.clone(),
                    description: o.description.clone(),
                    kind: o.kind,
                    value: o.value.clone(),
                    checked: checked(o),
                })
                .collect(),
        }
    }
    fn valid(&self) -> bool {
        crate::launcher::single_line(&self.bypass)
            && self.options.iter().all(|o| {
                LaunchOption {
                    name: o.name.clone(),
                    description: o.description.clone(),
                    kind: o.kind,
                    value: o.value.clone(),
                    checked: false,
                }
                .valid()
            })
    }
}
fn launch_key(agent: Agent) -> String {
    format!("launch/{}", agent.executable())
}
fn launch_agent(key: &str) -> Option<Agent> {
    LAUNCH_AGENTS.into_iter().find(|a| launch_key(*a) == key)
}
fn default_launch(agent: Agent) -> Value {
    Value::Launch(SharedLaunch::from_local(&AgentLaunch::defaults(agent)))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", deny_unknown_fields)]
pub enum Value {
    Host(Option<SharedHost>),
    Theme(String),
    Accent(crate::accent::AccentSettings),
    FontSize(i32),
    Scrollback(i32),
    Questions(bool),
    Responses(bool),
    Errors(bool),
    /// Requires document version 3.
    Launch(SharedLaunch),
}
impl Value {
    /// Untouched launch options are not a local edit; publishing them would race
    /// another device's customization and old clients cannot read version 3.
    fn untouched_launch(&self, key: &str) -> bool {
        launch_agent(key).is_some_and(|a| *self == default_launch(a))
    }
    fn valid(&self, key: &str) -> bool {
        match self {
            Self::Host(host) => key.strip_prefix("host/").is_some_and(|id| {
                crate::model::valid_id(id)
                    && host.as_ref().is_none_or(|h| {
                        h.id == id
                            && h.local(None).validate().is_ok()
                            && h.session_presets
                                .iter()
                                .all(|(n, d)| crate::command::validate_preset(n, d).is_ok())
                    })
            }),
            Self::Theme(v) => key == "theme" && ["system", "dark", "light"].contains(&v.as_str()),
            Self::Accent(v) => key == "accent" && v.valid(),
            Self::FontSize(v) => key == "fontSize" && (10..=28).contains(v),
            Self::Scrollback(v) => key == "scrollback" && (0..=1_000_000).contains(v),
            Self::Questions(_) => key == "questions",
            Self::Responses(_) => key == "responses",
            Self::Errors(_) => key == "errors",
            Self::Launch(v) => launch_agent(key).is_some() && v.valid(),
        }
    }
    pub fn label(&self, key: &str) -> String {
        match self {
            Self::Host(Some(h)) => {
                let mut label = format!(
                    "{} · {}@{}:{} · {:?}{}",
                    h.alias,
                    h.username,
                    h.hostname,
                    h.port,
                    h.auth,
                    if h.favorite {
                        t("sync.field_favorite_suffix")
                    } else {
                        ""
                    }
                );
                for (name, directory) in &h.session_presets {
                    label.push_str(&format!("\n{name} · {directory}"));
                }
                label
            }
            Self::Host(None) => t("host.delete").into(),
            Self::Theme(v) => tr!("sync.field_theme", v),
            Self::Accent(v) => tr!(
                "sync.field_accent_color",
                v.mode,
                v.custom_color.as_deref().unwrap_or("")
            ),
            Self::FontSize(v) => tr!("sync.field_font_size", v),
            Self::Scrollback(v) => tr!("sync.field_scrollback", v),
            Self::Questions(v) => tr!("sync.field_question_notifications", v),
            Self::Responses(v) => tr!("sync.field_response_notifications", v),
            Self::Errors(v) => tr!("sync.field_error_notifications", v),
            Self::Launch(v) => {
                let mut parts: Vec<&str> = vec![&v.bypass];
                parts.extend(v.options.iter().map(|o| o.name.as_str()));
                tr!(
                    "sync.field_launch",
                    launch_agent(key).map_or("", |a| a.launch_label()),
                    parts.join(" · ")
                )
            }
        }
    }
}
type Snapshot = BTreeMap<String, Value>;
fn snapshot(local: &LocalState) -> Snapshot {
    let p = &local.preferences;
    let mut result = BTreeMap::from([
        ("theme".into(), Value::Theme(p.theme.clone())),
        ("accent".into(), Value::Accent(p.accent.clone())),
        ("fontSize".into(), Value::FontSize(p.font_size)),
        ("scrollback".into(), Value::Scrollback(p.scrollback)),
        (
            "questions".into(),
            Value::Questions(p.agent_notifications.questions),
        ),
        (
            "responses".into(),
            Value::Responses(p.agent_notifications.responses),
        ),
        ("errors".into(), Value::Errors(p.agent_notifications.errors)),
    ]);
    for agent in LAUNCH_AGENTS {
        let launch = p
            .agent_launch
            .get(&agent)
            .cloned()
            .unwrap_or_else(|| AgentLaunch::defaults(agent));
        result.insert(
            launch_key(agent),
            Value::Launch(SharedLaunch::from_local(&launch)),
        );
    }
    for h in &local.hosts {
        let mut host = SharedHost::from_local(h);
        host.session_presets = local
            .session_presets
            .get(&h.id)
            .cloned()
            .unwrap_or_default();
        result.insert(format!("host/{}", h.id), Value::Host(Some(host)));
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    clock: u64,
    key: String,
    value: Value,
    parents: BTreeSet<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    format: String,
    version: u32,
    dataset: String,
    changes: BTreeMap<String, Change>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            format: "dgl-sync".into(),
            version: 2,
            dataset: identity(),
            changes: BTreeMap::new(),
        }
    }
}
impl Document {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::InvalidArgument);
        }
        let mut doc: Self = serde_json::from_slice(bytes).map_err(|_| Error::InvalidArgument)?;
        doc.validate()?;
        doc.version = doc.version.max(2);
        Ok(doc)
    }
    fn validate(&self) -> Result<()> {
        if self.format != "dgl-sync"
            || ![1, 2, 3, 4].contains(&self.version)
            || !crate::model::valid_id(&self.dataset)
            || self.changes.len() > MAX_CHANGES
        {
            return Err(Error::InvalidArgument);
        }
        for (id, c) in &self.changes {
            if !crate::model::valid_id(id)
                || c.clock == 0
                || !c.value.valid(&c.key)
                || (self.version == 1 && matches!(c.value, Value::Accent(_)))
                || (self.version < 4
                    && matches!(&c.value, Value::Host(Some(h)) if !h.session_presets.is_empty()))
                || (self.version < 3 && matches!(c.value, Value::Launch(_)))
                || c.parents.len() > MAX_CHANGES
            {
                return Err(Error::InvalidArgument);
            }
            for parent in &c.parents {
                let p = self.changes.get(parent).ok_or(Error::InvalidArgument)?;
                if p.key != c.key || p.clock >= c.clock {
                    return Err(Error::InvalidArgument);
                }
            }
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<String> {
        self.validate()?;
        let json = serde_json::to_string(self).map_err(|_| Error::Storage)?;
        if json.len() > MAX_BYTES {
            return Err(Error::InvalidArgument);
        }
        Ok(json)
    }
    fn merge(&mut self, other: Self) -> Result<()> {
        if self.dataset != other.dataset {
            return Err(Error::InvalidArgument);
        }
        for (id, c) in other.changes {
            if self.changes.get(&id).is_some_and(|old| old != &c) {
                return Err(Error::InvalidArgument);
            }
            self.changes.insert(id, c);
        }
        self.version = self.version.max(other.version);
        self.validate()
    }
    fn heads(&self) -> BTreeMap<String, Vec<String>> {
        let superseded: BTreeSet<_> = self
            .changes
            .values()
            .flat_map(|c| c.parents.iter())
            .collect();
        let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, c) in &self.changes {
            if !superseded.contains(id) {
                result.entry(c.key.clone()).or_default().push(id.clone());
            }
        }
        result
    }
    fn add(
        &mut self,
        device: &str,
        key: String,
        value: Value,
        parents: Vec<String>,
    ) -> Result<String> {
        let clock = self
            .changes
            .values()
            .map(|c| c.clock)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::InvalidArgument)?;
        let id = format!("{device}-{}", identity());
        if matches!(value, Value::Launch(_)) {
            // Only a document that carries launch options locks out older clients.
            self.version = self.version.max(3);
        } else if matches!(&value, Value::Host(Some(host)) if !host.session_presets.is_empty()) {
            self.version = 4;
        }
        self.changes.insert(
            id.clone(),
            Change {
                clock,
                key,
                value,
                parents: parents.into_iter().collect(),
            },
        );
        Ok(id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    device: String,
    observed: Snapshot,
    document: Document,
    #[serde(default)]
    known: BTreeMap<String, Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    pub key: String,
    pub revision: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Choice {
    pub revision: String,
    pub label: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conflict {
    pub key: String,
    pub choices: Vec<Choice>,
}
pub struct Exchange {
    pub cache: Cache,
    pub local: LocalState,
    pub document: String,
    pub conflicts: Vec<Conflict>,
}
impl Cache {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES * 2 {
            return Err(Error::InvalidArgument);
        }
        let cache: Self = serde_json::from_slice(bytes).map_err(|_| Error::InvalidArgument)?;
        cache.upgrade()
    }
    fn upgrade(mut self) -> Result<Self> {
        self.document.validate()?;
        if !crate::model::valid_id(&self.device)
            || self.observed.iter().any(|(k, v)| !v.valid(k))
            || self.known.iter().any(|(key, ids)| {
                ids.iter()
                    .any(|id| self.document.changes.get(id).is_none_or(|c| &c.key != key))
            })
        {
            return Err(Error::InvalidArgument);
        }
        self.document.version = self.document.version.max(2);
        self.observed
            .entry("accent".into())
            .or_insert_with(|| Value::Accent(Default::default()));
        // Caches from before launch options were shared observed only the defaults.
        for agent in LAUNCH_AGENTS {
            self.observed
                .entry(launch_key(agent))
                .or_insert_with(|| default_launch(agent));
        }
        Ok(self)
    }
    pub fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|_| Error::Storage)
    }
    /// Advance causal knowledge only after the proposed local settings were saved.
    /// Learning a remote revision during I/O is not equivalent to displaying it.
    pub fn acknowledge(&mut self, local: &LocalState) {
        self.observed = snapshot(local);
        for (key, heads) in self.document.heads() {
            let value = self
                .observed
                .get(&key)
                .cloned()
                .unwrap_or(Value::Host(None));
            let matching: Vec<_> = heads
                .into_iter()
                .filter(|id| self.document.changes[id].value == value)
                .collect();
            if !matching.is_empty() {
                self.known.insert(key, matching);
            }
        }
    }
}

/// Export only current shared values, with a new dataset and no historical revisions.
pub fn export_settings(local: &LocalState) -> Result<String> {
    local.validate()?;
    let mut document = Document::default();
    let device = identity();
    for (key, value) in snapshot(local) {
        if !value.untouched_launch(&key) {
            document.add(&device, key, value, vec![])?;
        }
    }
    document.encode()
}

/// One-shot merge: incoming values win, absent hosts and local-only state survive.
/// Conflicted journals are rejected rather than choosing a revision implicitly.
pub fn import_settings(local: &LocalState, bytes: &[u8]) -> Result<LocalState> {
    local.validate()?;
    let document = Document::decode(bytes)?;
    let mut next = local.clone();
    for (key, heads) in document.heads() {
        let value = &document.changes[&heads[0]].value;
        if heads.iter().any(|id| &document.changes[id].value != value) {
            return Err(Error::InvalidArgument);
        }
        if !matches!(value, Value::Host(None)) {
            apply_value(&mut next, &key, value)?;
            if document.version < 4
                && let Value::Host(Some(h)) = value
                && let Some(presets) = local.session_presets.get(&h.id)
            {
                next.session_presets.insert(h.id.clone(), presets.clone());
            }
        }
    }
    next.validate()?;
    Ok(next)
}

fn apply_value(next: &mut LocalState, key: &str, value: &Value) -> Result<()> {
    match value {
        Value::Host(host) => {
            let id = key.strip_prefix("host/").ok_or(Error::InvalidArgument)?;
            let index = next.hosts.iter().position(|h| h.id == id);
            if let Some(h) = host {
                if h.session_presets.is_empty() {
                    next.session_presets.remove(id);
                } else {
                    next.session_presets
                        .insert(id.into(), h.session_presets.clone());
                }
                let value = h.local(index.map(|i| &next.hosts[i]));
                if let Some(i) = index {
                    next.hosts[i] = value;
                } else {
                    next.hosts.push(value);
                }
            } else if let Some(i) = index {
                next.hosts.remove(i);
                next.session_presets.remove(id);
            }
        }
        Value::Theme(v) => next.preferences.theme = v.clone(),
        Value::Accent(v) => next.preferences.accent = v.clone(),
        Value::FontSize(v) => next.preferences.font_size = *v,
        Value::Scrollback(v) => next.preferences.scrollback = *v,
        Value::Questions(v) => next.preferences.agent_notifications.questions = *v,
        Value::Responses(v) => next.preferences.agent_notifications.responses = *v,
        Value::Errors(v) => next.preferences.agent_notifications.errors = *v,
        Value::Launch(v) => {
            let agent = launch_agent(key).ok_or(Error::InvalidArgument)?;
            let launch = &mut next.preferences.agent_launch;
            let value = v.local(launch.get(&agent));
            launch.insert(agent, value);
        }
    }
    Ok(())
}

/// Capture local changes against the previously observed state before learning any
/// remote revisions. A device must durably retain the returned cache before writing
/// the shared file. Re-exchange against the latest local state before applying.
pub fn exchange(
    cache: Option<Cache>,
    local: &LocalState,
    remote: &[u8],
    resolutions: &[Resolution],
) -> Result<Exchange> {
    local.validate()?;
    let remote = Document::decode(remote)?;
    // Desktop checkpoints embed Cache directly via serde; UniFFI uses decode.
    // Both entry paths must validate and migrate before adding v2 revisions.
    let cache = cache.map(Cache::upgrade).transpose()?;
    let current = snapshot(local);
    let first = cache.is_none();
    let mut cache = cache.unwrap_or_else(|| Cache {
        device: identity(),
        observed: Snapshot::new(),
        document: remote.clone(),
        known: BTreeMap::new(),
    });
    let heads = cache.document.heads();
    let keys: BTreeSet<_> = current
        .keys()
        .chain(cache.observed.keys())
        .cloned()
        .collect();
    for key in keys {
        let value = current.get(&key).cloned().unwrap_or(Value::Host(None));
        if !value.valid(&key) {
            return Err(Error::InvalidArgument);
        }
        let parents = heads.get(&key).cloned().unwrap_or_default();
        // First attach adopts existing common preferences, merges local hosts.
        if first && !key.starts_with("host/") && !parents.is_empty() {
            continue;
        }
        let matching: Vec<_> = parents
            .iter()
            .filter(|id| cache.document.changes[*id].value == value)
            .cloned()
            .collect();
        if !matching.is_empty() {
            cache.known.insert(key, matching);
            continue;
        }
        // Missing in v1 means system/default, not a new local edit. Do not
        // manufacture an upgrade revision concurrent with a remote color choice.
        if key == "accent" && parents.is_empty() && value == Value::Accent(Default::default()) {
            continue;
        }
        if parents.is_empty() && value.untouched_launch(&key) {
            continue;
        }
        if !first && cache.observed.get(&key) == current.get(&key) {
            continue;
        }
        let parents = if first {
            vec![]
        } else {
            cache.known.get(&key).cloned().unwrap_or_default()
        };
        let id = cache
            .document
            .add(&cache.device, key.clone(), value, parents)?;
        cache.known.insert(key, vec![id]);
    }
    let resolution_heads = cache.document.heads();
    cache.document.merge(remote)?;
    for resolution in resolutions {
        let heads = cache.document.heads();
        let choices = heads.get(&resolution.key).ok_or(Error::InvalidArgument)?;
        if !choices.contains(&resolution.revision) {
            return Err(Error::StaleGeneration);
        }
        let seen = resolution_heads
            .get(&resolution.key)
            .ok_or(Error::StaleGeneration)?;
        if !seen.contains(&resolution.revision) {
            return Err(Error::StaleGeneration);
        }
        let value = cache.document.changes[&resolution.revision].value.clone();
        cache
            .document
            .add(&cache.device, resolution.key.clone(), value, seen.clone())?;
    }
    let mut next = local.clone();
    let mut conflicts = vec![];
    for (key, heads) in cache.document.heads() {
        let first = &cache.document.changes[&heads[0]].value;
        if heads
            .iter()
            .any(|id| &cache.document.changes[id].value != first)
        {
            let choices = heads
                .iter()
                .map(|id| Choice {
                    revision: id.clone(),
                    label: cache.document.changes[id].value.label(&key),
                })
                .collect();
            conflicts.push(Conflict { key, choices });
            continue;
        }
        apply_value(&mut next, &key, first)?;
    }
    // Track the input, not the proposal: a failed local save must not look like an
    // edit on retry. Successful applications matching a head need no new revision.
    cache.observed = current;
    next.validate()?;
    let document = cache.document.encode()?;
    Ok(Exchange {
        cache,
        local: next,
        document,
        conflicts,
    })
}

/// Atomic private checkpoint; never use this replacement operation for a selected
/// cloud document, whose provider identity/Android URI must remain stable.
pub fn save_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(Error::Storage)?;
    std::fs::create_dir_all(parent).map_err(|_| Error::Storage)?;
    let temporary = parent.join(format!(".sync-{}.tmp", identity()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|_| Error::Storage)?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| Error::Storage)?;
        std::fs::rename(&temporary, path).map_err(|_| Error::Storage)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LinuxWindowDecorations;
    fn exchange(
        cache: Option<Cache>,
        local: &LocalState,
        remote: &[u8],
        resolutions: &[Resolution],
    ) -> Result<Exchange> {
        let mut result = super::exchange(cache, local, remote, resolutions)?;
        result.cache.acknowledge(&result.local);
        Ok(result)
    }
    fn host(id: &str) -> HostProfile {
        SharedHost {
            session_presets: Default::default(),
            id: id.into(),
            alias: id.into(),
            hostname: "example.test".into(),
            port: 22,
            username: "user".into(),
            auth: AuthKind::Password,
            favorite: false,
        }
        .local(None)
    }
    fn initial() -> (Exchange, String) {
        let mut local = LocalState::default();
        local.hosts.push(host("one"));
        let empty = Document::default().encode().unwrap();
        let a = exchange(None, &local, empty.as_bytes(), &[]).unwrap();
        let doc = a.document.clone();
        (a, doc)
    }
    #[test]
    fn presets_roundtrip_with_their_host_and_only_upgrade_when_shared() {
        let (mut initial, legacy) = initial();
        initial.cache.acknowledge(&initial.local);
        let mut local = initial.local.clone();
        local.session_presets.insert(
            ":local".into(),
            BTreeMap::from([("work".into(), "/device-only".into())]),
        );
        assert_eq!(
            Document::decode(export_settings(&local).unwrap().as_bytes())
                .unwrap()
                .version,
            2
        );
        local.session_presets.insert(
            "one".into(),
            BTreeMap::from([("work".into(), "/srv/work".into())]),
        );
        assert_eq!(
            import_settings(&local, legacy.as_bytes())
                .unwrap()
                .session_presets,
            local.session_presets
        );
        let mut shared = exchange(Some(initial.cache), &local, legacy.as_bytes(), &[]).unwrap();
        assert_eq!(shared.cache.document.version, 4);
        assert!(!shared.document.contains("/device-only"));
        let exported = export_settings(&local).unwrap();
        let restored = import_settings(&LocalState::default(), exported.as_bytes()).unwrap();
        assert_eq!(restored.session_presets["one"]["work"], "/srv/work");
        assert_eq!(restored.session_presets.len(), 1);
        shared.cache.acknowledge(&shared.local);
        local.session_presets.remove("one");
        let cleared =
            exchange(Some(shared.cache), &local, shared.document.as_bytes(), &[]).unwrap();
        assert_eq!(cleared.cache.document.version, 4);
        assert!(
            import_settings(&restored, cleared.document.as_bytes())
                .unwrap()
                .session_presets
                .is_empty()
        );
        assert!(cleared.local.session_presets.contains_key(":local"));
        let mut downgraded: serde_json::Value = serde_json::from_str(&exported).unwrap();
        downgraded["version"] = 3.into();
        assert!(Document::decode(downgraded.to_string().as_bytes()).is_err());
    }
    #[test]
    fn portable_export_roundtrip_uses_current_allowlist_without_history() {
        let (a, _) = initial();
        let mut local = a.local.clone();
        local.hosts[0].credential_ref = "PRIVATE-CREDENTIAL".into();
        local.hosts[0].last_session = Some("PRIVATE-SESSION".into());
        local
            .trust
            .insert("PRIVATE-TRUST".into(), "PRIVATE-FINGERPRINT".into());
        local.preferences.language = "ko".into();
        local.preferences.agent_launch.insert(
            crate::agent::Agent::Claude,
            crate::launcher::AgentLaunch {
                defaults_version: AgentLaunch::DEFAULTS_VERSION,
                bypass: "PRIVATE-LAUNCH-ARG".into(),
                bypass_checked: true,
                options: vec![],
            },
        );
        local.preferences.terminal_font_family = "PRIVATE-FONT".into();
        local.preferences.theme = "dark".into();
        local.preferences.linux_window_decorations = LinuxWindowDecorations::Never;
        local.preferences.accent = Default::default();
        let encoded = export_settings(&local).unwrap();
        for secret in [
            "PRIVATE-CREDENTIAL",
            "PRIVATE-SESSION",
            "PRIVATE-TRUST",
            "PRIVATE-FINGERPRINT",
            "PRIVATE-FONT",
            "agentLaunch",
            "bypassChecked",
            "checked",
            "credentialRef",
            "lastSession",
            "language",
            "terminalFontFamily",
            "linuxWindowDecorations",
        ] {
            assert!(!encoded.contains(secret), "{secret}");
        }
        let doc = Document::decode(encoded.as_bytes()).unwrap();
        assert_ne!(doc.dataset, a.cache.document.dataset);
        assert!(encoded.contains("PRIVATE-LAUNCH-ARG"));
        assert_eq!(
            doc.changes.len(),
            snapshot(&local)
                .iter()
                .filter(|(k, v)| !v.untouched_launch(k))
                .count()
        );
        assert_eq!(doc.version, 3);
        assert!(doc.changes.values().all(|c| c.parents.is_empty()));
        let restored = import_settings(&LocalState::default(), encoded.as_bytes()).unwrap();
        assert_eq!(snapshot(&restored), snapshot(&local));
        assert_ne!(
            restored.hosts[0].credential_ref,
            local.hosts[0].credential_ref
        );
        assert_eq!(restored.preferences.language, "system");
        assert_eq!(
            restored.preferences.linux_window_decorations,
            LinuxWindowDecorations::Auto
        );
        assert!(restored.trust.is_empty());
        assert!(restored.preferences.terminal_font_family.is_empty());
    }

    #[test]
    fn portable_import_merges_by_id_preserves_local_fields_and_invalidates_changed_targets() {
        let mut local = LocalState::default();
        local.hosts = vec![host("one"), host("local-only")];
        local.hosts[0].credential_ref = "local-secret".into();
        local.hosts[0].last_session = Some("session".into());
        local
            .trust
            .insert("local-trust".into(), "fingerprint".into());
        local.preferences.language = "ko".into();
        let mut incoming = LocalState::default();
        incoming.hosts = vec![host("one"), host("new")];
        incoming.hosts[0].alias = "imported".into();
        incoming.preferences.theme = "light".into();
        let file = export_settings(&incoming).unwrap();
        let merged = import_settings(&local, file.as_bytes()).unwrap();
        assert_eq!(merged.hosts.len(), 3);
        assert_eq!(merged.hosts[0].alias, "imported");
        assert_eq!(merged.hosts[0].credential_ref, "local-secret");
        assert_eq!(merged.hosts[0].last_session.as_deref(), Some("session"));
        assert_eq!(merged.trust, local.trust);
        assert_eq!(merged.preferences.language, "ko");
        assert_eq!(merged.preferences.theme, "light");
        assert_eq!(import_settings(&merged, file.as_bytes()).unwrap(), merged);
        incoming.hosts[0].hostname = "different.test".into();
        let changed =
            import_settings(&merged, export_settings(&incoming).unwrap().as_bytes()).unwrap();
        assert_ne!(changed.hosts[0].credential_ref, "local-secret");
        assert!(changed.hosts[0].last_session.is_none());
    }

    #[test]
    fn portable_import_ignores_deletions_and_rejects_invalid_or_conflicted_documents() {
        let mut local = LocalState::default();
        local.hosts.push(host("one"));
        let mut document = Document::default();
        document
            .add("device", "host/one".into(), Value::Host(None), vec![])
            .unwrap();
        let file = document.encode().unwrap();
        assert_eq!(import_settings(&local, file.as_bytes()).unwrap(), local);
        document
            .add("a", "theme".into(), Value::Theme("dark".into()), vec![])
            .unwrap();
        document
            .add("b", "theme".into(), Value::Theme("light".into()), vec![])
            .unwrap();
        assert!(import_settings(&local, document.encode().unwrap().as_bytes()).is_err());
        assert!(import_settings(&local, b"invalid").is_err());
        assert!(import_settings(&local, &vec![b' '; MAX_BYTES + 1]).is_err());
        let mut unsupported: serde_json::Value = serde_json::from_str(&file).unwrap();
        unsupported["version"] = 99.into();
        assert!(import_settings(&local, unsupported.to_string().as_bytes()).is_err());
        let legacy = file.replace("\"version\":2", "\"version\":1");
        assert_eq!(import_settings(&local, legacy.as_bytes()).unwrap(), local);
    }

    #[test]
    fn portable_import_is_a_local_edit_for_an_existing_sync_connection() {
        let (a, doc) = initial();
        let mut incoming = a.local.clone();
        incoming.hosts[0].alias = "imported".into();
        let imported =
            import_settings(&a.local, export_settings(&incoming).unwrap().as_bytes()).unwrap();
        let updated = exchange(Some(a.cache), &imported, doc.as_bytes(), &[]).unwrap();
        assert!(updated.conflicts.is_empty());
        let other = exchange(
            None,
            &LocalState::default(),
            updated.document.as_bytes(),
            &[],
        )
        .unwrap();
        assert_eq!(other.local.hosts[0].alias, "imported");
    }

    #[test]
    fn allowlist_and_credentials_stay_local() {
        let (a, doc) = initial();
        let mut local = a.local.clone();
        local.hosts[0].credential_ref = "SECRET-REFERENCE".into();
        local.hosts[0].last_session = Some("PRIVATE-SESSION".into());
        local
            .trust
            .insert("PRIVATE-TRUST".into(), "fingerprint".into());
        local
            .preferences
            .volume_up
            .steps
            .push(crate::input::MacroStep::Text {
                text: "PRIVATE-MACRO-TOKEN".into(),
            });
        local.preferences.agent_notifications.os = true;
        local.preferences.show_all_hierarchy = true;
        local.preferences.language = "ko".into();
        local.preferences.keep_connections_in_background = false;
        local.preferences.mobile_shortcut_bar_two_rows = false;
        local.preferences.android_keyboard_mode = "resize".into();
        local.preferences.composer_history_limit = 33;
        local.preferences.android_keyboard_always_visible = true;
        local.preferences.android_keyboard_on_touch = false;
        local.preferences.android_input_correction = "boundary".into();
        local.preferences.agent_launch.insert(
            crate::agent::Agent::Claude,
            crate::launcher::AgentLaunch {
                defaults_version: AgentLaunch::DEFAULTS_VERSION,
                bypass: "PRIVATE-LAUNCH-ARG".into(),
                bypass_checked: true,
                options: vec![],
            },
        );
        local.preferences.terminal_font_family = "PRIVATE-FONT".into();
        local.preferences.desktop_power_saving = "always".into();
        local.preferences.linux_window_decorations = LinuxWindowDecorations::Always;
        local.preferences.desktop_tmux_buffer_clipboard = true;
        local.preferences.desktop_sftp_open_limit_mb = 20;
        local.preferences.terminal_scroll_assist = "off".into();
        let out = exchange(Some(a.cache), &local, doc.as_bytes(), &[]).unwrap();
        for value in [
            "SECRET-REFERENCE",
            "PRIVATE-SESSION",
            "PRIVATE-TRUST",
            "PRIVATE-MACRO-TOKEN",
            "credentialRef",
            "volumeUp",
            "showAllHierarchy",
            "language",
            "keepConnectionsInBackground",
            "mobileShortcutBarTwoRows",
            "androidKeyboardMode",
            "androidKeyboardAlwaysVisible",
            "composerHistoryLimit",
            "androidKeyboardOnTouch",
            "androidInputCorrection",
            "terminalFontFamily",
            "PRIVATE-FONT",
            "agentLaunch",
            "bypassChecked",
            "desktopPowerSaving",
            "linuxWindowDecorations",
            "desktopTmuxBufferClipboard",
            "desktopSftpOpenLimitMb",
            "terminalScrollAssist",
            "privateKey",
            "password",
        ] {
            assert!(!out.document.contains(value));
            assert!(!out.cache.encode().unwrap().contains(value));
        }
        assert_eq!(out.local, local);
        let other = exchange(None, &LocalState::default(), out.document.as_bytes(), &[]).unwrap();
        assert_ne!(
            other.local.hosts[0].credential_ref,
            local.hosts[0].credential_ref
        );
        assert!(other.local.trust.is_empty());
        assert!(other.local.preferences.volume_up.steps.is_empty());
        assert!(!other.local.preferences.agent_notifications.os);
        assert!(!other.local.preferences.show_all_hierarchy);
        assert_eq!(other.local.preferences.language, "system");
        assert!(other.local.preferences.keep_connections_in_background);
        assert!(other.local.preferences.mobile_shortcut_bar_two_rows);
        assert_eq!(other.local.preferences.android_keyboard_mode, "auto");
        assert!(!other.local.preferences.android_keyboard_always_visible);
        assert_eq!(other.local.preferences.composer_history_limit, 10);
        assert!(other.local.preferences.android_keyboard_on_touch);
        assert_eq!(other.local.preferences.android_input_correction, "off");
        assert_eq!(other.local.preferences.terminal_font_family, "");
        assert_eq!(other.local.preferences.desktop_power_saving, "system");
        assert!(!other.local.preferences.desktop_tmux_buffer_clipboard);
        assert_eq!(other.local.preferences.desktop_sftp_open_limit_mb, 5);
        assert_eq!(other.local.preferences.terminal_scroll_assist, "auto");
        let launch = &other.local.preferences.agent_launch[&crate::agent::Agent::Claude];
        assert_eq!(launch.bypass, "PRIVATE-LAUNCH-ARG");
        assert!(!launch.bypass_checked);
    }
    #[test]
    fn offline_disjoint_changes_and_late_cloud_overwrite_converge() {
        let (a, doc) = initial();
        let b = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let mut la = a.local.clone();
        la.hosts.push(host("two"));
        let mut lb = b.local.clone();
        lb.preferences.theme = "dark".into();
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &lb, doc.as_bytes(), &[]).unwrap();
        let a = exchange(Some(a.cache), &a.local, b.document.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &b.local, a.document.as_bytes(), &[]).unwrap();
        assert_eq!(a.document, b.document);
        assert_eq!(b.local.hosts.len(), 2);
        assert_eq!(b.local.preferences.theme, "dark");
        assert!(b.conflicts.is_empty());
    }
    #[test]
    fn edit_delete_conflict_is_preserved_and_resolved() {
        let (a, doc) = initial();
        let b = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let mut la = a.local.clone();
        la.hosts.clear();
        let mut lb = b.local.clone();
        lb.hosts[0].alias = "edited".into();
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &lb, doc.as_bytes(), &[]).unwrap();
        let a = exchange(Some(a.cache), &a.local, b.document.as_bytes(), &[]).unwrap();
        assert_eq!(a.conflicts.len(), 1);
        assert_eq!(a.conflicts[0].choices.len(), 2);
        let deletion = a.conflicts[0]
            .choices
            .iter()
            .find(|c| c.label == "호스트 삭제")
            .unwrap();
        let resolved = exchange(
            Some(a.cache),
            &a.local,
            a.document.as_bytes(),
            &[Resolution {
                key: "host/one".into(),
                revision: deletion.revision.clone(),
            }],
        )
        .unwrap();
        let b = exchange(Some(b.cache), &b.local, resolved.document.as_bytes(), &[]).unwrap();
        assert!(b.local.hosts.is_empty());
        assert!(b.conflicts.is_empty());
        let stale = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &b.local, stale.document.as_bytes(), &[]).unwrap();
        assert!(b.local.hosts.is_empty());
    }
    #[test]
    fn failed_apply_retry_and_changed_endpoint_do_not_reuse_credentials() {
        let (a, doc) = initial();
        let b = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let mut la = a.local.clone();
        la.hosts[0].hostname = "other.test".into();
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let merged = super::exchange(Some(b.cache), &b.local, a.document.as_bytes(), &[]).unwrap();
        assert_ne!(
            merged.local.hosts[0].credential_ref,
            b.local.hosts[0].credential_ref
        );
        let retry =
            super::exchange(Some(merged.cache), &b.local, a.document.as_bytes(), &[]).unwrap();
        assert_eq!(retry.local.hosts[0].hostname, "other.test");
        assert!(retry.conflicts.is_empty());
        let again = exchange(
            Some(retry.cache),
            &retry.local,
            retry.document.as_bytes(),
            &[],
        )
        .unwrap();
        assert_eq!(again.document, retry.document);
    }
    #[test]
    fn edits_during_io_or_failed_apply_remain_concurrent_until_acknowledged() {
        let (a, doc) = initial();
        let b = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let mut remote = b.local.clone();
        remote.hosts[0].alias = "remote edit".into();
        let b = exchange(Some(b.cache), &remote, doc.as_bytes(), &[]).unwrap();
        let pending = super::exchange(Some(a.cache), &a.local, b.document.as_bytes(), &[]).unwrap();
        let mut concurrent = a.local.clone();
        concurrent.hosts[0].alias = "edit while reading".into();
        let out = exchange(
            Some(pending.cache.clone()),
            &concurrent,
            pending.document.as_bytes(),
            &[],
        )
        .unwrap();
        assert_eq!(out.conflicts.len(), 1);
        assert_eq!(out.conflicts[0].choices.len(), 2);
        let mut applied = pending.cache;
        applied.acknowledge(&pending.local);
        let out = exchange(Some(applied), &concurrent, pending.document.as_bytes(), &[]).unwrap();
        assert!(out.conflicts.is_empty());
        assert_eq!(out.local.hosts[0].alias, "edit while reading");
    }
    #[test]
    fn reject_wrong_format_missing_parents_future_schema_and_cross_dataset() {
        let (a, doc) = initial();
        for source in ["{}", "", "{\"password\":\"x\"}"] {
            assert!(Document::decode(source.as_bytes()).is_err());
        }
        let mut value: serde_json::Value = serde_json::from_str(&doc).unwrap();
        value["version"] = 5.into();
        assert!(Document::decode(value.to_string().as_bytes()).is_err());
        let other = Document::default().encode().unwrap();
        assert!(exchange(Some(a.cache), &a.local, other.as_bytes(), &[]).is_err());
        let mut document = Document::decode(doc.as_bytes()).unwrap();
        document
            .changes
            .values_mut()
            .next()
            .unwrap()
            .parents
            .insert("missing".into());
        assert!(document.encode().is_err());
    }
    #[test]
    fn v1_cache_upgrades_without_conflict_and_delayed_v1_preserves_history() {
        let (a, doc) = initial();
        // A real v1 has neither an accent revision nor an observed accent value.
        let mut legacy: serde_json::Value = serde_json::from_str(&doc).unwrap();
        legacy["version"] = 1.into();
        let v1 = legacy.to_string();
        let mut cache: serde_json::Value =
            serde_json::from_str(&a.cache.encode().unwrap()).unwrap();
        cache["document"] = legacy.clone();
        cache["observed"].as_object_mut().unwrap().remove("accent");
        let migrated = Cache::decode(cache.to_string().as_bytes()).unwrap();
        let embedded: Cache = serde_json::from_value(cache).unwrap();
        assert_eq!(migrated.document.dataset, a.cache.document.dataset);
        assert_eq!(migrated.document.changes, a.cache.document.changes);
        let upgraded = exchange(Some(migrated.clone()), &a.local, v1.as_bytes(), &[]).unwrap();
        assert!(upgraded.conflicts.is_empty());
        assert_eq!(
            upgraded.cache.document.changes.len(),
            a.cache.document.changes.len()
        );
        assert_eq!(upgraded.cache.document.version, 2);

        let mut custom = a.local.clone();
        custom.preferences.accent = crate::accent::AccentSettings {
            mode: "custom".into(),
            custom_color: Some("#E6BB24".into()),
        };
        let edited = exchange(Some(embedded), &custom, v1.as_bytes(), &[]).unwrap();
        let applied = exchange(Some(migrated), &a.local, edited.document.as_bytes(), &[]).unwrap();
        assert!(applied.conflicts.is_empty());
        assert_eq!(applied.local.preferences.accent, custom.preferences.accent);
        let mut old_doc = Document::decode(v1.as_bytes()).unwrap();
        let parents = old_doc.heads()["fontSize"].clone();
        old_doc
            .add(
                "old-device",
                "fontSize".into(),
                Value::FontSize(22),
                parents,
            )
            .unwrap();
        let mut old_json = serde_json::to_value(old_doc).unwrap();
        old_json["version"] = 1.into();
        let merged = exchange(
            Some(applied.cache),
            &applied.local,
            old_json.to_string().as_bytes(),
            &[],
        )
        .unwrap();
        assert!(merged.conflicts.is_empty());
        assert_eq!(merged.local.preferences.font_size, 22);
        assert_eq!(merged.local.preferences.accent, custom.preferences.accent);
        assert_eq!(merged.cache.document.dataset, a.cache.document.dataset);
        assert!(
            a.cache.document.changes.keys().all(|id| merged
                .cache
                .document
                .changes
                .contains_key(id))
        );
    }
    #[test]
    fn accent_is_one_atomic_choice_with_explicit_concurrent_resolution() {
        let (a, doc) = initial();
        let b = exchange(None, &a.local, doc.as_bytes(), &[]).unwrap();
        let mut la = a.local.clone();
        la.preferences.accent = crate::accent::AccentSettings {
            mode: "custom".into(),
            custom_color: Some("#8056D9".into()),
        };
        let mut lb = b.local.clone();
        lb.preferences.accent = crate::accent::AccentSettings {
            mode: "default".into(),
            custom_color: Some("#21999D".into()),
        };
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &lb, doc.as_bytes(), &[]).unwrap();
        let conflict = exchange(Some(a.cache), &a.local, b.document.as_bytes(), &[]).unwrap();
        assert_eq!(conflict.conflicts.len(), 1);
        assert_eq!(conflict.conflicts[0].key, "accent");
        assert_eq!(conflict.local.preferences.accent, la.preferences.accent);
        let revision = conflict.conflicts[0]
            .choices
            .iter()
            .find(|c| c.label.contains("#21999D"))
            .unwrap()
            .revision
            .clone();
        let resolved = exchange(
            Some(conflict.cache),
            &conflict.local,
            conflict.document.as_bytes(),
            &[Resolution {
                key: "accent".into(),
                revision,
            }],
        )
        .unwrap();
        assert!(resolved.conflicts.is_empty());
        assert_eq!(resolved.local.preferences.accent, lb.preferences.accent);
        assert!(!resolved.document.contains("systemColor"));
        assert!(!resolved.document.contains("resolved"));
    }
    fn custom_launch() -> crate::launcher::AgentLaunch {
        let mut launch = crate::launcher::AgentLaunch::defaults(crate::agent::Agent::Claude);
        launch.bypass_checked = true;
        launch.options[0].checked = true;
        launch.options.push(LaunchOption {
            name: "Model".into(),
            description: String::new(),
            kind: OptionKind::Argument,
            value: "--model opus".into(),
            checked: true,
        });
        launch.options.push(LaunchOption {
            name: "Key".into(),
            description: "env".into(),
            kind: OptionKind::Environment,
            value: "FOO=bar baz".into(),
            checked: false,
        });
        launch
    }
    #[test]
    fn launch_option_definitions_sync_but_check_states_stay_on_each_device() {
        use crate::agent::Agent;
        let (a, doc) = initial();
        // Untouched defaults publish nothing and keep older clients compatible.
        assert_eq!(Document::decode(doc.as_bytes()).unwrap().version, 2);
        assert!(!doc.contains("launch/"));
        let b = exchange(None, &LocalState::default(), doc.as_bytes(), &[]).unwrap();
        let mut b_local = b.local.clone();
        let mut previous = crate::launcher::AgentLaunch::defaults(Agent::Claude);
        previous.options[0].checked = true;
        b_local
            .preferences
            .agent_launch
            .insert(Agent::Claude, previous);

        let mut la = a.local.clone();
        la.preferences
            .agent_launch
            .insert(Agent::Claude, custom_launch());
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        assert_eq!(Document::decode(a.document.as_bytes()).unwrap().version, 3);
        assert!(a.document.contains("--model opus"));
        assert!(a.document.contains("FOO=bar baz"));
        assert!(!a.document.contains("checked"));
        assert_eq!(a.local, la);

        let b = exchange(Some(b.cache), &b_local, a.document.as_bytes(), &[]).unwrap();
        assert!(b.conflicts.is_empty());
        let got = &b.local.preferences.agent_launch[&Agent::Claude];
        assert_eq!(
            SharedLaunch::from_local(got),
            SharedLaunch::from_local(&custom_launch())
        );
        assert!(!got.bypass_checked);
        // Code Mode keeps this device's check; arriving options arrive unchecked.
        assert_eq!(
            got.options.iter().map(|o| o.checked).collect::<Vec<_>>(),
            [true, false, false, false]
        );
        assert!(!b.local.preferences.agent_launch.contains_key(&Agent::Codex));
        // Toggling a check is not a shared edit.
        let mut toggled = b.local.clone();
        toggled
            .preferences
            .agent_launch
            .get_mut(&Agent::Claude)
            .unwrap()
            .options[1]
            .checked = true;
        let c = exchange(Some(b.cache), &toggled, b.document.as_bytes(), &[]).unwrap();
        assert_eq!(c.document, b.document);
        assert_eq!(c.local, toggled);
    }
    #[test]
    fn upgraded_cache_adopts_remote_launch_options_without_conflict() {
        use crate::agent::Agent;
        let (a, doc) = initial();
        let b = exchange(None, &a.local, doc.as_bytes(), &[]).unwrap();
        let mut legacy: serde_json::Value =
            serde_json::from_str(&b.cache.encode().unwrap()).unwrap();
        let observed = legacy["observed"].as_object_mut().unwrap();
        observed.retain(|k, _| !k.starts_with("launch/"));
        let legacy = Cache::decode(legacy.to_string().as_bytes()).unwrap();
        let mut la = a.local.clone();
        la.preferences
            .agent_launch
            .insert(Agent::Claude, custom_launch());
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(legacy), &b.local, a.document.as_bytes(), &[]).unwrap();
        assert!(b.conflicts.is_empty());
        assert_eq!(
            SharedLaunch::from_local(&b.local.preferences.agent_launch[&Agent::Claude]),
            SharedLaunch::from_local(&custom_launch())
        );
        // A version 2 reader rejects launch values instead of silently dropping them.
        let mut old: serde_json::Value = serde_json::from_str(&a.document).unwrap();
        old["version"] = 2.into();
        assert!(Document::decode(old.to_string().as_bytes()).is_err());
        let mut bad: serde_json::Value = serde_json::from_str(&a.document).unwrap();
        for c in bad["changes"].as_object_mut().unwrap().values_mut() {
            if c["key"] == "launch/claude" {
                c["value"]["value"]["options"][0]["value"] = "1BAD=x".into();
            }
        }
        assert!(Document::decode(bad.to_string().as_bytes()).is_err());
    }
    #[test]
    fn concurrent_launch_edits_conflict_with_agent_labels() {
        use crate::agent::Agent;
        let (a, doc) = initial();
        let b = exchange(None, &a.local, doc.as_bytes(), &[]).unwrap();
        let mut la = a.local.clone();
        la.preferences
            .agent_launch
            .insert(Agent::Claude, custom_launch());
        let mut lb = b.local.clone();
        let mut other = crate::launcher::AgentLaunch::defaults(Agent::Claude);
        other.bypass = "--other".into();
        lb.preferences.agent_launch.insert(Agent::Claude, other);
        let a = exchange(Some(a.cache), &la, doc.as_bytes(), &[]).unwrap();
        let b = exchange(Some(b.cache), &lb, doc.as_bytes(), &[]).unwrap();
        let conflict = exchange(Some(a.cache), &a.local, b.document.as_bytes(), &[]).unwrap();
        assert_eq!(conflict.conflicts.len(), 1);
        assert_eq!(conflict.conflicts[0].key, "launch/claude");
        assert!(
            conflict.conflicts[0]
                .choices
                .iter()
                .all(|c| c.label.contains("Claude Code"))
        );
        assert!(
            conflict.conflicts[0]
                .choices
                .iter()
                .any(|c| c.label.contains("--other"))
        );
    }
}
