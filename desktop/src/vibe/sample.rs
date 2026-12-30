//! Debug-only in-memory provider. No connection, installation or filesystem actions.
use super::*;

/// A request at level 2: a discussion, its outcome and the tasks that follow.
fn discuss(state: &mut VibeHostOverview) {
    let ux = json!({"agent":"Claude","model":"Sonnet","effort":"high"});
    let project = &mut state.projects[0].settings;
    project["roles"] = json!({"UX":ux,"Core":{"agent":"Codex","model":"gpt-5","effort":"high"},
        "Security":{"agent":"Grok","model":"grok-code","effort":""}});
    project["discuss"] = true.into();
    state.conversations[0].orchestrate = 2;
    state.approvals.clear();
    let long = "Retrying in the background keeps the workspace calm, but people must see that input is blocked.\n\n\
        - Show the host name and the elapsed time\n- Keep the draft and never resend it\n\n\
        A dialog would interrupt every short network change, so I recommend one line above the composer.";
    let members = json!({"members":[{"role":"UX","agent":"Claude"},{"role":"Core","agent":"Codex"},
        {"role":"Security","agent":"Grok"}]});
    let say = |name: &str, role: &str, turn: u32| json!({"name":name,"role":role,"turn":turn});
    let time = dgl_core::agent::now_ms() as f64 / 1000. - 400.;
    state.events = [
        ("user", "", "Fix reconnection after sleep and test the recovery path.", Value::Null),
        ("discuss", "Codex", "Should reconnection run silently or tell the user every time?", members),
        ("statement", "Claude", long, say("UX 1", "UX", 1)),
        ("statement", "Codex", "The generation check already blocks stale input. A silent retry is safe for 30 seconds.",
            say("Core 1", "Core", 1)),
        ("statement", "Grok", "A changed host key must always stop the retry and ask.", say("Security 1", "Security", 1)),
        ("statement", "Claude", "I agree with **Security**: a changed key needs a dialog. Everything else fits in one line.",
            say("UX 2", "UX", 2)),
        ("plan", "Codex", "Tasks to hand out: 2", Value::Null),
        ("delegate", "Codex", "Repair retry logic", json!({"peer":"AGY","name":"2","role":"Core",
            "done":"All recovery checks pass","depends":["1"]})),
        ("report", "AGY", "Added the generation check in `src/connection.rs`. 12 tests pass.",
            json!({"peer":"Codex","name":"2","role":"Core"})),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (kind, agent, body, exchange))| VibeEvent {
        seq: i as u64 + 1,
        kind: kind.into(),
        agent: agent.into(),
        model: match agent {
            "Claude" => "Sonnet",
            "Codex" => "gpt-5",
            "Grok" => "grok-code",
            "AGY" => "Gemini Pro",
            _ => "",
        }
        .into(),
        body: body.into(),
        time: Some(time + i as f64 * 40.),
        task: if exchange["peer"].is_string() { "1" } else { "" }.into(),
        exchange: serde_json::from_value(exchange).unwrap_or_default(),
        ..Default::default()
    })
    .collect();
    state.build_messages();
}

/// A plan that waits for the user, with a message and a side question sent while it was written.
fn propose(state: &mut VibeHostOverview) {
    let time = dgl_core::agent::now_ms() as f64 / 1000. - 200.;
    let plan = "**Plan**\n\n1. Check the connection generation in `src/connection.rs` before every retry.\n\
        2. Keep the draft and never send it again.\n3. Test sleep, network change and a changed host key.\n\n\
        **Risk**: a slow host can look disconnected for a moment.\n\n\
        **Question**: Should a retry stop after 30 seconds? I recommend it.";
    state.events = [
        (
            "user",
            "",
            "",
            "Fix reconnection after sleep and test the recovery path.",
        ),
        ("note", "sent", "", "Leave the manual mode as it is."),
        ("aside", "done", "", "Which file decides when to reconnect?"),
        (
            "reply",
            "",
            "Codex",
            "`src/connection.rs`. The timer is in `retry()`.",
        ),
        ("assistant", "", "Codex", plan),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (kind, delivery, agent, body))| VibeEvent {
        seq: i as u64 + 1,
        kind: kind.into(),
        state: delivery.into(),
        agent: agent.into(),
        model: if agent.is_empty() { "" } else { "gpt-5" }.into(),
        body: body.into(),
        time: Some(time + i as f64 * 20.),
        exchange: (kind == "reply").then(|| VibeExchange {
            question: "Which file decides when to reconnect?".into(),
            ..Default::default()
        }),
        ..Default::default()
    })
    .collect();
    state.status = "waiting".into();
    state.tasks.truncate(1);
    state.tasks[0].id = "propose".into();
    state.tasks[0].kind = "propose".into();
    state.tasks[0].status = "done".into();
    state.approvals = vec![VibeApproval {
        id: "proposal".into(),
        task: "propose".into(),
        kind: "proposal".into(),
        body: t("vibe.proposal_ready").into(),
        revision: 0,
        form: None,
    }];
    state.build_messages();
}

