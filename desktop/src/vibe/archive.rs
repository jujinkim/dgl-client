//! The menu of a project, its archived chats and how long it keeps quiet ones. Reading that
//! list belongs to the dialog alone. It never selects a project, a chat or a terminal.
use super::*;
use dgl_core::Error;

pub(super) const MENU_BUTTON: &str = "-actions-";
/// The first choice when automatic archiving is turned on.
const FIRST_DAYS: u8 = 7;
const MAX_DAYS: u8 = 15;

#[derive(Clone, PartialEq)]
pub(super) struct Target {
    host: String,
    project: String,
    name: String,
    /// The list that the menu was opened from, and the host browsed there.
    pub(super) from: Option<(Setup, Option<String>)>,
    pub(super) button: SharedString,
    /// The receipt of the list. An empty one was refused.
    read: Option<String>,
    interval: Option<Interval>,
}

#[derive(Clone, PartialEq)]
struct Interval {
    // A new connection may have the same generation number as the previous one.
    connection: (u64, u64),
    revision: u64,
    original: u8,
    days: u8,
    step: Step,
}

#[derive(Clone, PartialEq)]
enum Step {
    Editing,
    Selecting(String),
    Saving(String),
    Failed(String),
}

/// What the host does with these can start or continue agents.
pub(super) fn starts_work(q: &Value) -> bool {
    match text(&q["op"]) {
        "send" | "aside" | "restart" | "decide" | "revise" | "assign" => true,
        "model" => text(&q["picker"]).starts_with("task:"),
        _ => false,
    }
}

/// When the last answer ended, on this device's clock. The first text is for a row and the
/// second one describes it in full.
fn completed(time: Option<f64>, now: &jiff::ZonedDateTime) -> Option<(String, String)> {
    let time = time.filter(|t| t.is_finite() && *t > 0.)?;
    let at = jiff::Timestamp::from_second(time as i64)
        .ok()?
        .to_zoned_datetime(now.time_zone().clone());
    let short = if at.year() == now.year() {
        "%m.%d %H:%M"
    } else {
        "%y.%m.%d %H:%M"
    };
    Some((
        at.strftime(short).to_string(),
        at.strftime("%Y-%m-%d %H:%M:%S").to_string(),
    ))
}

/// Unlike a list read, a mutation has to match the action receipt on the detail subscription.
pub(super) struct Change {
    id: String,
    project: String,
    connection: (u64, u64),
    expected: Expected,
}
enum Expected {
    Chat { conversation: String, archived: u8 },
    Days { days: u8, revision: u64 },
}
impl Change {
    fn confirmed(&self, state: &VibeHostOverview) -> bool {
        state.connected
            && state.installed
            && state.error.is_empty()
            && !self.id.is_empty()
            && state.ack == self.id
            && state.project == self.project
            && match &self.expected {
                Expected::Chat {
                    conversation,
                    archived,
                } => {
                    state.conversation == *conversation
                        && state.chat().is_some_and(|c| c.archived == *archived)
                }
                Expected::Days { days, revision } => state.selected().is_some_and(|p| {
                    p.revision > *revision && p.settings["autoArchiveDays"] == *days
                }),
            }
    }
}

impl Panel {
    fn archive_connection(&self, host: &str) -> Option<(u64, u64)> {
        #[cfg(debug_assertions)]
        if self.sample {
            return Some((0, 0));
        }
        let state = self.connections.get(host)?.state();
        state
            .browses_sessions()
            .then_some((state.handle, state.generation.connection))
    }

    pub(super) fn outdated_archive_reply(&self, host: &str, state: &VibeHostOverview) -> bool {
        state.connected
            && state.version <= self.host_state(host).version
            && (self.archive_changes.contains_key(host)
                || self
                    .menu
                    .as_ref()
                    .is_some_and(|menu| menu.host == host && menu.interval.is_some()))
    }

