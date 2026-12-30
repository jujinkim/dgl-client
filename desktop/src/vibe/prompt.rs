//! An editable prompt owns its input until cancellation or a matching reply.
//! Navigation may hide it, and polling may finish it while it is hidden.
use super::*;
#[cfg(test)]
mod tests;

#[derive(Clone, Default, PartialEq)]
pub(super) struct Target {
    page_host: String,
    project: String,
    chat: String,
    run: Option<String>,
    revision: Option<u64>,
}

#[derive(Clone, Default)]
pub(super) enum Status {
    #[default]
    Editing,
    Sending {
        id: String,
        edit: u64,
        text: SharedString,
    },
    Failed(String),
}

impl Prompt {
    pub(super) fn sending(&self) -> bool {
        matches!(self.status, Status::Sending { .. })
    }

    fn approval(&self) -> bool {
        matches!(text(&self.command["op"]), "revise" | "decide")
    }

    // Reading a draft requires its original workspace, even when a picker
    // targets a second host. Never rebind it to that workspace's new session.
    fn same_page(&self, panel: &Panel) -> bool {
        self.host == panel.target_host()
            && self.target.as_ref().is_some_and(|target| {
                target.page_host == panel.here.host
                    && target.project == panel.here.project
                    && target.chat == panel.here.conversation
            })
    }

    pub(super) fn current(&self, panel: &Panel) -> bool {
        self.same_page(panel)
            && self.connection == panel.prompt_connection(&self.host)
            && (self.command["op"] == "register" || !panel.switching_page())
            && self.target == panel.prompt_target(&self.command)
    }

    pub(super) fn notice<'a>(&'a self, panel: &Panel) -> Option<&'a str> {
        if self.target.is_none() || self.sending() {
            return None;
        }
        if let Status::Failed(reason) = &self.status {
            return Some(reason);
        }
        if !panel.target_state().connected {
            return Some(t("vibe.offline"));
        }
        (!self.current(panel)).then(|| t("vibe.stale"))
    }

    // An approval normally disappears on success. Check the original receipt
    // and destination here, never look up a replacement approval to acknowledge.
    fn finished(
        &mut self,
        host: &str,
        connection: Option<(u64, u64)>,
        state: &VibeHostOverview,
        cx: &App,
    ) -> bool {
        if self.host != host || state.busy {
            return false;
        }
        let Status::Sending { id, edit, text } = &self.status else {
            return false;
        };
        let Some(target) = &self.target else {
            return false;
        };
        let destination = match self.command["op"].as_str() {
            Some("register") => state.selected().is_some(),
            Some("send") if target.chat.is_empty() => {
                state.project == target.project && !state.conversation.is_empty()
            }
            _ => {
                state.project == target.project
                    && state.conversation == target.chat
                    && (!self.approval() || target.run.as_ref() == Some(&state.run))
            }
        };
        if self.connection != connection
            || !state.connected
            || !state.installed
            || !state.error.is_empty()
            || id.is_empty()
            || state.ack != *id
            || !destination
        {
            self.status = Status::Failed(if state.error.is_empty() {
                t("vibe.uncertain").into()
            } else {
                state.error.clone()
            });
            return false;
        }
        let input = self.input.read(cx);
        if input.is_composing() || *edit != input.edit_revision() || *text != input.content {
            self.status = Status::Editing;
            return false;
        }
        true
    }
}

impl Panel {
    pub(super) fn prompt_connection(&self, host: &str) -> Option<(u64, u64)> {
        self.connections.get(host).map(|conn| {
            let live = conn.state();
            (live.handle, live.generation.connection)
        })
    }

    // Pin what the user is editing. Unrelated log/progress updates are free to
    // advance the host version while the field is open.
    pub(super) fn prompt_target(&self, command: &Value) -> Option<Target> {
        let state = self.target_state();
        let op = text(&command["op"]);
        if op == "register" {
            return Some(Target {
                page_host: self.here.host.clone(),
                project: self.here.project.clone(),
                chat: self.here.conversation.clone(),
                ..Default::default()
            });
        }
        let project = state.selected()?;
        if matches!(op, "revise" | "decide") {
            state.approvals.iter().find(|a| {
                a.id == command["approval"]
                    && a.revision == command["revision"]
                    && if op == "revise" {
                        a.is_plan()
                    } else {
                        a.kind == "question"
                    }
            })?;
        }
        Some(Target {
            page_host: self.target_host().to_owned(),
            project: project.id.clone(),
            chat: state.conversation.clone(),
            run: matches!(op, "revise" | "decide" | "send").then(|| state.run.clone()),
            revision: match op {
                "rename" => Some(state.chat()?.revision),
                "renameProject" | "addRole" | "renameRole" | "rolePrompt" => Some(project.revision),
                _ => None,
            },
        })
    }

    pub(super) fn suspend_prompt(&mut self) {
        self.hide_prompt(true);
    }

