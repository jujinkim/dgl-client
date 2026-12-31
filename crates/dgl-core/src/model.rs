use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    #[default]
    Password,
    PrivateKey,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostProfile {
    pub id: String,
    pub alias: String,
    pub hostname: String,
    #[serde(default = "port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth: AuthKind,
    #[serde(default)]
    pub credential_ref: String,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub last_connected: i64,
    #[serde(default)]
    pub last_session: Option<String>,
    #[serde(default)]
    pub last_pane: Option<String>,
}
fn port() -> u16 {
    22
}
pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
impl HostProfile {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id)
            || !valid_id(&self.credential_ref)
            || self.port == 0
            || self.alias.trim().is_empty()
            || self.alias.encode_utf16().count() > 128
            || self.hostname.trim().is_empty()
            || self.hostname.len() > 253
            || self.hostname.chars().any(|c| c.is_whitespace() || c < ' ')
            || self.username.trim().is_empty()
            || self.username.encode_utf16().count() > 128
            || self.username.chars().any(|c| c < ' ')
        {
            return Err(Error::InvalidArgument);
        }
        Ok(())
    }
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.hostname.to_lowercase(), self.port)
    }
}
#[derive(Clone, Default, Serialize, Deserialize, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub private_key: String,
    #[serde(default)]
    pub passphrase: String,
}
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([redacted])")
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProject {
    pub id: String,
    pub name: String,
}

/// Device-local preference for the frame drawn by the Linux desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinuxWindowDecorations {
    Always,
    Never,
    #[default]
    #[serde(other)]
    Auto,
}

pub const COMPOSER_HISTORY_RANGE: std::ops::RangeInclusive<i32> = 1..=50;

fn history_limit<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<i32, D::Error> {
    let value = i64::deserialize(de)?;
    Ok(value.clamp(
        *COMPOSER_HISTORY_RANGE.start() as i64,
        *COMPOSER_HISTORY_RANGE.end() as i64,
    ) as i32)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vibe_mode: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vibe_enter_sends: bool,
    /// Whether agents bypass permission checks for requests from this device.
    /// None until the first Vibe setup is answered. Not synced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vibe_yolo: Option<bool>,
    /// Providers whose Fast mode costs were accepted, by host, as each host can use
    /// another account. Stays on this device.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub vibe_fast_consent: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub vibe_recent: BTreeMap<String, Vec<RecentProject>>,
    /// Local project list exclusions. Keep them across sync without exporting them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub vibe_hidden_projects: BTreeMap<String, Vec<RecentProject>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vibe_auto: Vec<String>,
    /// Only for an explicitly selected Vibe host on this device. Never synced.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vibe_runner_auto_update: bool,
    pub language: String,
    pub theme: String,
    pub accent: crate::accent::AccentSettings,
    pub mobile_pane_toolbar_visible: bool,
    pub mobile_shortcut_bar_two_rows: bool,
    pub android_keyboard_mode: String,
    pub android_input_correction: String,
    pub android_keyboard_always_visible: bool,
    /// Android: a finished tap on the terminal opens the soft keyboard. Off leaves only the
    /// keyboard button. Stays on this device.
    pub android_keyboard_on_touch: bool,
    pub font_size: i32,
    /// Device-local capacity only. Drafts and saved text never enter LocalState.
    #[serde(deserialize_with = "history_limit")]
    pub composer_history_limit: i32,
    /// Installed monospace family for the terminal; empty uses the platform default.
    /// Stays on this device: another device may not have the same font installed.
    pub terminal_font_family: String,
    /// Desktop idle pacing: `system` follows the OS power saving mode, `always` or `off`
    /// override it. Unknown values are kept and behave as `system`. Stays on this device.
    pub desktop_power_saving: String,
    pub linux_window_decorations: LinuxWindowDecorations,
    /// Desktop opt-in: copy remote tmux paste buffers to the local clipboard when they
    /// change (tmux 3.4+). Off by default. Stays on this device.
    pub desktop_tmux_buffer_clipboard: bool,
    /// This desktop's SFTP double-click limit in MiB. Zero disables the prompt.
    pub desktop_sftp_open_limit_mb: u32,
    pub scrollback: i32,
    /// Wheel/drag over an alternate screen without mouse tracking: `auto` sends
    /// PageUp/PageDown in panes running a supported agent CLI, `on` in every pane,
    /// `off` keeps Up/Down. Unknown values behave as `auto`. Stays on this device.
    pub terminal_scroll_assist: String,
    pub terminal_shortcuts: Vec<crate::input::TerminalShortcut>,
    pub agent_launch: std::collections::HashMap<crate::agent::Agent, crate::launcher::AgentLaunch>,
    pub volume_keys_enabled: bool,
    pub agent_notifications: crate::agent::NotificationSettings,
    /// Where and which agent status parts are shown. Stays on this device.
    pub agent_status: crate::agent::AgentStatusSettings,
    pub volume_up: crate::input::VolumeBinding,
    pub volume_down: crate::input::VolumeBinding,
    pub smooth_terminal_transitions: bool,
    pub keep_connections_in_background: bool,
    pub show_all_hierarchy: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            vibe_mode: false,
            vibe_enter_sends: false,
            vibe_yolo: None,
            vibe_fast_consent: Default::default(),
            vibe_recent: Default::default(),
            vibe_hidden_projects: Default::default(),
            vibe_auto: vec![],
            vibe_runner_auto_update: false,
            language: "system".into(),
            theme: "system".into(),
            accent: Default::default(),
            mobile_pane_toolbar_visible: true,
            mobile_shortcut_bar_two_rows: true,
            android_keyboard_mode: "auto".into(),
            android_input_correction: "off".into(),
            android_keyboard_always_visible: false,
            android_keyboard_on_touch: true,
            font_size: 12,
            composer_history_limit: 10,
            terminal_font_family: String::new(),
            desktop_power_saving: "system".into(),
            linux_window_decorations: LinuxWindowDecorations::Auto,
            desktop_tmux_buffer_clipboard: false,
            desktop_sftp_open_limit_mb: 5,
            scrollback: 5000,
            terminal_scroll_assist: "auto".into(),
            terminal_shortcuts: crate::input::TerminalShortcut::defaults(),
            agent_launch: Default::default(),
            volume_keys_enabled: false,
            agent_notifications: Default::default(),
            agent_status: Default::default(),
            volume_up: Default::default(),
            volume_down: Default::default(),
            smooth_terminal_transitions: false,
            keep_connections_in_background: true,
            show_all_hierarchy: false,
        }
    }
}

