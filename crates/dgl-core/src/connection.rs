//! Connection actor: all remote commands and input are serialized on one task.
use crate::{
    Error, Result,
    command::{Command, Operation},
    flow::{Generation, MAX_BATCH, OutputKind, OutputQueue, PaneTarget},
    local::LocalConfig,
    model::{self, Credential, HostProfile, RemoteState, Size},
    protocol::{Event, Parser},
    ssh,
    transport::{Stream, Transport},
};
use crate::{i18n::t, tr};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinSet;
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
static SESSION_LIST_REVISION: AtomicU64 = AtomicU64::new(0);

/// Queries started before a tab was bound cannot invalidate its session.
pub fn session_list_revision() -> u64 {
    SESSION_LIST_REVISION.load(Ordering::Relaxed)
}

struct Listing {
    revision: u64,
    remote: RemoteState,
}
impl Listing {
    fn begin() -> u64 {
        SESSION_LIST_REVISION.fetch_add(1, Ordering::Relaxed) + 1
    }
    fn publish(self, state: &mut State) {
        state.session_list_revision = self.revision;
        state.remote = self.remote;
    }
}

pub const MAX_RETRIES: u8 = 3;
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(3);
/// Matches tmux's own one-second subscription check.
const METADATA_POLL: Duration = Duration::from_secs(1);
/// Largest text a remote program may put on the local clipboard (OSC 52 or a tmux buffer).
pub const MAX_CLIPBOARD_TEXT: usize = 1 << 20;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RetryState {
    pub attempt: u8,
    pub wait_seconds: Option<u64>,
    pub stopped: bool,
    pub connecting: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Connecting,
    TrustRequired,
    Authenticating,
    Selecting,
    Restoring,
    Ready,
    Reconnecting,
    MissingSession,
    Failed,
    Shell,
    Closed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub sequence: u64,
    pub handle: u64,
    pub phase: Phase,
    #[serde(default)]
    pub resizing: bool,
    #[serde(default)]
    pub checking: bool,
    /// Another client of the same tmux window has taken its size since this one last
    /// had it. A platform claims it back with `Action::ClaimSize` before user input.
    #[serde(default)]
    pub displaced: bool,
    pub generation: Generation,
    pub session: Option<String>,
    pub pane: Option<String>,
    pub window: Option<String>,
    /// Render identities are independent of the active input pane.
    pub render_targets: BTreeMap<String, PaneTarget>,
    pub remote: RemoteState,
    /// Zero until this connection generation has a complete tmux inventory.
    #[serde(default)]
    pub session_list_revision: u64,
    pub fingerprint: Option<String>,
    pub error: Option<Error>,
    #[serde(default)]
    pub retry: RetryState,
    pub diagnostics: Vec<ssh::Probe>,
    pub agents: crate::agent::Snapshot,
    pub agent_setup: Option<serde_json::Value>,
}
impl State {
    pub fn accepts_input(&self) -> bool {
        !self.checking
            && (matches!(self.phase, Phase::Ready | Phase::Shell)
                || (self.phase == Phase::Restoring && self.resizing && !self.retry.connecting))
    }
    pub fn accepts_pointer(&self) -> bool {
        self.accepts_input() && !self.resizing
    }
    /// tmux sessions can be listed and targeted (select, create, manage) without
    /// waiting for a transport attempt.
    pub fn browses_sessions(&self) -> bool {
        matches!(
            self.phase,
            Phase::Selecting | Phase::Ready | Phase::MissingSession
        )
    }
    /// The phases in which the connection runs its agent observer.
    pub fn observing_agents(&self) -> bool {
        self.browses_sessions() || self.phase == Phase::Restoring
    }
    pub fn input_target(&self) -> Option<PaneTarget> {
        self.pane.as_ref().map(|p| PaneTarget {
            connection: self.handle,
            pane_id: p.clone(),
            generation: self.generation.clone(),
        })
    }
    // tmux sends %layout-change for the initial client size even when the
    // setup listing already contains that exact layout. Check both layouts
    // and flags so a real resize, zoom or window switch still triggers a list.
    fn lists_layout(&self, arguments: &str) -> bool {
        let mut fields = arguments.split_ascii_whitespace();
        let (Some(id), Some(layout), Some(visible)) = (fields.next(), fields.next(), fields.next())
        else {
            return false;
        };
        let flags = fields.next().unwrap_or_default();
        fields.next().is_none()
            && self.remote.windows.iter().any(|w| {
                Some(&w.session) == self.session.as_ref()
                    && w.id == id
                    && w.layout == layout
                    && w.visible_layout == visible
                    && w.zoomed == flags.contains('Z')
                    && w.active == flags.contains('*')
            })
    }
    /// Output belongs to a pane renderer, independently of input focus; a plain shell
    /// has a single target that is also its input target.
    pub fn accepts_output(&self, target: &PaneTarget) -> bool {
        if target.pane_id == "shell" {
            self.input_target().as_ref() == Some(target)
        } else {
            self.render_targets.get(&target.pane_id) == Some(target)
                && matches!(self.phase, Phase::Ready | Phase::Restoring)
        }
    }
    pub fn retry_exhausted(&self) -> bool {
        self.resume_exhausted() && self.retry.attempt >= MAX_RETRIES
    }
    /// Progress is visible from the first error. Raise a separate outage banner
    /// only if the immediate retry failed. Input results are always independent.
    pub fn network_notice(&self) -> bool {
        self.error == Some(Error::Network)
            && !self.retry.stopped
            && (self.phase == Phase::Failed
                || (self.phase == Phase::Reconnecting
                    && (self.retry.attempt > 1 || self.retry.wait_seconds.is_some_and(|s| s > 0))))
    }
    fn can_check(&self) -> bool {
        matches!(
            self.phase,
            Phase::Ready | Phase::Shell | Phase::Selecting | Phase::MissingSession
        ) || (self.phase == Phase::Restoring && !self.retry.connecting)
    }
    fn resume_exhausted(&self) -> bool {
        self.phase == Phase::Failed && self.error == Some(Error::Network) && !self.retry.stopped
    }
    /// A transport attempt (connect, authenticate, reconnect or reattach) is in flight.
    pub fn reconnecting(&self) -> bool {
        matches!(
            self.phase,
            Phase::Connecting | Phase::Authenticating | Phase::Reconnecting
        ) || (self.phase == Phase::Restoring && self.retry.connecting)
    }
    fn retry_failed(&self) -> bool {
        self.phase == Phase::Failed && (self.error == Some(Error::Network) || self.retry.stopped)
    }
    /// The connection is in a retry cycle, regardless of a pending connection check.
    pub fn retry_available(&self) -> bool {
        self.reconnecting() || self.retry_failed()
    }
    /// Admission rule; a pending connection check also accepts (and merges) retry actions.
    pub fn can_stop_retrying(&self) -> bool {
        self.checking || self.reconnecting()
    }
    pub fn can_retry_now(&self) -> bool {
        self.can_stop_retrying() || self.retry_failed()
    }
    /// Whether a UI shows retry controls: never while a connection check is pending.
    pub fn offers_retry(&self) -> bool {
        !self.checking && self.retry_available()
    }
    /// The binding's JSON form. Fields keep their declared order (no `serde_json::Value`
    /// round trip), because adapters compare serialized pane targets as strings.
    pub fn view(&self) -> StateView<'_> {
        StateView {
            state: self,
            derived: self.derived(),
        }
    }
    /// Retry predicates serialized next to the state so bindings never re-derive them.
    pub fn derived(&self) -> Derived {
        Derived {
            observing_agents: self.observing_agents(),
            reconnecting: self.reconnecting(),
            retry_available: self.retry_available(),
            retry_exhausted: self.retry_exhausted(),
            network_notice: self.network_notice(),
            retry_message: self.retry_message(),
        }
    }
    pub fn retry_message(&self) -> Option<String> {
        if self.retry.stopped {
            Some(t("connection.retry_stopped").into())
        } else if self.phase == Phase::Failed && self.error == Some(Error::Network) {
            Some(t("connection.retry_exhausted").into())
        } else if let Some(seconds) = self.retry.wait_seconds {
            Some(tr!("connection.retry_waiting", self.retry.attempt, seconds))
        } else if self.phase == Phase::Reconnecting {
            Some(tr!("connection.retry_reconnecting", self.retry.attempt))
        } else {
            None
        }
    }
}
#[derive(Serialize)]
pub struct StateView<'a> {
    #[serde(flatten)]
    pub state: &'a State,
    pub derived: Derived,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Derived {
    pub observing_agents: bool,
    pub reconnecting: bool,
    pub retry_available: bool,
    pub retry_exhausted: bool,
    pub network_notice: bool,
    pub retry_message: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Completion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub request_id: u64,
    pub outcome: CompletionOutcome,
    pub error: Option<Error>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompletionOutcome {
    Sent,
    Completed,
    Cancelled,
    StaleGeneration,
    TransportLost,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Action {
    CheckConnection,
    RetryNow,
    StopRetrying,
    SelectSession {
        id: String,
    },
    PresetDirectory {
        session: String,
        generation: u64,
    },
    OpenPreset {
        name: String,
        directory: String,
        generation: u64,
    },
    ProjectTerminal {
        name: String,
        directory: String,
        generation: u64,
    },
    SelectTarget {
        session: String,
        window: Option<String>,
        pane: Option<String>,
    },
    SelectPane {
        id: String,
    },
    Manage {
        operation: Operation,
    },
    AgentSetup {
        operation: String,
        token: Option<String>,
        /// `install` only: also install detailed status collection (`--status`).
        #[serde(default)]
        status: bool,
        #[serde(default, rename = "statusAgents")]
        status_agents: Vec<crate::agent::Agent>,
        /// CLI user settings the user authorized this operation to modify.
        #[serde(default, rename = "changeAgents")]
        change_agents: Vec<crate::agent::Agent>,
    },
    Refresh,
    Snapshot,
    Resize {
        columns: u16,
        rows: u16,
    },
    /// Makes the current tmux window follow this client's size (`Operation::ClaimSize`).
    /// A focus gain claims with `force`; user input claims without it, which does
    /// nothing unless another client has taken the size since (`State::displaced`).
    ClaimSize {
        #[serde(default)]
        force: bool,
    },
}
enum RequestKind {
    /// The renderer subscribed before attachment began. Its first capture is
    /// already part of startup. Keep the completion ordered behind that work.
    InitialSnapshot,
    Input {
        target: PaneTarget,
        bytes: Vec<u8>,
        revision: u64,
        coordinates: bool,
    },
    /// tmux IDs can be reused when a server has restarted.
    Session {
        generation: u64,
        action: Action,
    },
    Action(Action),
}
struct Request {
    id: u64,
    kind: RequestKind,
    permit: Option<OwnedSemaphorePermit>,
    owner: Weak<Shared>,
}
impl Drop for Request {
    fn drop(&mut self) {
        // Control-lane cancellation may drop an actor future at any await point.
        // Keep its result and permit until the client consumes the completion.
        if let Some(permit) = self.permit.take()
            && let Some(shared) = self.owner.upgrade()
        {
            shared.cancelled.lock().unwrap().remove(&self.id);
            shared.results.lock().unwrap().push_back((
                Completion {
                    value: None,
                    request_id: self.id,
                    outcome: CompletionOutcome::Cancelled,
                    error: Some(Error::Cancelled),
                },
                Some(permit),
            ));
        }
    }
}
#[derive(Default)]
struct TitleVisibility {
    enabled: bool,
    revision: u64,
    last_start: Option<tokio::time::Instant>,
}
/// Opt-in copying of changed tmux paste buffers to the local clipboard. A new revision
/// invalidates fetches and texts started under the old one.
#[derive(Default)]
struct PasteSync {
    enabled: bool,
    revision: u64,
}
/// Where a paste buffer fetch started: its text is published only if this still holds.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PasteScope {
    revision: u64,
    handle: u64,
    connection: u64,
}
type PasteRequest = (PasteScope, Command);
type PasteResult = (PasteScope, Result<(u32, Vec<u8>)>);
/// The actor's side of `fetch_paste_buffers`: at most one fetch in flight.
struct PasteLane<'a> {
    requests: mpsc::Sender<PasteRequest>,
    results: &'a mut mpsc::Receiver<PasteResult>,
    busy: bool,
}
struct Shared {
    vibe: crate::vibe::Client,
    /// Copy-on-write snapshot: readers clone the `Arc`; an update copies only while a reader holds one.
    state: Mutex<Arc<State>>,
    output: Arc<OutputQueue>,
    cancel: AtomicBool,
    stop: Notify,
    done: AtomicBool,
    finished: Notify,
    results: Mutex<VecDeque<(Completion, Option<OwnedSemaphorePermit>)>>,
    cancelled: Mutex<HashSet<u64>>,
    requests: Mutex<HashSet<u64>>,
    input_revision: AtomicU64,
    check_request: AtomicU64,
    retry_request: AtomicU64,
    title_visibility: Mutex<TitleVisibility>,
    title_changed: Notify,
    paste_sync: Mutex<PasteSync>,
    /// The latest synced paste buffer text, until the platform takes it.
    clipboard: Mutex<Option<String>>,
}
pub struct Connection {
    shared: Arc<Shared>,
    tx: mpsc::Sender<Request>,
    retry_tx: mpsc::Sender<Request>,
    check_tx: mpsc::Sender<Request>,
    slots: Arc<Semaphore>,
    controls: Arc<Semaphore>,
    next: AtomicU64,
}
impl Shared {
    fn update(&self, f: impl FnOnce(&mut State)) {
        let mut guard = self.state.lock().unwrap();
        let s = Arc::make_mut(&mut guard);
        f(s);
        if s.phase != Phase::Restoring || s.error.is_some() {
            s.resizing = false;
        }
        s.sequence = s.sequence.checked_add(1).expect("state sequence exhausted");
    }
    fn phase(&self, p: Phase) {
        self.update(|s| {
            if matches!(p, Phase::Ready | Phase::Selecting) {
                s.retry = RetryState::default();
            }
            s.phase = p;
            s.resizing = false;
        });
    }
    fn target(&self) -> Option<PaneTarget> {
        self.state.lock().unwrap().input_target()
    }
    fn title_scope(&self) -> Option<crate::title::Scope> {
        let visibility = self.title_visibility.lock().unwrap();
        if !visibility.enabled {
            return None;
        }
        let s = self.state.lock().unwrap();
        if s.phase != Phase::Ready || s.checking {
            return None;
        }
        Some(crate::title::Scope {
            visibility: visibility.revision,
            target: PaneTarget {
                connection: s.handle,
                pane_id: s.pane.clone()?,
                generation: s.generation.clone(),
            },
        })
    }
    fn paste_sync_enabled(&self) -> bool {
        self.paste_sync.lock().unwrap().enabled
    }
    fn paste_scope(&self) -> Option<PasteScope> {
        let sync = self.paste_sync.lock().unwrap();
        if !sync.enabled {
            return None;
        }
        let s = self.state.lock().unwrap();
        (s.phase == Phase::Ready && !s.checking).then(|| PasteScope {
            revision: sync.revision,
            handle: s.handle,
            connection: s.generation.connection,
        })
    }
    /// A buffer fetch finished. Only a complete, valid text from the same connection
    /// generation and setting revision is kept; every failure is dropped and not retried.
    fn publish_paste(&self, scope: &PasteScope, result: Result<(u32, Vec<u8>)>) {
        let Ok((0, bytes)) = result else {
            return;
        };
        if bytes.is_empty() || bytes.len() > MAX_CLIPBOARD_TEXT {
            return;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            return;
        };
        let sync = self.paste_sync.lock().unwrap();
        if !sync.enabled || sync.revision != scope.revision {
            return;
        }
        let s = self.state.lock().unwrap();
        if s.phase != Phase::Ready
            || s.checking
            || s.handle != scope.handle
            || s.generation.connection != scope.connection
        {
            return;
        }
        *self.clipboard.lock().unwrap() = Some(text);
    }
    fn apply_title(&self, scope: &crate::title::Scope, title: String) {
        // Serialize hiding with publication; a hide/return also invalidates old responses.
        let visibility = self.title_visibility.lock().unwrap();
        if !visibility.enabled || visibility.revision != scope.visibility {
            return;
        }
        let mut guard = self.state.lock().unwrap();
        let s = &**guard;
        if s.phase != Phase::Ready
            || s.checking
            || s.handle != scope.target.connection
            || s.pane.as_ref() != Some(&scope.target.pane_id)
            || s.generation.connection != scope.target.generation.connection
            || s.generation.pane != scope.target.generation.pane
        {
            return;
        }
        if let Some(index) = s
            .remote
            .panes
            .iter()
            .position(|p| p.id == scope.target.pane_id && p.title != title)
        {
            let s = Arc::make_mut(&mut guard);
            s.remote.panes[index].title = title;
            s.sequence = s.sequence.checked_add(1).expect("state sequence exhausted");
        }
    }
    fn complete(&self, r: Request, error: Option<Error>) {
        self.complete_with(r, error, None)
    }
    fn complete_with(&self, mut r: Request, error: Option<Error>, value: Option<String>) {
        let _ = self
            .retry_request
            .compare_exchange(r.id, 0, Ordering::SeqCst, Ordering::SeqCst);
        self.cancelled.lock().unwrap().remove(&r.id);
        self.results.lock().unwrap().push_back((
            Completion {
                value,
                request_id: r.id,
                outcome: match error {
                    None if matches!(r.kind, RequestKind::Input { .. }) => CompletionOutcome::Sent,
                    None => CompletionOutcome::Completed,
                    Some(Error::Cancelled) => CompletionOutcome::Cancelled,
                    Some(Error::StaleGeneration) => CompletionOutcome::StaleGeneration,
                    Some(Error::Network) => CompletionOutcome::TransportLost,
                    Some(_) => CompletionOutcome::Failed,
                },
                error,
            },
            r.permit.take(),
        ));
    }
    async fn emit_to(
        &self,
        target: &PaneTarget,
        kind: OutputKind,
        size: Size,
        bytes: &[u8],
    ) -> Result<()> {
        let id = self.output.subscription();
        self.emit_to_subscription(id, target, kind, size, bytes)
            .await
    }
    async fn emit_to_subscription(
        &self,
        id: u64,
        target: &PaneTarget,
        kind: OutputKind,
        size: Size,
        bytes: &[u8],
    ) -> Result<()> {
        if id != 0 {
            match self.output.push(id, target, kind, size, bytes).await {
                Err(Error::StaleGeneration) => {}
                r => r?,
            }
        }
        Ok(())
    }
    async fn emit(&self, kind: OutputKind, size: Size, bytes: &[u8]) -> Result<()> {
        if let Some(target) = self.target() {
            let id = self.output.subscription();
            if id != 0 {
                match self.output.push(id, &target, kind, size, bytes).await {
                    Err(Error::StaleGeneration) => {}
                    r => r?,
                }
            }
        }
        Ok(())
    }
}
impl Connection {
    /// Desktop tests drive this runtime only at teardown, after closing the connection.
    #[cfg(feature = "vibe-test-support")]
    pub fn vibe_fixture(
        host: HostProfile,
        runtime: &tokio::runtime::Runtime,
    ) -> (Arc<Self>, crate::vibe::TestRunner) {
        assert_eq!(
            runtime.handle().runtime_flavor(),
            tokio::runtime::RuntimeFlavor::CurrentThread
        );
        let _guard = runtime.enter();
        let conn = Self::start(host, Credential::default(), None);
        conn.shared.phase(Phase::Selecting);
        (conn.clone(), crate::vibe::TestRunner(conn))
    }

