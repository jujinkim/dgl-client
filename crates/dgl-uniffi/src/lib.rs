//! Kotlin owns this object explicitly; shutdown joins the actor before wrapper close().
mod sftp;
use dgl_core::{
    connection::{Action, Connection},
    flow::{OutputEvent, OutputKind},
    model::{Credential, HostProfile},
};
use std::sync::{Arc, OnceLock};
uniffi::setup_scaffolding!();
/// Configure UI copy only; action names, error codes and terminal bytes stay stable.
#[uniffi::export]
pub fn configure_language(preference: String, system_locale: String) {
    dgl_core::i18n::configure(&preference, &system_locale);
}
#[uniffi::export]
pub fn session_list_revision() -> u64 {
    dgl_core::connection::session_list_revision()
}
fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("native runtime")
    })
}
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("{code}")]
    Failure { code: String },
}
impl From<dgl_core::Error> for CoreError {
    fn from(e: dgl_core::Error) -> Self {
        Self::Failure {
            code: e.to_string(),
        }
    }
}
fn invalid() -> CoreError {
    dgl_core::Error::InvalidArgument.into()
}
#[derive(uniffi::Record)]
pub struct NativeKeyPair {
    pub private_key: String,
    pub public_key: String,
}
#[uniffi::export]
pub fn generate_key() -> Result<NativeKeyPair, CoreError> {
    let credential = dgl_core::ssh::generate_key()?;
    Ok(NativeKeyPair {
        public_key: dgl_core::ssh::public_key(&credential)?,
        private_key: credential.private_key.clone(),
    })
}
#[uniffi::export]
pub fn public_key(private_key: String, passphrase: String) -> Result<String, CoreError> {
    Ok(dgl_core::ssh::public_key(&Credential {
        password: String::new(),
        private_key,
        passphrase,
    })?)
}
/// Typed so a new core output kind fails Kotlin's exhaustive `when` instead of being acked unseen.
#[derive(uniffi::Enum)]
pub enum NativeOutputKind {
    Resize,
    ResetBegin,
    ResetChunk,
    ResetEnd,
    Live,
}
impl From<OutputKind> for NativeOutputKind {
    fn from(kind: OutputKind) -> Self {
        match kind {
            OutputKind::Resize => Self::Resize,
            OutputKind::ResetBegin => Self::ResetBegin,
            OutputKind::ResetChunk => Self::ResetChunk,
            OutputKind::ResetEnd => Self::ResetEnd,
            OutputKind::Live => Self::Live,
        }
    }
}
#[derive(uniffi::Record)]
pub struct NativeOutput {
    pub subscription: u64,
    pub sequence: u64,
    pub target_json: String,
    pub kind: NativeOutputKind,
    pub columns: u16,
    pub rows: u16,
    pub bytes: Vec<u8>,
}
impl From<OutputEvent> for NativeOutput {
    fn from(e: OutputEvent) -> Self {
        Self {
            subscription: e.subscription,
            sequence: e.sequence,
            target_json: serde_json::to_string(&e.target).unwrap(),
            kind: e.kind.into(),
            columns: e.size.columns,
            rows: e.size.rows,
            bytes: e.bytes,
        }
    }
}
#[derive(uniffi::Object)]
pub struct NativeConnection {
    inner: Arc<Connection>,
}
#[uniffi::export]
impl NativeConnection {
    #[uniffi::constructor]
    pub fn new(
        host_json: String,
        credential_json: String,
        trusted_fingerprint: Option<String>,
    ) -> Result<Arc<Self>, CoreError> {
        let host: HostProfile = serde_json::from_str(&host_json).map_err(|_| invalid())?;
        host.validate()?;
        let credential: Credential =
            serde_json::from_str(&credential_json).map_err(|_| invalid())?;
        let _guard = runtime().enter();
        Ok(Arc::new(Self {
            inner: Connection::start(host, credential, trusted_fingerprint),
        }))
    }
    /// State fields plus `derived`, the core's own predicates for input and retry controls.
    pub fn state_json(&self) -> String {
        serde_json::to_string(&self.inner.state().view()).unwrap()
    }
    /// Cheap change check: poll this and fetch `state_json` only when it differs.
    pub fn state_sequence(&self) -> u64 {
        self.inner.sequence()
    }
    pub fn vibe_overview(&self, after: u64, summary: bool) -> Option<String> {
        self.inner
            .vibe()
            .overview(after, summary)
            .map(|v| serde_json::to_string(&v).unwrap())
    }
    pub fn vibe_preview(
        &self,
        project: String,
        conversation: String,
        after: u64,
    ) -> Option<String> {
        self.inner
            .vibe()
            .preview(&project, &conversation, after)
            .map(|v| serde_json::to_string(&v).unwrap())
    }
    pub fn vibe_request(&self, version: u64, command: String) -> Result<String, CoreError> {
        let q = serde_json::from_str(&command).map_err(|_| dgl_core::Error::InvalidArgument)?;
        Ok(self.inner.vibe_request(version, q)?)
    }
    pub fn target_json(&self) -> Option<String> {
        self.inner
            .target()
            .map(|t| serde_json::to_string(&t).unwrap())
    }
    /// Output identity belongs to a pane renderer, independently of input focus.
    pub fn accepts_output(&self, target_json: String) -> bool {
        let Ok(target) = serde_json::from_str::<dgl_core::flow::PaneTarget>(&target_json) else {
            return false;
        };
        self.inner.state().accepts_output(&target)
    }
    pub fn submit_input(&self, target_json: String, bytes: Vec<u8>) -> Result<u64, CoreError> {
        Ok(self.inner.input(
            serde_json::from_str(&target_json).map_err(|_| invalid())?,
            bytes,
        )?)
    }
    pub fn submit_action(&self, action_json: String) -> Result<u64, CoreError> {
        let action: Action = serde_json::from_str(&action_json).map_err(|_| invalid())?;
        Ok(self.inner.action(action)?)
    }
    pub fn set_title_updates_enabled(&self, enabled: bool) {
        self.inner.set_title_updates_enabled(enabled)
    }
    pub fn subscribe(&self) -> Result<u64, CoreError> {
        Ok(self.inner.output().subscribe()?)
    }
    pub fn unsubscribe(&self, subscription: u64) {
        self.inner.output().unsubscribe(subscription)
    }
    pub fn poll_output(&self, subscription: u64) -> Result<Option<NativeOutput>, CoreError> {
        Ok(self.inner.output().poll(subscription)?.map(Into::into))
    }
    pub fn acknowledge(&self, subscription: u64, sequence: u64) -> Result<(), CoreError> {
        Ok(self.inner.output().ack(subscription, sequence)?)
    }
    pub fn completions_json(&self) -> String {
        serde_json::to_string(&self.inner.completions()).unwrap()
    }
    pub fn stop(&self) {
        self.inner.close()
    }
    #[uniffi::method(async_runtime = "tokio")]
    pub async fn shutdown(&self) {
        self.inner.close();
        self.inner.join().await;
    }
}
#[uniffi::export]
pub fn new_sync_document() -> Result<String, CoreError> {
    Ok(dgl_core::sync::Document::default().encode()?)
}