const DAY: f64 = 86_400.;

/// The archived chats of each project: a recent one, a long name from another year and one
/// that never finished.
fn archived_chats(project: &str) -> Vec<VibeConversation> {
    let now = dgl_core::agent::now_ms() as f64 / 1000.;
    let chats: &[(&str, &str, &str, Option<f64>)] = match project {
        "0" => &[
            ("a0", "Host key warnings", "done", Some(8.)),
            (
                "a1",
                "Compare every reconnection strategy for hosts that sleep, change networks or replace their keys",
                "stopped",
                Some(400.),
            ),
            ("a2", "Notes for a later release", "stopped", None),
        ],
        "1" => &[("a3", "Dashboard layout", "failed", Some(12.))],
        _ => &[],
    };
    chats
        .iter()
        .map(|&(id, name, status, days)| VibeConversation {
            id: id.into(),
            name: name.into(),
            status: Some(status.into()),
            orchestrate: 1,
            archived: 1,
            last_completed_at: days.map(|days| now - days * DAY),
            ..Default::default()
        })
        .collect()
}

/// When the chats that are still listed last finished. One runs again since then, one failed
/// after an answer and another one has not finished yet.
fn last_completed(id: &str) -> Option<f64> {
    let ago = match id {
        "0" => 3. * 3600.,
        "1" => 26. * 3600.,
        "4" => 5. * DAY,
        "5" => 370. * DAY,
        _ => return None,
    };
    Some(dgl_core::agent::now_ms() as f64 / 1000. - ago)
}