#[cfg(test)]
mod preference_tests {
    use super::{LinuxWindowDecorations, LocalState};

    #[test]
    fn vibe_enter_sends_defaults_to_false_and_round_trips_only_when_enabled() {
        let mut local = LocalState::decode(br#"{"preferences":{}}"#).unwrap();
        assert!(!local.preferences.vibe_enter_sends);
        let encoded = serde_json::to_value(&local).unwrap();
        assert!(encoded["preferences"].get("vibeEnterSends").is_none());

        local.preferences.vibe_enter_sends = true;
        let encoded = serde_json::to_value(&local).unwrap();
        assert_eq!(encoded["preferences"]["vibeEnterSends"], true);
        assert_eq!(
            LocalState::decode(encoded.to_string().as_bytes()).unwrap(),
            local
        );
    }

    #[test]
    fn vibe_yolo_is_unanswered_until_set_and_keeps_both_answers() {
        let mut local = LocalState::decode(br#"{"preferences":{"vibeMode":true}}"#).unwrap();
        assert_eq!(local.preferences.vibe_yolo, None);
        let encoded = serde_json::to_value(&local).unwrap();
        assert!(encoded["preferences"].get("vibeYolo").is_none());
        for answer in [true, false] {
            local.preferences.vibe_yolo = Some(answer);
            let encoded = serde_json::to_value(&local).unwrap();
            assert_eq!(encoded["preferences"]["vibeYolo"], answer);
            assert_eq!(
                LocalState::decode(encoded.to_string().as_bytes()).unwrap(),
                local
            );
        }
    }

    #[test]
    fn composer_history_limit_defaults_clamps_and_round_trips() {
        assert_eq!(
            LocalState::decode(b"{}")
                .unwrap()
                .preferences
                .composer_history_limit,
            10
        );
        for (value, expected) in [(-20, 1), (0, 1), (15, 15), (1000, 50)] {
            let source = serde_json::json!({"preferences": {"composerHistoryLimit": value}});
            let local = LocalState::decode(source.to_string().as_bytes()).unwrap();
            assert_eq!(local.preferences.composer_history_limit, expected);
            let encoded = serde_json::to_value(&local).unwrap();
            assert_eq!(encoded["preferences"]["composerHistoryLimit"], expected);
            assert_eq!(
                LocalState::decode(encoded.to_string().as_bytes()).unwrap(),
                local
            );
        }
    }

    #[test]
    fn linux_window_decorations_round_trip_and_unknown_modes_use_auto() {
        use LinuxWindowDecorations::{Always, Auto, Never};
        for (value, mode, saved) in [
            ("auto", Auto, "auto"),
            ("always", Always, "always"),
            ("never", Never, "never"),
            ("future", Auto, "auto"),
        ] {
            let source = serde_json::json!({"preferences": {"linuxWindowDecorations": value, "fontSize": 19}});
            let local = LocalState::decode(source.to_string().as_bytes()).unwrap();
            assert_eq!(local.preferences.linux_window_decorations, mode);
            assert_eq!(local.preferences.font_size, 19);
            let encoded = serde_json::to_value(&local).unwrap();
            assert_eq!(encoded["preferences"]["linuxWindowDecorations"], saved);
            assert_eq!(
                LocalState::decode(encoded.to_string().as_bytes()).unwrap(),
                local
            );
        }
    }

    #[test]
    fn keyboard_modes_survive_the_always_visible_override() {
        let mut state = LocalState::default();
        for mode in ["auto", "pan", "resize", "future-mode"] {
            state.preferences.android_keyboard_mode = mode.into();
            for visible in [false, true] {
                state.preferences.android_keyboard_always_visible = visible;
                let encoded = serde_json::to_vec(&state).unwrap();
                assert_eq!(LocalState::decode(&encoded).unwrap(), state);
            }
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalState {
    pub hosts: Vec<HostProfile>,
    /// Host ID → exact tmux session name → start directory (empty uses the server default).
    #[serde(rename = "sessionPresets", skip_serializing_if = "BTreeMap::is_empty")]
    pub session_presets: BTreeMap<String, BTreeMap<String, String>>,
    pub trust: BTreeMap<String, String>,
    pub preferences: Preferences,
}
impl LocalState {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(Error::InvalidArgument);
        }
        // credentialRef defaults to the host ID only when absent, not when malformed.
        let mut value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| Error::InvalidArgument)?;
        if let Some(hosts) = value.get_mut("hosts").and_then(|x| x.as_array_mut()) {
            for h in hosts {
                if h.get("credentialRef").is_none() {
                    h["credentialRef"] = h["id"].clone();
                }
            }
        }
        let mut state: Self = serde_json::from_value(value).map_err(|_| Error::InvalidArgument)?;
        for (&agent, launch) in &mut state.preferences.agent_launch {
            launch.upgrade_defaults(agent);
        }
        state.validate()?;
        Ok(state)
    }
    pub fn validate(&self) -> Result<()> {
        let mut ids = std::collections::HashSet::new();
        for h in &self.hosts {
            h.validate()?;
            if !ids.insert(h.id.as_str()) {
                return Err(Error::InvalidArgument);
            }
        }
        // Per-device Vibe state contains display names and opaque IDs only.
        let preferences = &self.preferences;
        if preferences
            .vibe_auto
            .iter()
            .chain(preferences.vibe_recent.keys())
            .chain(preferences.vibe_hidden_projects.keys())
            .any(|id| id != ":local" && !valid_id(id))
            || preferences
                .vibe_recent
                .values()
                .any(|items| items.len() > 12)
            || preferences
                .vibe_recent
                .values()
                .chain(preferences.vibe_hidden_projects.values())
                .flatten()
                .any(|p| {
                    p.id.len() != 32
                        || !p.id.bytes().all(|b| b.is_ascii_hexdigit())
                        || p.name.trim().is_empty()
                        || p.name.chars().count() > 120
                        || p.name.contains('\0')
                })
        {
            return Err(Error::InvalidArgument);
        }
        for (host, entries) in &self.session_presets {
            if host != ":local" && !ids.contains(host.as_str()) {
                return Err(Error::InvalidArgument);
            }
            for (name, directory) in entries {
                crate::command::validate_preset(name, directory)?;
            }
        }
        Ok(())
    }
    pub fn read(path: &Path) -> Result<Self> {
        use std::io::Read;
        match std::fs::File::open(path) {
            Ok(f) => {
                let mut data = Vec::new();
                f.take(16 * 1024 * 1024 + 1)
                    .read_to_end(&mut data)
                    .map_err(|_| Error::Storage)?;
                Self::decode(&data)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(Error::Storage),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|_| Error::Storage)?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(Error::InvalidArgument);
        }
        let parent = path.parent().ok_or(Error::Storage)?;
        std::fs::create_dir_all(parent).map_err(|_| Error::Storage)?;
        let temp = path.with_extension("json.tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&temp).map_err(|_| Error::Storage)?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| Error::Storage)?;
        std::fs::rename(temp, path).map_err(|_| Error::Storage)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}
impl Default for Size {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
        }
    }
}
impl Size {
    pub fn new(columns: u16, rows: u16) -> Result<Self> {
        if !(2..=500).contains(&columns) || !(2..=250).contains(&rows) {
            Err(Error::InvalidArgument)
        } else {
            Ok(Self { columns, rows })
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteState {
    pub sessions: Vec<RemoteSession>,
    pub windows: Vec<RemoteWindow>,
    pub panes: Vec<RemotePane>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSession {
    pub id: String,
    pub name: String,
    pub attached: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWindow {
    pub id: String,
    pub session: String,
    pub name: String,
    pub active: bool,
    pub layout: String,
    pub index: u32,
    #[serde(default)]
    pub width: u16,
    #[serde(default)]
    pub height: u16,
    #[serde(default)]
    pub zoomed: bool,
    #[serde(default)]
    pub visible_layout: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePane {
    pub id: String,
    pub window: String,
    pub width: u16,
    pub height: u16,
    pub active: bool,
    pub mode: String,
    pub command: String,
    pub title: String,
    #[serde(default)]
    pub left: u16,
    #[serde(default)]
    pub top: u16,
}

pub fn split_record(row: &[u8], count: usize) -> Result<Vec<String>> {
    let text = std::str::from_utf8(row).map_err(|_| Error::Protocol)?;
    let mut fields = vec![];
    let mut part = String::new();
    let mut escaped = false;
    for c in text.chars() {
        if c == '|' && !escaped {
            fields.push(std::mem::take(&mut part));
        } else {
            part.push(c);
            escaped = c == '\\' && !escaped;
        }
    }
    fields.push(part);
    if fields.len() != count {
        return Err(Error::Protocol);
    }
    Ok(fields)
}
fn unquote(s: &str) -> String {
    let mut out = String::new();
    let mut escaped = false;
    for c in s.chars() {
        if escaped {
            out.push(c);
            escaped = false
        } else if c == '\\' {
            escaped = true
        } else {
            out.push(c)
        }
    }
    if escaped {
        out.push('\\')
    }
    out
}
fn target(s: &str, prefix: char) -> Result<String> {
    crate::command::target(s, prefix)
        .map(|_| s.to_string())
        .map_err(|_| Error::Protocol)
}
fn num<T: std::str::FromStr>(s: &str) -> Result<T> {
    s.parse().map_err(|_| Error::Protocol)
}
pub fn sessions(rows: &[Vec<u8>]) -> Result<Vec<RemoteSession>> {
    rows.iter()
        .map(|r| {
            let f = split_record(r, 3)?;
            Ok(RemoteSession {
                id: target(&f[0], '$')?,
                name: unquote(&f[1]),
                attached: num(&f[2])?,
            })
        })
        .collect()
}
pub fn windows(rows: &[Vec<u8>]) -> Result<Vec<RemoteWindow>> {
    rows.iter()
        .map(|r| {
            let f = split_record(r, 10)?;
            Ok(RemoteWindow {
                id: target(&f[1], '@')?,
                session: target(&f[0], '$')?,
                name: unquote(&f[2]),
                active: f[3] == "1",
                layout: f[4].clone(),
                index: num(&f[5])?,
                width: num(&f[6])?,
                height: num(&f[7])?,
                zoomed: f[8] == "1",
                visible_layout: f[9].clone(),
            })
        })
        .collect()
}
pub fn panes(rows: &[Vec<u8>]) -> Result<Vec<RemotePane>> {
    rows.iter()
        .map(|r| {
            let f = split_record(r, 10)?;
            Ok(RemotePane {
                id: target(&f[0], '%')?,
                window: target(&f[1], '@')?,
                width: num(&f[2])?,
                height: num(&f[3])?,
                active: f[4] == "1",
                mode: unquote(&f[5]),
                command: unquote(&f[6]),
                title: unquote(&f[7]),
                left: num(&f[8])?,
                top: num(&f[9])?,
            })
        })
        .collect()
}
/// tmux lists a pane once per session its window is linked into; keep the first.
pub fn remote(sessions: &[Vec<u8>], windows: &[Vec<u8>], panes: &[Vec<u8>]) -> Result<RemoteState> {
    let mut panes = self::panes(panes)?;
    let mut seen = std::collections::HashSet::new();
    panes.retain(|p| seen.insert(p.id.clone()));
    Ok(RemoteState {
        sessions: self::sessions(sessions)?,
        windows: self::windows(windows)?,
        panes,
    })
}
/// Rows of `Command::inventory`, sorted back into their listings by tag.
pub fn inventory(rows: &[Vec<u8>]) -> Result<RemoteState> {
    let mut lists: [Vec<Vec<u8>>; 3] = Default::default();
    for row in rows {
        let list = match row.get(..2) {
            Some(b"s|") => 0,
            Some(b"w|") => 1,
            Some(b"p|") => 2,
            _ => return Err(Error::Protocol),
        };
        lists[list].push(row[2..].to_vec());
    }
    remote(&lists[0], &lists[1], &lists[2])
}

/// Same quoting and control-character normalization as the full pane listing.
pub fn pane_title(rows: &[Vec<u8>]) -> Result<String> {
    let [row] = rows else {
        return Err(Error::Protocol);
    };
    Ok(unquote(
        std::str::from_utf8(row).map_err(|_| Error::Protocol)?,
    ))
}
