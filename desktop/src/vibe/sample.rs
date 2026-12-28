//! Debug-only in-memory provider. No connection, installation or filesystem actions.
use super::*;
impl Desktop {
    pub(crate) fn preview_vibe(&mut self, screen: &str, cx: &mut Context<Self>) {
        self.vibe.sample = true;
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
            "chat" | "settings" | "models" | "usage" => Chat,
            "files" | "edit" | "conflict" => Files,
            "tasks" => Tasks,
            "changes" => Changes,
            _ => Home,
        };
        self.vibe.accept("Mac Studio", state, cx);
        match screen {
            "usage" if self.vibe.inspector() != Some(Inspector::Usage) => {
                self.vibe.inspect(Inspector::Usage, 1240.)
            }
            "projects" => self.vibe.open_setup(Projects),
            "settings" => self.vibe.open_setup(Settings),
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
        if !matches!(text(&q["op"]), "references" | "folders") {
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
                            ..Default::default()
                        })
                        .collect();
                }
                if state.conversation.is_empty()
                    || state.conversation != previous_chat
                    || state.project != previous_project
                {
                    state.status.clear();
                    state.run.clear();
                    state.events.clear();
                    state.messages.clear();
                    state.approvals.clear();
                    state.tasks.clear();
                }
            }
            "decide" => state
                .approvals
                .retain(|a| a.id != q["approval"] || a.revision != q["revision"]),
            "stop" => state.status = "stopped".into(),
            "send" => {
                if state.conversation.is_empty() {
                    let enabled = q["initial"]["orchestrate"].as_bool().unwrap_or_else(|| {
                        state
                            .selected()
                            .is_some_and(|p| p.settings["orchestrate"] == true)
                    });
                    state.conversation = id.clone();
                    state.conversations.push(VibeConversation {
                        id: id.clone(),
                        name: text(&q["text"]).into(),
                        orchestrate: u8::from(enabled),
                        profile: q["initial"]["profile"].clone(),
                        ..Default::default()
                    });
                }
                state.events.push(VibeEvent {
                    kind: "user".into(),
                    body: text(&q["text"]).into(),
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
            "orchestrate" => {
                if let Some(c) = state
                    .conversations
                    .iter_mut()
                    .find(|c| c.id == state.conversation)
                {
                    c.orchestrate ^= 1;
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
