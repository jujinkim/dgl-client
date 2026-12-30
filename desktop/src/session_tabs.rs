use super::*;
use dgl_core::{connection::State, model::RemoteSession};

/// Keep resume targets current in memory while a burst of clicks settles.
/// Flush the latest values on the UI thread, serialized with explicit saves.
#[derive(Default)]
pub(super) struct RecentSave {
    pub local: bool,
    pub hosts: bool,
    pub due: Option<std::time::Instant>,
}
impl RecentSave {
    pub fn defer(&mut self) {
        self.due = Some(std::time::Instant::now() + Duration::from_millis(250));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Existing(TabId),
    Bind(TabId),
    Create,
    Blocked,
}
fn route<'a>(
    tabs: impl IntoIterator<Item = (TabId, &'a str, Option<&'a str>)>,
    host: &str,
    session: &str,
    can_create: bool,
) -> Route {
    let mut unbound = None;
    for (id, tab_host, tab_session) in tabs {
        if tab_host != host {
            continue;
        }
        if tab_session == Some(session) {
            return Route::Existing(id);
        }
        if tab_session.is_none() {
            unbound = unbound.or(Some(id));
        }
    }
    if !can_create {
        Route::Blocked
    } else if let Some(id) = unbound {
        Route::Bind(id)
    } else {
        Route::Create
    }
}

#[derive(Default)]
pub(super) struct SessionCheck {
    revision: u64,
    missing: bool,
}
impl SessionCheck {
    fn bound() -> Self {
        Self {
            revision: dgl_core::connection::session_list_revision(),
            missing: false,
        }
    }
}
pub(super) fn same_host(a: &HostProfile, b: &HostProfile) -> bool {
    a.id == b.id
        && a.username == b.username
        && a.port == b.port
        && a.hostname.eq_ignore_ascii_case(&b.hostname)
}