impl Desktop {
    pub(crate) fn preview_vibe(&mut self, screen: &str, cx: &mut Context<Self>) {
        self.vibe.sample = true;
        // No sample draft may reach the store of this account.
        self.vibe.keeper.use_vault(drafts::Memory::default());
        self.local.preferences.vibe_mode = true;
        self.local.preferences.vibe_yolo = (screen != "intro").then_some(true);
        self.vibe.here.host = "Mac Studio".into();
        let mut state: VibeHostOverview = serde_json::from_str(include_str!(
            "../../../androidApp/src/androidTest/assets/vibe.json"
        ))
        .unwrap();
        if let Some(d) = &mut state.detail {
            d.lines = diff_lines(&d.text);
        }
        for chat in &mut state.conversations {
            chat.last_completed_at = last_completed(&chat.id);
        }
        state.conversations.extend(archived_chats(&state.project));
        // The settings demo includes a different setup to compare. Other demos
        // rely on the shared projects starting with identical defaults.
        if matches!(screen, "settings" | "roles")
            && let Some(source) = state.projects.get_mut(1)
        {
            let settings = &mut source.settings;
            settings["main"]["effort"] = "low".into();
            settings["roles"] =
                json!({"Review":{"agent":"Claude","model":"Sonnet","effort":"low"}});
            if let Some(fallback) = settings["fallback"].as_array_mut() {
                fallback.reverse();
            }
            settings["discuss"] = true.into();
        }
        // The shared sample has fixed times. Show resets as far away as real ones.
        let now = dgl_core::agent::now_ms() as f64 / 1000.;
        for usage in &mut state.usage {
            usage.sampled = if usage.sampled > 0. { now - 90. } else { 0. };
            usage.blocked = if usage.blocked > 0. { now + 8000. } else { 0. };
            for limit in &mut usage.limits {
                let left = if limit.window == "five_hour" {
                    8000.
                } else {
                    300_000.
                };
                limit.resets_at = Some(now + left);
            }
        }
        self.vibe.close_setup();
        self.vibe.here.screen = match screen {
            "chat" | "settings" | "roles" | "collaboration" | "models" | "usage" | "team"
            | "levels" | "plan" | "fast" => Chat,
            "files" | "edit" | "conflict" => Files,
            "tasks" => Tasks,
            "changes" => Changes,
            _ => Home,
        };
        if matches!(screen, "team" | "levels") {
            discuss(&mut state);
        }
        if screen == "plan" {
            propose(&mut state);
        }
        if screen == "fast" {
            state.fast = serde_json::from_value(json!({
                "Codex":{"models":["gpt-5"],"model":"gpt-5","enabled":true,"applied":true,"session":"s"},
                "Claude":{"models":["Sonnet"]}
            }))
            .unwrap_or_default();
        }
        self.vibe.accept("Mac Studio", state, cx);
        match screen {
            "levels" => self.vibe.open_setup(Team),
            "fast" => self.vibe.open_setup(Fast),
            "usage" if self.vibe.inspector() != Some(Inspector::Usage) => {
                self.vibe.inspect(Inspector::Usage, 1240.)
            }
            "projects" => self.vibe.open_setup(Projects),
            "project-menu" | "archived" | "auto-archive" => {
                self.preview_project_menu(screen, cx);
            }
            "archived-chat" => {
                self.open_vibe("Mac Studio".into(), "0".into(), Some("a1".into()), cx);
                self.draft("Mac Studio:0:a1".into(), cx)
                    .update(cx, |i, cx| {
                        i.set_content("Continue with the second strategy.", cx)
                    });
            }
            "drafts" => {
                self.vibe.open_setup(Projects);
                for (project, text) in [
                    ("0", "Check the recovery after a network change."),
                    ("2", "Test the connection limit."),
                ] {
                    self.draft(format!("Mac Studio:{project}:"), cx)
                        .update(cx, |i, cx| i.set_content(text, cx));
                }
            }
            "settings" => self.vibe.open_setup(Settings),
            "roles" | "collaboration" => {
                self.vibe.open_setup(Settings);
                self.vibe.category = Some(if screen == "roles" { 1 } else { 2 });
            }
            "models" => {
                self.vibe.picker = "chat".into();
                self.vibe.open_setup(Models);
            }
            _ => (),
        }
        if matches!(screen, "edit" | "conflict")
            && let Some(b) = self.vibe.docs.values_mut().next()
        {
            b.editing = true;
            b.input.update(cx, |i, cx| {
                i.set_content(&i.content.replace("resume();", "restore();"), cx)
            });
            if screen == "conflict" {
                let mut latest = b.base.clone();
                latest.text.push_str("// Changed on host\n");
                b.latest = Some(latest);
            }
        }
    }
    pub(super) fn simulate(&mut self, q: Value, cx: &mut Context<Self>) -> Option<String> {
        self.vibe.sample_request = q.clone();
        let mut state = self.vibe.target_state().clone();
        state.version += 1;
        let id = state.version.to_string();
        if !matches!(text(&q["op"]), "references" | "folders" | "archivedChats") {
            state.ack = id.clone();
            state.folders = None;
        }
        let host = self.vibe.target_host().to_owned();
        match text(&q["op"]) {
            "folders" => {
                let path = match text(&q["path"]) {
                    "" => "/home",
                    path => path,
                };
                let child = match path {
                    "/" => Some("home"),
                    "/home" => Some("한 글 日本語"),
                    _ => None,
                };
                state.folders = Some(VibeFolders {
                    id: id.clone(),
                    path: path.into(),
                    parent: match path {
                        "/" => "",
                        "/home" => "/",
                        _ => "/home",
                    }
                    .into(),
                    entries: child
                        .into_iter()
                        .map(|name| VibeFolder {
                            name: name.into(),
                            path: format!("{}/{name}", path.trim_end_matches('/')),
                        })
                        .collect(),
                    ..Default::default()
                });
            }
            "references" => {
                state.references = Some(VibeReferences {
                    id: id.clone(),
                    paths: state
                        .detail
                        .iter()
                        .flat_map(|d| &d.entries)
                        .filter(|e| !e.directory)
                        .map(|e| e.name.clone())
                        .collect(),
                    ..Default::default()
                });
            }
            "snapshot" => {
                state.references = None;
                let previous_project = state.project.clone();
                let previous_chat = state.conversation.clone();
                if q.get("project").is_some() {
                    state.project = text(&q["project"]).into();
                }
                state.conversation = text(&q["conversation"]).into();
                if q["latest"] == true
                    && let Some(r) = state.summaries.iter().find(|r| r.project == state.project)
                {
                    state.conversation = r.conversation.clone();
                }
                if state.project != previous_project {
                    state.conversations = state
                        .summaries
                        .iter()
                        .filter(|r| r.project == state.project)
                        .map(|r| VibeConversation {
                            id: r.conversation.clone(),
                            name: r.name.clone(),
                            status: Some(r.status.clone()),
                            last_completed_at: last_completed(&r.conversation),
                            ..Default::default()
                        })
                        .chain(archived_chats(&state.project))
                        .collect();
                }
                if state.conversation.is_empty()
                    || state.conversation != previous_chat
                    || state.project != previous_project
                {
                    for fast in state.fast.values_mut() {
                        *fast = VibeFast {
                            models: std::mem::take(&mut fast.models),
                            ..Default::default()
                        };
                    }
                    state.status.clear();
                    state.run.clear();
                    state.events.clear();
                    state.messages.clear();
                    state.approvals.clear();
                    state.tasks.clear();
                    // An archived chat keeps what it was asked and how it ended.
                    if let Some(chat) = state.chat().filter(|c| c.archived != 0).cloned() {
                        state.status = chat.status.unwrap_or_default();
                        state.events.push(VibeEvent {
                            seq: 1,
                            kind: "user".into(),
                            body: chat.name,
                            ..Default::default()
                        });
                        state.build_messages();
                    }
                }
            }
            "archivedChats" => {
                let project = text(&q["project"]);
                let mut chats = if project == state.project {
                    state.conversations.clone()
                } else {
                    archived_chats(project)
                };
                chats.retain(|c| c.archived != 0);
                state.archived_chats = Some(VibeArchivedChats {
                    id: id.clone(),
                    project: project.into(),
                    conversations: chats,
                    ..Default::default()
                });
            }
            "archive" => {
                state.archived_chats = None;
                let id = state.conversation.clone();
                let chat = state.conversations.iter_mut().find(|c| c.id == id)?;
                chat.archived = 1 - chat.archived.min(1);
                if chat.archived != 0 {
                    state.summaries.retain(|r| r.conversation != id);
                }
            }
            "autoArchive" => {
                let days = q["days"].as_u64().filter(|days| *days <= 15)?;
                let project = state.projects.iter_mut().find(|p| p.id == state.project)?;
                project.settings["autoArchiveDays"] = days.into();
                project.revision += 1;
                self.vibe.hosts.get_mut(&host)?.busy = true;
            }
            "decide" => state
                .approvals
                .retain(|a| a.id != q["approval"] || a.revision != q["revision"]),
            "stop" => state.status = "stopped".into(),
            "send" => {
                if state.conversation.is_empty() {
                    let level = q["initial"]["orchestrate"]
                        .as_u64()
                        .map_or_else(|| state.level(), |n| n as u8);
                    for (agent, fast) in &mut state.fast {
                        fast.enabled = q["initial"]["fast"][agent] == true;
                    }
                    state.conversation = id.clone();
                    state.conversations.push(VibeConversation {
                        id: id.clone(),
                        name: text(&q["text"]).into(),
                        orchestrate: level,
                        profile: q["initial"]["profile"].clone(),
                        ..Default::default()
                    });
                }
                let (kind, body, delivery) = match dgl_core::vibe::aside(text(&q["text"])) {
                    Some(question) => ("aside", question, "running"),
                    None if state.running() => ("note", text(&q["text"]), "queued"),
                    None => ("user", text(&q["text"]), ""),
                };
                state.events.push(VibeEvent {
                    kind: kind.into(),
                    body: body.into(),
                    state: delivery.into(),
                    seq: state.version + 10,
                    ..Default::default()
                });
                state.build_messages();
            }
            "save" | "file" => {
                if let Some(d) = state.detail.as_mut().and_then(|d| d.document.as_mut()) {
                    if q["name"] != "." {
                        d.file = text(&q["name"]).into();
                    }
                    if q["op"] == "save" {
                        d.text = text(&q["text"]).into();
                        d.revision = id.clone();
                    }
                }
            }
            "toggle" => {
                let field = q["field"].as_str()?;
                let project = state.projects.iter_mut().find(|p| p.id == state.project)?;
                project.settings[field] = (project.settings[field] != true).into();
                // Keep the displayed version busy until the deferred reply arrives.
                self.vibe.hosts.get_mut(&host)?.busy = true;
            }
            "collaborate" | "importSettings" => {
                let source = if q["op"] == "importSettings" {
                    let preview = state.imports.iter().find(|p| {
                        p.project == q["source"]
                            && p.token == q["token"]
                            && p.ready
                            && q["confirmed"] == true
                    })?;
                    Some(
                        state
                            .projects
                            .iter()
                            .find(|p| p.id == preview.project)?
                            .settings
                            .clone(),
                    )
                } else {
                    None
                };
                let project = state.projects.iter_mut().find(|p| p.id == state.project)?;
                let level = if let Some(settings) = source {
                    for key in ["main", "roles", "fallback"] {
                        project.settings[key] = settings[key].clone();
                    }
                    collaboration_level(&settings) as u64
                } else {
                    q["level"].as_u64()?
                };
                project.settings["orchestrate"] = matches!(level, 1 | 2).into();
                project.settings["discuss"] = (level == 2).into();
                project.settings["native"] = (level == 3).into();
                project.revision += 1;
                state.error.clear();
                self.vibe.hosts.get_mut(&host)?.busy = true;
            }
            "fast" => {
                let fast = state.fast.get_mut(text(&q["agent"]))?;
                fast.enabled = q["enabled"] == true;
                fast.pending =
                    !text(&q["run"]).is_empty() && fast.applied.unwrap_or_default() != fast.enabled;
            }
            "orchestrate" => {
                if let Some(c) = state
                    .conversations
                    .iter_mut()
                    .find(|c| c.id == state.conversation)
                {
                    c.orchestrate = q["level"].as_u64()? as u8;
                }
            }
            "model" if text(&q["picker"]).starts_with("task:") => {
                let task = text(&q["picker"]).strip_prefix("task:")?;
                let item = state
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == task && t.status == "proposed")?;
                let approval = state.approvals.iter_mut().find(|a| {
                    a.id == q["approval"]
                        && a.revision == q["revision"]
                        && matches!(a.kind.as_str(), "plan" | "limit")
                })?;
                item.profile = q["profile"].clone();
                approval.revision += 1;
            }
            "model" if q["picker"] == "chat" => {
                if let Some(c) = state
                    .conversations
                    .iter_mut()
                    .find(|c| c.id == state.conversation)
                {
                    c.profile = q["profile"].clone();
                }
            }
            "model" => {
                let project = state.projects.iter_mut().find(|p| p.id == state.project)?;
                let picker = text(&q["picker"]);
                if picker == "main" {
                    project.settings["main"] = q["profile"].clone();
                } else if picker == "fallback" {
                    project.settings["fallback"]
                        .as_array_mut()?
                        .push(q["profile"].clone());
                } else {
                    let role = picker
                        .strip_prefix("role:")
                        .unwrap_or_else(|| text(&q["text"]));
                    project.settings["roles"][role] = q["profile"].clone();
                }
            }
            "removeFallback" | "raiseFallback" => {
                let project = state.projects.iter_mut().find(|p| p.id == state.project)?;
                let list = project.settings["fallback"].as_array_mut()?;
                let index = q["index"].as_u64()? as usize;
                if q["op"] == "removeFallback" {
                    list.remove(index);
                } else {
                    list.swap(index, index - 1);
                }
            }
            "apply" => state.workspaces.clear(),
            "register" => {
                state.project = format!("new-{id}");
                state.projects.push(VibeProject {
                    name: text(&q["text"]).into(),
                    path: text(&q["text"]).into(),
                    id: state.project.clone(),
                    ..Default::default()
                });
                state.conversation.clear();
                state.conversations.clear();
                state.messages.clear();
                state.events.clear();
                state.tasks.clear();
                state.approvals.clear();
                state.status.clear();
            }
            _ => (),
        }
        let entity = cx.entity();
        cx.defer(move |cx| {
            entity.update(cx, |s, cx| {
                s.vibe.accept(&host, state, cx);
                cx.notify()
            })
        });
        Some(id)
    }
}
