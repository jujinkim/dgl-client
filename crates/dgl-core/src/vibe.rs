//! Per-connection, opt-in Vibe channel. Chat never enters State, completions or sync.
mod model;
pub use model::*;
mod request;
use crate::i18n::t;

use crate::{
    Error, Result,
    agent::{self, Observer},
    connection::{Action, Connection, State},
    transport::Transport,
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

fn bundle() -> &'static (Value, String) {
    static BUNDLE: OnceLock<(Value, String)> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let files = json!({
            "adapters.py":include_str!("../agent/vibe/adapters.py"),
            "jobs.py":include_str!("../agent/vibe/jobs.py"),
            "observer.py":agent::HELPER,
            "runner.py":include_str!("../agent/vibe/runner.py"),
            "store.py":include_str!("../agent/vibe/store.py"),
            "workspace.py":include_str!("../agent/vibe/workspace.py")
        });
        let hash = Sha256::digest(files.to_string().as_bytes());
        (files, hash.iter().map(|b| format!("{b:02x}")).collect())
    })
}

async fn open(transport: &Transport, install: bool) -> Result<Option<Observer>> {
    let (files, hash) = bundle();
    let action = if install { "vibe-install" } else { "vibe" };
    let stream = agent::helper(transport, &[action, "--token", hash]).await?;
    let mut pipe = Observer::bootstrap(stream).await?;
    let reply = if install {
        pipe.exchange(files).await?
    } else {
        pipe.reply().await?
    };
    match reply["installed"].as_bool() {
        Some(true) => Ok(Some(pipe)),
        Some(false) if !install => {
            pipe.close().await;
            Ok(None)
        }
        _ => Err(Error::Protocol),
    }
}