    pub(super) fn check_archive_change(&mut self, host: &str, state: &mut VibeHostOverview) {
        if state.busy {
            return;
        }
        let Some(change) = self.archive_changes.remove(host) else {
            return;
        };
        let same_connection = self.archive_connection(host) == Some(change.connection);
        let confirmed = same_connection && change.confirmed(state);
        if matches!(change.expected, Expected::Days { .. }) {
            let current = self
                .menu
                .as_mut()
                .filter(|m| m.host == host && m.project == change.project)
                .and_then(|m| m.interval.as_mut())
                .filter(|e| matches!(&e.step, Step::Saving(id) if *id == change.id));
            if !same_connection || !state.connected || !confirmed && state.error.is_empty() {
                state.error = t("vibe.uncertain").into();
            }
            if let Some(edit) = current {
                if confirmed {
                    self.close_setup();
                } else {
                    edit.step = Step::Failed(state.error.clone());
                }
            }
            return;
        }
        if confirmed || !state.connected || !state.error.is_empty() {
            return;
        }
        state.error = t("vibe.stale").into();
        // A conflicting snapshot must not unlock a resumed chat. Require a fresh selection.
        if self.here.host == host
            && self.here.project == change.project
            && self.requested.is_none()
            && self.selecting.is_none()
            && matches!(change.expected, Expected::Chat { ref conversation, .. } if self.here.conversation == *conversation)
        {
            self.selecting = Some(PageSelection {
                latest: false,
                receipt: None,
            });
        }
    }

    pub(super) fn leave_project_menu(&mut self, menu: Target) {
        let Some((panel, host)) = menu.from else {
            self.close_setup();
            return;
        };
        self.open_setup(panel);
        self.project_host = host;
        self.restore_control = Some(menu.button);
    }

    /// A connection keeps one list. When it no longer has ours, the dialog reads it again.
    pub(super) fn follow_archived_chats(&mut self, host: &str, s: &VibeHostOverview) {
        if let Some(menu) = self.menu.as_mut().filter(|m| m.host == host)
            && let Some(id) = &menu.read
            && !id.is_empty()
            && s.archived_chats
                .as_ref()
                .is_none_or(|page| &page.id != id || page.project != menu.project)
        {
            menu.read = None;
        }
    }

    /// The project of the dialog, once the workspace and its host agree on it.
    fn checked_project(&self) -> Option<&VibeProject> {
        let menu = self.menu.as_ref()?;
        let state = self.state();
        (self.here.screen != Home
            && self.here.host == menu.host
            && self.here.project == menu.project
            && self.here.project == state.project
            && self.here.conversation == state.conversation
            && self.requested.is_none()
            && self.selecting.is_none()
            && state.connected
            && state.installed
            && state.cached_detail_seq.is_none()
            && self.target_host() == menu.host)
            .then(|| state.selected())
            .flatten()
    }

    fn interval_base(&self) -> Option<Interval> {
        let menu = self.menu.as_ref()?;
        let state = self.host_state(&menu.host);
        if !state.connected || !state.installed {
            return None;
        }
        let project = state.projects.iter().find(|p| p.id == menu.project)?;
        let days = project.auto_archive_days();
        Some(Interval {
            connection: self.archive_connection(&menu.host)?,
            revision: project.revision,
            original: days,
            days,
            step: Step::Editing,
        })
    }

    pub(super) fn interval_saving(&self) -> bool {
        self.menu
            .as_ref()
            .and_then(|m| m.interval.as_ref())
            .is_some_and(|edit| matches!(edit.step, Step::Saving(_)))
    }