/// Shared with the desktop. JSON keeps the provider adapter independent of the
/// versioned journal schema; only the Rust allowlist can produce cloud content.
#[uniffi::export]
pub fn exchange_sync(
    cache: Option<String>,
    local: String,
    remote: String,
    resolutions: String,
) -> Result<String, CoreError> {
    let cache = cache
        .map(|v| dgl_core::sync::Cache::decode(v.as_bytes()))
        .transpose()?;
    let local = dgl_core::model::LocalState::decode(local.as_bytes())?;
    let resolutions: Vec<dgl_core::sync::Resolution> =
        serde_json::from_str(&resolutions).map_err(|_| invalid())?;
    let out = dgl_core::sync::exchange(cache, &local, remote.as_bytes(), &resolutions)?;
    Ok(
        serde_json::json!({"cache":out.cache.encode()?, "local":out.local,
        "document":out.document, "conflicts":out.conflicts})
        .to_string(),
    )
}

/// One-shot portable settings, using the same Rust allowlist as synchronization.
#[uniffi::export]
pub fn export_settings(local: String) -> Result<String, CoreError> {
    let local = dgl_core::model::LocalState::decode(local.as_bytes())?;
    Ok(dgl_core::sync::export_settings(&local)?)
}

#[uniffi::export]
pub fn import_settings(local: String, document: String) -> Result<String, CoreError> {
    let local = dgl_core::model::LocalState::decode(local.as_bytes())?;
    let next = dgl_core::sync::import_settings(&local, document.as_bytes())?;
    Ok(serde_json::to_string(&next).map_err(|_| invalid())?)
}

/// Mark only the settings successfully saved on this device as observed.
#[uniffi::export]
pub fn acknowledge_sync(cache: String, local: String) -> Result<String, CoreError> {
    let mut cache = dgl_core::sync::Cache::decode(cache.as_bytes())?;
    let local = dgl_core::model::LocalState::decode(local.as_bytes())?;
    cache.acknowledge(&local);
    Ok(cache.encode()?)
}