    // Closing a pending form only hides it. A stale draft needs an explicit
    // discard, and neither kind should pop back up on the next render.
    pub(super) fn close_prompt(&mut self, discard: bool) {
        if !discard || self.prompt.as_ref().is_some_and(Prompt::sending) {
            self.hide_prompt(false);
        } else {
            self.prompt = None;
        }
    }

    fn hide_prompt(&mut self, auto_restore: bool) {
        if let Some(mut f) = self.prompt.take()
            && f.target.is_some()
        {
            // A picker is a transient read. Only keep the underlying form.
            f.folder_request = None;
            f.sessions = None;
            f.auto_restore = auto_restore;
            self.hidden_prompts.push(f);
        }
    }

    fn reopen_prompt(&mut self, index: usize, cx: &mut App) {
        let mut f = self.hidden_prompts.remove(index);
        if f.current(self) {
            f.version = self.target_state().version;
        }
        f.input.update(cx, TextInput::commit_composition);
        self.prompt = Some(f);
    }

    pub(super) fn reopen_form(&mut self, command: &Value, cx: &mut App) -> bool {
        let Some(index) = self.hidden_prompts.iter().rposition(|f| {
            f.same_page(self)
                && (f.command == *command
                    || (f.approval()
                        && f.command["op"] == command["op"]
                        && f.command["approval"] == command["approval"]))
        }) else {
            return false;
        };
        self.reopen_prompt(index, cx);
        true
    }

    pub(super) fn hidden_approval(&self) -> Option<usize> {
        self.hidden_prompts
            .iter()
            .rposition(|f| f.auto_restore && f.approval() && f.same_page(self))
    }

    pub(super) fn restore_prompt(&mut self, cx: &mut App) {
        if self
            .prompt
            .as_ref()
            .is_some_and(|f| f.target.is_some() && !f.same_page(self))
        {
            self.suspend_prompt();
        }
        if self.prompt.is_none()
            && self.setup.is_none()
            && self.here.screen != Home
            && let Some(i) = self.hidden_approval()
        {
            self.reopen_prompt(i, cx);
        }
    }

    pub(super) fn pending_prompt(&self, host: Option<&str>) -> bool {
        self.prompt
            .iter()
            .chain(&self.hidden_prompts)
            .any(|f| f.sending() && host.is_none_or(|h| f.host == h))
    }

    // A registration snapshot selects its result on the host. Only a matching
    // visible form may turn that selection into a visit on the desktop.
    pub(super) fn finish_prompts(
        &mut self,
        host: &str,
        state: &mut VibeHostOverview,
        cx: &App,
    ) -> bool {
        let registration = self
            .prompt
            .iter()
            .chain(&self.hidden_prompts)
            .any(|f| f.host == host && f.sending() && f.command["op"] == "register");
        let connection = self.prompt_connection(host);
        self.hidden_prompts
            .retain_mut(|f| !f.finished(host, connection, state, cx));
        if let Some(f) = self
            .prompt
            .take_if(|f| f.finished(host, connection, state, cx))
            && f.same_page(self)
        {
            if f.command["op"] == "register" {
                self.enter_project(host, state.project.clone(), state.conversation.clone());
                return true;
            } else if self.setup == Some(ChatMenu) && f.command["op"] == "rename" {
                self.close_setup();
            }
        }
        if registration
            && !state.busy
            && state.connected
            && state.installed
            && self.here.host == host
            && self.here.screen != Home
            && !self.here.project.is_empty()
            && (state.project != self.here.project || state.conversation != self.here.conversation)
            && self.requested.is_none()
            && self.selecting.is_none()
        {
            #[cfg(debug_assertions)]
            if self.sample {
                // The sample has no polling loop. Keep the open chat and the
                // updated project list just as the restoring snapshot would.
                *state = VibeHostOverview {
                    version: state.version,
                    projects: std::mem::take(&mut state.projects),
                    ack: std::mem::take(&mut state.ack),
                    ..self.state().clone()
                };
                return false;
            }
            self.request_current_page();
        }
        !registration
    }
}

impl Desktop {
    pub(super) fn prepare_prompt_input(
        &mut self,
        f: &Prompt,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if f.target.is_some() && self.vibe.prompt_activation.is_none() {
            self.vibe.prompt_activation = Some(cx.observe_window_activation(w, |s, w, cx| {
                if !w.is_window_active()
                    && let Some(f) = &s.vibe.prompt
                {
                    f.input.update(cx, TextInput::commit_composition);
                }
            }));
        }
        f.input.update(cx, |i, cx| {
            i.palette = self.palette;
            if !i.focus_handle(cx).is_focused(w) {
                i.commit_composition(cx);
            }
        });
    }