fn error(value: &str) -> &str {
    match value {
        "" => "",
        "missing" | "old" => t("vibe.missing"),
        "inactive" | "hook" => t("vibe.inactive"),
        "login" => t("vibe.login"),
        "model" => t("vibe.model_error"),
        "path" => t("vibe.path_error"),
        "owner" | "mux" => t("vibe.owner"),
        "conflict" | "git" => t("vibe.conflict"),
        "busy" => t("vibe.busy"),
        "duplicate" | "stale" => t("vibe.stale"),
        "interrupted" | "uncertain" => t("vibe.uncertain"),
        "transport" => t("vibe.transport"),
        "plan" => t("vibe.plan_error"),
        "changed" => t("vibe.changed"),
        "unsupported" => t("editor.unsupported"),
        "large" => t("vibe.large"),
        _ => t("vibe.error"),
    }
}
#[derive(Default)]
struct Board {
    snapshot: VibeHostOverview,
    version: u64,
    generation: Option<u64>,
    requested: Option<Instant>,
    pending: Option<Value>,
    summary: bool,
    busy: bool,
    error: String,
    task: String,
}
impl Board {
    fn changed(&mut self) {
        self.version += 1;
    }
    fn scope(&self) -> Value {
        let s = &self.snapshot;
        json!({"op":"snapshot","project":s.project,"conversation":s.conversation,"task":self.task,"summary":self.summary})
    }
    fn invalidate(&mut self) {
        self.generation = None;
        if self.busy {
            self.error = "uncertain".into();
        }
        self.busy = false;
        self.pending = None;
        self.changed();
    }
    fn accept(&mut self, reply: Value, request: &Value, generation: u64) -> Result<()> {
        if !reply["installed"].is_boolean() {
            return Err(Error::Protocol);
        }
        let action = request["id"].is_string();
        let fail = reply["error"].as_str().unwrap_or_default();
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
        let mut state: VibeHostOverview =
            serde_json::from_value(reply).map_err(|_| Error::Protocol)?;
        let prior = &self.snapshot;
        let moved = prior.project != state.project || prior.conversation != state.conversation;
        if !moved && state.seq < prior.seq && state.installed {
            return Err(Error::StaleGeneration);
        }
        if moved {
            self.task.clear();
        }
        if action {
            self.busy = false;
            if state.error.is_empty() && state.installed {
                state.ack = request["id"].as_str().unwrap().to_owned();
            }
            if let Some(task) = request["task"].as_str() {
                self.task = task.to_owned();
            }
        } else if !moved {
            state.ack = prior.ack.clone();
        }
        if request["summary"] == true && state.installed {
            // A project can disappear while Home is open. Its replacement's
            // cross-project previews must never be interpreted as chat messages.
            state.home_events = std::mem::take(&mut state.events);
            if !moved {
                state.events = prior.events.clone();
                state.older = prior.older;
                state.target = prior.target.clone();
                state.messages = prior.messages.clone();
                state.conversations = prior.conversations.clone();
                state.agents = prior.agents.clone();
                state.tasks = prior.tasks.clone();
                state.approvals = prior.approvals.clone();
                state.workspaces = prior.workspaces.clone();
                state.git = prior.git.clone();
                state.run = prior.run.clone();
                state.status = prior.status.clone();
            }
        } else {
            if !moved && state.installed {
                state.home_events = prior.home_events.clone();
                if request["before"].is_number() {
                    // Prepend exactly once. The live tail still advances while older
                    // events are being inspected, even across home/detail switches.
                    state.events.extend_from_slice(&prior.events);
                } else if state.older
                    && let (Some(first), Some(last)) = (state.events.first(), prior.events.last())
                    && first.seq <= last.seq
                {
                    let count = prior.events.partition_point(|e| e.seq < first.seq);
                    state
                        .events
                        .splice(..0, prior.events[..count].iter().cloned());
                    state.older = prior.older;
                }
            }
            state.build_messages();
        }
        if let Some(d) = &mut state.detail {
            if !d.file.is_empty() {
                d.lines = diff_lines(&d.text);
                d.text.clear();
            }
        } else if !moved && !action {
            state.detail = prior.detail.clone();
        }
        // The runner cannot set client-side connectivity, version or operation state.
        state.version = 0;
        state.connected = false;
        state.busy = false;
        state.error.clear();
        if action || self.generation != Some(generation) || self.snapshot != state {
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
        if b.requested.replace(Instant::now()).is_none() || b.summary != summary {
            b.summary = summary;
            self.wake.notify_one();
        }
        if after != 0 && b.version == after {
            return None;
        }
        let mut state = b.snapshot.clone();
        state.version = b.version;
        state.busy = b.busy;
        state.connected = b.generation.is_some();
        state.error = error(&b.error).into();
        for agent in &mut state.agents {
            agent.error = agent.error.as_deref().map(|code| error(code).into());
        }
        for task in &mut state.tasks {
            task.error = error(&task.error).into();
        }
        Some(state)
    }

    pub(crate) async fn serve(&self, transport: &Transport, state: impl Fn() -> Arc<State>) {
        let mut pipe: Option<Observer> = None;
        let mut absent = false;
        loop {
            let current = state();
            let generation = current.generation.connection;
            let request = {
                let mut b = self.board.lock().unwrap();
                let visible = b.requested.is_some_and(|t| {
                    t.elapsed() < Duration::from_secs(if b.summary { 7 } else { 4 })
                });
                if !visible && b.pending.is_none() {
                    b.requested = None;
                    None
                } else if !current.browses_sessions() || current.checking {
                    if b.pending.is_some() {
                        b.invalidate();
                    }
                    None
                } else if absent && b.pending.is_none() {
                    None
                } else {
                    Some(b.pending.take().unwrap_or_else(|| b.scope()))
                }
            };
            if let Some(request) = request {
                let install = request["op"] == "install";
                let reply = tokio::time::timeout(Duration::from_secs(145), async {
                    if pipe.is_none() || install {
                        pipe = open(transport, install).await?;
                    }
                    let Some(client) = &mut pipe else {
                        absent = true;
                        return Ok(json!({"installed":false}));
                    };
                    absent = false;
                    let latest = state();
                    if latest.generation.connection != generation
                        || !latest.browses_sessions()
                        || latest.checking
                    {
                        return Err(Error::StaleGeneration);
                    }
                    if install {
                        client.exchange(&json!({"op":"snapshot"})).await
                    } else {
                        client.exchange(&request).await
                    }
                })
                .await;
                let success = match reply {
                    Ok(Ok(value)) if state().generation.connection == generation => self
                        .board
                        .lock()
                        .unwrap()
                        .accept(value, &request, generation)
                        .is_ok(),
                    _ => false,
                };
                if !success {
                    pipe = None;
                    let mut b = self.board.lock().unwrap();
                    b.invalidate();
                    if b.error.is_empty() {
                        b.error = "transport".into();
                    }
                }
            } else if self.board.lock().unwrap().requested.is_none() {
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
                if board.generation.is_none() && board.error.is_empty() {
                    200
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
        let state = self.state();
        if b.version != version || b.generation != Some(state.generation.connection) {
            return Err(Error::StaleGeneration);
        }
        if !state.browses_sessions() || state.checking || b.busy {
            return Err(Error::NotReady);
        }
        let mut q = b.snapshot.prepare(&input)?;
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
        b.error.clear();
        b.busy = true;
        q["id"] = id.clone().into();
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
    fn initial_preferences_only_apply_to_valid_first_messages() {
        let mut state: VibeHostOverview = serde_json::from_value(json!({
            "installed":true, "project":"p", "projects":[{"id":"p","revision":3,"settings":{"main":null}}],
            "agents":[{"agent":"Codex","active":true,"models":{"gpt-test":["high"]}}]
        })).unwrap();
        let profile = json!({"agent":"Codex","model":"gpt-test","effort":"high"});
        let send = json!({"op":"send","project":"wrong","projectRevision":0,"text":"hello",
                          "initial":{"profile":profile,"orchestrate":false}});
        let request = state.prepare(&send).unwrap();
        assert_eq!(request["projectRevision"], 3);
        assert_eq!(request["project"], "p");
        assert_eq!(request["initial"], send["initial"]);
        for invalid in [
            json!({}),
            json!({"orchestrate":1}),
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
        assert!(
            state
                .prepare(&json!({"op":"send","text":"follow up"}))
                .is_ok()
        );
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
    fn summary_replaces_previews_without_leaking_into_chat_on_refresh_or_reconnect() {
        let client = Client::default();
        let summary = json!({"op":"snapshot","summary":true});
        let detail = json!({"installed":true,"project":"p","conversation":"c","seq":1,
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
        let wire = serde_json::to_value(&first).unwrap();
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