/// One per application, shared by all connection adapters (including hidden tabs).
#[derive(uniffi::Object, Default)]
pub struct NativeAgentInbox {
    inner: std::sync::Mutex<dgl_core::agent::Inbox>,
}
#[uniffi::export]
impl NativeAgentInbox {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn tick(
        &self,
        sources_json: String,
        visible_json: String,
        settings_json: String,
    ) -> Result<String, CoreError> {
        let sources: Vec<(String, dgl_core::agent::Snapshot)> =
            serde_json::from_str(&sources_json).map_err(|_| invalid())?;
        let visible: std::collections::HashSet<String> =
            serde_json::from_str(&visible_json).map_err(|_| invalid())?;
        let settings = serde_json::from_str(&settings_json).map_err(|_| invalid())?;
        let mut inbox = self.inner.lock().unwrap();
        let deliver = inbox.tick(
            sources
                .iter()
                .map(|(endpoint, snapshot)| (endpoint.as_str(), snapshot)),
            &visible,
            &settings,
            dgl_core::agent::now_ms(),
        );
        Ok(serde_json::json!({"recent": inbox.recent, "deliver": deliver}).to_string())
    }
    /// Reads the open Vibe questions of one host before `tick`. True while its running
    /// request keeps them coming, so the connection is still needed.
    pub fn follow_vibe(
        &self,
        host: String,
        connection: Arc<NativeConnection>,
        settings_json: String,
    ) -> Result<bool, CoreError> {
        let settings = serde_json::from_str(&settings_json).map_err(|_| invalid())?;
        Ok(self.inner.lock().unwrap().follow_vibe(
            &host,
            connection.inner.vibe(),
            &settings,
            dgl_core::agent::now_ms(),
        ))
    }
    pub fn mark_read(&self, id: String) {
        self.inner.lock().unwrap().mark_read(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibe_fast_changes_round_trip_through_the_kotlin_json_api() {
        use serde_json::{Value, json};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let host = serde_json::from_value(
            json!({"id":"vibe-fast","alias":"test","hostname":"127.0.0.1",
            "port":1,"username":"test","credentialRef":"test"}),
        )
        .unwrap();
        let (inner, runner) = Connection::vibe_fixture(host, &rt);
        let c = NativeConnection { inner };
        let mut reply = json!({"installed":true,"project":"p","conversation":"c","projects":[{"id":"p","revision":5}],
            "conversations":[{"id":"c","revision":2}],"run":"r","status":"running",
            "fast":{"Codex":{"models":["fixture"],"model":"fixture","session":"scope","applied":false}}});
        runner.reply(reply.clone());
        let read = || serde_json::from_str::<Value>(&c.vibe_overview(0, false).unwrap()).unwrap();
        let page = read();
        assert_eq!(page["fast"]["Codex"]["cooldown"], false);
        let version = page["version"].as_u64().unwrap();
        let cmd = json!({"op":"fast","agent":"Codex","project":"p","conversation":"c","enabled":true,
            "run":page["run"],"session":page["fast"]["Codex"]["session"]});
        let id = c.vibe_request(version, cmd.to_string()).unwrap();
        assert!(c.vibe_request(version, cmd.to_string()).is_err());
        reply["fast"]["Codex"]["enabled"] = json!(true);
        reply["fast"]["Codex"]["pending"] = json!(true);
        reply["fast"]["Codex"]["cooldown"] = json!(true);
        reply["conversations"][0]["revision"] = json!(3);
        let request = runner.reply(reply);
        assert_eq!(request["op"], "fast");
        assert_eq!(request["conversationRevision"], 2);
        assert_eq!(request["projectRevision"], 5);
        assert!(request.get("text").is_none());
        let state = read();
        assert_eq!(state["ack"], id);
        let fast = &state["fast"]["Codex"];
        assert_eq!(fast["enabled"], true);
        assert_eq!(fast["pending"], true);
        assert_eq!(fast["cooldown"], true);
        assert_eq!(fast["applied"], false);
        assert!(!c.state_json().contains("fixture"));
        c.stop();
        rt.block_on(c.shutdown());
    }

    #[test]
    fn portable_settings_bindings_roundtrip_and_reject_invalid_files() {
        let local = serde_json::to_string(&dgl_core::model::LocalState::default()).unwrap();
        let file = export_settings(local.clone()).unwrap();
        assert!(!file.contains("credentialRef"));
        let restored = import_settings(local.clone(), file).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&restored).unwrap(),
            serde_json::from_str::<serde_json::Value>(&local).unwrap()
        );
        assert!(import_settings(local, "invalid".into()).is_err());
    }
    #[test]
    fn vibe_disconnect_and_device_mode_do_not_export_or_replay() {
        let mut local = dgl_core::model::LocalState::default();
        local.preferences.vibe_mode = true;
        local.preferences.vibe_enter_sends = true;
        local.preferences.vibe_yolo = Some(true);
        local
            .preferences
            .vibe_fast_consent
            .insert("demo".into(), vec!["Claude".into()]);
        local.preferences.vibe_recent.insert(
            "demo".into(),
            vec![dgl_core::model::RecentProject {
                id: "a".repeat(32),
                name: "Private project".into(),
            }],
        );
        local.preferences.vibe_hidden_projects.insert(
            "demo".into(),
            vec![dgl_core::model::RecentProject {
                id: "b".repeat(32),
                name: "Hidden project".into(),
            }],
        );
        local.preferences.vibe_auto.push("demo".into());
        let saved = serde_json::to_string(&local).unwrap();
        let shared = export_settings(saved.clone()).unwrap();
        let remote = new_sync_document().unwrap();
        let result = exchange_sync(None, saved.clone(), remote, "[]".into()).unwrap();
        let sync: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(sync["local"]["preferences"]["vibeEnterSends"], true);
        assert_eq!(sync["local"]["preferences"]["vibeYolo"], true);
        assert_eq!(
            sync["local"]["preferences"]["vibeHiddenProjects"]["demo"][0]["name"],
            "Hidden project"
        );
        assert_eq!(
            sync["local"]["preferences"]["vibeFastConsent"]["demo"][0],
            "Claude"
        );
        let document = sync["document"].as_str().unwrap();
        for token in [
            "vibeMode",
            "vibeEnterSends",
            "vibeYolo",
            "vibeFastConsent",
            "Private project",
            "vibeAuto",
            "vibeRecent",
            "vibeHiddenProjects",
            "Hidden project",
        ] {
            assert!(saved.contains(token), "{token}");
            assert!(!shared.contains(token), "{token}");
            assert!(!document.contains(token), "{token}");
        }
        let c = NativeConnection::new(
            r#"{"id":"vibe-test","alias":"test","hostname":"127.0.0.1","port":1,"username":"test","credentialRef":"test"}"#.into(),
            r#"{"password":"","privateKey":"","passphrase":""}"#.into(), None).unwrap();
        let page: serde_json::Value =
            serde_json::from_str(&c.vibe_overview(0, true).unwrap()).unwrap();
        assert_eq!(page["connected"], false);
        assert!(page["projects"].as_array().unwrap().is_empty());
        assert!(
            c.vibe_request(0, r#"{"op":"send","text":"private goal"}"#.into())
                .is_err()
        );
        assert!(!c.state_json().contains("private goal"));
        assert_eq!(c.completions_json(), "[]");
        c.stop();
    }
    #[test]
    fn keyboard_encoder_matches_core_and_rejects_unsupported_compositions() {
        assert_eq!(
            encode_terminal_input("left".into(), None, true, true, true, true).unwrap(),
            b"\x1b[1;8D"
        );
        assert_eq!(
            encode_terminal_input("c".into(), Some("c".into()), true, false, false, false).unwrap(),
            b"\x03"
        );
        assert!(
            encode_terminal_input("text".into(), Some("한".into()), true, false, false, false)
                .is_err()
        );
    }
    #[test]
    fn title_visibility_is_transient_and_independent_of_subscriptions() {
        let c = NativeConnection::new(
            r#"{"id":"title-test","alias":"test","hostname":"127.0.0.1","port":1,"username":"test","credentialRef":"test"}"#.into(),
            r#"{"password":"","privateKey":"","passphrase":""}"#.into(), None).unwrap();
        let before: serde_json::Value = serde_json::from_str(&c.state_json()).unwrap();
        for enabled in [true, true, false, true, false] {
            c.set_title_updates_enabled(enabled);
        }
        // Visibility is a direct control signal: no queued actions or output consumer.
        assert_eq!(c.completions_json(), "[]");
        assert_eq!(c.inner.output().subscription(), 0);
        assert!(before.get("title_updates_enabled").is_none());
        // Bindings read the core's predicates instead of re-deriving them.
        let derived = &before["derived"];
        for key in [
            "observing_agents",
            "reconnecting",
            "retry_available",
            "retry_exhausted",
            "network_notice",
        ] {
            assert!(derived[key].is_boolean(), "{key}");
        }
        assert!(derived.get("retry_message").is_some());
        c.stop();
        runtime().block_on(c.inner.join());
    }
    #[test]
    fn native_key_round_trip_and_invalid_import() {
        let key = generate_key().unwrap();
        assert!(key.public_key.starts_with("ssh-ed25519 "));
        assert_eq!(
            public_key(key.private_key, String::new()).unwrap(),
            key.public_key
        );
        assert!(public_key("invalid key".into(), "secret".into()).is_err());
    }
}

/// Encodes semantic keyboard input, not already encoded onData/paste/mouse bytes.
#[uniffi::export]
pub fn encode_terminal_input(
    key: String,
    text: Option<String>,
    control: bool,
    shift: bool,
    alt: bool,
    application_cursor: bool,
) -> Result<Vec<u8>, CoreError> {
    dgl_core::input::encode_key(
        &key,
        text.as_deref(),
        dgl_core::input::Modifiers {
            control,
            shift,
            alt,
        },
        application_cursor,
    )
    .ok_or_else(invalid)
}