    pub fn start(host: HostProfile, credential: Credential, trusted: Option<String>) -> Arc<Self> {
        Self::start_target(host, credential, trusted, None)
    }
    /// Local requires no SSH host, trust, or credentials. It never creates a session on start.
    pub fn start_local(config: LocalConfig) -> Arc<Self> {
        let host = HostProfile {
            id: "local".into(),
            alias: "Local".into(),
            hostname: "localhost".into(),
            port: 22,
            username: "local".into(),
            auth: Default::default(),
            credential_ref: String::new(),
            favorite: false,
            last_connected: 0,
            last_session: config.last_session.clone(),
            last_pane: config.last_pane.clone(),
        };
        Self::start_target(host, Credential::default(), None, Some(config))
    }
    fn start_target(
        host: HostProfile,
        credential: Credential,
        trusted: Option<String>,
        local: Option<LocalConfig>,
    ) -> Arc<Self> {
        let handle = NEXT_HANDLE
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |x| x.checked_add(1))
            .expect("connection handles exhausted");
        let shared = Arc::new(Shared {
            vibe: Default::default(),
            state: Mutex::new(Arc::new(State {
                sequence: 0,
                handle,
                phase: Phase::Connecting,
                resizing: false,
                checking: false,
                displaced: false,
                generation: Generation {
                    connection: 1,
                    pane: 0,
                    size: 0,
                },
                session: host.last_session.clone(),
                pane: None,
                window: None,
                render_targets: BTreeMap::new(),
                remote: Default::default(),
                session_list_revision: 0,
                fingerprint: trusted.clone(),
                error: None,
                retry: RetryState::default(),
                diagnostics: vec![],
                agents: Default::default(),
                agent_setup: None,
            })),
            output: Arc::new(OutputQueue::default()),
            cancel: AtomicBool::new(false),
            stop: Notify::new(),
            done: AtomicBool::new(false),
            finished: Notify::new(),
            results: Mutex::new(VecDeque::new()),
            cancelled: Mutex::new(HashSet::new()),
            requests: Mutex::new(HashSet::new()),
            input_revision: AtomicU64::new(0),
            check_request: AtomicU64::new(0),
            retry_request: AtomicU64::new(0),
            title_visibility: Mutex::new(TitleVisibility::default()),
            title_changed: Notify::new(),
            paste_sync: Mutex::new(PasteSync::default()),
            clipboard: Mutex::new(None),
        });
        let (tx, rx) = mpsc::channel(32);
        let (retry_tx, retry_rx) = mpsc::channel(32);
        let (check_tx, check_rx) = mpsc::channel(1);
        let result = Arc::new(Self {
            shared: shared.clone(),
            tx,
            retry_tx,
            check_tx,
            slots: Arc::new(Semaphore::new(33)),
            controls: Arc::new(Semaphore::new(3)),
            next: AtomicU64::new(1),
        });
        tokio::spawn(async move {
            let stopped = shared.stop.notified();
            tokio::pin!(stopped);
            stopped.as_mut().enable();
            if !shared.cancel.load(Ordering::SeqCst) {
                tokio::select! {biased;_=stopped=>{},_=run(shared.clone(),host,credential,trusted,local,rx,retry_rx,check_rx)=>{}}
            } else {
                drop(rx);
                drop(retry_rx);
                drop(check_rx);
            }
            shared.output.close();
            shared.vibe.disconnect();
            // Close cancels outstanding work without losing its completion record.
            // Release permits now; data and reserved control results remain drainable.
            {
                let requests = shared.requests.lock().unwrap();
                let mut results = shared.results.lock().unwrap();
                let completed: HashSet<_> = results.iter().map(|(r, _)| r.request_id).collect();
                for (_, permit) in results.iter_mut() {
                    permit.take();
                }
                for id in requests.iter().filter(|id| !completed.contains(id)) {
                    results.push_back((
                        Completion {
                            value: None,
                            request_id: *id,
                            outcome: CompletionOutcome::Cancelled,
                            error: Some(Error::Cancelled),
                        },
                        None,
                    ));
                }
            }
            shared.cancelled.lock().unwrap().clear();
            shared.update(|s| {
                s.phase = Phase::Closed;
                s.session_list_revision = 0;
                s.checking = false;
                s.retry.wait_seconds = None;
                s.retry.stopped = false;
                s.retry.connecting = false;
                s.agents.invalidate();
                s.pane = None;
                s.window = None;
                s.displaced = false;
                s.generation.connection = s.generation.connection.saturating_add(1);
                s.render_targets.clear();
            });
            shared.done.store(true, Ordering::SeqCst);
            shared.finished.notify_waiters();
        });
        result
    }
    /// A shared snapshot; cloning it is a reference-count increment.
    pub fn vibe(&self) -> &crate::vibe::Client {
        &self.shared.vibe
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.shared.cancel.load(Ordering::SeqCst) || self.shared.done.load(Ordering::SeqCst)
    }
    pub fn state(&self) -> Arc<State> {
        self.shared.state.lock().unwrap().clone()
    }
    /// Changes whenever a new state snapshot is published.
    pub fn sequence(&self) -> u64 {
        self.shared.state.lock().unwrap().sequence
    }
    pub fn target(&self) -> Option<PaneTarget> {
        self.shared.target()
    }
    pub fn output(&self) -> Arc<OutputQueue> {
        self.shared.output.clone()
    }
    /// Transient UI visibility, independent of output subscriptions and saved state.
    pub fn set_title_updates_enabled(&self, enabled: bool) {
        let mut visibility = self.shared.title_visibility.lock().unwrap();
        if visibility.enabled == enabled {
            return;
        }
        visibility.enabled = enabled;
        visibility.revision = visibility
            .revision
            .checked_add(1)
            .expect("visibility revision exhausted");
        self.shared.title_changed.notify_one();
    }
    /// Opt-in and transient: while enabled, a tmux 3.4+ buffer change (`%paste-buffer-changed`)
    /// is fetched outside the control stream and offered by `take_clipboard_text`.
    /// Disabling drops pending and in-flight texts.
    pub fn set_paste_buffer_sync_enabled(&self, enabled: bool) {
        let mut sync = self.shared.paste_sync.lock().unwrap();
        if sync.enabled == enabled {
            return;
        }
        sync.enabled = enabled;
        sync.revision = sync
            .revision
            .checked_add(1)
            .expect("paste sync revision exhausted");
        self.shared.clipboard.lock().unwrap().take();
    }
    /// The latest synced paste buffer text, at most `MAX_CLIPBOARD_TEXT` bytes of UTF-8.
    pub fn take_clipboard_text(&self) -> Option<String> {
        self.shared.clipboard.lock().unwrap().take()
    }
    fn submit(&self, kind: RequestKind) -> Result<u64> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        let retry = matches!(&kind, RequestKind::Action(Action::RetryNow));
        // Serialize admission so repeated clicks cannot cancel/restart a handshake.
        let retry_guard = retry.then(|| self.shared.state.lock().unwrap());
        if retry {
            if retry_guard.as_ref().unwrap().checking {
                return Ok(self.shared.check_request.load(Ordering::SeqCst));
            }
            let pending = self.shared.retry_request.load(Ordering::SeqCst);
            if pending != 0 {
                return Ok(pending);
            }
        }
        let controls = matches!(
            &kind,
            RequestKind::Action(Action::CheckConnection | Action::RetryNow | Action::StopRetrying)
        );
        let permit = if controls {
            &self.controls
        } else {
            &self.slots
        }
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::QueueFull)?;
        let id = self
            .next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |x| x.checked_add(1))
            .map_err(|_| Error::Closed)?;
        self.shared.requests.lock().unwrap().insert(id);
        if retry {
            if retry_guard.as_ref().unwrap().retry.connecting {
                drop(retry_guard);
                self.shared.complete(
                    Request {
                        id,
                        kind,
                        permit: Some(permit),
                        owner: Arc::downgrade(&self.shared),
                    },
                    None,
                );
                return Ok(id);
            }
            self.shared.retry_request.store(id, Ordering::SeqCst);
        }
        drop(retry_guard);
        if matches!(&kind, RequestKind::Action(Action::CheckConnection)) {
            let mut state = self.shared.state.lock().unwrap();
            if state.checking {
                self.shared.requests.lock().unwrap().remove(&id);
                return Ok(self.shared.check_request.load(Ordering::SeqCst));
            }
            if !(state.can_check() || state.resume_exhausted()) {
                drop(state);
                self.shared.complete(
                    Request {
                        id,
                        kind,
                        permit: Some(permit),
                        owner: Arc::downgrade(&self.shared),
                    },
                    None,
                );
                return Ok(id);
            }
            // Block input at admission, before the actor or UI next polls state.
            let s = Arc::make_mut(&mut state);
            s.checking = true;
            self.shared.check_request.store(id, Ordering::SeqCst);
            self.shared.input_revision.fetch_add(1, Ordering::SeqCst);
            s.sequence += 1;
            drop(state);
            if let Err(error) = self.check_tx.try_send(Request {
                id,
                kind,
                permit: Some(permit),
                owner: Arc::downgrade(&self.shared),
            }) {
                error.into_inner().permit.take();
                self.shared.update(|s| s.checking = false);
                self.shared.requests.lock().unwrap().remove(&id);
                return Err(Error::QueueFull);
            }
            return Ok(id);
        }
        let tx = if matches!(
            &kind,
            RequestKind::Action(Action::RetryNow | Action::StopRetrying)
        ) {
            &self.retry_tx
        } else {
            &self.tx
        };
        if let Err(error) = tx.try_send(Request {
            id,
            kind,
            permit: Some(permit),
            owner: Arc::downgrade(&self.shared),
        }) {
            error.into_inner().permit.take();
            let _ = self.shared.retry_request.compare_exchange(
                id,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            self.shared.requests.lock().unwrap().remove(&id);
            return Err(Error::QueueFull);
        }
        Ok(id)
    }
    pub fn input(&self, target: PaneTarget, bytes: Vec<u8>) -> Result<u64> {
        if bytes.is_empty() || bytes.len() > 65536 {
            return Err(Error::InvalidArgument);
        }
        // Existing raw-input ABI: mouse reports retain their exact grid generation.
        let coordinates = bytes.starts_with(b"\x1b[M") || bytes.starts_with(b"\x1b[<");
        let revision = self.shared.input_revision.load(Ordering::SeqCst);
        let s = self.state();
        if s.phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if !s.accepts_input() || (coordinates && !s.accepts_pointer()) {
            return Err(Error::NotReady);
        }
        if s.input_target().is_none_or(|current| {
            !current.same_input_destination(&target) || (coordinates && current != target)
        }) {
            return Err(Error::StaleGeneration);
        }
        self.submit(RequestKind::Input {
            target,
            bytes,
            revision,
            coordinates,
        })
    }
    /// Scope a click or its follow-up operation to the connection that supplied
    /// the target. The actor checks the generation again after dequeuing it.
    pub fn session_action(&self, state: &State, action: Action) -> Result<u64> {
        let current = self.state();
        let generation = state.generation.connection;
        if state.handle != current.handle || generation != current.generation.connection {
            return Err(Error::StaleGeneration);
        }
        match &action {
            Action::SelectSession { id } => {
                crate::command::target(id, '$')?;
            }
            Action::SelectTarget {
                session,
                window,
                pane,
            } => {
                crate::command::target(session, '$')?;
                if let Some(id) = window {
                    crate::command::target(id, '@')?;
                }
                if let Some(id) = pane {
                    crate::command::target(id, '%')?;
                }
            }
            Action::SelectPane { id } => {
                crate::command::target(id, '%')?;
            }
            Action::Manage { operation } => {
                Command::new(operation)?;
            }
            _ => return Err(Error::InvalidArgument),
        }
        self.submit(RequestKind::Session { generation, action })
    }
    pub fn action(&self, action: Action) -> Result<u64> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        if matches!(action, Action::CheckConnection) && self.state().checking {
            return Ok(self.shared.check_request.load(Ordering::SeqCst));
        }
        match &action {
            Action::Snapshot
                if matches!(
                    self.state().phase,
                    Phase::Connecting
                        | Phase::Authenticating
                        | Phase::Reconnecting
                        | Phase::Selecting
                        | Phase::MissingSession
                ) =>
            {
                return self.submit(RequestKind::InitialSnapshot);
            }
            Action::RetryNow if !self.state().can_retry_now() => return Err(Error::NotReady),
            Action::StopRetrying if !self.state().can_stop_retrying() => {
                return Err(Error::NotReady);
            }
            Action::ProjectTerminal {
                name, directory, ..
            }
            | Action::OpenPreset {
                name, directory, ..
            } => crate::command::validate_preset(name, directory)?,
            Action::PresetDirectory { session: id, .. } => {
                crate::command::target(id, '$')?;
            }
            Action::SelectSession { .. }
            | Action::SelectTarget { .. }
            | Action::SelectPane { .. }
            | Action::Manage { .. } => return self.session_action(&self.state(), action),
            Action::AgentSetup {
                operation,
                token,
                status_agents,
                change_agents,
                ..
            } => {
                if !["inspect", "install", "remove"].contains(&operation.as_str()) {
                    return Err(Error::InvalidArgument);
                }
                if operation != "inspect"
                    && (change_agents.is_empty()
                        || !status_agents
                            .iter()
                            .all(|agent| change_agents.contains(agent)))
                {
                    return Err(Error::InvalidArgument);
                }
                if operation != "inspect"
                    && !token
                        .as_ref()
                        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err(Error::InvalidArgument);
                }
            }
            Action::Resize { columns, rows } => {
                Size::new(*columns, *rows)?;
            }
            // Only an attached tmux client has a window to claim; a focus change while
            // detached, reconnecting or in a plain shell has nothing to do.
            Action::ClaimSize { .. }
                if !matches!(self.state().phase, Phase::Ready | Phase::Restoring) =>
            {
                return Err(Error::NotReady);
            }
            _ => {}
        }
        if matches!(action, Action::AgentSetup { .. }) {
            self.shared.update(|s| s.agent_setup = None);
        }
        self.submit(RequestKind::Action(action))
    }
    pub fn cancel(&self, id: u64) -> Result<()> {
        if self.shared.cancel.load(Ordering::SeqCst) {
            return Err(Error::Closed);
        }
        if self.shared.requests.lock().unwrap().contains(&id) {
            self.shared.cancelled.lock().unwrap().insert(id);
        }
        Ok(())
    }
    pub fn completions(&self) -> Vec<Completion> {
        let mut requests = self.shared.requests.lock().unwrap();
        self.shared
            .results
            .lock()
            .unwrap()
            .drain(..)
            .map(|(r, _)| {
                requests.remove(&r.request_id);
                r
            })
            .collect()
    }
    pub fn close(&self) {
        if !self.shared.cancel.swap(true, Ordering::SeqCst) {
            self.shared.output.close();
            self.shared.stop.notify_waiters();
        }
    }
    pub async fn join(&self) {
        loop {
            let done = self.shared.finished.notified();
            tokio::pin!(done);
            done.as_mut().enable();
            if self.shared.done.load(Ordering::SeqCst) {
                return;
            }
            done.await;
        }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}
/// A capture is one byte stream, not one renderer round trip per cursor move/row.
/// Keep only one bounded batch while the output queue owns all pending payload.
struct SnapshotWriter {
    output: Arc<OutputQueue>,
    subscription: u64,
    target: PaneTarget,
    size: Size,
    bytes: Vec<u8>,
}
impl SnapshotWriter {
    fn new(output: Arc<OutputQueue>, subscription: u64, target: PaneTarget, size: Size) -> Self {
        Self {
            output,
            subscription,
            target,
            size,
            bytes: Vec::with_capacity(MAX_BATCH),
        }
    }
    async fn write(&mut self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            let n = bytes.len().min(MAX_BATCH - self.bytes.len());
            self.bytes.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.bytes.len() == MAX_BATCH {
                self.flush().await?;
            }
        }
        Ok(())
    }
    async fn rows(&mut self, rows: Vec<Vec<u8>>) -> Result<()> {
        for (i, row) in rows.into_iter().enumerate() {
            self.write(format!("\x1b[{};1H", i + 1).as_bytes()).await?;
            self.write(&crate::protocol::decode(&row, true)?).await?;
        }
        Ok(())
    }
    async fn flush(&mut self) -> Result<()> {
        if !self.bytes.is_empty() && self.subscription != 0 {
            match self
                .output
                .push(
                    self.subscription,
                    &self.target,
                    OutputKind::ResetChunk,
                    self.size,
                    &self.bytes,
                )
                .await
            {
                // A capture remains bound to the subscriber present at its start.
                Err(Error::StaleGeneration) => {}
                result => result?,
            }
        }
        self.bytes.clear();
        Ok(())
    }
}