    // Only the snapshot requested by Save may advance the dialog to a settings request.
    pub(super) fn follow_auto_archive(
        &mut self,
        host: &str,
        resolved_latest: bool,
        cx: &mut Context<Desktop>,
    ) {
        if self.setup != Some(AutoArchive) || self.target_host() != host {
            return;
        }
        let Some(state) = self.hosts.get(host) else {
            return;
        };
        if state.connected && state.busy {
            return;
        }
        let base = self.interval_base();
        let Some(menu) = self.menu.as_mut().filter(|m| m.host == host) else {
            return;
        };
        let Some(edit) = &mut menu.interval else {
            menu.interval = base;
            return;
        };
        let Step::Selecting(receipt) = &edit.step else {
            return;
        };
        if !resolved_latest || state.ack != *receipt || !state.error.is_empty() {
            if let Some(selection) = &mut self.selecting
                && selection.receipt.as_ref() == Some(receipt)
            {
                selection.receipt = None;
            }
            edit.step = Step::Failed(if state.error.is_empty() {
                t("vibe.stale").into()
            } else {
                state.error.clone()
            });
            return;
        }
        let shown = menu.clone();
        let entity = cx.entity();
        cx.defer(move |cx| {
            entity.update(cx, |s, cx| s.save_auto_archive(&shown, cx));
        });
    }
}

impl Desktop {
    pub(super) fn project_menu_button(
        &self,
        prefix: &str,
        host: &str,
        project: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let button: SharedString = format!("{prefix}{MENU_BUTTON}{host}-{project}").into();
        let target = Target {
            host: host.into(),
            project: project.into(),
            name: name.into(),
            from: None,
            button: button.clone(),
            read: None,
            interval: None,
        };
        self.vicon(
            button,
            UiIcon::More,
            format!("{name} · {}", t("vibe.project_actions")),
            cx,
            move |s, _, _| s.open_project_menu(&target),
        )
        .flex_shrink_0()
    }

    fn open_project_menu(&mut self, target: &Target) {
        let v = &mut self.vibe;
        let from = v.setup.map(|panel| (panel, v.project_host.take()));
        v.open_setup(ProjectMenu);
        // Browse this host. The workspace stays with the one it has.
        v.project_host = Some(target.host.clone());
        v.menu = Some(Target {
            from,
            ..target.clone()
        });
    }

    #[cfg(debug_assertions)]
    pub(super) fn preview_project_menu(&mut self, screen: &str, cx: &mut Context<Self>) {
        // The menu hangs from its button, so the list has to be there.
        self.vibe.docks.left = Some(Explorer::Projects);
        self.open_project_menu(&Target {
            host: "Mac Studio".into(),
            project: "0".into(),
            name: "DGL".into(),
            from: None,
            button: format!("v{MENU_BUTTON}Mac Studio-0").into(),
            read: None,
            interval: None,
        });
        match screen {
            "archived" => self.open_archived_chats(cx),
            "auto-archive" => self.open_auto_archive(),
            _ => (),
        }
    }

    pub(super) fn project_heading(&self, title: &str) -> String {
        match &self.vibe.menu {
            Some(m) => format!("{title}  ·  {} / {}", self.host_label(&m.host), m.name),
            None => title.to_owned(),
        }
    }

    pub(super) fn project_menu(&self, cx: &mut Context<Self>) -> Div {
        let days = self.vibe.menu.as_ref().and_then(|menu| {
            let host = self.vibe.host_state(&menu.host);
            let project = host.projects.iter().find(|p| p.id == menu.project)?;
            Some(project.auto_archive_days())
        });
        let days = days.map(|days| match days {
            0 => t("vibe.off").to_owned(),
            _ => tr!("vibe.auto_archive_days", days),
        });
        let label = t("vibe.auto_archive");
        let spoken = match &days {
            Some(days) => format!("{label} · {days}"),
            None => label.to_owned(),
        };
        column()
            .flex_1()
            .p_1()
            .child(
                self.vrow(
                    "v-archived-open",
                    t("vibe.archived_chats"),
                    cx,
                    |s, _, cx| s.open_archived_chats(cx),
                )
                .w_full(),
            )
            .child(
                self.vbutton(
                    "v-auto-archive-open".into(),
                    spoken.into(),
                    cx,
                    |s, _, _| s.open_auto_archive(),
                )
                .px(px(GUTTER))
                .w_full()
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(days.map(|days| {
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(rgb(self.palette.muted))
                        .child(days)
                })),
            )
    }