pub(super) struct PendingTarget {
    pub session: String,
    pub window: Option<String>,
    pub pane: Option<String>,
    pub generation: u64,
    pub operation: Option<Operation>,
}
impl PendingTarget {
    /// A target waits while the connection settles; a reconnect cycle or failure drops it.
    pub fn waits_for(phase: &Phase) -> bool {
        matches!(
            phase,
            Phase::Connecting | Phase::TrustRequired | Phase::Authenticating | Phase::Restoring
        )
    }
    fn matches(&self, state: &State) -> bool {
        state.phase == Phase::Ready
            && self.generation == state.generation.connection
            && state.session.as_ref() == Some(&self.session)
            && self
                .window
                .as_ref()
                .is_none_or(|w| state.window.as_ref() == Some(w))
            && self
                .pane
                .as_ref()
                .is_none_or(|p| state.pane.as_ref() == Some(p))
    }
    fn action(&self) -> Action {
        Action::SelectTarget {
            session: self.session.clone(),
            window: self.window.clone(),
            pane: self.pane.clone(),
        }
    }
}
/// A `new-session` request from a tab, waiting for its completion to open the session.
pub(super) struct CreatedSession {
    pub request: u64,
    name: String,
    /// Sessions listed when the request was made; the created one is not among them.
    known: Vec<String>,
}
impl CreatedSession {
    pub fn new(request: u64, name: String, connection: &Connection) -> Self {
        let known = connection
            .state()
            .remote
            .sessions
            .iter()
            .map(|s| s.id.clone())
            .collect();
        Self {
            request,
            name,
            known,
        }
    }
    /// The ID of the session the request added. The requested name decides between
    /// sessions that another client created at the same time.
    pub fn resolve(&self, sessions: &[RemoteSession]) -> Option<String> {
        let added: Vec<_> = sessions
            .iter()
            .filter(|s| !self.known.contains(&s.id))
            .collect();
        added
            .iter()
            .find(|s| s.name == self.name)
            .or_else(|| added.first().filter(|_| added.len() == 1))
            .map(|s| s.id.clone())
    }
}
impl Tab {
    /// At most one selection is on the wire. Keep only the latest click behind
    /// it, and never send a deferred click to a replacement connection.
    pub(super) fn submit_target(&mut self, state: &State) -> dgl_core::Result<()> {
        if self.selecting.is_some() {
            return Ok(());
        }
        let Some(target) = self.pending_target.take() else {
            return Ok(());
        };
        if target.generation != state.generation.connection {
            self.release_selection(state);
            return Ok(());
        }
        if state.checking || PendingTarget::waits_for(&state.phase) {
            self.pending_target = Some(target);
        } else if !state.browses_sessions() {
            self.release_selection(state);
        } else if target.matches(state) {
            self.finish_target(target, state)?;
        } else {
            match self.connection.session_action(state, target.action()) {
                Ok(request) => self.selecting = Some((request, target)),
                Err(e) => {
                    self.release_selection(state);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// An unbound picker must remain usable if submission or selection failed.
    pub(super) fn release_selection(&mut self, state: &State) {
        if self.pending_target.is_none() && state.session.is_none() {
            self.session = None;
            self.session_name = None;
            self.session_title = None;
        }
    }

    /// A menu split belongs to the selected pane, never to whatever happens to
    /// be active after a refused or superseded selection.
    pub(super) fn finish_target(
        &self,
        target: PendingTarget,
        state: &State,
    ) -> dgl_core::Result<()> {
        if self.pending_target.is_none()
            && target.matches(state)
            && !state.checking
            && let Some(operation) = target.operation
        {
            self.connection
                .session_action(state, Action::Manage { operation })?;
        }
        Ok(())
    }

    pub(super) fn update_session(&mut self, state: &State) {
        if self.session.is_none() && state.phase == Phase::Ready {
            self.session = state.session.clone();
        }
        if let Some(session) = state
            .remote
            .sessions
            .iter()
            .find(|s| Some(&s.id) == self.session.as_ref())
        {
            self.set_session_parts(hierarchy::session_tab_parts(&state.remote, session));
        }
    }
    pub(super) fn set_session_parts(&mut self, (name, title): (String, String)) {
        self.session_name = Some(name);
        self.session_title = Some(title);
    }
    pub(super) fn label(&self) -> String {
        let alias = hierarchy::display_text(&self.host.alias);
        format!("{alias} · {}", self.title())
    }
    /// An unbound tab shows the preset being opened or the selection prompt.
    pub(super) fn name(&self) -> String {
        match self.session.as_deref() {
            Some(id) => hierarchy::display_text(self.session_name.as_deref().unwrap_or(id)),
            None => self.preset.as_ref().map_or_else(
                || t("common.select_session").into(),
                |pending| hierarchy::display_text(&pending.name),
            ),
        }
    }
    /// The session's window and pane title; empty when it has none beyond the name.
    pub(super) fn session_heading(&self) -> Option<String> {
        self.session.as_ref()?;
        let title = hierarchy::display_text(self.session_title.as_deref()?);
        (!title.is_empty()).then_some(title)
    }
    /// The full title for the window title bar and tooltips: name, then session title.
    pub(super) fn title(&self) -> String {
        match self.session_heading() {
            Some(title) => format!("{} · {title}", self.name()),
            None => self.name(),
        }
    }
}
impl Desktop {
    pub(super) fn flush_recent(&mut self) -> bool {
        let pending = std::mem::take(&mut self.recent_save);
        let mut saved = true;
        if pending.local
            && let Err(e) = self
                .recent_local
                .save(&self.path.with_file_name("local-session.json"))
        {
            self.snackbar
                .show_snackbar(tr!("app.settings_save_failed", e));
            saved = false;
        }
        if pending.hosts
            && let Err(e) = self.local.save(&self.path)
        {
            self.snackbar.show_snackbar_with_duration(
                tr!("app.settings_save_failed", e),
                SnackbarDuration::Long,
            );
            saved = false;
        }
        saved
    }
    /// A live tab or probe lists the entire host. Apply the newest inventory before
    /// closing anything, since independent connections can finish out of order.
    pub(super) fn reconcile_session_tabs(
        &mut self,
        listings: &[(HostProfile, Arc<State>)],
        cx: &mut Context<Self>,
    ) -> bool {
        let mut missing = Vec::new();
        for tab in &mut self.tabs {
            let Some(session) = &tab.session else {
                continue;
            };
            if listings.is_empty() && !tab.session_check.missing
                || tab.connection.state().phase == Phase::Shell
            {
                continue;
            }
            if let Some((_, state)) = listings
                .iter()
                .filter(|(host, s)| {
                    s.session_list_revision > tab.session_check.revision
                        && same_host(host, &tab.host)
                })
                .max_by_key(|(_, s)| s.session_list_revision)
            {
                tab.session_check.revision = state.session_list_revision;
                tab.session_check.missing = !state.remote.sessions.iter().any(|s| &s.id == session);
            }
            if tab.session_check.missing {
                missing.push((tab.id, tab.host.clone(), session.clone()));
            }
        }
        let selected = self.workspace.selected();
        let mut closed = false;
        let mut save_hosts = false;
        for (id, host, session) in missing {
            if host.id == local_host::ID && self.recent_local.session.as_ref() == Some(&session) {
                self.recent_local = Default::default();
                self.recent_save.local = false;
                if let Err(e) = self
                    .recent_local
                    .save(&self.path.with_file_name("local-session.json"))
                {
                    self.snackbar
                        .show_snackbar(tr!("app.settings_save_failed", e));
                }
            } else if let Some(saved) = self
                .local
                .hosts
                .iter_mut()
                .find(|h| same_host(h, &host) && h.last_session.as_ref() == Some(&session))
            {
                saved.last_session = None;
                saved.last_pane = None;
                save_hosts = true;
            }
            self.close_tab(id);
            closed = true;
        }
        if save_hosts {
            self.save();
        }
        if self.workspace.selected() != selected && self.dialog.is_none() {
            self.focus_active_tab(cx);
        }
        closed
    }
    /// What the active tab types into: its terminal or SFTP browser, else the window itself.
    pub(super) fn active_focus(&self, cx: &App) -> FocusHandle {
        match (self.active_files(), self.active_tab()) {
            (Some(files), _) => self.files[&files].files_focus(cx),
            (_, Some(tab)) => tab.terminal.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
    /// Focuses the active tab's terminal or SFTP browser.
    pub(super) fn focus_active_tab(&self, cx: &mut Context<Self>) {
        if self.workspace.selected().is_some() {
            let focus = self.active_focus(cx);
            for handle in cx.windows() {
                let focus = focus.clone();
                if cx.update_window(handle, |_, w, _| w.focus(&focus)).is_err() {
                    // A click already updates its window, which takes the focus afterwards.
                    cx.defer(move |cx| {
                        let _ = cx.update_window(handle, |_, w, _| w.focus(&focus));
                    });
                }
            }
        }
    }
    /// The tab that types with `focus`: its terminal, SFTP browser or a field in that.
    pub(super) fn focus_owner(&self, focus: &FocusHandle, cx: &App) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|tab| tab.terminal.focus_handle(cx) == *focus)
            .map(|tab| tab.id)
            .or_else(|| {
                self.files
                    .values()
                    .find(|browser| browser.takes_keys(focus, cx))
                    .map(|browser| browser.tab)
            })
    }
    fn active_tab_has(&self, focus: Option<&FocusHandle>, cx: &App) -> bool {
        let owner = focus.and_then(|focus| self.focus_owner(focus, cx));
        owner.is_some() && owner == self.workspace.selected()
    }
    /// Focuses the active tab, unless it already has the focus in one of its fields. This
    /// covers the focus an open dialog gives back as well.
    pub(super) fn keep_active_focus(&mut self, cx: &mut Context<Self>) {
        if !self.active_tab_has(self.modal.previous(), cx) {
            self.modal.restore_to(self.active_focus(cx));
        }
        if self.workspace.selected().is_none() {
            return;
        }
        let view = cx.entity();
        // A click already updates its window, so its focus is read afterwards.
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, w, cx| {
                    let s = view.read(cx);
                    if !s.active_tab_has(w.focused(cx).as_ref(), cx) {
                        w.focus(&s.active_focus(cx));
                    }
                });
            }
        });
    }
    pub(super) fn save_host_order(&mut self) {
        if let Err(e) = self
            .host_order
            .save(&self.path.with_file_name("host-order.json"))
        {
            self.snackbar.show_snackbar_with_duration(
                tr!("app.host_order_save_failed", e),
                SnackbarDuration::Long,
            );
        }
    }
    pub(super) fn reconcile_hosts(&mut self) {
        if self.host_order.reconcile(&self.local.hosts) {
            self.save_host_order();
        }
        for tab in &mut self.tabs {
            if let Some(host) = self.local.hosts.iter().find(|h| h.id == tab.host.id) {
                tab.host.alias = host.alias.clone();
                tab.host.favorite = host.favorite;
            }
        }
        for browser in self.files.values_mut() {
            if let Some(host) = self
                .local
                .hosts
                .iter()
                .find(|h| h.id == browser.source().0.id)
            {
                browser.rename_host(&host.alias);
            }
        }
    }
    pub(super) fn host_tab(&self, host: &str) -> Option<TabId> {
        self.last_host_tab
            .get(host)
            .and_then(|tabs| tabs.last())
            .copied()
            .filter(|id| self.tabs.iter().any(|t| t.id == *id && t.host.id == host))
            .or_else(|| {
                self.tabs
                    .iter()
                    .rev()
                    .find(|t| t.host.id == host)
                    .map(|t| t.id)
            })
    }
    pub(super) fn session_tab(&self, host: &str, session: &str) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|t| t.host.id == host && t.session.as_deref() == Some(session))
            .map(|t| t.id)
    }
    pub(super) fn activate_tab(&mut self, id: TabId) -> bool {
        let Some(group) = self.workspace.group_for(id) else {
            return false;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            let history = self.last_host_tab.entry(tab.host.id.clone()).or_default();
            if history.last() != Some(&id) {
                history.retain(|t| *t != id);
                history.push(id);
                // Apply this tab's current resume target on the next UI tick.
                tab.last_sequence = 0;
            }
        } else if self.tab_files(id).is_none() {
            return false;
        }
        self.workspace.select(group, id);
        crate::cadence::wake();
        true
    }
    pub(super) fn create_tab(
        &mut self,
        host: HostProfile,
        credential: Credential,
        trusted: Option<String>,
        cx: &mut Context<Self>,
    ) -> TabId {
        let session_check = SessionCheck::bound();
        let connection = self.connect(&host, credential, trusted);
        self.install_tab(host, connection, session_check, cx)
    }

    pub(super) fn install_tab(
        &mut self,
        host: HostProfile,
        connection: Arc<Connection>,
        session_check: SessionCheck,
        cx: &mut Context<Self>,
    ) -> TabId {
        // Reserve the slot and session before another selection can be dispatched.
        let id = self.workspace.add_tab();
        let session = host.last_session.clone();
        let terminal = self.terminal_for(&host, &connection, cx);
        self.expanded.insert(host_tree::expand_key(&host.id));
        self.tabs.push(Tab {
            id,
            host,
            connection,
            terminal,
            session,
            session_name: None,
            session_title: None,
            pending_target: None,
            selecting: None,
            check_request: None,
            created_session: None,
            preset: None,
            refresh: None,
            last_sequence: 0,
            network_issue: false,
            session_check,
        });
        self.activate_tab(id);
        id
    }

    pub(super) fn connect(
        &self,
        host: &HostProfile,
        credential: Credential,
        trusted: Option<String>,
    ) -> Arc<Connection> {
        let _enter = self.runtime.enter();
        match local_host::Target::of(host) {
            local_host::Target::Local => Connection::start_local(dgl_core::local::LocalConfig {
                last_session: host.last_session.clone(),
                last_pane: host.last_pane.clone(),
                ..Default::default()
            }),
            local_host::Target::Ssh(_) => Connection::start(host.clone(), credential, trusted),
        }
    }
    fn terminal_for(
        &mut self,
        host: &HostProfile,
        connection: &Arc<Connection>,
        cx: &mut Context<Self>,
    ) -> Entity<Terminal> {
        self.host_order.reconcile(&self.local.hosts);
        if self.host_order.connection_started(&host.id) {
            self.save_host_order();
        }
        let terminal = cx.new(|cx| {
            Terminal::new(
                connection.clone(),
                self.local.preferences.font_size,
                self.local.preferences.scrollback,
                cx,
            )
        });
        cx.subscribe(&terminal, Self::terminal_link).detach();
        cx.subscribe(&terminal, Self::terminal_selection).detach();
        terminal
    }

    /// Move the live session browser into a tab. A cached listing, an edited
    /// endpoint, or a replaced/recovering connection must start afresh.
    pub(super) fn take_probe_tab(
        &mut self,
        host: &HostProfile,
        listed: Option<&State>,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let probe = self.probes.get(&host.id)?;
        let current = probe.connection.as_ref()?.state();
        if current.phase != Phase::Selecting
            || current.checking
            || !same_host(host, &probe.host)
            || host.credential_ref != probe.host.credential_ref
            || host.auth != probe.host.auth
            || (host.id != local_host::ID
                && current
                    .fingerprint
                    .as_ref()
                    .is_none_or(|key| Some(key) != self.local.trust.get(&host.endpoint())))
            || listed.is_some_and(|s| {
                s.handle != current.handle
                    || s.generation.connection != current.generation.connection
            })
        {
            return None;
        }
        let probe = self.probes.remove(&host.id)?;
        let id = self.install_tab(
            host_tree::probe_host(host),
            probe.connection?,
            SessionCheck::bound(),
            cx,
        );
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        tab.refresh = probe.refresh;
        tab.created_session = probe.created;
        Some(id)
    }
    /// A manual reconnect replaces only the SSH connection and its terminal. The tab keeps
    /// its ID, slot, position, session and title.
    pub(super) fn replace_connection(
        &mut self,
        id: TabId,
        host: HostProfile,
        credential: Credential,
        trusted: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        let session_check = SessionCheck::bound();
        let connection = self.connect(&host, credential, trusted);
        let terminal = self.terminal_for(&host, &connection, cx);
        // Drafts and pending requests carry the old connection's request IDs.
        self.composers.remove(&id);
        if matches!(self.dialog, Some(Dialog::Compose(tab)) if tab == id) {
            self.dialog = None;
        }
        let tab = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
        let old = std::mem::replace(&mut tab.connection, connection);
        tab.terminal = terminal;
        tab.host = host;
        tab.refresh = None;
        tab.pending_target = None;
        tab.selecting = None;
        tab.check_request = None;
        tab.created_session = None;
        tab.preset = None;
        tab.last_sequence = 0;
        tab.network_issue = false;
        tab.session_check = session_check;
        self.release(old);
        self.activate_tab(id);
    }
    /// A row is evidence from a specific connection generation. It cannot mutate a
    /// replacement connection. Activation remains available while either tab recovers.
    pub(super) fn select_session_tab(
        &mut self,
        source: &Arc<Connection>,
        generation: u64,
        session: &str,
        window: Option<String>,
        pane: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let host = self
            .tabs
            .iter()
            .find(|t| Arc::ptr_eq(&t.connection, source))
            .map(|t| t.host.clone())
            .or_else(|| {
                self.probes
                    .values()
                    .find(|p| {
                        p.connection
                            .as_ref()
                            .is_some_and(|c| Arc::ptr_eq(c, source))
                    })
                    .map(|p| p.host.clone())
            })?;
        let state = source.state();
        if state.generation.connection != generation {
            return None;
        }
        self.route_session(host, session, window, pane, &state, cx)
    }
    /// Opens `session` of `host` as listed in `state`: activates its tab, binds a tab
    /// still selecting, or starts a new one.
    pub(super) fn route_session(
        &mut self,
        host: HostProfile,
        session: &str,
        window: Option<String>,
        pane: Option<String>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        self.touch_probe(&host.id);
        // The current generation's inventory remains useful during a pane or
        // geometry change. Never queue a selection across a reconnect.
        let browse = state.browses_sessions()
            || (state.phase == Phase::Restoring
                && !state.retry.connecting
                && state.session_list_revision != 0);
        let remote = state.remote.sessions.iter().find(|s| s.id == session);
        let route = route(
            self.tabs
                .iter()
                .filter(|t| same_host(&t.host, &host))
                .filter(|t| {
                    if t.session.is_some() {
                        return true;
                    }
                    let state = t.connection.state();
                    state.browses_sessions() || PendingTarget::waits_for(&state.phase)
                })
                .map(|t| (t.id, t.host.id.as_str(), t.session.as_deref())),
            &host.id,
            session,
            browse && remote.is_some(),
        );
        let id = match route {
            Route::Blocked => return None,
            Route::Existing(id) | Route::Bind(id) => id,
            Route::Create => {
                let mut resolved = self
                    .local
                    .hosts
                    .iter()
                    .find(|h| h.id == host.id)
                    .cloned()
                    .unwrap_or_else(|| host.clone());
                if !same_host(&resolved, &host) {
                    return None;
                }
                if let Some(id) = self.take_probe_tab(&resolved, Some(state), cx) {
                    id
                } else {
                    resolved.last_session = Some(session.into());
                    resolved.last_pane = None;
                    self.start_tab(resolved, cx)?
                }
            }
        };
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        let bind = tab.session.is_none();
        if bind {
            // Reserve before submitting, including when the actor is still starting.
            tab.session_check = SessionCheck::bound();
            tab.session = Some(session.into());
        }
        // Re-selecting a session only activates it, preserving its window and pane.
        if bind || (browse && (window.is_some() || pane.is_some())) {
            let current = tab.connection.state();
            tab.pending_target = Some(PendingTarget {
                session: session.into(),
                window,
                pane,
                generation: current.generation.connection,
                operation: None,
            });
            if let Err(e) = tab.submit_target(&current) {
                self.snackbar
                    .show_snackbar(tr!("app.target_select_failed", e));
                return None;
            }
        }
        if let Some(remote) = remote {
            tab.set_session_parts(hierarchy::session_tab_parts(&state.remote, remote));
        }
        self.activate_tab(id);
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{CreatedSession, PendingTarget, Route, route};
    use dgl_core::{connection::Phase::*, model::RemoteSession};
    #[test]
    fn a_created_session_is_the_new_one_with_the_requested_name() {
        let session = |id: &str, name: &str| RemoteSession {
            id: id.into(),
            name: name.into(),
            attached: 0,
        };
        let created = CreatedSession {
            request: 1,
            name: "work".into(),
            known: vec!["$1".into()],
        };
        let before = session("$1", "work");
        assert_eq!(created.resolve(std::slice::from_ref(&before)), None);
        assert_eq!(
            created.resolve(&[
                before.clone(),
                session("$2", "other"),
                session("$3", "work")
            ]),
            Some("$3".into())
        );
        // tmux may store a different name; a single new session is still the created one.
        assert_eq!(
            created.resolve(&[before.clone(), session("$2", "work_")]),
            Some("$2".into())
        );
        assert_eq!(
            created.resolve(&[before, session("$2", "a"), session("$3", "b")]),
            None
        );
    }
    #[test]
    fn pending_targets_wait_only_while_the_connection_settles() {
        for phase in [Connecting, TrustRequired, Authenticating, Restoring] {
            assert!(PendingTarget::waits_for(&phase), "{phase:?}");
        }
        // A reconnect cycle or a settled phase drops or submits the target instead.
        for phase in [
            Reconnecting,
            Selecting,
            Ready,
            MissingSession,
            Failed,
            Shell,
            Closed,
        ] {
            assert!(!PendingTarget::waits_for(&phase), "{phase:?}");
        }
    }
    #[test]
    fn identity_reservation_reuses_sessions_across_hosts_and_blocks_creation_during_recovery() {
        let mut tabs = vec![(1, "a", None), (2, "b", Some("$1"))];
        assert_eq!(route(tabs.clone(), "a", "$1", true), Route::Bind(1));
        // Reservation happens before the actor receives selection, even if it fails.
        tabs[0].2 = Some("$1");
        for can_create in [false, true] {
            for _ in 0..8 {
                assert_eq!(
                    route(tabs.clone(), "a", "$1", can_create),
                    Route::Existing(1)
                );
                assert_eq!(
                    route(tabs.clone(), "b", "$1", can_create),
                    Route::Existing(2)
                );
            }
        }
        assert_eq!(route(tabs.clone(), "a", "$2", false), Route::Blocked);
        assert_eq!(route(tabs.clone(), "a", "$2", true), Route::Create);
        tabs.push((3, "a", Some("$2")));
        assert_eq!(route(tabs.clone(), "a", "$2", false), Route::Existing(3));
        tabs.remove(0);
        assert_eq!(route(tabs, "a", "$1", true), Route::Create);
    }
}