/// Older tmux reads a format over the control stream. psmux lists sessions
/// through separate CLI processes that can be polled alongside the stream.
struct MetadataPoll {
    due: tokio::time::Instant,
    last: Vec<Vec<u8>>,
    /// At most one read-only listing. Dropping the set cancels its worker on detach.
    inventory: JoinSet<Result<Listing>>,
}
impl MetadataPoll {
    async fn next(&mut self) -> Incoming {
        if let Some(result) = self.inventory.join_next().await {
            self.due = tokio::time::Instant::now() + METADATA_POLL;
            Incoming::Inventory(result.unwrap_or(Err(Error::Protocol)))
        } else {
            tokio::time::sleep_until(self.due).await;
            Incoming::Metadata
        }
    }
}
struct Control {
    stream: Stream,
    psmux: Option<crate::local::psmux::Adapter>,
    parser: Parser,
    events: VecDeque<Event>,
    shared: Arc<Shared>,
    size: Size,
    /// The size last requested with `refresh-client -C`; `size` is the last capture's.
    client: Size,
    /// The current window had `client`'s size at the last listing.
    fits: bool,
    /// Attached with `ignore-size`: an automatic reattach must not take the window from
    /// the client in use. The first claim makes the size count again.
    ignoring_size: bool,
    screens: BTreeMap<String, (PaneTarget, Size, String)>,
    capturing: Option<String>,
    /// psmux cannot pause on demand. Preserve output arriving after its capture response.
    capture_live: Option<Vec<Vec<u8>>>,
    dirty: bool,
    paused: HashSet<String>,
    titles: crate::title::Updates,
    metadata: Option<MetadataPoll>,
    /// The server sends `%paste-buffer-changed` (tmux 3.4+, not psmux).
    paste_notifications: bool,
    /// The latest changed paste buffer not fetched yet.
    paste: Option<String>,
}
impl Control {
    async fn next(&mut self) -> Result<Event> {
        loop {
            if let Some(e) = self.events.pop_front() {
                return match &self.psmux {
                    Some(adapter) => adapter.event(e),
                    None => Ok(e),
                };
            }
            let msg = self.stream.wait().await.ok_or(Error::Network)?;
            match msg {
                russh::ChannelMsg::Data { data } => {
                    if let Some(adapter) = &mut self.psmux {
                        self.events
                            .extend(self.parser.feed(&adapter.framing.feed(&data)?)?);
                    } else {
                        self.events.extend(self.parser.feed(&data)?);
                    }
                }
                russh::ChannelMsg::ExitStatus { .. } | russh::ChannelMsg::Close => {
                    return Err(Error::MissingSession);
                }
                _ => {}
            }
        }
    }
    async fn unsolicited(&mut self, e: Event) -> Result<()> {
        match e {
            Event::Output { pane, bytes } => {
                self.titles.reconcile(self.shared.title_scope());
                self.titles.feed(&pane, &bytes);
                if self.capturing.as_ref() == Some(&pane)
                    && let Some(pending) = &mut self.capture_live
                {
                    if pending.iter().map(Vec::len).sum::<usize>() + bytes.len() > 4 * 1024 * 1024 {
                        return Err(Error::Network);
                    }
                    pending.push(bytes);
                    return Ok(());
                }
                if self.capturing.as_ref() != Some(&pane)
                    && let Some((target, size, _)) = self.screens.get(&pane)
                {
                    self.shared
                        .emit_to(target, OutputKind::Live, *size, &bytes)
                        .await?;
                }
            }
            Event::Notification { name, arguments } => {
                if name == "%exit" {
                    return Err(Error::MissingSession);
                }
                if self.psmux.is_none() && self.screens.is_empty() {
                    // The attach notification precedes the first inventory.
                    // Its layout notification can arrive during the first
                    // capture, after the inventory. Don't delay the first key
                    // by another round trip for these two acknowledgements.
                    let state = self.shared.state.lock().unwrap();
                    if state.phase == Phase::Restoring
                        && match name.as_str() {
                            "%session-changed" => {
                                state.pane.is_none()
                                    && state.session.as_deref()
                                        == arguments.split_whitespace().next()
                            }
                            "%layout-change" => {
                                self.capturing.is_some() && state.lists_layout(&arguments)
                            }
                            _ => false,
                        }
                    {
                        return Ok(());
                    }
                }
                if name == "%pause"
                    && let Some(pane) = arguments.split_whitespace().next()
                {
                    self.paused.insert(pane.to_owned());
                }
                // Only record it: this runs inside `reply`, so a command here would take
                // another command's response. The actor fetches it out of band.
                if name == "%paste-buffer-changed"
                    && self.paste_notifications
                    && !arguments.contains(char::REPLACEMENT_CHARACTER)
                    && self.shared.paste_sync_enabled()
                {
                    self.paste = Some(arguments);
                }
                if [
                    "%session-changed",
                    "%sessions-changed",
                    "%session-renamed",
                    "%window-add",
                    "%window-close",
                    "%window-renamed",
                    "%unlinked-window-add",
                    "%unlinked-window-close",
                    "%unlinked-window-renamed",
                    "%layout-change",
                    "%window-pane-changed",
                    "%session-window-changed",
                    "%pane-mode-changed",
                    "%subscription-changed",
                ]
                .contains(&name.as_str())
                {
                    self.dirty = true;
                }
            }
            Event::Response { flags, .. } if flags & 1 == 0 => {}
            Event::Response { .. } => return Err(Error::Protocol),
        }
        Ok(())
    }
    /// The reply to the next command DGL sent.
    async fn response(&mut self) -> Result<Vec<Vec<u8>>> {
        self.reply(true).await
    }
    async fn reply(&mut self, sent: bool) -> Result<Vec<Vec<u8>>> {
        match self.block(sent).await? {
            (true, _) => Err(Error::InvalidArgument),
            (false, lines) => Ok(lines),
        }
    }
    /// The next reply block as (failed, lines).
    async fn block(&mut self, sent: bool) -> Result<(bool, Vec<Vec<u8>>)> {
        // Count time waiting for the peer, not time waiting for a local renderer
        // to ACK output. Unsolicited messages don't reset the response budget.
        let mut remaining = Duration::from_secs(15);
        loop {
            let start = tokio::time::Instant::now();
            let event = tokio::time::timeout(remaining, self.next())
                .await
                .map_err(|_| Error::Network)??;
            remaining = remaining
                .checked_sub(start.elapsed())
                .ok_or(Error::Network)?;
            match event {
                // A command that DGL did not send on this stream, such as a hook's, is
                // framed with flags 0; only flag 1 blocks answer DGL's commands, in order.
                Event::Response { flags, .. } if sent && flags & 1 == 0 => {}
                Event::Response { failed, lines, .. } => return Ok((failed, lines)),
                _ => self.unsolicited(event).await?,
            }
        }
    }
    async fn command(&mut self, op: Operation) -> Result<Vec<Vec<u8>>> {
        self.commands(&[op]).await?.pop().unwrap()
    }
    /// Writes the commands at once and reads their replies in order: one round trip.
    /// Each is its own line, so a failed command (`Err` in its reply) does not stop
    /// the ones after it the way a `;` command list would.
    async fn commands(&mut self, ops: &[Operation]) -> Result<Vec<Result<Vec<Vec<u8>>>>> {
        if self.psmux.is_some() {
            let mut replies = Vec::new();
            for op in ops {
                if let Some(rows) = self.psmux.as_mut().unwrap().listing(op).await? {
                    replies.push(Ok(rows));
                    continue;
                }
                if matches!(
                    op,
                    Operation::CaptureMain { .. }
                        | Operation::Pending { .. }
                        | Operation::Pause { .. }
                        | Operation::CountSize
                        | Operation::MetadataPoll
                ) {
                    replies.push(Ok(Vec::new()));
                    continue;
                }
                if matches!(
                    op,
                    Operation::NewSession { .. }
                        | Operation::RenameSession { .. }
                        | Operation::KillSession { .. }
                        | Operation::NewWindow { .. }
                ) {
                    let (code, _) = self
                        .psmux
                        .as_ref()
                        .unwrap()
                        .transport
                        .execute_tmux(&Command::new(op)?)
                        .await?;
                    replies.push(if code == 0 {
                        Ok(Vec::new())
                    } else {
                        Err(Error::InvalidArgument)
                    });
                    continue;
                }
                if let Operation::RenameWindow { target, .. }
                | Operation::RenamePane { target, .. }
                | Operation::KillWindow { target }
                | Operation::KillPane { target } = op
                {
                    let adapter = self.psmux.as_ref().unwrap();
                    if crate::local::psmux::native(target)?.0 != adapter.session {
                        let (code, _) = adapter.transport.execute_tmux(&Command::new(op)?).await?;
                        replies.push(if code == 0 {
                            Ok(Vec::new())
                        } else {
                            Err(Error::InvalidArgument)
                        });
                        continue;
                    }
                }
                let command = self.psmux.as_ref().unwrap().operation(op)?;
                self.stream
                    .write(format!("{}\n", command.wire).as_bytes())
                    .await?;
                // Only a framed command refusal is local to the operation. Losing
                // the stream must stop the batch, including any remaining sends.
                let mut rows = match self.block(true).await? {
                    (true, lines) if matches!(op, Operation::Send { .. }) => {
                        crate::local::psmux::send_reply(&lines)
                    }
                    (true, _) => Err(Error::InvalidArgument),
                    (false, lines) => Ok(lines),
                };
                if matches!(op, Operation::Capture { .. }) {
                    self.capture_live = Some(Vec::new());
                    rows = rows.map(crate::local::psmux::capture);
                }
                if matches!(op, Operation::Modes { .. })
                    && let Ok(rows) = &mut rows
                    && let Some(row) = rows.first_mut()
                {
                    let mut fields = model::split_record(row, 17)?;
                    fields[2] = "0".into(); // ConPTY captures only the primary buffer.
                    *row = fields.join("|").into_bytes();
                }
                replies.push(rows);
            }
            return Ok(replies);
        }
        let mut wire = String::new();
        for op in ops {
            wire.push_str(&Command::new(op)?.wire);
            wire.push('\n');
        }
        self.stream.write(wire.as_bytes()).await?;
        let mut replies = Vec::with_capacity(ops.len());
        for _ in ops {
            replies.push(match self.response().await {
                Err(Error::InvalidArgument) => Err(Error::InvalidArgument),
                reply => Ok(reply?),
            });
        }
        Ok(replies)
    }
    async fn refresh(&mut self) -> Result<()> {
        self.refresh_after(&[]).await.map(drop)
    }
    /// Runs `ops`, then lists every session, in one round trip. The listing is applied
    /// even if an operation failed; the first failure is returned after it.
    async fn refresh_after(&mut self, ops: &[Operation]) -> Result<Vec<Vec<Vec<u8>>>> {
        // A foreground listing supersedes any older periodic inventory.
        self.cancel_inventory();
        // Clear before reading: notifications received during the queries still
        // require another pass, otherwise a concurrent title change can be lost.
        self.dirty = false;
        // Title output after this point gets its own query even if the listing covers it.
        self.titles.covered_by_refresh();
        let mut all = ops.to_vec();
        all.extend([Operation::Sessions, Operation::Windows, Operation::Panes]);
        let revision = Listing::begin();
        let mut replies = self.commands(&all).await?;
        let lists = replies.split_off(ops.len());
        let [sessions, windows, panes] = <[_; 3]>::try_from(lists).unwrap();
        let remote = model::remote(&sessions?, &windows?, &panes?)?;
        self.apply_listing(Listing { revision, remote });
        replies.into_iter().collect()
    }
    fn apply_listing(&mut self, listing: Listing) {
        let (client, was_fitting) = (self.client, self.fits);
        let mut now_fits = false;
        self.shared.update(|s| {
            listing.publish(s);
            if s.session
                .as_ref()
                .is_some_and(|id| !s.remote.sessions.iter().any(|v| &v.id == id))
            {
                s.phase = Phase::MissingSession;
                s.pane = None;
                s.window = None;
                s.render_targets.clear();
            } else {
                // Window/pane selection is shared with ordinary clients in this session.
                let window = s
                    .remote
                    .windows
                    .iter()
                    .find(|w| Some(&w.session) == s.session.as_ref() && w.active);
                let pane = window
                    .and_then(|w| s.remote.panes.iter().find(|p| p.window == w.id && p.active));
                let next = pane.map(|p| p.id.clone());
                if s.pane != next {
                    s.pane = next;
                    s.generation.pane = s.generation.pane.saturating_add(1);
                }
                s.window = window.map(|w| w.id.clone());
            }
            // Only a change from fitting to not fitting means another client took the
            // window: a window-size policy other than `latest` that keeps it at another
            // size, or a failed claim, must not claim again on every key.
            let fits = s
                .remote
                .windows
                .iter()
                .find(|w| {
                    Some(&w.id) == s.window.as_ref() && Some(&w.session) == s.session.as_ref()
                })
                .is_some_and(|w| w.width == client.columns && w.height == client.rows);
            if fits || s.window.is_none() {
                s.displaced = false;
            } else if was_fitting {
                s.displaced = true;
            }
            now_fits = fits;
        });
        self.fits = now_fits;
    }
    async fn refresh_title(&mut self) -> Result<()> {
        self.titles.reconcile(self.shared.title_scope());
        let Some(scope) = self.titles.begin() else {
            return Ok(());
        };
        self.shared.title_visibility.lock().unwrap().last_start = Some(tokio::time::Instant::now());
        let result = self
            .command(Operation::PaneTitle {
                target: scope.target.pane_id.clone(),
            })
            .await;
        self.titles.finish();
        match result {
            Ok(rows) => self.shared.apply_title(&scope, model::pane_title(&rows)?),
            // A deleted pane is resolved by the normal metadata/screen path.
            Err(Error::InvalidArgument) => self.dirty = true,
            Err(error) => return Err(error),
        }
        Ok(())
    }
    async fn poll_metadata(&mut self) -> Result<()> {
        if let Some(adapter) = &self.psmux {
            let transport = adapter.transport.clone();
            self.metadata
                .as_mut()
                .unwrap()
                .inventory
                .spawn(async move { list(&transport).await });
            return Ok(());
        }
        let value = self.command(Operation::MetadataPoll).await;
        let poll = self.metadata.as_mut().unwrap();
        poll.due = tokio::time::Instant::now() + METADATA_POLL;
        match value {
            Ok(value) if value == poll.last => {}
            Ok(value) => {
                poll.last = value;
                self.dirty = true;
            }
            Err(Error::InvalidArgument) => self.dirty = true,
            Err(error) => return Err(error),
        }
        Ok(())
    }
    fn cancel_inventory(&mut self) {
        if let Some(poll) = &mut self.metadata
            && !poll.inventory.is_empty()
        {
            poll.inventory = JoinSet::new();
            poll.due = tokio::time::Instant::now() + METADATA_POLL;
        }
    }
    async fn finish_inventory(&mut self, result: Result<Listing>) -> Result<()> {
        let listing = result?;
        if self.shared.state.lock().unwrap().remote != listing.remote {
            let before = self.shared.target();
            self.apply_listing(listing);
            self.sync_screens(before, false).await?;
        }
        Ok(())
    }
    async fn refresh_screen_if_needed(&mut self) -> Result<()> {
        self.refresh_screen_after(&[]).await.map(drop)
    }
    /// `refresh_after`, then captures the panes it changed. A failed operation still
    /// leaves the screens in step with the listing before its error is returned.
    async fn refresh_screen_after(&mut self, ops: &[Operation]) -> Result<Vec<Vec<Vec<u8>>>> {
        let before = self.shared.target();
        let result = self.refresh_after(ops).await;
        if result
            .as_ref()
            .is_err_and(|error| *error != Error::InvalidArgument)
        {
            return result;
        }
        self.sync_screens(before, false).await?;
        result
    }
    async fn select_pane(&mut self, id: String) -> Result<()> {
        let state = self.shared.state.lock().unwrap().clone();
        let p = state
            .remote
            .panes
            .iter()
            .find(|p| p.id == id)
            .ok_or(Error::InvalidArgument)?;
        let window = state
            .remote
            .windows
            .iter()
            .find(|w| w.id == p.window && Some(&w.session) == state.session.as_ref())
            .ok_or(Error::InvalidArgument)?;
        let mut ops = vec![
            Operation::SelectWindow {
                target: window.id.clone(),
            },
            Operation::SelectPane { target: id },
        ];
        // `select-window` makes this client the window's latest but tmux resizes it only
        // after the listing below; the client size applies it now, so the listing is not
        // read as another client's takeover. A window that already has this size needs
        // none: `refresh-client -C` would still resize (and redraw) every window.
        if (window.width, window.height) != (self.client.columns, self.client.rows) {
            ops.push(Operation::ClientSize {
                columns: self.client.columns,
                rows: self.client.rows,
            });
        }
        self.refresh_screen_after(&ops).await.map(drop)
    }
    async fn sync_screens(&mut self, before: Option<PaneTarget>, force: bool) -> Result<()> {
        let result = self.sync_visible(before, force).await;
        // A pane can close between the listing and its turn in a multi-pane
        // capture. tmux stops the command group at %error. Re-list once and
        // capture the surviving layout without reissuing the user's operation.
        if result != Err(Error::InvalidArgument) {
            return result;
        }
        let Some(failed) = self.capturing.take() else {
            return result;
        };
        self.capture_live = None;
        // Do not leave an incomplete capture in Restoring if the recovery
        // listing or the next capture also fails.
        let recovery_error = |error| match error {
            Error::InvalidArgument => Error::Protocol,
            error => error,
        };
        self.refresh().await.map_err(recovery_error)?;
        {
            let state = self.shared.state.lock().unwrap();
            if state.phase == Phase::MissingSession {
                return Err(Error::MissingSession);
            }
            if state.remote.panes.iter().any(|p| p.id == failed) {
                // A refusal for a pane that still exists is a real capture failure.
                return Err(Error::Protocol);
            }
        }
        self.sync_visible(None, force).await.map_err(recovery_error)
    }
    async fn sync_visible(&mut self, before: Option<PaneTarget>, force: bool) -> Result<()> {
        let state = self.shared.state.lock().unwrap().clone();
        let mut visible = state
            .remote
            .windows
            .iter()
            .find(|w| {
                Some(&w.id) == state.window.as_ref() && Some(&w.session) == state.session.as_ref()
            })
            .map(|w| {
                state
                    .remote
                    .panes
                    .iter()
                    .filter(|p| p.window == w.id && (!w.zoomed || p.active))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Geometry may be changed by another client as well as our own
        // resize. Only a pure size change can keep keyboard input enabled.
        let resizing = !force
            && state.phase == Phase::Ready
            && before
                .as_ref()
                .zip(state.input_target().as_ref())
                .is_some_and(|(a, b)| a.same_input_destination(b))
            && visible.len() == self.screens.len()
            && visible.iter().all(|p| {
                !self.paused.contains(&p.id)
                    && self
                        .screens
                        .get(&p.id)
                        .is_some_and(|(_, _, mode)| *mode == p.mode)
            });
        let previous_count = self.screens.len();
        self.screens
            .retain(|id, _| visible.iter().any(|p| &p.id == id));
        if self.screens.len() != previous_count {
            self.shared.update(|s| {
                s.render_targets
                    .retain(|id, _| self.screens.contains_key(id))
            });
        }
        visible.retain(|p| {
            let size = Size {
                columns: p.width,
                rows: p.height,
            };
            force
                || self.paused.contains(&p.id)
                || self
                    .screens
                    .get(&p.id)
                    .is_none_or(|(_, old, mode)| *old != size || *mode != p.mode)
        });
        if !visible.is_empty() {
            // Never deliver the rest of this capture to a replacement surface.
            let subscription = self.shared.output.subscription();
            self.cancel_inventory();
            self.shared.update(|s| {
                s.phase = Phase::Restoring;
                s.resizing = resizing;
            });
            // One bounded command group per round trip. Decode and ACK output
            // pane by pane, with the same backpressure as a single capture.
            for group in visible.chunks(4) {
                if self.psmux.is_none() {
                    self.request_captures(group.iter().map(|p| p.id.as_str()))
                        .await?;
                }
                for p in group {
                    self.snapshot_pane(p, subscription).await?;
                }
            }
        }
        self.paused.retain(|id| self.screens.contains_key(id));
        let ready = {
            let current = self.shared.state.lock().unwrap();
            current.pane.is_some() && current.phase != Phase::Ready
        };
        if ready {
            self.shared.phase(Phase::Ready);
        }
        Ok(())
    }
    fn capture_commands(id: &str) -> [Operation; 6] {
        [
            Operation::Pause { target: id.into() },
            Operation::Modes { target: id.into() },
            Operation::CaptureMain { target: id.into() },
            Operation::Capture { target: id.into() },
            Operation::Pending { target: id.into() },
            Operation::Resume { target: id.into() },
        ]
    }
    async fn request_captures<'a>(&mut self, ids: impl Iterator<Item = &'a str>) -> Result<()> {
        // A single tmux command list stops at the first refusal. This leaves
        // no trailing replies ahead of a recovery listing when a pane closes.
        let mut wire = String::new();
        for op in ids.flat_map(Self::capture_commands) {
            if !wire.is_empty() {
                wire.push_str(" ; ");
            }
            wire.push_str(&Command::new(&op)?.wire);
        }
        wire.push('\n');
        self.stream.write(wire.as_bytes()).await
    }
    async fn snapshot_pane(&mut self, pane: &model::RemotePane, subscription: u64) -> Result<()> {
        let id = pane.id.clone();
        self.capturing = Some(id.clone());
        self.capture_live = None;
        if self.psmux.is_some() {
            // ConPTY captures run individually. Consume the real replies
            // first so a refusal cannot leave synthetic blocks in the queue.
            let replies = self
                .commands(&Self::capture_commands(&id))
                .await?
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            for (number, lines) in replies.into_iter().enumerate().rev() {
                self.events.push_front(Event::Response {
                    timestamp: 0,
                    number: number as u64,
                    flags: 1,
                    failed: false,
                    lines,
                });
            }
        }
        self.response().await?;
        let mode = self.response().await?;
        // For a vanished target, display-message returns empty fields and
        // capture-pane reports the actual refusal. Consume that frame first.
        let main = self.response().await?;
        let fields = mode
            .first()
            .ok_or(Error::Protocol)?
            .split(|b| *b == b'|')
            .map(|v| {
                if v.is_empty() {
                    Ok(0)
                } else {
                    std::str::from_utf8(v)
                        .map_err(|_| Error::Protocol)?
                        .parse::<u16>()
                        .map_err(|_| Error::Protocol)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        if fields.len() != 17 {
            return Err(Error::Protocol);
        }
        if fields[15] == 0 || fields[16] == 0 {
            return Err(Error::Protocol);
        }
        self.size = Size {
            columns: fields[15],
            rows: fields[16],
        };
        let target = {
            let s = self.shared.state.lock().unwrap();
            PaneTarget {
                connection: s.handle,
                pane_id: id.clone(),
                generation: Generation {
                    connection: s.generation.connection,
                    pane: 0,
                    size: s.generation.size.checked_add(1).expect("size exhausted"),
                },
            }
        };
        self.screens
            .insert(id.clone(), (target.clone(), self.size, pane.mode.clone()));
        self.shared.update(|s| {
            s.render_targets.insert(id.clone(), target.clone());
            s.generation.size = s.generation.size.checked_add(1).expect("size exhausted");
            // The capture may observe a newer layout than the preceding list query.
            // Keep that baseline so its queued layout notification cannot recapture it.
            if let Some(pane) = s.remote.panes.iter_mut().find(|p| p.id == id) {
                pane.width = self.size.columns;
                pane.height = self.size.rows;
            }
        });
        self.shared
            .emit_to_subscription(subscription, &target, OutputKind::Resize, self.size, &[])
            .await?;
        self.shared
            .emit_to_subscription(
                subscription,
                &target,
                OutputKind::ResetBegin,
                self.size,
                b"\x1bc",
            )
            .await?;
        let mut writer = SnapshotWriter::new(
            self.shared.output.clone(),
            subscription,
            target.clone(),
            self.size,
        );
        if fields[2] == 1 {
            writer.rows(main).await?;
            writer.write(b"\x1b[?1049h").await?;
        }
        let screen = self.response().await?;
        writer.rows(screen).await?;
        let modes = restore_modes(&fields);
        writer.write(modes.as_bytes()).await?;
        for row in self.response().await? {
            writer.write(&crate::protocol::decode(&row, true)?).await?;
        }
        self.response().await?;
        writer.flush().await?;
        self.shared
            .emit_to_subscription(subscription, &target, OutputKind::ResetEnd, self.size, &[])
            .await?;
        self.capturing = None;
        for bytes in self.capture_live.take().unwrap_or_default() {
            self.shared
                .emit_to_subscription(subscription, &target, OutputKind::Live, self.size, &bytes)
                .await?;
        }
        self.paused.remove(&id);
        Ok(())
    }
}
/// Terminal modes that recreate a pane's state after its captured rows, from the
/// `Command::modes` fields. tmux keeps exactly one mouse tracking mode, and
/// `mouse_any_flag` means any of them is on: all-motion is the one that is neither
/// button nor standard. Every tracking mode is reset before the active one is set,
/// because xterm.js turns tracking off for a reset of any of 1000/1002/1003.
fn restore_modes(fields: &[u16]) -> String {
    let mut modes = format!(
        "\x1b[0m\x1b[{};{}r\x1b[{};{}H",
        fields[12] + 1,
        fields[13] + 1,
        fields[1] + 1,
        fields[0] + 1
    );
    for (code, index) in [(25, 3), (1, 4)] {
        modes.push_str(&format!(
            "\x1b[?{code}{}",
            if fields[index] == 1 { 'h' } else { 'l' }
        ));
    }
    modes.push_str("\x1b[?1000l\x1b[?1002l\x1b[?1003l");
    let (any, button, standard) = (fields[6] == 1, fields[7] == 1, fields[8] == 1);
    if button {
        modes.push_str("\x1b[?1002h");
    } else if standard {
        modes.push_str("\x1b[?1000h");
    } else if any {
        modes.push_str("\x1b[?1003h");
    }
    for (code, index) in [(1005, 9), (1006, 10), (2004, 11)] {
        modes.push_str(&format!(
            "\x1b[?{code}{}",
            if fields[index] == 1 { 'h' } else { 'l' }
        ));
    }
    modes.push_str(if fields[5] == 1 { "\x1b=" } else { "\x1b>" });
    modes.push_str(&format!(
        "\x1b[4{}",
        if fields[14] == 1 { 'h' } else { 'l' }
    ));
    modes
}
async fn list(ssh: &Transport) -> Result<Listing> {
    let revision = Listing::begin();
    let bytes = ssh.inventory().await?;
    let rows: Vec<_> = bytes
        .split(|b| *b == b'\n')
        .filter(|s| !s.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    Ok(Listing {
        revision,
        remote: model::inventory(&rows)?,
    })
}
fn resolve_target(
    remote: &RemoteState,
    session: &str,
    window: Option<&str>,
    pane: Option<&str>,
) -> Result<String> {
    if !remote.sessions.iter().any(|s| s.id == session) {
        return Err(Error::InvalidArgument);
    }
    let windows: Vec<_> = remote
        .windows
        .iter()
        .filter(|w| w.session == session && window.is_none_or(|id| id == w.id))
        .collect();
    let candidates: Vec<_> = remote
        .panes
        .iter()
        .filter(|p| windows.iter().any(|w| w.id == p.window) && pane.is_none_or(|id| id == p.id))
        .collect();
    candidates
        .iter()
        .find(|p| {
            p.active
                && windows
                    .iter()
                    .any(|w| w.id == p.window && (window.is_some() || w.active))
        })
        .or_else(|| candidates.first())
        .map(|p| p.id.clone())
        .ok_or(Error::InvalidArgument)
}
async fn attach(
    ssh: &Transport,
    shared: Arc<Shared>,
    id: String,
    size: &mut Size,
    remembered: Option<String>,
    ignore_size: bool,
    requests: &mut Requests<'_>,
) -> Result<Control> {
    shared.update(|s| {
        s.phase = Phase::Restoring;
        s.resizing = false;
        s.error = None;
        s.session = Some(id.clone());
        s.pane = None;
        s.window = None;
        s.displaced = false;
        s.render_targets.clear();
    });
    let stream = ssh.control(&id, ignore_size).await?;
    let mut c = Control {
        stream,
        psmux: if ssh.psmux() {
            Some(crate::local::psmux::Adapter::new(ssh.clone(), &id)?)
        } else {
            None
        },
        parser: Parser::default(),
        events: VecDeque::new(),
        shared,
        size: *size,
        client: *size,
        // An attach makes this client the window's latest, so the first listing that
        // finds another size is not a takeover (see `refresh_after`). An attach that
        // ignores its size leaves the window to the others: that is one.
        fits: ignore_size,
        ignoring_size: ignore_size,
        screens: BTreeMap::new(),
        capturing: None,
        capture_live: None,
        dirty: false,
        paused: HashSet::new(),
        titles: Default::default(),
        metadata: None,
        paste_notifications: !ssh.psmux()
            && crate::command::paste_buffer_notifications(ssh.version()),
        paste: None,
    };
    c.titles
        .set_last_start(c.shared.title_visibility.lock().unwrap().last_start);
    // The attach command itself, given on the command line, is framed with flags 0.
    match c.reply(false).await {
        // -N exits without a frame if the socket disappeared. Re-list before
        // deciding that the requested session has gone away.
        Err(Error::InvalidArgument | Error::MissingSession) => return Err(Error::MissingSession),
        Err(Error::Network) if matches!(ssh, Transport::Local(_)) => {
            if !list(ssh).await?.remote.sessions.iter().any(|s| s.id == id) {
                return Err(Error::MissingSession);
            }
            return Err(Error::Network);
        }
        result => {
            result?;
        }
    }
    // A session click may have created the viewport while attach was in flight.
    requests.initial_size(&c.shared, size);
    c.client = *size;
    let subscribe = !ssh.psmux() && crate::command::safe_subscriptions(ssh.version());
    let setup = [
        Operation::FlowControl,
        // A polled baseline is read before the listing, so later changes are not missed.
        if subscribe {
            Operation::MetadataSubscription
        } else {
            Operation::MetadataPoll
        },
        Operation::ClientSize {
            columns: size.columns,
            rows: size.rows,
        },
    ];
    let mut replies = c.refresh_after(&setup).await?;
    if !subscribe {
        c.metadata = Some(MetadataPoll {
            due: tokio::time::Instant::now() + METADATA_POLL,
            last: replies.swap_remove(1),
            inventory: JoinSet::new(),
        });
    }
    let state = c.shared.state.lock().unwrap().clone();
    let windows: Vec<_> = state
        .remote
        .windows
        .iter()
        .filter(|w| w.session == id)
        .collect();
    let pane = state
        .remote
        .panes
        .iter()
        .find(|p| Some(&p.id) == remembered.as_ref() && windows.iter().any(|w| w.id == p.window))
        .or_else(|| {
            state
                .remote
                .panes
                .iter()
                .find(|p| p.active && windows.iter().any(|w| w.active && w.id == p.window))
        })
        .or_else(|| {
            state
                .remote
                .panes
                .iter()
                .find(|p| windows.iter().any(|w| w.id == p.window))
        })
        .map(|p| p.id.clone());
    if state.phase == Phase::MissingSession {
        return Err(Error::MissingSession);
    } else if pane.is_some() && pane == state.pane {
        // The setup listing is authoritative. Selecting the already active pane
        // would rerun hooks, race other clients and read every session again.
        c.sync_screens(None, false).await?;
    } else if let Some(p) = pane {
        c.select_pane(p).await?;
    } else {
        c.shared.phase(Phase::Selecting)
    }
    Ok(c)
}
// Retry controls have a separate queue so a backoff or an in-flight SSH handshake
// never blocks Stop/Retry behind ordinary terminal requests.
async fn next_retry_control(shared: &Shared, rx: &mut mpsc::Receiver<Request>) -> Request {
    loop {
        let Some(request) = rx.recv().await else {
            return std::future::pending().await;
        };
        let state = shared.state.lock().unwrap().clone();
        let allowed = match request.kind {
            RequestKind::Action(Action::RetryNow) => state.can_retry_now(),
            RequestKind::Action(Action::StopRetrying) => state.can_stop_retrying(),
            _ => false,
        };
        let error = if shared.cancelled.lock().unwrap().contains(&request.id) {
            Some(Error::Cancelled)
        } else if !allowed {
            Some(Error::NotReady)
        } else {
            None
        };
        if let Some(error) = error {
            shared.complete(request, Some(error));
        } else {
            return request;
        }
    }
}
fn apply_retry_control(shared: &Shared, request: Request) -> bool {
    let retry = matches!(request.kind, RequestKind::Action(Action::RetryNow));
    shared.update(|s| {
        s.checking = false;
        if retry {
            s.retry = RetryState {
                attempt: 1,
                connecting: true,
                ..RetryState::default()
            };
            s.phase = Phase::Reconnecting;
            s.error = None;
        } else {
            s.retry.stopped = true;
            s.retry.wait_seconds = None;
            s.retry.connecting = false;
            s.phase = Phase::Failed;
        }
    });
    shared.complete(request, None);
    retry
}
fn schedule_retry(shared: &Shared, error: Error) -> Option<Duration> {
    let mut delay = None;
    shared.update(|s| {
        s.retry.wait_seconds = None;
        s.retry.connecting = false;
        if error == Error::Network && s.retry.attempt < MAX_RETRIES {
            let seconds = if s.retry.attempt == 0 { 0 } else { 1 };
            s.phase = Phase::Reconnecting;
            s.retry.wait_seconds = Some(seconds);
            delay = Some(Duration::from_secs(seconds));
        } else {
            s.phase = match error {
                Error::HostKeyUnknown => Phase::TrustRequired,
                Error::MissingSession => Phase::MissingSession,
                _ => Phase::Failed,
            };
        }
    });
    delay
}
async fn wait_for_retry(
    shared: &Shared,
    rx: &mut mpsc::Receiver<Request>,
    checks: &mut mpsc::Receiver<Request>,
    mut delay: Option<Duration>,
) {
    loop {
        let timer = async {
            if let Some(delay) = delay {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            Some(request) = checks.recv() => {
                let state = shared.state.lock().unwrap().clone();
                let cancelled = shared.cancelled.lock().unwrap().contains(&request.id);
                shared.update(|s| s.checking = false);
                if !cancelled && state.resume_exhausted() {
                    shared.update(|s| s.retry = RetryState::default());
                    delay = schedule_retry(shared, Error::Network);
                }
                shared.complete(request, if cancelled { Some(Error::Cancelled) } else { None });
            }
            request = next_retry_control(shared, rx) => {
                if apply_retry_control(shared, request) { return; }
                delay = None;
            }
            _ = timer => {
                shared.update(|s| {
                    s.retry.attempt += 1;
                    s.retry.wait_seconds = None;
                });
                return;
            }
        }
    }
}
async fn run(
    shared: Arc<Shared>,
    host: HostProfile,
    credential: Credential,
    trusted: Option<String>,
    local: Option<LocalConfig>,
    mut rx: mpsc::Receiver<Request>,
    mut retry_rx: mpsc::Receiver<Request>,
    mut check_rx: mpsc::Receiver<Request>,
) {
    let mut first = true;
    let mut size = Size::default();
    let mut remembered = host.last_pane.clone();
    loop {
        let observed = Arc::new(Mutex::new(None));
        shared.update(|s| {
            s.phase = if first {
                Phase::Connecting
            } else {
                Phase::Reconnecting
            };
            s.retry.connecting = true;
        });
        let reattach = !first;
        first = false;
        let connection = async {
            let (ssh, tmux, diagnostics) = if let Some(config) = &local {
                let local = config.clone().detect().await?;
                let diagnostic = local.diagnostic();
                (Transport::Local(local), true, vec![diagnostic])
            } else {
                let mut ssh =
                    ssh::connect(&host, &credential, trusted.clone(), observed.clone()).await?;
                shared.phase(Phase::Authenticating);
                let tmux = ssh.discover().await?;
                let diagnostics = ssh.diagnostics.clone();
                (Transport::Ssh(Arc::new(ssh)), tmux, diagnostics)
            };
            shared.update(|s| {
                s.error = None;
                s.diagnostics = diagnostics;
            });
            let (checked_tx, mut checked_rx) = mpsc::channel(1);
            let (paste_tx, paste_rx) = mpsc::channel(1);
            let (pasted_tx, mut pasted_rx) = mpsc::channel(1);
            let paste = PasteLane {
                requests: paste_tx,
                results: &mut pasted_rx,
                busy: false,
            };
            // The observer uses a separate exec channel and runs even if output delivery
            // is backpressured or no terminal is subscribed. Dropping this future cancels it.
            let result = tokio::select! {
                result = connected(&ssh, shared.clone(), &mut rx, &mut checked_rx, tmux, &mut size, &mut remembered, reattach, paste) => result,
                _ = fetch_paste_buffers(&ssh, paste_rx, pasted_tx) => unreachable!(),
                result = check_connections(&ssh, shared.clone(), &mut check_rx, checked_tx) => result,
                _ = observe_agents(&ssh, shared.clone(), tmux) => unreachable!(),
                _ = shared.vibe.serve(&ssh, || shared.state.lock().unwrap().clone()), if tmux => unreachable!(),
                _ = end_orphans(&ssh, tmux) => unreachable!(),
            };
            if result == Err(Error::Network) {
                ssh.abort();
            }
            ssh.close().await;
            result
        };
        let result = tokio::select! {
            biased;
            request = next_retry_control(&shared, &mut retry_rx) => Err(request),
            result = connection => Ok(result),
        };
        shared.vibe.disconnect();
        while let Ok(r) = rx.try_recv() {
            shared.complete(r, Some(Error::Cancelled));
        }
        while let Ok(r) = check_rx.try_recv() {
            shared.complete(r, Some(Error::Cancelled));
        }
        shared.update(|s| {
            s.checking = false;
            s.agents.invalidate();
            if let Some(fingerprint) = observed.lock().unwrap().clone() {
                s.fingerprint = Some(fingerprint);
            }
            s.session_list_revision = 0;
            s.generation.connection = s
                .generation
                .connection
                .checked_add(1)
                .expect("connection generation exhausted");
            s.pane = None;
            s.window = None;
            s.displaced = false;
            s.render_targets.clear();
        });
        let delay = match result {
            Err(request) => {
                if apply_retry_control(&shared, request) {
                    continue;
                }
                None
            }
            Ok(result) => {
                let error = result.err().unwrap_or(Error::Closed);
                shared.update(|s| s.error = Some(error));
                schedule_retry(&shared, error)
            }
        };
        // The actor retains host, credentials, trust, session, pane and size while
        // A foreground check can restart a network-exhausted cycle, never a user stop.
        wait_for_retry(&shared, &mut retry_rx, &mut check_rx, delay).await;
    }
}
// This future is polled alongside the terminal actor: neither a tmux response nor
// a full output queue can delay the independent transport probe or its deadline.
async fn check_connections(
    ssh: &Transport,
    shared: Arc<Shared>,
    rx: &mut mpsc::Receiver<Request>,
    tx: mpsc::Sender<Request>,
) -> Result<()> {
    loop {
        let Some(request) = rx.recv().await else {
            return std::future::pending().await;
        };
        if shared.cancelled.lock().unwrap().contains(&request.id) {
            shared.update(|s| s.checking = false);
            shared.complete(request, Some(Error::Cancelled));
            continue;
        }
        if !matches!(
            tokio::time::timeout(CHECK_TIMEOUT, ssh.check()).await,
            Ok(Ok(()))
        ) {
            shared.complete(request, Some(Error::Network));
            return Err(Error::Network);
        }
        tx.send(request).await.map_err(|_| Error::Closed)?;
    }
}
/// How long a helper that never answered (no Python, a failed start) is left to the
/// basic fallback. One that had answered is restarted on the next poll.
const OBSERVER_RETRY: Duration = Duration::from_secs(30);
/// Reads changed paste buffers on their own exec channel, beside the actor rather than in
/// it: russh queues each channel's messages in one slot, so a channel left unread while
/// the actor awaits a control reply would stall the whole session.
async fn fetch_paste_buffers(
    ssh: &Transport,
    mut requests: mpsc::Receiver<PasteRequest>,
    results: mpsc::Sender<PasteResult>,
) {
    while let Some((scope, command)) = requests.recv().await {
        let result = ssh.execute_tmux_limited(&command, MAX_CLIPBOARD_TEXT).await;
        if results.send((scope, result)).await.is_err() {
            break;
        }
    }
    std::future::pending().await
}
/// Best effort, once per connection and beside it; a failure changes nothing.
async fn end_orphans(ssh: &Transport, tmux: bool) {
    if tmux && let Some(ssh) = ssh.as_ssh() {
        let _ = ssh.end_orphans().await;
    }
    std::future::pending().await
}
async fn observe_agents(ssh: &Transport, shared: Arc<Shared>, tmux: bool) {
    let mut cursor = 0u64;
    let mut epoch = String::new();
    let mut server = String::new();
    let mut observation_floor = 0;
    let mut observer: Option<crate::agent::Observer> = None;
    let mut answered = false;
    let mut retry_at: Option<tokio::time::Instant> = None;
    loop {
        let state = shared.state.lock().unwrap().clone();
        // Every session of the server, attached or not: a tab that is not selected, or
        // a session no tab shows, keeps its CLIs and their status in the sidebar.
        if tmux && state.observing_agents() {
            if observer.is_none() && retry_at.is_none_or(|at| tokio::time::Instant::now() >= at) {
                observer = tokio::time::timeout(
                    Duration::from_secs(8),
                    crate::agent::Observer::for_transport(ssh),
                )
                .await
                .ok()
                .and_then(|r| r.ok());
                answered = false;
                if observer.is_none() {
                    retry_at = Some(tokio::time::Instant::now() + OBSERVER_RETRY);
                }
            }
            let mut snapshot = None;
            if let Some(o) = observer.as_mut() {
                match tokio::time::timeout(Duration::from_secs(8), o.poll(cursor, &epoch)).await {
                    // An `{"error"}` reply keeps the helper; only this poll falls back.
                    Ok(Ok(v)) => {
                        answered = true;
                        snapshot = Some(v)
                            .filter(|v| v.get("server").is_some())
                            .and_then(|v| serde_json::from_value::<crate::agent::Snapshot>(v).ok())
                            .filter(|s| s.validate().is_ok());
                    }
                    // Missing Python, an exited helper, or a reply out of step: the basic
                    // fallback serves until the next start attempt.
                    _ => {
                        if let Some(o) = observer.take() {
                            o.close().await;
                        }
                        retry_at =
                            (!answered).then(|| tokio::time::Instant::now() + OBSERVER_RETRY);
                    }
                }
            }
            // A transient helper failure (e.g. a busy event DB) says nothing about
            // any pane. Keep the last full poll up to its original expiry, including
            // its cursor. Basic polls have no server identity or hook events.
            let recent_helper_poll = !state.agents.server.is_empty()
                && state.agents.has_fresh_poll(crate::agent::now_ms());
            if snapshot.is_none() && !recent_helper_poll {
                snapshot = tokio::time::timeout(
                    Duration::from_secs(2),
                    crate::agent::basic_for_transport(ssh),
                )
                .await
                .ok()
                .and_then(|r| r.ok());
            }
            match snapshot {
                Some(mut snapshot) => {
                    if epoch != snapshot.epoch || server != snapshot.server {
                        observation_floor = 0;
                        snapshot.events.clear();
                    }
                    if snapshot.gap {
                        observation_floor = snapshot.cursor;
                        snapshot.events.clear();
                    }
                    snapshot.discard_observations_through(observation_floor);
                    cursor = snapshot.cursor;
                    epoch = snapshot.epoch.clone();
                    server = snapshot.server.clone();
                    snapshot.valid = true;
                    snapshot.observed_at = crate::agent::now_ms();
                    shared.update(|s| s.agents = snapshot);
                }
                None if state.agents.has_fresh_poll(crate::agent::now_ms()) => {}
                None => {
                    shared.update(|s| s.agents.invalidate());
                    cursor = 0;
                    epoch.clear();
                }
            }
        } else {
            shared.update(|s| s.agents.invalidate());
            cursor = 0;
            epoch.clear();
            if let Some(o) = observer.take() {
                o.close().await;
            }
        }
        // One sequential poll per connection, independent of the terminal actor.
        let wait = tokio::time::sleep(Duration::from_secs(2));
        if let Some(o) = observer.as_mut() {
            tokio::select! {
                _ = wait => {}
                _ = o.drain() => {
                    observer.take().unwrap().close().await;
                    retry_at = (!answered).then(|| tokio::time::Instant::now() + OBSERVER_RETRY);
                }
            }
        } else {
            wait.await;
        }
    }
}

/// Keys typed while one is in flight go out together instead of a round trip each.
const INPUT_PIPELINE: usize = 16;
/// Checks an input request before any of it is sent.
fn admit_input(shared: &Shared, r: &Request) -> Result<()> {
    let RequestKind::Input {
        target,
        revision,
        coordinates,
        ..
    } = &r.kind
    else {
        unreachable!()
    };
    if *revision != shared.input_revision.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    if shared.target().is_none_or(|current| {
        !current.same_input_destination(target) || (*coordinates && &current != target)
    }) {
        return Err(Error::StaleGeneration);
    }
    let state = shared.state.lock().unwrap().clone();
    if !state.accepts_input() || (*coordinates && !state.accepts_pointer()) {
        return Err(Error::NotReady);
    }
    if shared.cancelled.lock().unwrap().contains(&r.id) {
        return Err(Error::Cancelled);
    }
    Ok(())
}
/// Checks a partly sent input request before its next chunks.
fn input_continues(shared: &Shared, r: &Request) -> Result<()> {
    let RequestKind::Input {
        target,
        revision,
        coordinates,
        ..
    } = &r.kind
    else {
        unreachable!()
    };
    if !shared.state.lock().unwrap().accepts_input()
        || *revision != shared.input_revision.load(Ordering::SeqCst)
    {
        return Err(Error::NotReady);
    }
    if shared.target().is_none_or(|current| {
        !current.same_input_destination(target) || (*coordinates && &current != target)
    }) {
        return Err(Error::StaleGeneration);
    }
    if shared.cancelled.lock().unwrap().contains(&r.id) {
        return Err(Error::Cancelled);
    }
    Ok(())
}
fn same_input(a: &Request, b: &Request) -> bool {
    match (&a.kind, &b.kind) {
        (
            RequestKind::Input {
                target,
                revision,
                coordinates,
                ..
            },
            RequestKind::Input {
                target: t,
                revision: r,
                coordinates: c,
                ..
            },
        ) => target == t && revision == r && coordinates == c,
        _ => false,
    }
}
/// What remains of a batch after `error` ended it: the requests none of which was written.
struct Unsent {
    requests: Vec<Request>,
    error: Option<Error>,
}
/// Sends the batch's 256-byte `send-keys` chunks in order, up to `INPUT_PIPELINE` per
/// write, checking the target before each write. A request stops at its first failed
/// chunk and is never resent; chunks already written behind it in the same write still run.
/// Each request completes as soon as its last reply is read, so a later write that is
/// dropped or fails cannot report delivered input as lost.
async fn send_input(c: &mut Control, shared: &Shared, batch: Vec<Request>) -> Unsent {
    // psmux sends one command at a time. Re-check cancellation and the target
    // before *each* write and stop on the first refused chunk.
    let pipeline = if c.psmux.is_some() { 1 } else { INPUT_PIPELINE };
    let mut items: Vec<_> = batch.into_iter().map(|r| Some((r, 0, None))).collect();
    let finish = |items: &mut Vec<Option<(Request, usize, Option<Error>)>>| {
        for item in items.iter_mut() {
            let done = item.as_ref().is_some_and(|(r, sent, error)| {
                let RequestKind::Input { bytes, .. } = &r.kind else {
                    unreachable!()
                };
                error.is_some() || *sent == bytes.len()
            });
            if done {
                let (r, _, error) = item.take().unwrap();
                shared.complete(r, error);
            }
        }
    };
    let error = loop {
        let mut ops = Vec::new();
        let mut owners = Vec::new();
        for (i, item) in items.iter_mut().enumerate() {
            let Some((r, sent, error)) = item else {
                continue;
            };
            if ops.len() == pipeline {
                break;
            }
            let RequestKind::Input { target, bytes, .. } = &r.kind else {
                unreachable!()
            };
            let check = if *sent == 0 {
                admit_input(shared, r)
            } else {
                input_continues(shared, r)
            };
            if let Err(e) = check {
                *error = Some(e);
                continue;
            }
            for chunk in bytes[*sent..].chunks(256).take(pipeline - ops.len()) {
                ops.push(Operation::Send {
                    target: target.pane_id.clone(),
                    bytes: chunk.to_vec(),
                });
                owners.push(i);
                *sent += chunk.len();
            }
        }
        if ops.is_empty() {
            finish(&mut items);
            break None;
        }
        match c.commands(&ops).await {
            Ok(replies) => {
                for (i, reply) in owners.into_iter().zip(replies) {
                    if let (Err(e), Some((_, _, error))) = (reply, &mut items[i]) {
                        error.get_or_insert(e);
                    }
                }
                finish(&mut items);
            }
            Err(e) => break Some(e),
        }
    };
    let mut unsent = Unsent {
        requests: Vec::new(),
        error,
    };
    for (r, sent, e) in items.into_iter().flatten() {
        match error {
            Some(_) if e.is_none() && sent == 0 => unsent.requests.push(r),
            // Delivery of the failed write, or of what was left, is unknown.
            _ => shared.complete(r, e.or(error)),
        }
    }
    unsent
}

/// What a connection drives: tmux, with a control client while a session is attached,
/// or a login shell on a host without tmux.
// One value per connection, so the variant sizes do not matter.
#[allow(clippy::large_enum_variant)]
enum Remote {
    Tmux(Option<Control>),
    Shell(Stream),
}
enum Incoming {
    Checked(Request),
    Request(Option<Request>),
    Event(Result<Event>),
    Shell(Option<russh::ChannelMsg>),
    Refresh,
    Title,
    Metadata,
    Inventory(Result<Listing>),
    Visibility,
    Paste(PasteScope, Result<(u32, Vec<u8>)>),
}
/// Requests prefetched during attachment or input batching stay in FIFO order
/// and keep their original permits until the consumer sees a completion.
struct Requests<'a> {
    rx: &'a mut mpsc::Receiver<Request>,
    backlog: VecDeque<Request>,
}
impl Requests<'_> {
    fn initial_size(&mut self, shared: &Shared, size: &mut Size) {
        if !self.backlog.is_empty() {
            return;
        }
        while let Ok(request) = self.rx.try_recv() {
            let snapshot = matches!(request.kind, RequestKind::InitialSnapshot);
            if let RequestKind::Action(Action::Resize { columns, rows }) = request.kind
                && !shared.cancelled.lock().unwrap().contains(&request.id)
            {
                *size = Size { columns, rows };
            }
            self.backlog.push_back(request);
            if !snapshot {
                break;
            }
        }
    }
}
/// One SSH connection serving requests in order until it fails or the client goes away.
struct Actor<'a> {
    ssh: &'a Transport,
    shared: Arc<Shared>,
    remote: Remote,
    size: &'a mut Size,
    remembered: &'a mut Option<String>,
    requests: Requests<'a>,
    /// An automatic reconnect: its attach must not take the window from the client in use.
    reattach: bool,
    /// Paste buffers are read beside the actor (`fetch_paste_buffers`), so a slow or large
    /// buffer neither delays input nor touches the control stream's framing.
    paste: PasteLane<'a>,
}
async fn connected(
    ssh: &Transport,
    shared: Arc<Shared>,
    rx: &mut mpsc::Receiver<Request>,
    checks: &mut mpsc::Receiver<Request>,
    tmux: bool,
    size: &mut Size,
    remembered: &mut Option<String>,
    reattach: bool,
    paste: PasteLane<'_>,
) -> Result<()> {
    let mut requests = Requests {
        rx,
        backlog: VecDeque::new(),
    };
    let remote = if tmux {
        Remote::Tmux(None)
    } else {
        requests.initial_size(&shared, size);
        Remote::Shell(ssh.shell(*size).await?)
    };
    let mut actor = Actor {
        ssh,
        shared,
        remote,
        size,
        remembered,
        requests,
        reattach,
        paste,
    };
    actor.start().await?;
    // A successfully restored connection gets a fresh budget for the next outage.
    actor.shared.update(|s| s.retry = RetryState::default());
    loop {
        actor.serve_changes().await?;
        match actor.next(checks).await {
            Incoming::Request(None) => return Ok(()),
            Incoming::Request(Some(r)) => actor.request(r).await?,
            Incoming::Checked(check) => actor.checked(check).await?,
            Incoming::Shell(message) => actor.shell_output(message).await?,
            Incoming::Refresh | Incoming::Visibility => {}
            Incoming::Paste(scope, result) => {
                actor.paste.busy = false;
                actor.shared.publish_paste(&scope, result);
            }
            incoming @ (Incoming::Title
            | Incoming::Metadata
            | Incoming::Inventory(_)
            | Incoming::Event(_)) => {
                let Remote::Tmux(Some(c)) = &mut actor.remote else {
                    unreachable!("only an attached control client produces these")
                };
                let result = match incoming {
                    Incoming::Title => c.refresh_title().await,
                    Incoming::Metadata => c.poll_metadata().await,
                    Incoming::Inventory(result) => c.finish_inventory(result).await,
                    Incoming::Event(event) => match event {
                        Ok(event) => c.unsolicited(event).await,
                        Err(error) => Err(error),
                    },
                    _ => unreachable!(),
                };
                actor.recover(result).await?;
            }
        }
    }
}
impl Actor<'_> {
    async fn start(&mut self) -> Result<()> {
        match &mut self.remote {
            Remote::Tmux(control) => {
                let session = self.shared.state.lock().unwrap().session.clone();
                // Attach by stable ID. Setup lists the whole server after attachment,
                // so only a missing target or the session browser needs an exec listing.
                if let Some(id) = session
                    .as_ref()
                    .filter(|id| crate::command::target(id, '$').is_ok())
                {
                    let remembered = match self.ssh {
                        Transport::Local(_) => self.remembered.clone(),
                        Transport::Ssh(_) => None,
                    };
                    match attach(
                        self.ssh,
                        self.shared.clone(),
                        id.clone(),
                        self.size,
                        remembered,
                        self.reattach,
                        &mut self.requests,
                    )
                    .await
                    {
                        Ok(c) => {
                            *control = Some(c);
                            return Ok(());
                        }
                        Err(Error::MissingSession) => {}
                        Err(e) => return Err(e),
                    }
                }
                let listing = list(self.ssh).await?;
                self.shared.update(|s| listing.publish(s));
                self.shared.phase(if session.is_some() {
                    Phase::MissingSession
                } else {
                    Phase::Selecting
                });
            }
            Remote::Shell(_) => {
                self.shared.update(|s| {
                    s.phase = Phase::Shell;
                    s.retry = RetryState::default();
                    s.pane = Some("shell".into());
                    s.generation.pane += 1;
                });
                let size = *self.size;
                self.shared.emit(OutputKind::Resize, size, &[]).await?;
                self.shared
                    .emit(OutputKind::ResetBegin, size, b"\x1bc")
                    .await?;
                self.shared.emit(OutputKind::ResetEnd, size, &[]).await?;
            }
        }
        Ok(())
    }
    /// Commands also consume notifications while waiting for their response.
    /// Serve those changes before waiting for another unsolicited event.
    async fn serve_changes(&mut self) -> Result<()> {
        let Remote::Tmux(Some(c)) = &mut self.remote else {
            return Ok(());
        };
        if !c.dirty && c.paused.is_empty() {
            return Ok(());
        }
        let result = async {
            // Adjacent notifications already parsed from one packet can be
            // covered by one list. Keep output and reply ordering intact.
            while matches!(c.events.front(), Some(Event::Notification { .. })) {
                let event = c.next().await?;
                c.unsolicited(event).await?;
            }
            if c.dirty {
                c.refresh_screen_if_needed().await?;
            }
            if !c.paused.is_empty() {
                c.sync_screens(None, false).await?;
            }
            Ok(())
        }
        .await;
        self.recover(result).await
    }
    async fn next(&mut self, checks: &mut mpsc::Receiver<Request>) -> Incoming {
        if let Some(r) = self.requests.backlog.pop_front() {
            return Incoming::Request(Some(r));
        }
        match &mut self.remote {
            Remote::Tmux(Some(c)) => {
                // One fetch at a time; changes meanwhile coalesce to the latest name.
                // While checking or not `Ready`, the name waits for the next turn.
                if !self.paste.busy && c.paste.is_some() {
                    if !self.shared.paste_sync_enabled() {
                        c.paste = None;
                    } else if let Some(scope) = self.shared.paste_scope()
                        && let Some(name) = c.paste.take()
                        && let Ok(command) = Command::save_buffer(&name)
                    {
                        self.paste.busy = self.paste.requests.try_send((scope, command)).is_ok();
                    }
                }
                let pasted = &mut *self.paste.results;
                c.titles.reconcile(self.shared.title_scope());
                let title_deadline = c.titles.deadline();
                // Keep an unfinished listing across input and stream events. A pending
                // title query runs after it, so the older listing cannot undo the title.
                let mut metadata = c.metadata.take();
                let listing = metadata
                    .as_ref()
                    .is_some_and(|poll| !poll.inventory.is_empty());
                let pending_refresh = c.dirty || !c.paused.is_empty();
                // A slow link may receive another change during every refresh.
                // Keep pending user requests eligible instead of starving input.
                let incoming = tokio::select! {
                    Some(check) = checks.recv() => Incoming::Checked(check),
                    r = self.requests.rx.recv() => Incoming::Request(r),
                    e = c.next() => Incoming::Event(e),
                    _ = self.shared.title_changed.notified() => Incoming::Visibility,
                    _ = async {
                        match title_deadline {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    }, if !listing => Incoming::Title,
                    event = async {
                        match &mut metadata {
                            Some(poll) => poll.next().await,
                            None => std::future::pending().await,
                        }
                    } => event,
                    Some((scope, result)) = pasted.recv() => Incoming::Paste(scope, result),
                    _ = std::future::ready(()), if pending_refresh => Incoming::Refresh,
                };
                c.metadata = metadata;
                incoming
            }
            Remote::Shell(sh) => tokio::select! {
                Some(check) = checks.recv() => Incoming::Checked(check),
                r = self.requests.rx.recv() => Incoming::Request(r),
                m = sh.wait() => Incoming::Shell(m),
            },
            Remote::Tmux(None) => tokio::select! {
                Some(check) = checks.recv() => Incoming::Checked(check),
                r = self.requests.rx.recv() => Incoming::Request(r),
            },
        }
    }
    /// A vanished tmux session leaves the connection up but detached.
    async fn recover(&mut self, result: Result<()>) -> Result<()> {
        if result == Err(Error::MissingSession) {
            self.missing_session().await
        } else {
            result
        }
    }
    /// After a request was completed with `error`: a vanished session detaches, a lost or
    /// confused transport ends the connection, and anything else was the request's own.
    async fn after_request(&mut self, error: Option<Error>) -> Result<()> {
        match error {
            Some(Error::MissingSession) => self.missing_session().await,
            Some(error @ (Error::Network | Error::Protocol)) => Err(error),
            _ => Ok(()),
        }
    }
    async fn missing_session(&mut self) -> Result<()> {
        if let Remote::Tmux(control) = &mut self.remote
            && let Some(c) = control.take()
        {
            let _ = c.stream.close().await;
        }
        let listing = list(self.ssh).await?;
        self.shared.update(|s| {
            listing.publish(s);
            s.window = None;
            s.displaced = false;
            s.render_targets.clear();
            s.phase = Phase::MissingSession;
            s.error = Some(Error::MissingSession);
            s.pane = None;
            s.generation.pane = s.generation.pane.saturating_add(1);
        });
        Ok(())
    }
    /// A check that reached the server; the connection's generation cannot have changed
    /// since, as it only changes after this actor ends.
    async fn checked(&mut self, check: Request) -> Result<()> {
        let result = if self.shared.cancelled.lock().unwrap().contains(&check.id) {
            Err(Error::Cancelled)
        } else {
            match &mut self.remote {
                // A healthy resume keeps the existing renderer and stream.
                // Only changed/paused panes need a fresh capture.
                Remote::Tmux(Some(c)) => c.refresh_screen_if_needed().await,
                Remote::Tmux(None) => list(self.ssh)
                    .await
                    .map(|listing| self.shared.update(|s| listing.publish(s))),
                Remote::Shell(_) => Ok(()),
            }
        };
        let error = result.err();
        self.shared.complete(check, error);
        self.after_request(error).await?;
        self.shared.update(|s| s.checking = false);
        Ok(())
    }
    async fn shell_output(&mut self, message: Option<russh::ChannelMsg>) -> Result<()> {
        match message {
            Some(russh::ChannelMsg::Data { data }) => {
                self.shared.emit(OutputKind::Live, *self.size, &data).await
            }
            None | Some(russh::ChannelMsg::Close | russh::ChannelMsg::ExitStatus { .. }) => {
                Err(Error::Network)
            }
            Some(_) => Ok(()),
        }
    }
    async fn request(&mut self, r: Request) -> Result<()> {
        if self.shared.cancelled.lock().unwrap().contains(&r.id) {
            self.shared.complete(r, Some(Error::Cancelled));
            return Ok(());
        }
        if let (RequestKind::Input { .. }, Remote::Tmux(Some(c))) = (&r.kind, &mut self.remote) {
            let mut batch = vec![r];
            while self.requests.backlog.is_empty() && batch.len() < INPUT_PIPELINE {
                match self.requests.rx.try_recv() {
                    Ok(next) if same_input(&batch[0], &next) => batch.push(next),
                    Ok(next) => {
                        self.requests.backlog.push_back(next);
                        break;
                    }
                    Err(_) => break,
                }
            }
            let unsent = send_input(c, &self.shared, batch).await;
            for r in unsent.requests.into_iter().rev() {
                self.requests.backlog.push_front(r);
            }
            return self.after_request(unsent.error).await;
        }
        let result = match &r.kind {
            RequestKind::InitialSnapshot => Ok(None),
            RequestKind::Input { bytes, .. } => self.shell_input(&r, bytes).await.map(|()| None),
            RequestKind::Session { generation, .. }
                if *generation != self.shared.state.lock().unwrap().generation.connection =>
            {
                Err(Error::StaleGeneration)
            }
            RequestKind::Session { action, .. } | RequestKind::Action(action) => {
                self.action(action).await
            }
        };
        let (value, error) = match result {
            Ok(value) => (value, None),
            Err(error) => (None, Some(error)),
        };
        if error.is_some() {
            self.shared.update(|s| s.resizing = false);
        }
        self.shared.complete_with(r, error, value);
        self.after_request(error).await
    }
    /// tmux input goes through `send_input`; this is the shell's, or none at all.
    async fn shell_input(&mut self, r: &Request, bytes: &[u8]) -> Result<()> {
        admit_input(&self.shared, r)?;
        let Remote::Shell(sh) = &self.remote else {
            return Err(Error::NotReady);
        };
        sh.write(bytes).await
    }
    async fn action(&mut self, action: &Action) -> Result<Option<String>> {
        match action {
            Action::RetryNow | Action::StopRetrying | Action::CheckConnection => {
                Err(Error::NotReady)
            }
            Action::SelectSession { id } => self.attach_session(id.clone(), None).await,
            Action::SelectTarget {
                session,
                window,
                pane,
            } => {
                self.select_target(session, window.as_deref(), pane.as_deref())
                    .await
            }
            Action::SelectPane { id } => {
                let Remote::Tmux(Some(c)) = &mut self.remote else {
                    return Err(Error::NotReady);
                };
                c.select_pane(id.clone()).await?;
                *self.remembered = Some(id.clone());
                Ok(())
            }
            Action::PresetDirectory {
                session,
                generation,
            } => {
                self.check_preset_generation(*generation)?;
                let (code, bytes) = self
                    .ssh
                    .execute_tmux(&Command::session_directory(session)?)
                    .await?;
                let raw = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
                let raw = if self.ssh.psmux() {
                    raw.strip_suffix(b"\r").unwrap_or(raw)
                } else {
                    raw
                };
                let path = std::str::from_utf8(raw).map_err(|_| Error::InvalidArgument)?;
                if code != 0 || path.is_empty() {
                    return Err(Error::InvalidArgument);
                }
                crate::command::validate_preset("cwd", path)?;
                return Ok(Some(path.into()));
            }
            Action::ProjectTerminal {
                name,
                directory,
                generation,
            }
            | Action::OpenPreset {
                name,
                directory,
                generation,
            } => {
                self.check_preset_generation(*generation)?;
                let mut listing = list(self.ssh).await?;
                let find = |listing: &Listing| {
                    listing
                        .remote
                        .sessions
                        .iter()
                        .find(|s| s.name == *name)
                        .map(|s| s.id.clone())
                };
                let id = if let Some(id) = find(&listing) {
                    id
                } else {
                    self.ssh.check_directory(directory).await?;
                    self.check_preset_generation(*generation)?;
                    // A competing client's create may win. Only the exact name can satisfy this request.
                    self.ssh.create_preset(name, directory).await?;
                    listing = list(self.ssh).await?;
                    find(&listing).ok_or(Error::InvalidArgument)?
                };
                self.shared.update(|s| listing.publish(s));
                if matches!(action, Action::ProjectTerminal { .. }) {
                    self.check_preset_generation(*generation)?;
                    return self.attach_session(id, None).await.map(|()| None);
                }
                return Ok(Some(id));
            }
            Action::Manage { operation } => self.manage(operation).await,
            Action::AgentSetup {
                operation,
                token,
                status,
                status_agents,
                change_agents,
            } => {
                let args = crate::agent::selected_setup_args(
                    operation,
                    token.as_deref(),
                    *status,
                    status_agents,
                    change_agents,
                );
                let result = crate::agent::setup(self.ssh, &args).await.unwrap_or_else(
                    |error| serde_json::json!({"error": crate::agent::setup_error(&error)}),
                );
                self.shared.update(|s| s.agent_setup = Some(result));
                Ok(())
            }
            Action::Refresh => match &mut self.remote {
                Remote::Tmux(Some(c)) => c.refresh_screen_if_needed().await,
                Remote::Tmux(None) => {
                    let listing = list(self.ssh).await?;
                    self.shared.update(|s| listing.publish(s));
                    Ok(())
                }
                Remote::Shell(_) => Ok(()),
            },
            Action::Snapshot => match &mut self.remote {
                Remote::Tmux(Some(c)) => c.sync_screens(None, true).await,
                _ => Ok(()),
            },
            Action::Resize { columns, rows } => self.resize(*columns, *rows).await,
            Action::ClaimSize { force } => match &mut self.remote {
                Remote::Tmux(Some(c)) if *force || self.shared.state.lock().unwrap().displaced => {
                    // One claim per takeover: if the window keeps another size anyway
                    // (a policy other than `latest`), later input does not claim again.
                    self.shared.update(|s| s.displaced = false);
                    // `select-window` only marks the window for a resize after the listing;
                    // the client size applies it in this round trip, so the new grid is
                    // captured as a resize and keyboard input stays admitted.
                    let mut ops = vec![
                        Operation::ClaimSize,
                        Operation::ClientSize {
                            columns: c.client.columns,
                            rows: c.client.rows,
                        },
                    ];
                    if c.ignoring_size {
                        ops.insert(0, Operation::CountSize);
                    }
                    let result = c.refresh_screen_after(&ops).await;
                    if result.is_ok() {
                        c.ignoring_size = false;
                    }
                    result.map(drop)
                }
                Remote::Tmux(Some(_)) => Ok(()),
                _ => Err(Error::NotReady),
            },
        }
        .map(|()| None)
    }
    fn check_preset_generation(&self, generation: u64) -> Result<()> {
        let state = self.shared.state.lock().unwrap();
        if state.generation.connection != generation {
            return Err(Error::StaleGeneration);
        }
        if !state.browses_sessions() || state.checking {
            return Err(Error::NotReady);
        }
        Ok(())
    }
    /// Replaces any control client with one attached to `session`.
    async fn attach_session(&mut self, session: String, pane: Option<String>) -> Result<()> {
        let Remote::Tmux(control) = &mut self.remote else {
            return Err(Error::NotReady);
        };
        if let Some(c) = control.take() {
            let _ = c.stream.close().await;
        }
        // Choosing a session is a use of this client: it takes the window.
        *control = Some(
            attach(
                self.ssh,
                self.shared.clone(),
                session,
                self.size,
                pane,
                false,
                &mut self.requests,
            )
            .await?,
        );
        Ok(())
    }
    async fn select_target(
        &mut self,
        session: &str,
        window: Option<&str>,
        pane: Option<&str>,
    ) -> Result<()> {
        let Remote::Tmux(control) = &mut self.remote else {
            return Err(Error::NotReady);
        };
        // A listed session with no requested child can be validated directly by
        // attach. Never turn an explicit window/pane into an unqualified selection.
        if control.is_none()
            && window.is_none()
            && pane.is_none()
            && self
                .shared
                .state
                .lock()
                .unwrap()
                .remote
                .sessions
                .iter()
                .any(|s| s.id == session)
        {
            self.attach_session(session.to_owned(), None).await?;
            *self.remembered = self.shared.state.lock().unwrap().pane.clone();
            return Ok(());
        }
        let selected = if let Some(c) = control.as_mut() {
            // The attached client already lists every session.
            c.refresh().await?;
            let state = self.shared.state.lock().unwrap().clone();
            resolve_target(&state.remote, session, window, pane)
                // The refresh may have moved the active pane.
                .inspect_err(|_| c.dirty = true)?
        } else {
            let listing = list(self.ssh).await?;
            let selected = resolve_target(&listing.remote, session, window, pane);
            // Even a rejected click on a stale row supplies a new inventory.
            self.shared.update(|s| listing.publish(s));
            selected?
        };
        let current = self.shared.state.lock().unwrap().session.clone();
        if let Some(c) = control
            .as_mut()
            .filter(|_| current.as_deref() == Some(session))
        {
            if self.shared.state.lock().unwrap().pane.as_ref() == Some(&selected) {
                c.sync_screens(None, false).await?;
            } else {
                c.select_pane(selected.clone()).await?;
            }
        } else {
            self.attach_session(session.to_owned(), Some(selected.clone()))
                .await?;
        }
        *self.remembered = Some(selected);
        Ok(())
    }
    async fn manage(&mut self, operation: &Operation) -> Result<()> {
        let c = match &mut self.remote {
            Remote::Tmux(Some(c)) => c,
            // Without an attached session only session-independent operations run.
            Remote::Tmux(None) => {
                if !matches!(
                    operation,
                    Operation::NewSession { .. }
                        | Operation::NewWindow { .. }
                        | Operation::RenameSession { .. }
                        | Operation::RenameWindow { .. }
                        | Operation::RenamePane { .. }
                        | Operation::KillSession { .. }
                        | Operation::KillWindow { .. }
                        | Operation::KillPane { .. }
                ) {
                    return Err(Error::NotReady);
                }
                let (code, _) = self.ssh.execute_tmux(&Command::new(operation)?).await?;
                if code != 0 {
                    return Err(Error::InvalidArgument);
                }
                let listing = list(self.ssh).await?;
                self.shared.update(|s| listing.publish(s));
                return Ok(());
            }
            Remote::Shell(_) => return Err(Error::NotReady),
        };
        // Directional selection starts at this connection's displayed pane.
        // Other connections keep their own PaneTarget, even in the same tmux window.
        let selected_window = match operation {
            Operation::FocusPane { target, .. } | Operation::Split { target, .. } => {
                let state = self.shared.state.lock().unwrap().clone();
                if state.pane.as_ref() != Some(target) {
                    return Err(Error::StaleGeneration);
                }
                Some(
                    state
                        .remote
                        .panes
                        .iter()
                        .find(|p| &p.id == target)
                        .ok_or(Error::InvalidArgument)?
                        .window
                        .clone(),
                )
            }
            Operation::SelectWindow { target } => Some(target.clone()),
            _ => None,
        };
        if let Operation::SelectPane { target } = operation {
            return c.select_pane(target.clone()).await;
        }
        c.refresh_screen_after(std::slice::from_ref(operation))
            .await?;
        if let Some(window) = selected_window {
            let remote = self.shared.state.lock().unwrap().remote.clone();
            let pane = remote
                .panes
                .iter()
                .find(|p| p.window == window && p.active)
                .ok_or(Error::InvalidArgument)?
                .id
                .clone();
            c.select_pane(pane.clone()).await?;
            *self.remembered = Some(pane);
        }
        Ok(())
    }
    async fn resize(&mut self, columns: u16, rows: u16) -> Result<()> {
        let next = Size::new(columns, rows)?;
        if next == *self.size {
            return Ok(());
        }
        // Retain the requested viewport even if transport fails below;
        // the next attachment must start at the latest dimensions.
        *self.size = next;
        match &mut self.remote {
            Remote::Shell(sh) => {
                sh.window_change(columns.into(), rows.into(), 0, 0)
                    .await
                    .map_err(|_| Error::Network)?;
                self.shared.update(|s| s.generation.size += 1);
                self.shared.emit(OutputKind::Resize, next, &[]).await
            }
            Remote::Tmux(Some(c)) => {
                c.client = next;
                // After an automatic reattach that no other client has taken the window
                // from, this client's own resizes must count: tmux ignores a flagged
                // client while any unflagged one is attached anywhere on the server.
                let count = c.ignoring_size && c.fits;
                let mut ops = vec![Operation::ClientSize { columns, rows }];
                if count {
                    ops.insert(0, Operation::CountSize);
                }
                let result = c.refresh_screen_after(&ops).await;
                if count && result.is_ok() {
                    c.ignoring_size = false;
                }
                result.map(drop)
            }
            Remote::Tmux(None) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn stalled_control(window: u32) -> (crate::ssh::tests::Fixture, ssh::Ssh, Control) {
        let fixture = crate::ssh::tests::Fixture::new(window, 32, true, false).await;
        let ssh = fixture.connect().await;
        let stream = ssh.shell(Size::default()).await.unwrap();
        // Reuse the actor's real state, without running a second actor against it.
        let c = Connection::start(host(1), Credential::default(), None);
        c.close();
        c.join().await;
        c.shared.update(|s| {
            s.phase = Phase::Ready;
            s.pane = Some("%34".into());
            s.retry = RetryState::default();
        });
        let control = Control {
            stream: stream.into(),
            psmux: None,
            parser: Parser::default(),
            events: VecDeque::new(),
            shared: c.shared.clone(),
            size: Size::default(),
            client: Size::default(),
            fits: true,
            ignoring_size: false,
            screens: BTreeMap::new(),
            capturing: None,
            capture_live: None,
            dirty: false,
            paused: HashSet::new(),
            titles: Default::default(),
            metadata: None,
            paste_notifications: true,
            paste: None,
        };
        (fixture, ssh, control)
    }

    #[tokio::test]
    async fn a_full_renderer_queue_does_not_expire_a_received_tmux_reply() {
        let (_fixture, ssh, mut control) = stalled_control(32).await;
        let output = Arc::new(OutputQueue::default());
        Arc::get_mut(&mut control.shared).unwrap().output = output.clone();
        let target = control.shared.target().unwrap();
        let sub = output.subscribe().unwrap();
        for _ in 0..crate::flow::MAX_EVENTS {
            output
                .try_push(
                    sub,
                    target.clone(),
                    OutputKind::Live,
                    Size::default(),
                    Vec::new(),
                )
                .unwrap();
        }
        let pane = target.pane_id.clone();
        control
            .screens
            .insert(pane.clone(), (target, Size::default(), String::new()));
        control.events.extend([
            Event::Output {
                pane,
                bytes: b"live".to_vec(),
            },
            Event::Response {
                timestamp: 0,
                number: 1,
                flags: 1,
                lines: vec![b"ok".to_vec()],
                failed: false,
            },
        ]);
        tokio::time::pause();
        let ack = async {
            tokio::time::advance(Duration::from_secs(20)).await;
            tokio::task::yield_now().await;
            let event = output.poll(sub).unwrap().unwrap();
            output.ack(sub, event.sequence).unwrap();
        };
        let (reply, _) = tokio::join!(biased; control.response(), ack);
        assert_eq!(reply.unwrap(), [b"ok".to_vec()]);
        assert_eq!(output.metrics(), (4, crate::flow::MAX_EVENTS));
        tokio::time::resume();
        ssh.abort();
        ssh.close().await;
    }

    #[tokio::test]
    async fn tmux_failed_and_partial_writes_complete_input_without_returning_it_for_replay() {
        for window in [0, 32] {
            let (_fixture, ssh, mut control) = stalled_control(window).await;
            let shared = control.shared.clone();
            let target = shared.target().unwrap();
            let make_request = |id| Request {
                id,
                kind: RequestKind::Input {
                    target: target.clone(),
                    bytes: vec![b'x'; 4096],
                    revision: shared.input_revision.load(Ordering::SeqCst),
                    coordinates: false,
                },
                permit: None,
                owner: Arc::downgrade(&shared),
            };
            let unsent = tokio::time::timeout(
                Duration::from_secs(18),
                send_input(&mut control, &shared, vec![make_request(1)]),
            )
            .await
            .unwrap();
            assert_eq!(unsent.error, Some(Error::Network));
            assert!(
                unsent.requests.is_empty(),
                "delivery is unknown; never enqueue it again"
            );
            {
                let results = shared.results.lock().unwrap();
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].0.outcome, CompletionOutcome::TransportLost);
                assert_eq!(results[0].0.error, Some(Error::Network));
            }
            shared.phase(Phase::Reconnecting);
            assert_eq!(admit_input(&shared, &make_request(2)), Err(Error::NotReady));
            shared.update(|s| {
                s.phase = Phase::Ready;
                s.generation.connection += 1;
            });
            assert_eq!(
                admit_input(&shared, &make_request(3)),
                Err(Error::StaleGeneration)
            );
            ssh.abort();
            ssh.close().await;
        }
    }

    #[tokio::test]
    async fn tmux_capture_request_write_is_bounded() {
        let (_fixture, ssh, mut control) = stalled_control(0).await;
        let result = tokio::time::timeout(
            Duration::from_secs(18),
            control.request_captures(std::iter::once("%34")),
        )
        .await
        .unwrap();
        assert_eq!(result, Err(Error::Network));
        ssh.abort();
        ssh.close().await;
    }

    fn snapshot_writer() -> (Arc<OutputQueue>, SnapshotWriter) {
        let output = Arc::new(OutputQueue::default());
        let id = output.subscribe().unwrap();
        let target = PaneTarget {
            connection: 1,
            pane_id: "%1".into(),
            generation: Generation {
                connection: 1,
                pane: 0,
                size: 1,
            },
        };
        let writer = SnapshotWriter::new(output.clone(), id, target, Size::default());
        (output, writer)
    }
    #[test]
    fn restored_modes_keep_the_single_tmux_mouse_mode() {
        // tmux 3.7c flags: 1000 any+standard, 1002 any+button, 1003 any only.
        let fields = |any, button, standard, sgr| {
            let mut f = vec![0u16; 17];
            (f[6], f[7], f[8], f[10]) = (any, button, standard, sgr);
            f
        };
        let reset = "\x1b[?1000l\x1b[?1002l\x1b[?1003l";
        for (any, button, standard, set) in [
            (0, 0, 0, ""),
            (1, 0, 1, "\x1b[?1000h"),
            (1, 1, 0, "\x1b[?1002h"),
            (1, 0, 0, "\x1b[?1003h"),
        ] {
            for sgr in [0, 1] {
                let modes = restore_modes(&fields(any, button, standard, sgr));
                let mouse = format!(
                    "{reset}{set}\x1b[?1005l\x1b[?1006{}",
                    if sgr == 1 { 'h' } else { 'l' }
                );
                assert!(modes.contains(&mouse), "{modes:?}");
                // Nothing after the active mode may reset tracking again.
                let tail = &modes[modes.find(&mouse).unwrap() + mouse.len()..];
                assert!(!tail.contains("\x1b[?100"), "{tail:?}");
            }
        }
        assert_eq!(
            restore_modes(&fields(0, 0, 0, 0)),
            "\x1b[0m\x1b[1;1r\x1b[1;1H\x1b[?25l\x1b[?1l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?2004l\x1b>\x1b[4l"
        );
    }
    #[tokio::test]
    async fn snapshot_batches_preserve_main_alternate_modes_and_pending_bytes() {
        let (output, mut writer) = snapshot_writer();
        let mut expected = Vec::new();
        for alternate in [false, true] {
            if alternate {
                writer.write(b"\x1b[?1049h").await.unwrap();
                expected.extend_from_slice(b"\x1b[?1049h");
            }
            let mut rows = Vec::new();
            for i in 1..=40 {
                rows.push("한글😀\\\\shell or TUI".as_bytes().to_vec());
                expected.extend_from_slice(format!("\x1b[{i};1H한글😀\\shell or TUI").as_bytes());
            }
            writer.rows(rows).await.unwrap();
        }
        let suffix = b"\x1b[0m\x1b[1;40r\x1b[5;10H\x1b[?2004h\x1b[38;2;";
        writer.write(suffix).await.unwrap();
        expected.extend_from_slice(suffix);
        assert_eq!(
            output.metrics(),
            (0, 0),
            "Small rows share one renderer write"
        );
        writer.flush().await.unwrap();
        let event = output.poll(writer.subscription).unwrap().unwrap();
        assert_eq!(event.kind, OutputKind::ResetChunk);
        assert_eq!(event.bytes, expected);
        assert!(output.poll(writer.subscription).unwrap().is_none());
        assert_eq!(
            output.metrics(),
            (expected.len(), 1),
            "Payload stays charged until renderer ACK"
        );
        output.ack(writer.subscription, event.sequence).unwrap();
        assert_eq!(output.metrics(), (0, 0));
    }
    #[tokio::test]
    async fn snapshot_batches_split_at_limit_without_losing_utf8_or_escape_bytes() {
        let (output, mut writer) = snapshot_writer();
        let mut bytes = vec![b'a'; MAX_BATCH - 1];
        bytes.extend_from_slice("한글😀\x1b[?1049h".as_bytes());
        bytes.extend_from_slice(&vec![b'b'; MAX_BATCH]);
        writer.write(&bytes).await.unwrap();
        writer.flush().await.unwrap();
        writer.flush().await.unwrap();
        let mut restored = Vec::new();
        let mut writes = 0;
        while let Some(event) = output.poll(writer.subscription).unwrap() {
            assert!(!event.bytes.is_empty() && event.bytes.len() <= MAX_BATCH);
            restored.extend_from_slice(&event.bytes);
            output.ack(writer.subscription, event.sequence).unwrap();
            writes += 1;
        }
        assert_eq!(restored, bytes);
        assert_eq!(writes, bytes.len().div_ceil(MAX_BATCH));
        assert_eq!(writer.bytes.capacity(), MAX_BATCH);
        assert_eq!(output.metrics(), (0, 0));
    }
    #[tokio::test]
    async fn snapshot_batch_backpressure_is_released_by_unsubscribe_without_leaking_to_successor() {
        let (output, mut writer) = snapshot_writer();
        let id = writer.subscription;
        for _ in 0..crate::flow::MAX_OUTPUT / MAX_BATCH {
            writer.write(&vec![b'x'; MAX_BATCH]).await.unwrap();
        }
        let task = tokio::spawn(async move { writer.write(&vec![b'y'; MAX_BATCH]).await });
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        output.unsubscribe(id);
        let next = output.subscribe().unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(output.poll(next).unwrap().is_none());
        assert_eq!(output.metrics(), (0, 0));
    }
    #[tokio::test]
    async fn startup_layout_acknowledgement_must_match_the_session_layout_and_flags() {
        let c = Connection::start(host(1), Credential::default(), None);
        c.shared.update(|s| {
            s.remote.windows = model::windows(&[
                b"$12|@1|w|1|layout|0|80|24|0|visible".to_vec(),
                b"$99|@2|w|1|layout|0|80|24|0|visible".to_vec(),
            ])
            .unwrap();
        });
        let state = c.state();
        assert!(state.lists_layout("@1 layout visible *"));
        for changed in [
            "@2 layout visible *",
            "@1 split visible *",
            "@1 layout zoomed *Z",
            "@1 layout visible *Z",
            "@1 layout visible -",
            "@1 layout",
            "@1 layout visible * extra",
        ] {
            assert!(!state.lists_layout(changed), "{changed}");
        }
        c.close();
        c.join().await;
    }
    fn host(port: u16) -> HostProfile {
        HostProfile {
            id: "retry-fixture".into(),
            alias: "retry-fixture".into(),
            hostname: "127.0.0.1".into(),
            port,
            username: "fixture".into(),
            auth: model::AuthKind::Password,
            credential_ref: "fixture".into(),
            favorite: false,
            last_connected: 0,
            last_session: Some("$12".into()),
            last_pane: Some("%34".into()),
        }
    }
    #[tokio::test]
    async fn session_browsing_is_exactly_the_settled_tmux_phases() {
        let c = Connection::start(host(1), Credential::default(), None);
        let mut s = (*c.state()).clone();
        c.close();
        use Phase::*;
        for phase in [
            Connecting,
            TrustRequired,
            Authenticating,
            Selecting,
            Restoring,
            Ready,
            Reconnecting,
            MissingSession,
            Failed,
            Shell,
            Closed,
        ] {
            let expected = matches!(phase, Selecting | Ready | MissingSession);
            s.phase = phase.clone();
            assert_eq!(s.browses_sessions(), expected, "{phase:?}");
        }
    }
    #[tokio::test]
    async fn immediate_reconnect_keeps_progress_without_an_extra_failure_banner() {
        let c = Connection::start(host(1), Credential::default(), None);
        let mut state = (*c.state()).clone();
        c.close();
        c.join().await;
        state.phase = Phase::Reconnecting;
        state.error = Some(Error::Network);
        state.retry.wait_seconds = Some(0);
        assert!(!state.derived().network_notice && !state.accepts_input());
        state.retry.attempt = 1;
        state.retry.wait_seconds = None;
        assert!(!state.network_notice() && state.retry_message().is_some());
        state.retry.wait_seconds = Some(1);
        assert!(state.network_notice());
        state.retry.attempt = 2;
        state.retry.wait_seconds = None;
        assert!(state.network_notice());
        state.phase = Phase::Failed;
        assert!(state.derived().network_notice);
        state.retry.stopped = true;
        assert!(!state.network_notice());
        state.retry.stopped = false;
        state.error = Some(Error::Authentication);
        assert!(!state.network_notice());
    }
    #[tokio::test]
    async fn retry_controls_hide_during_a_check_that_still_admits_retry() {
        let c = Connection::start(host(1), Credential::default(), None);
        let mut s = (*c.state()).clone();
        c.close();
        s.phase = Phase::Failed;
        s.error = Some(Error::Network);
        s.retry.attempt = MAX_RETRIES;
        let failed = s.derived();
        assert!(failed.retry_available && failed.retry_exhausted && !failed.reconnecting);
        assert!(s.offers_retry() && failed.retry_message.is_some());
        // A check after exhausted retries still counts as a retry cycle for menus and guards.
        s.checking = true;
        assert!(s.can_retry_now() && s.can_stop_retrying());
        assert!(s.derived().retry_available && !s.offers_retry() && !s.accepts_input());
        s.checking = false;
        s.phase = Phase::Restoring;
        s.error = None;
        s.retry.connecting = true;
        let reattach = s.derived();
        assert!(reattach.reconnecting && reattach.retry_available && !reattach.retry_exhausted);
        s.retry.connecting = false;
        s.resizing = true;
        assert!(s.accepts_input() && !s.accepts_pointer() && !s.derived().retry_available);
        s.render_targets.insert(
            "%34".into(),
            crate::flow::PaneTarget {
                connection: s.handle,
                pane_id: "%34".into(),
                generation: s.generation.clone(),
            },
        );
        // Same bytes as the plain state plus `derived`: target strings must match output events.
        let plain = serde_json::to_string(&s).unwrap();
        let view = serde_json::to_string(&s.view()).unwrap();
        assert!(view.starts_with(plain.strip_suffix('}').unwrap()));
        let target = serde_json::to_string(&s.render_targets["%34"]).unwrap();
        assert!(view.contains(&target));
        // Output follows render targets in Ready/Restoring, not input focus.
        let rendered = s.render_targets["%34"].clone();
        s.phase = Phase::Ready;
        s.pane = Some("%35".into());
        assert!(s.accepts_output(&rendered) && s.observing_agents());
        s.phase = Phase::MissingSession;
        assert!(s.observing_agents() && !s.accepts_input());
        s.phase = Phase::Ready;
        let mut stale = rendered.clone();
        stale.generation.size += 1;
        assert!(!s.accepts_output(&stale));
        s.phase = Phase::Reconnecting;
        assert!(!s.accepts_output(&rendered) && !s.observing_agents());
        s.phase = Phase::Shell;
        s.pane = Some("shell".into());
        let shell = s.input_target().unwrap();
        assert!(s.accepts_output(&shell));
    }
    #[tokio::test]
    async fn title_publication_rejects_stale_responses_and_only_changes_title() {
        let c = Connection::start(host(1), Credential::default(), None);
        assert!(c.shared.title_scope().is_none()); // disabled by default
        c.shared.update(|s| {
            s.phase = Phase::Ready;
            s.pane = Some("%34".into());
            s.window = Some("@2".into());
            s.remote.panes = model::panes(&[b"%34|@2|80|24|1||sh|old|0|0".to_vec()]).unwrap();
        });
        let before = serde_json::to_value(&*c.state()).unwrap();
        c.set_title_updates_enabled(true);
        assert_eq!(serde_json::to_value(&*c.state()).unwrap(), before);
        let scope = c.shared.title_scope().unwrap();
        c.shared.apply_title(&scope, "old".into());
        assert_eq!(serde_json::to_value(&*c.state()).unwrap(), before);
        c.shared.apply_title(&scope, "한글 🚀".into());
        let mut expected = before.clone();
        expected["sequence"] = (c.state().sequence).into();
        expected["remote"]["panes"][0]["title"] = "한글 🚀".into();
        assert_eq!(serde_json::to_value(&*c.state()).unwrap(), expected);
        assert_eq!(c.state().sequence, before["sequence"].as_u64().unwrap() + 1);
        c.set_title_updates_enabled(false);
        c.set_title_updates_enabled(true);
        let hidden = c.state().sequence;
        c.shared.apply_title(&scope, "stale hide/return".into());
        assert_eq!(c.state().sequence, hidden);
        for change_connection in [false, true] {
            let old = c.shared.title_scope().unwrap();
            c.shared.update(|s| {
                if change_connection {
                    s.generation.connection += 1;
                } else {
                    s.generation.pane += 1;
                }
            });
            let sequence = c.state().sequence;
            c.shared.apply_title(&old, "stale destination".into());
            assert_eq!(c.state().sequence, sequence);
        }
        let fresh = c.shared.title_scope().unwrap();
        c.shared.update(|s| s.generation.size += 1);
        c.shared.apply_title(&fresh, String::new());
        assert!(c.state().remote.panes[0].title.is_empty());
        c.shared.update(|s| s.phase = Phase::Reconnecting);
        let sequence = c.state().sequence;
        c.shared.apply_title(&fresh, "stale phase".into());
        assert_eq!(c.state().sequence, sequence);
        c.close();
        c.join().await;
    }
    #[tokio::test]
    async fn paste_publication_needs_the_setting_its_scope_and_valid_text() {
        let c = Connection::start(host(1), Credential::default(), None);
        // Without a running actor, so only this test changes the state.
        c.close();
        c.join().await;
        c.shared.update(|s| s.phase = Phase::Ready);
        assert!(c.shared.paste_scope().is_none()); // disabled by default
        c.set_paste_buffer_sync_enabled(true);
        let scope = c.shared.paste_scope().unwrap();
        for result in [
            Err(Error::Network),
            Err(Error::Protocol),
            Ok((1, b"no buffer".to_vec())),
            Ok((0, Vec::new())),
            Ok((0, b"\xff\xfe".to_vec())),
            Ok((0, vec![b'a'; MAX_CLIPBOARD_TEXT + 1])),
        ] {
            c.shared.publish_paste(&scope, result);
            assert_eq!(c.take_clipboard_text(), None);
        }
        c.shared
            .publish_paste(&scope, Ok((0, vec![b'a'; MAX_CLIPBOARD_TEXT])));
        assert_eq!(
            c.take_clipboard_text().map(|t| t.len()),
            Some(MAX_CLIPBOARD_TEXT)
        );
        c.shared
            .publish_paste(&scope, Ok((0, "한글\n".as_bytes().to_vec())));
        assert_eq!(c.take_clipboard_text().as_deref(), Some("한글\n"));
        assert_eq!(c.take_clipboard_text(), None);
        // Turning it off drops a text not taken yet and any fetch started before.
        c.shared.publish_paste(&scope, Ok((0, b"waiting".to_vec())));
        c.set_paste_buffer_sync_enabled(false);
        assert_eq!(c.take_clipboard_text(), None);
        c.set_paste_buffer_sync_enabled(true);
        c.shared
            .publish_paste(&scope, Ok((0, b"old revision".to_vec())));
        assert_eq!(c.take_clipboard_text(), None);
        let fresh = c.shared.paste_scope().unwrap();
        c.shared.update(|s| s.generation.connection += 1);
        c.shared
            .publish_paste(&fresh, Ok((0, b"old connection".to_vec())));
        assert_eq!(c.take_clipboard_text(), None);
        let fresh = c.shared.paste_scope().unwrap();
        c.shared.update(|s| s.phase = Phase::Reconnecting);
        assert!(c.shared.paste_scope().is_none());
        c.shared
            .publish_paste(&fresh, Ok((0, b"not ready".to_vec())));
        assert_eq!(c.take_clipboard_text(), None);
        // State stays free of clipboard text.
        assert!(
            !serde_json::to_string(&*c.state())
                .unwrap()
                .contains("clipboard")
        );
    }
    #[tokio::test]
    async fn paste_fetches_keep_draining_while_another_channel_is_awaited() {
        // russh queues each channel's messages in one slot. An exec channel nobody reads
        // would stall the session, so the actor's inline awaits (here: other exec channels,
        // like a control reply) must not keep the fetch from being read.
        let fixture = crate::ssh::tests::Fixture::new(32, 32, false, false).await;
        let mut ssh = fixture.connect().await;
        ssh.tmux = Some("/usr/bin/tmux".into());
        let transport = Transport::Ssh(Arc::new(ssh));
        let (requests, paste_rx) = mpsc::channel(1);
        let (pasted_tx, mut pasted) = mpsc::channel(1);
        let scope = PasteScope {
            revision: 1,
            handle: 1,
            connection: 1,
        };
        let actor = async {
            let command = Command::save_buffer("copied").unwrap();
            requests.send((scope.clone(), command)).await.unwrap();
            for _ in 0..3 {
                let other = Command::save_buffer("other").unwrap();
                assert_eq!(transport.execute_tmux(&other).await, Ok((127, Vec::new())));
            }
            pasted.recv().await.unwrap()
        };
        let (fetched, result) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                fetched = actor => fetched,
                _ = fetch_paste_buffers(&transport, paste_rx, pasted_tx) => unreachable!(),
            }
        })
        .await
        .expect("the SSH session stalled");
        assert_eq!(fetched, scope);
        assert_eq!(result, Ok((127, Vec::new())));
        transport.close().await;
    }
    #[tokio::test]
    async fn paste_notifications_are_recorded_only_when_supported_and_enabled() {
        let (_fixture, _ssh, mut control) = stalled_control(32).await;
        let changed = |name: &str| Event::Notification {
            name: "%paste-buffer-changed".into(),
            arguments: name.into(),
        };
        control.unsolicited(changed("off")).await.unwrap();
        assert_eq!(control.paste, None);
        control.shared.paste_sync.lock().unwrap().enabled = true;
        control.unsolicited(changed("a b")).await.unwrap();
        control.unsolicited(changed("buffer2")).await.unwrap();
        assert_eq!(control.paste.as_deref(), Some("buffer2")); // the latest wins
        control
            .unsolicited(Event::Notification {
                name: "%paste-buffer-deleted".into(),
                arguments: "buffer2".into(),
            })
            .await
            .unwrap();
        assert_eq!(control.paste.as_deref(), Some("buffer2"));
        control.paste = None;
        control.unsolicited(changed("bad \u{fffd}")).await.unwrap();
        assert_eq!(control.paste, None);
        control.paste_notifications = false;
        control.unsolicited(changed("buffer3")).await.unwrap();
        assert_eq!(control.paste, None);
    }
    // Yield to real loopback I/O without advancing the paused retry clock.
    async fn until(mut predicate: impl FnMut() -> bool) {
        for _ in 0..100_000 {
            if predicate() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("connection did not reach the expected state");
    }
    #[tokio::test(start_paused = true)]
    async fn immediate_then_two_one_second_retries_preserve_user_stop() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicU64::new(0));
        let count = accepted.clone();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                drop(socket);
            }
        });
        let c = Connection::start(
            host(port),
            Credential::default(),
            Some("saved-fingerprint".into()),
        );
        let handle = c.state().handle;
        until(|| c.state().retry.wait_seconds == Some(1)).await;
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            2,
            "first retry needs no clock advance"
        );
        for attempt in 1..3 {
            let seconds = 1;
            assert_eq!(c.state().retry.attempt as usize, attempt);
            assert_eq!(c.state().retry.wait_seconds, Some(seconds));
            tokio::time::advance(Duration::from_millis(999)).await;
            tokio::task::yield_now().await;
            assert_eq!(c.state().retry.attempt as usize, attempt);
            tokio::time::advance(Duration::from_millis(1)).await;
            until(|| {
                let s = c.state();
                s.retry.attempt as usize == attempt + 1
                    && (s.retry.wait_seconds.is_some() || s.phase == Phase::Failed)
            })
            .await;
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 4); // first attempt + three retries
        assert_eq!(c.state().phase, Phase::Failed);
        assert!(c.state().can_retry_now());
        assert!(!c.state().can_stop_retrying());
        tokio::time::advance(Duration::from_secs(3600)).await;
        tokio::task::yield_now().await;
        assert_eq!(accepted.load(Ordering::SeqCst), 4);

        // Foreground recovery starts immediately, coalescing duplicate resumes.
        let retry = c.action(Action::CheckConnection).unwrap();
        c.action(Action::CheckConnection).unwrap();
        until(|| accepted.load(Ordering::SeqCst) == 5 && c.state().retry.wait_seconds == Some(1))
            .await;
        assert_eq!(c.state().retry.attempt, 1);
        assert!(
            c.completions()
                .iter()
                .any(|r| r.request_id == retry && r.error.is_none())
        );
        // Manual retry also skips an existing delay, without advancing the clock.
        let manual = c.action(Action::RetryNow).unwrap();
        assert_eq!(c.action(Action::RetryNow).unwrap(), manual);
        until(|| accepted.load(Ordering::SeqCst) == 6 && c.state().retry.wait_seconds == Some(1))
            .await;
        let stop = c.action(Action::StopRetrying).unwrap();
        until(|| c.state().retry.stopped).await;
        assert!(
            c.completions()
                .iter()
                .any(|r| r.request_id == stop && r.error.is_none())
        );
        assert_eq!(c.state().phase, Phase::Failed);
        c.action(Action::CheckConnection).unwrap();
        tokio::time::advance(Duration::from_secs(3600)).await;
        tokio::task::yield_now().await;
        assert!(c.state().retry.stopped);
        assert_eq!(accepted.load(Ordering::SeqCst), 6);
        assert_eq!(c.state().handle, handle);
        assert_eq!(c.state().session.as_deref(), Some("$12"));
        assert_eq!(c.state().fingerprint.as_deref(), Some("saved-fingerprint"));
        assert!(c.state().can_retry_now());
        c.action(Action::RetryNow).unwrap();
        until(|| accepted.load(Ordering::SeqCst) == 7 && c.state().retry.wait_seconds == Some(1))
            .await;
        assert!(!c.state().retry.stopped);
        c.close();
        c.join().await;
        server.abort();
    }
    #[tokio::test(start_paused = true)]
    async fn stop_cancels_in_flight_handshake_without_waiting_for_timeout() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let c = Connection::start(
            host(listener.local_addr().unwrap().port()),
            Credential::default(),
            None,
        );
        let closed = Arc::new(AtomicBool::new(false));
        let observed = closed.clone();
        let accepted = Arc::new(AtomicBool::new(false));
        let ready = accepted.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            ready.store(true, Ordering::SeqCst);
            let _ = socket.read_to_end(&mut Vec::new()).await;
            observed.store(true, Ordering::SeqCst);
        });
        until(|| accepted.load(Ordering::SeqCst)).await;
        let before = tokio::time::Instant::now();
        let retry = c.action(Action::RetryNow).unwrap();
        assert!(
            c.completions()
                .iter()
                .any(|r| r.request_id == retry && r.error.is_none())
        );
        assert!(
            !closed.load(Ordering::SeqCst),
            "retry must reuse an in-flight handshake"
        );
        c.action(Action::StopRetrying).unwrap();
        until(|| c.state().retry.stopped && closed.load(Ordering::SeqCst)).await;
        assert_eq!(tokio::time::Instant::now(), before);
        assert!(c.state().can_retry_now());
        assert_eq!(c.state().session.as_deref(), Some("$12"));
        c.close();
        c.join().await;
        server.await.unwrap();
    }
    #[tokio::test]
    async fn checks_coalesce_with_reserved_capacity_and_never_restart_connecting_or_closed() {
        let c = Connection::start(host(1), Credential::default(), None);
        let ignored = c.action(Action::CheckConnection).unwrap();
        assert!(!c.state().checking);
        assert!(
            c.completions()
                .iter()
                .any(|r| r.request_id == ignored && r.error.is_none())
        );
        c.shared.update(|s| {
            s.phase = Phase::Ready;
            s.pane = Some("%1".into());
            s.retry.attempt = MAX_RETRIES;
        });
        c.shared.phase(Phase::Ready);
        assert_eq!(c.state().retry.attempt, 0);
        let mut legacy = serde_json::to_value(&*c.state()).unwrap();
        legacy.as_object_mut().unwrap().remove("checking");
        assert!(!serde_json::from_value::<State>(legacy).unwrap().checking);
        // Fill the ordinary queue; control admission must still succeed immediately.
        for _ in 0..32 {
            c.input(c.target().unwrap(), vec![1]).unwrap();
        }
        let check = c.action(Action::CheckConnection).unwrap();
        for _ in 0..10 {
            assert_eq!(c.action(Action::CheckConnection).unwrap(), check);
        }
        assert_eq!(c.action(Action::RetryNow).unwrap(), check);
        assert!(c.state().checking);
        assert_eq!(c.input(c.target().unwrap(), vec![1]), Err(Error::NotReady));
        c.close();
        c.join().await;
        let results = c.completions();
        assert_eq!(results.len(), 33);
        assert!(results.iter().all(|r| r.error == Some(Error::Cancelled)));
        assert_eq!(c.action(Action::CheckConnection), Err(Error::Closed));
    }
    #[tokio::test]
    async fn session_click_and_split_cannot_cross_a_connection_generation() {
        use crate::ssh::tests::{Fixture, until};
        let fixture = Fixture::new(65536, 16384, false, false).await;
        let c = fixture.connection();
        // The fixture provides a plain shell. If a stale request gets through to
        // the actor it would fail there as NotReady instead of StaleGeneration.
        until(|| c.state().phase == Phase::Shell).await;
        let state = c.state();
        let select = || Action::SelectTarget {
            session: "$1".into(),
            window: Some("@2".into()),
            pane: Some("%3".into()),
        };
        let mut other = (*state).clone();
        other.handle += 1;
        assert_eq!(
            c.session_action(&other, select()),
            Err(Error::StaleGeneration)
        );
        // A single-threaded runtime guarantees the actor cannot consume the
        // queue before the generation changes below.
        let click = c.session_action(&state, select()).unwrap();
        let split = c
            .action(Action::Manage {
                operation: Operation::Split {
                    target: "%3".into(),
                    horizontal: true,
                },
            })
            .unwrap();
        c.shared.update(|s| s.generation.connection += 1);
        assert_eq!(
            c.session_action(&state, select()),
            Err(Error::StaleGeneration)
        );
        until(|| c.shared.results.lock().unwrap().len() == 2).await;
        for (result, request) in c.completions().into_iter().zip([click, split]) {
            assert_eq!(result.request_id, request);
            assert_eq!(result.error, Some(Error::StaleGeneration));
            assert_eq!(result.outcome, CompletionOutcome::StaleGeneration);
        }
        c.close();
        c.join().await;
    }
    #[tokio::test]
    async fn size_only_restore_accepts_bounded_input_and_rejects_recovery_or_changed_target() {
        let c = Connection::start(host(1), Credential::default(), None);
        c.shared.update(|s| {
            s.phase = Phase::Restoring;
            s.resizing = true;
            s.retry.connecting = false;
            s.pane = Some("%1".into());
        });
        let target = c.target().unwrap();
        assert!(c.state().accepts_input());
        assert!(!c.state().accepts_pointer());
        c.shared.update(|s| s.generation.size += 1);
        c.input(target.clone(), "한글abc\u{1b}[A".as_bytes().to_vec())
            .unwrap();
        assert_eq!(
            c.input(c.target().unwrap(), b"\x1b[<0;1;1M".to_vec()),
            Err(Error::NotReady)
        );
        c.shared.phase(Phase::Ready);
        assert_eq!(
            c.input(target.clone(), b"\x1b[<0;1;1M".to_vec()),
            Err(Error::StaleGeneration)
        );
        c.shared.update(|s| {
            s.phase = Phase::Restoring;
            s.resizing = true;
        });
        c.shared.update(|s| s.generation.pane += 1);
        assert_eq!(c.input(target, vec![1]), Err(Error::StaleGeneration));
        c.shared.update(|s| s.resizing = false);
        assert_eq!(c.input(c.target().unwrap(), vec![1]), Err(Error::NotReady));
        c.shared.update(|s| {
            s.resizing = true;
            s.checking = true;
        });
        assert_eq!(c.input(c.target().unwrap(), vec![1]), Err(Error::NotReady));
        c.close();
        c.join().await;
        assert!(
            c.completions()
                .iter()
                .all(|r| r.error == Some(Error::Cancelled))
        );
    }
    #[tokio::test]
    async fn bounded_requests_cancel_and_close_before_connect() {
        let host = HostProfile {
            id: "fixture".into(),
            alias: "fixture".into(),
            hostname: "127.0.0.1".into(),
            port: 1,
            username: "fixture".into(),
            auth: model::AuthKind::Password,
            credential_ref: "fixture".into(),
            favorite: false,
            last_connected: 0,
            last_session: None,
            last_pane: None,
        };
        let c = Connection::start(host, Credential::default(), None);
        c.shared.update(|s| {
            s.phase = Phase::Ready;
            s.pane = Some("%1".into());
            s.generation.pane = 1;
        });
        let target = c.target().unwrap();
        let ids = (0..32)
            .map(|_| c.input(target.clone(), vec![0; 65536]).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(c.input(target.clone(), vec![1]), Err(Error::QueueFull));
        assert_eq!(c.input(target.clone(), vec![]), Err(Error::InvalidArgument));
        c.cancel(ids[0]).unwrap();
        c.cancel(ids[0]).unwrap();
        c.shared.update(|s| s.pane = Some("%2".into()));
        assert_eq!(
            c.input(target.clone(), vec![1]),
            Err(Error::StaleGeneration)
        );
        c.shared.phase(Phase::Reconnecting);
        assert_eq!(c.input(c.target().unwrap(), vec![1]), Err(Error::NotReady));
        c.close();
        c.close();
        tokio::time::timeout(Duration::from_secs(1), c.join())
            .await
            .unwrap();
        assert_eq!(c.state().phase, Phase::Closed);
        assert_eq!(c.output().metrics(), (0, 0));
        assert_eq!(c.input(target, vec![1]), Err(Error::Closed));
        let completed = c.completions();
        assert_eq!(completed.len(), 32);
        assert!(
            completed
                .iter()
                .all(|r| r.outcome == CompletionOutcome::Cancelled)
        );
        assert!(c.shared.requests.lock().unwrap().is_empty());
        assert!(c.completions().is_empty());
    }
    #[tokio::test]
    async fn size_claims_need_an_attached_tmux_window() {
        let c = Connection::start(host(1), Credential::default(), None);
        for phase in [
            Phase::Connecting,
            Phase::Selecting,
            Phase::Reconnecting,
            Phase::MissingSession,
            Phase::Shell,
        ] {
            c.shared.phase(phase.clone());
            for force in [false, true] {
                assert_eq!(
                    c.action(Action::ClaimSize { force }),
                    Err(Error::NotReady),
                    "{phase:?}"
                );
            }
        }
        c.shared.phase(Phase::Ready);
        assert!(c.action(Action::ClaimSize { force: true }).is_ok());
        c.close();
        tokio::time::timeout(Duration::from_secs(1), c.join())
            .await
            .unwrap();
        assert_eq!(
            c.action(Action::ClaimSize { force: true }),
            Err(Error::Closed)
        );
    }
}