    fn open_archived_chats(&mut self, cx: &mut Context<Self>) {
        self.vibe.open_setup(ArchivedChats);
        let Some(menu) = &mut self.vibe.menu else {
            return;
        };
        menu.read = None;
        let host = menu.host.clone();
        if !self.vibe.host_state(&host).connected {
            self.connect_vibe_host(host, cx);
        }
        self.load_archived_chats(cx);
    }

    pub(super) fn load_archived_chats(&mut self, cx: &mut Context<Self>) {
        let v = &self.vibe;
        let Some(menu) = v
            .menu
            .as_ref()
            .filter(|m| v.setup == Some(ArchivedChats) && m.read.is_none())
        else {
            return;
        };
        let state = v.host_state(&menu.host);
        // A selection or an action of the workspace always goes first.
        if !state.connected
            || !state.installed
            || state.busy
            || v.requested.as_ref().is_some_and(|(id, _)| id == &menu.host)
        {
            return;
        }
        let q = json!({"op":"archivedChats","project":menu.project});
        #[cfg(debug_assertions)]
        if v.sample {
            let read = self.simulate(q, cx);
            if let Some(menu) = &mut self.vibe.menu {
                menu.read = Some(read.unwrap_or_default());
            }
            return;
        }
        let Some(conn) = v.connections.get(&menu.host).filter(|conn| {
            self.source_vibe(&menu.host)
                .is_some_and(|active| Arc::ptr_eq(&active, conn))
        }) else {
            return;
        };
        // This read has its own receipt. It neither makes the host busy nor confirms a draft.
        let read = match conn.vibe_request(state.version, q) {
            Ok(id) => Some(id),
            // The next poll has the current version, or an earlier read has ended by then.
            Err(Error::NotReady | Error::StaleGeneration) => None,
            Err(_) => Some(String::new()),
        };
        if read.is_some() {
            self.vibe.tick = 0;
        }
        if let Some(menu) = &mut self.vibe.menu {
            menu.read = read;
        }
        cx.notify();
    }