    // The original approval or role may no longer have a button of its own.
    pub(super) fn prompt_drafts(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let v = &self.vibe;
        if v.prompt.is_some() || v.setup.is_some() || v.here.screen == Home {
            return None;
        }
        let mut drafts = v
            .hidden_prompts
            .iter()
            .rev()
            .filter(|f| f.same_page(v) && f.command["op"] != "register")
            .peekable();
        drafts.peek()?;
        Some(
            self.vstrip("v-prompt-drafts")
                .children(drafts.enumerate().map(|(n, f)| {
                    let input = f.input.entity_id();
                    let id = if n == 0 {
                        "v-prompt-resume".into()
                    } else {
                        format!("v-prompt-resume-{n}")
                    };
                    self.vbtn(
                        id,
                        format!("{} · {}", t("vibe.draft"), f.label),
                        cx,
                        move |s, _, cx| {
                            let v = &mut s.vibe;
                            if v.prompt.is_none()
                                && v.setup.is_none()
                                && v.here.screen != Home
                                && let Some(i) = v
                                    .hidden_prompts
                                    .iter()
                                    .position(|f| f.input.entity_id() == input && f.same_page(v))
                            {
                                v.reopen_prompt(i, cx);
                            }
                        },
                    )
                    .text_color(rgb(self.palette.accent))
                })),
        )
    }

    pub(super) fn prompt_actions(&self, f: &Prompt, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let input = f.input.entity_id();
        let stale = f.target.is_some() && !f.current(&self.vibe);
        let mut actions = row().flex_wrap().justify_end();
        if f.command["op"] == "revise" && !stale && !f.sending() && width >= 460. {
            let shortcut = if cfg!(target_os = "macos") {
                "⌘ + Enter"
            } else {
                "Ctrl + Enter"
            };
            actions = actions.child(div().flex_1().text_color(rgb(p.muted)).child(shortcut));
        }
        let close = if f.sending() {
            "common.close"
        } else if stale {
            "editor.discard"
        } else {
            "vibe.cancel"
        };
        let discard = !f.sending();
        actions = actions.child(self.vbtn("v-no", t(close), cx, move |s, _, _| {
            if s.vibe
                .prompt
                .as_ref()
                .is_some_and(|f| f.input.entity_id() == input)
            {
                s.vibe.close_prompt(discard);
            }
        }));
        if f.sending() {
            return actions.child(t("vibe.sending"));
        }
        if stale {
            return actions.child(self.vbtn(
                "v-prompt-copy",
                t("vibe.copy"),
                cx,
                move |s, _, cx| {
                    if let Some(f) = &s.vibe.prompt
                        && f.input.entity_id() == input
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            f.input.read(cx).content.to_string(),
                        ));
                    }
                },
            ));
        }
        let confirm = match text(&f.command["op"]) {
            "addRole" => t("vibe.choose"),
            "rolePrompt" => t("common.save"),
            _ => &f.label,
        };
        actions.child(
            self.vbtn("v-yes", confirm.to_owned(), cx, move |s, w, cx| {
                if let Some(f) = &s.vibe.prompt
                    && f.input.entity_id() == input
                {
                    if f.target.is_some() {
                        w.focus(&f.input.focus_handle(cx));
                    }
                    s.confirm_vibe(cx);
                }
            })
            .bg(rgb(p.selection))
            .when(f.hooks.as_ref().is_some_and(|h| !h.install), |button| {
                button.text_color(rgb(p.danger))
            }),
        )
    }

    pub(super) fn submit_prompt(&mut self, f: &Prompt, cx: &mut Context<Self>) {
        if self.vibe.pending_prompt(Some(&f.host)) {
            return;
        }
        // A focus change can leave the UI one poll behind the connection.
        // Read once before dispatch, never retry a rejected request.
        if f.approval()
            && f.same_page(&self.vibe)
            && let Some(conn) = self.vibe.connections.get(&f.host)
            && let Some(next) = conn
                .vibe()
                .overview(self.vibe.target_state().version, false)
        {
            self.vibe.accept(&f.host, next, cx);
        }
        if self
            .vibe
            .prompt
            .as_ref()
            .is_none_or(|current| current.input != f.input)
        {
            return;
        }
        let state = self.vibe.target_state();
        let input = f.input.read(cx);
        let status = if !state.connected || !state.installed {
            Status::Failed(t("vibe.offline").into())
        } else if state.busy
            || self.vibe.connections.get(&f.host).is_some_and(|c| {
                let live = c.state();
                live.checking || !live.browses_sessions()
            })
        {
            Status::Failed(t("vibe.busy").into())
        } else if !f.current(&self.vibe) {
            Status::Failed(t("vibe.stale").into())
        } else {
            let edit = input.edit_revision();
            let text = input.content.clone();
            let mut q = f.command.clone();
            q["text"] = text.to_string().into();
            q["confirmed"] = true.into();
            match self.dispatch(state.version, q, cx) {
                Some(id) => Status::Sending { id, edit, text },
                None => Status::Failed(t("vibe.stale").into()),
            }
        };
        if let Some(prompt) = &mut self.vibe.prompt {
            prompt.status = status;
        }
        cx.notify();
    }
}