    pub(super) fn archived_chats(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let list = self.vibe.list("v-archived-list").py_1();
        let Some(menu) = &self.vibe.menu else {
            return column();
        };
        let state = self.vibe.host_state(&menu.host);
        let line = |text: &'static str| {
            div()
                .flex_shrink_0()
                .px(px(GUTTER))
                .py_2()
                .text_color(rgb(p.muted))
                .child(text)
        };
        if !state.connected {
            return column()
                .flex_1()
                .child(list.child(self.connection_controls(cx)));
        }
        if !state.installed {
            return column().flex_1().child(
                list.child(div().px(px(GUTTER)).py_2().child(state.runner_notice()))
                    .child(
                        fit(
                            self.vbtn("v-archived-setup", t("vibe.projects"), cx, |s, _, _| {
                                let host = s.vibe.project_host.take();
                                s.vibe.open_setup(Projects);
                                s.vibe.project_host = host;
                            }),
                        )
                        .px(px(GUTTER)),
                    ),
            );
        }
        let page = state
            .archived_chats
            .as_ref()
            .filter(|page| Some(&page.id) == menu.read.as_ref() && page.project == menu.project);
        let refused = menu.read.as_deref() == Some("");
        if refused || page.is_some_and(|page| page.failed) {
            return column().flex_1().child(
                list.child(line(t("vibe.stale")).text_color(rgb(p.danger)))
                    .child(
                        fit(
                            self.vbtn("v-archived-retry", t("vibe.refresh"), cx, |s, _, cx| {
                                s.open_archived_chats(cx)
                            }),
                        )
                        .px(px(GUTTER)),
                    ),
            );
        }
        let Some(page) = page.filter(|page| !page.loading) else {
            return column()
                .flex_1()
                .child(list.child(line(t("files.loading"))));
        };
        let mut chats = page
            .conversations
            .iter()
            .filter(|c| c.archived == 1)
            .peekable();
        if chats.peek().is_none() {
            return column().flex_1().child(list.child(
                line(t("vibe.archived_empty")).debug_selector(|| "v-archived-empty".into()),
            ));
        }
        let now = jiff::ZonedDateTime::now();
        column().flex_1().child(list.children(chats.map(|c| {
            let (h, k, cid) = (menu.host.clone(), menu.project.clone(), c.id.clone());
            let read = page.id.clone();
            self.conversation_row(format!("v-archived-{cid}"), c, &now, cx, move |s, _, cx| {
                // A replaced list can still have a queued keyboard or accessibility action.
                let v = &s.vibe;
                let state = v.host_state(&h);
                if v.setup == Some(ArchivedChats)
                    && v.menu.as_ref().is_some_and(|m| {
                        m.host == h && m.project == k && m.read.as_ref() == Some(&read)
                    })
                    && state.connected
                    && state.installed
                    && state.archived_chats.as_ref().is_some_and(|page| {
                        page.id == read
                            && page.project == k
                            && !page.failed
                            && !page.loading
                            && page
                                .conversations
                                .iter()
                                .any(|c| c.id == cid && c.archived == 1)
                    })
                {
                    s.open_vibe(h.clone(), k.clone(), Some(cid.clone()), cx)
                }
            })
            .pl(px(GUTTER))
        })))
    }

    /// A chat in a list. The end of a long name gives way to the time.
    pub(super) fn conversation_row(
        &self,
        id: String,
        c: &VibeConversation,
        now: &jiff::ZonedDateTime,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette;
        let state = c.status.as_deref().unwrap_or_default();
        let name = c.name.replace(char::is_control, " ");
        let (short, full) = completed(c.last_completed_at, now).unzip();
        let full = full.map(|full| tr!("vibe.last_completed", full));
        let archived = if c.archived != 0 {
            t("vibe.archived")
        } else {
            ""
        };
        let spoken: Vec<_> = [
            status_style(p, state).1,
            archived,
            &name,
            full.as_deref().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
        let spoken = spoken.join("  ");
        let hint = full.map_or_else(|| name.clone(), |full| format!("{name}\n{full}"));
        let (mark, label, time) = (
            format!("{id}-mark"),
            format!("{id}-name"),
            format!("{id}-time"),
        );
        self.vbutton(id.into(), spoken.into(), cx, action)
            .w_full()
            .flex_shrink_0()
            .h(px(32.))
            .pr(px(EDGE))
            .gap(px(6.))
            .native_tooltip(hint)
            .child(status_mark(p, state, mark))
            .child(
                div()
                    .debug_selector(move || label)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(name),
            )
            .children(short.map(|short| {
                div()
                    .debug_selector(move || time)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(p.muted))
                    .child(short)
            }))
    }

    /// Archives or resumes the chat this was drawn for, and only from the state it showed.
    pub(super) fn archive_action(
        &self,
        chat: &VibeConversation,
    ) -> impl Fn(&mut Self, &mut Window, &mut Context<Self>) + use<> {
        let key = self.vibe.key();
        let connection = self.vibe.archive_connection(&self.vibe.here.host);
        let revision = chat.revision;
        let archived = chat.archived;
        move |s, _, cx| {
            let v = &mut s.vibe;
            if v.key() != key
                || connection.is_none()
                || v.archive_connection(&v.here.host) != connection
                || v.target_host() != v.here.host
                || !v.state().connected
                || v.state().busy
                || v.switching_page()
                || v.state()
                    .chat()
                    .is_none_or(|c| c.archived != archived || c.revision != revision)
            {
                s.snackbar.show_snackbar(t("vibe.stale"));
                return;
            }
            v.close_setup();
            let expected = Expected::Chat {
                conversation: v.here.conversation.clone(),
                archived: u8::from(archived == 0),
            };
            s.change_archive(s.vibe.state().version, expected, cx);
        }
    }

    pub(super) fn resume_button(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let chat = self.vibe.state().chat().filter(|c| c.archived != 0)?;
        Some(
            self.vbtn(id, t("vibe.resume"), cx, self.archive_action(chat))
                .flex_shrink_0()
                .bg(rgb(self.palette.accent_fill))
                .text_color(rgb(self.palette.on_accent))
                .font_weight(FontWeight::SEMIBOLD),
        )
    }

    fn open_auto_archive(&mut self) {
        let interval = self.vibe.interval_base();
        if let Some(menu) = &mut self.vibe.menu {
            menu.interval = interval;
            self.vibe.open_setup(AutoArchive);
            self.vibe.navigation.reset_scroll("v-auto-archive");
        }
    }

    fn save_auto_archive(&mut self, shown: &Target, cx: &mut Context<Self>) {
        let v = &mut self.vibe;
        let Some(edit) = &shown.interval else { return };
        if v.setup != Some(AutoArchive)
            || v.menu.as_ref() != Some(shown)
            || !matches!(edit.step, Step::Editing | Step::Selecting(_))
        {
            return;
        }
        if edit.days == edit.original {
            v.back_setup();
            return;
        }
        let stale = || Step::Failed(t("vibe.stale").into());
        let state = v.target_state();
        let version = state.version;
        let step = if edit.days > MAX_DAYS
            || v.target_host() != shown.host
            || state.busy
            || v.requested.is_some()
            || v.selecting.is_some()
            || v.interval_base().is_none_or(|now| {
                now.connection != edit.connection
                    || now.revision != edit.revision
                    || now.original != edit.original
            })
            || matches!(&edit.step, Step::Selecting(id) if id.is_empty() || state.ack != *id || !state.error.is_empty())
        {
            stale()
        } else if v.checked_project().is_some() {
            self.change_archive(
                version,
                Expected::Days {
                    days: edit.days,
                    revision: edit.revision,
                },
                cx,
            )
            .map_or_else(stale, Step::Saving)
        } else if edit.step == Step::Editing {
            // This internal selection always requests the latest chat, even when a draft exists.
            self.open_vibe(shown.host.clone(), shown.project.clone(), None, cx);
            let v = &mut self.vibe;
            let receipt = v.selecting.as_ref().and_then(|s| s.receipt.clone());
            v.open_setup(AutoArchive);
            v.menu = Some(Target {
                from: None,
                ..shown.clone()
            });
            receipt
                .filter(|id| !id.is_empty())
                .map_or_else(stale, Step::Selecting)
        } else {
            stale()
        };
        if let Some(edit) = self.vibe.menu.as_mut().and_then(|m| m.interval.as_mut()) {
            edit.step = step;
        }
        cx.notify();
    }

    fn change_archive(
        &mut self,
        version: u64,
        expected: Expected,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let request = match expected {
            Expected::Chat { .. } => json!({"op":"archive"}),
            Expected::Days { days, .. } => json!({"op":"autoArchive","days":days}),
        };
        let connection = self.vibe.archive_connection(&self.vibe.here.host)?;
        let id = self.dispatch(version, request, cx)?;
        let here = &self.vibe.here;
        self.vibe.archive_changes.insert(
            here.host.clone(),
            Change {
                id: id.clone(),
                project: here.project.clone(),
                connection,
                expected,
            },
        );
        Some(id)
    }

    fn interval_choices(&self, menu: &Target, edit: &Interval, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let days = edit.days;
        let shown = std::rc::Rc::new(menu.clone());
        let change = |days: u8| {
            let shown = shown.clone();
            move |s: &mut Self, _: &mut Window, _: &mut Context<Self>| {
                if s.vibe.setup == Some(AutoArchive)
                    && let Some(current) = s.vibe.menu.as_mut().filter(|m| **m == *shown)
                    && let Some(edit) = &mut current.interval
                {
                    edit.days = days;
                }
            }
        };
        let on = days > 0;
        let enable = if edit.original > 0 {
            edit.original
        } else {
            FIRST_DAYS
        };
        let switch = self
            .vcheckbox(
                "v-auto-archive-toggle",
                t("vibe.auto_archive"),
                on,
                cx,
                change(if on { 0 } else { enable }),
            )
            .child(checked_state(p, on));
        let mut body = column().flex_shrink_0().gap_2().child(fit(switch)).child(
            div()
                .text_color(rgb(p.muted))
                .child(t("vibe.auto_archive_note")),
        );
        if on {
            let mut choices = row().flex_shrink_0().flex_wrap().gap_1();
            for n in 1..=MAX_DAYS {
                let chosen = n == days;
                let label = tr!("vibe.auto_archive_days", n);
                choices = choices.child(
                    self.vbutton(
                        format!("v-auto-archive-{n}").into(),
                        if chosen {
                            format!("{label} · {}", t("vibe.selected")).into()
                        } else {
                            label.into()
                        },
                        cx,
                        change(n),
                    )
                    .w(px(36.))
                    .px_0()
                    .justify_center()
                    .rounded_sm()
                    .border_color(rgb(if chosen { p.accent } else { p.line }))
                    .when(chosen, |d| {
                        d.bg(rgb(p.selection)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(n.to_string()),
                );
            }
            body = body
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr!("vibe.auto_archive_days", days)),
                )
                .child(choices);
        }
        body
    }

    pub(super) fn auto_archive(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let v = &self.vibe;
        let Some(menu) = &v.menu else { return column() };
        let state = v.target_state();
        let mut body = v.list("v-auto-archive").p(px(GUTTER)).gap_2();
        let mut buttons = row().flex_shrink_0().justify_end().p_2().gap_2();
        if !v.interval_saving() {
            buttons = buttons.child(self.vbtn(
                "v-auto-archive-cancel",
                t("common.cancel"),
                cx,
                |s, _, _| s.vibe.back_setup(),
            ));
        }
        let note = |text: String, color| div().flex_shrink_0().text_color(rgb(color)).child(text);
        let edit = menu.interval.as_ref();
        if let Some(edit) = edit.filter(|e| e.step == Step::Editing) {
            if v.checked_project().is_none() && state.connected && state.installed {
                body = body.child(note(t("vibe.auto_archive_open").into(), p.muted));
            }
            body = body.child(self.interval_choices(menu, edit, cx));
            if !state.connected {
                body = body.child(self.connection_controls(cx));
            } else if !state.installed {
                body = body.child(note(t("vibe.stale").into(), p.danger));
            } else if !state.busy {
                let shown = menu.clone();
                buttons = buttons.child(
                    self.vbtn(
                        "v-auto-archive-save",
                        t("common.save"),
                        cx,
                        move |s, _, cx| s.save_auto_archive(&shown, cx),
                    )
                    .bg(rgb(p.accent_fill))
                    .text_color(rgb(p.on_accent)),
                );
            }
        } else if let Some(Step::Failed(error)) = edit.map(|e| &e.step) {
            if &state.error != error {
                body = body.child(note(error.clone(), p.danger));
            }
            if v.interval_base().is_some() && !state.busy && v.selecting.is_none() {
                buttons = buttons.child(self.vbtn(
                    "v-auto-archive-refresh",
                    t("vibe.refresh"),
                    cx,
                    |s, _, _| s.open_auto_archive(),
                ));
            }
        } else if !state.connected {
            body = body.child(self.connection_controls(cx));
        } else {
            body = body.child(note(
                t(if edit.is_none() {
                    "vibe.stale"
                } else {
                    "files.loading"
                })
                .into(),
                p.muted,
            ));
        }
        column().flex_1().child(body).child(buttons)
    }
}

#[cfg(test)]
mod tests;
