//! Only named intents and identifiers cross the UI boundary. Always derive the
//! project, approval scope, settings and terminal working directory from this host.
use super::*;
pub const MAX_FALLBACKS: usize = 8;
fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidArgument)
    }
}
/// 0 is off, 1 delegates to the roles, 2 also lets them discuss and 3 leaves it to the CLI's own agents.
fn level(v: &Value) -> Result<u64> {
    v.as_u64().filter(|n| *n <= 3).ok_or(Error::InvalidArgument)
}
pub(super) fn set_level(settings: &mut Value, level: u64) {
    settings["orchestrate"] = matches!(level, 1 | 2).into();
    settings["discuss"] = (level == 2).into();
    settings["native"] = (level == 3).into();
}
fn string(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Error::InvalidArgument)
}
/// The question of a message that starts with `/btw`. Empty while it is still being typed.
pub fn aside(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix("/btw")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

impl VibeHostOverview {
    /// Apply the same validation to the in-memory demo as to a connected project.
    #[cfg(debug_assertions)]
    pub fn preview_settings(&self, input: &Value) -> Option<Value> {
        self.prepare(input).ok()?.get("settings").cloned()
    }

    fn checked_approval(&self, input: &Value) -> Result<&VibeApproval> {
        self.approvals
            .iter()
            .find(|a| a.id == input["approval"] && a.revision == input["revision"])
            .ok_or(Error::StaleGeneration)
    }

    pub(super) fn validate_profile(&self, profile: &Value) -> Result<()> {
        let agent = string(&profile["agent"])?;
        let model = string(&profile["model"])?;
        let effort = string(&profile["effort"])?;
        require(profile.as_object().is_some_and(|p| p.len() == 3))?;
        require(self.agents.iter().any(|a| {
            a.active
                && a.agent == agent
                && a.models
                    .get(model)
                    .is_some_and(|levels| effort.is_empty() || levels.iter().any(|s| s == effort))
        }))
    }

    pub(super) fn prepare(&self, input: &Value) -> Result<Value> {
        let op = string(&input["op"])?;
        // Fast is a setting, never an annotation on a message or an approval.
        require(input.get("fast").is_none() && (op == "fast" || input.get("enabled").is_none()))?;
        let confirmed = input["confirmed"] == true;
        require(self.installed || op == "install")?;
        if op == "sessionFolder" {
            let session = string(&input["session"])?;
            crate::command::target(session, '$')?;
            let name = string(&input["name"])?;
            require(
                input.as_object().is_some_and(|q| q.len() == 3)
                    && !name.is_empty()
                    && !name.contains(char::is_control)
                    && !manager_session(name),
            )?;
            return Ok(json!({"op":op,"session":session,"name":name}));
        }
        if op == "folders" {
            let path = string(&input["path"])?;
            let page = input["page"].as_u64().ok_or(Error::InvalidArgument)?;
            require(
                input.as_object().is_some_and(|q| q.len() == 3)
                    && path.chars().count() <= 4096
                    && !path.contains(char::is_control)
                    && page <= u32::MAX as u64,
            )?;
            return Ok(json!({"op":op,"path":path,"page":page}));
        }
        if op == "references" {
            require(self.selected().is_some() && input.as_object().is_some_and(|q| q.len() == 1))?;
            return Ok(json!({"op":op,"project":self.project}));
        }
        if op == "archivedChats" {
            let project = string(&input["project"])?;
            require(
                input.as_object().is_some_and(|q| q.len() == 2)
                    && !project.is_empty()
                    && self.projects.iter().any(|p| p.id == project),
            )?;
            return Ok(json!({"op":op,"project":project}));
        }
        if op == "homeOlder" {
            return Ok(json!({"op":op,"before":super::cursor(&self.home_events)?}));
        }
        if op == "homeBody" {
            let seqs = input["seqs"].as_array().ok_or(Error::InvalidArgument)?;
            require((1..=120).contains(&seqs.len()))?;
            for seq in seqs {
                let seq = seq.as_u64().ok_or(Error::InvalidArgument)?;
                require(
                    self.home_events
                        .binary_search_by_key(&seq, |e| e.seq)
                        .is_ok_and(|i| self.home_events[i].truncated),
                )?;
            }
            return Ok(json!({"op":op,"seqs":seqs}));
        }
        let mut q = json!({"op":op,"project":self.project,"conversation":self.conversation});
        if matches!(
            op,
            "install"
                | "hook"
                | "update"
                | "delete"
                | "restart"
                | "apply"
                | "module"
                | "removeRole"
                | "importSettings"
        ) {
            require(confirmed)?;
            q["confirmed"] = true.into();
        }
        let project = self.selected();
        let chat = self.chat();
        // A draft cannot mutate project defaults or override an existing conversation.
        // Unspecified fields inherit the project's settings at its checked revision.
        if let Some(initial) = input.get("initial") {
            require(op == "send" && self.conversation.is_empty())?;
            let fields = initial.as_object().ok_or(Error::InvalidArgument)?;
            require(!fields.is_empty())?;
            for (key, value) in fields {
                match key.as_str() {
                    "profile" => self.validate_profile(value)?,
                    "orchestrate" => _ = level(value)?,
                    "fast" => {
                        let choices = value.as_object().ok_or(Error::InvalidArgument)?;
                        require(
                            !choices.is_empty()
                                && choices.iter().all(|(agent, value)| {
                                    value.is_boolean()
                                        && agent::Agent::ALL.iter().any(|a| a.key() == agent)
                                        && self
                                            .fast
                                            .get(agent)
                                            .is_some_and(|s| !s.models.is_empty())
                                }),
                        )?;
                    }
                    _ => return Err(Error::InvalidArgument),
                }
            }
            q["initial"] = initial.clone();
        }
        // A device preference, not host state: only a new run can carry it.
        if let Some(yolo) = input.get("yolo") {
            require(matches!(op, "send" | "restart") && yolo.is_boolean())?;
            q["yolo"] = yolo.clone();
        }
        if let Some(project) = project {
            q["projectRevision"] = project.revision.into();
        }
        if let Some(chat) = chat {
            q["conversationRevision"] = chat.revision.into();
        }
        if matches!(
            op,
            "new" | "rename" | "renameProject" | "register" | "revise" | "send"
        ) {
            let value = string(&input["text"])?;
            require(!value.trim().is_empty() && value.len() <= 131072 && !value.contains('\0'))?;
            q["text"] = value.into();
        }
        if !matches!(op, "snapshot" | "install" | "register" | "usage") {
            require(project.is_some())?;
        }
        // Only a new run can start with a plan. What is sent during one belongs to that run.
        if let Some(plan) = input.get("plan") {
            require(op == "send" && plan.is_boolean() && !(plan == true && self.running()))?;
            if plan == true {
                q["plan"] = true.into();
            }
        }
        if let Some(target) = input["target"].as_str().filter(|v| !v.is_empty()) {
            require(matches!(op, "git" | "diff" | "module" | "send") && model::valid_path(target))?;
            q["target"] = target.into();
        }
        match op {
            "install" => require(!self.installed)?,
            "snapshot" => {
                let project = input["project"].as_str().unwrap_or(&self.project);
                require(project.is_empty() || self.projects.iter().any(|p| p.id == project))?;
                q["project"] = project.into();
                q["conversation"] = input["conversation"].as_str().unwrap_or_default().into();
                q["latest"] = (input["latest"] == true).into();
            }
            "older" => {
                q["op"] = "snapshot".into();
                q["before"] = super::cursor(&self.events)?.into();
            }
            "task" => {
                let id = string(&input["task"])?;
                require(id.is_empty() || self.tasks.iter().any(|t| t.id == id))?;
                q["op"] = "snapshot".into();
                q["task"] = id.into();
            }
            "register" | "new" | "renameProject" | "terminal" | "usage" => (),
            "rename" | "delete" => require(chat.is_some())?,
            "fast" => {
                let agent = string(&input["agent"])?;
                let enabled = input["enabled"].as_bool().ok_or(Error::InvalidArgument)?;
                let expected = self
                    .fast_request(agent, enabled)
                    .ok_or(Error::InvalidArgument)?;
                require(*input == expected)?;
                for field in ["agent", "enabled", "run", "session"] {
                    q[field] = expected[field].clone();
                }
            }
            // An archive list row never authorizes toggling the open conversation.
            "archive" => {
                require(chat.is_some() && input.as_object().is_some_and(|q| q.len() == 1))?
            }
            "orchestrate" => {
                require(chat.is_some())?;
                q["level"] = level(&input["level"])?.into();
            }
            "restart" => {
                require(
                    chat.is_some()
                        && matches!(self.status.as_str(), "failed" | "stopped")
                        && !self.run.is_empty()
                        && input["run"] == self.run,
                )?;
                q["run"] = self.run.clone().into();
            }
            "send" => {
                let target = q.get("target").is_some();
                if let Some(question) = aside(string(&input["text"])?).filter(|_| !target) {
                    // Side questions share a conversation's private /btw history.
                    require(chat.is_some() && !question.is_empty())?;
                    require(question.chars().count() <= 8192)?;
                    let text = question.into();
                    q["op"] = "aside".into();
                    q["text"] = text;
                    for choice in ["yolo", "plan"] {
                        q.as_object_mut().unwrap().remove(choice);
                    }
                } else {
                    require(self.conversation.is_empty() || chat.is_some())?;
                    // The host adds it to the running request, or starts the next one if that has just ended.
                    require(!self.running() || (self.status != "stopping" && !target))?;
                }
            }
            "stop" => {
                require(self.running() && input["run"] == self.run)?;
                q["run"] = self.run.clone().into();
            }
            "probe" | "hook" | "update" => {
                let agent = string(&input["agent"])?;
                require(agent::Agent::ALL.iter().any(|a| a.key() == agent))?;
                q["agent"] = agent.into();
                if op == "hook" {
                    let info = self
                        .agents
                        .iter()
                        .find(|a| a.agent == agent)
                        .ok_or(Error::NotReady)?;
                    require(
                        info.token.as_deref() == Some(string(&input["token"])?)
                            && input["install"].is_boolean(),
                    )?;
                    q["token"] = input["token"].clone();
                    q["install"] = input["install"].clone();
                    if let Some(detailed) = input.get("detailed") {
                        require(
                            input["install"] == true
                                && detailed.is_boolean()
                                && info.config["agent"] == agent
                                && info.config["supported"] == true
                                && info.config["status_collection"]["supported"] == true,
                        )?;
                        q["detailed"] = detailed.clone();
                    }
                }
            }
            "decide" | "revise" => {
                let a = self.checked_approval(input)?;
                require(matches!(
                    a.kind.as_str(),
                    "plan" | "limit" | "proposal" | "permission" | "question"
                ))?;
                q["approval"] = a.id.clone().into();
                q["revision"] = a.revision.into();
                if op == "revise" {
                    require(a.is_plan())?;
                } else if a.kind == "question" && input["answer"] != false {
                    let answer = if input["answer"].is_object() {
                        require(a.form.is_some())?;
                        &input["answer"]
                    } else {
                        &input["text"]
                    };
                    if let Some(form) = &a.form {
                        require(form.answer(answer).is_some())?;
                    } else {
                        let text = string(answer)?;
                        require(!text.trim().is_empty() && text.chars().count() <= 8192)?;
                    }
                    q["answer"] = answer.clone();
                } else {
                    require(input["answer"].is_boolean())?;
                    q["answer"] = input["answer"].clone();
                }
            }
            // One save with the checked revision of this project. The host accepts all of it or nothing.
            "importSettings" => {
                q["settings"] =
                    self.imported(string(&input["source"])?, string(&input["token"])?)?;
                q["op"] = "settings".into();
            }
            "toggle" | "collaborate" | "autoArchive" | "yoloCap" | "removeRole" | "renameRole"
            | "rolePrompt" | "model" | "removeFallback" | "raiseFallback" => {
                let mut config = project.ok_or(Error::NotReady)?.settings.clone();
                require(config.is_object())?;
                q["op"] = "settings".into();
                match op {
                    "toggle" => {
                        let field = string(&input["field"])?;
                        require(matches!(field, "isolate" | "autoPlan" | "autoApply"))?;
                        config[field] = (!config[field].as_bool().ok_or(Error::Protocol)?).into();
                    }
                    "collaborate" => {
                        set_level(&mut config, level(&input["level"])?);
                    }
                    "autoArchive" => {
                        require(input.as_object().is_some_and(|q| q.len() == 2))?;
                        config["autoArchiveDays"] = model::archive_days(&input["days"])
                            .ok_or(Error::InvalidArgument)?
                            .into();
                    }
                    "yoloCap" => {
                        require(input.as_object().is_some_and(|q| q.len() == 3))?;
                        // An older runner would refuse the whole save.
                        model::yolo_cap(&config["yoloCap"]).ok_or(Error::NotReady)?;
                        let (mode, tasks) = model::yolo_cap(input).ok_or(Error::InvalidArgument)?;
                        config["yoloCap"] = serde_json::json!({"mode":mode,"tasks":tasks});
                    }
                    "removeRole" | "renameRole" | "rolePrompt" => {
                        let roles = config["roles"].as_object_mut().ok_or(Error::Protocol)?;
                        let old = string(&input["role"])?;
                        let mut role = roles.remove(old).ok_or(Error::StaleGeneration)?;
                        if op == "renameRole" {
                            let name = string(&input["text"])?.trim();
                            require(valid_role_name(name) && !roles.contains_key(name))?;
                            roles.insert(name.into(), role);
                        } else if op == "rolePrompt" {
                            let prompt = string(&input["text"])?.trim();
                            require(valid_role_prompt(prompt))?;
                            let fields = role.as_object_mut().ok_or(Error::Protocol)?;
                            if prompt.is_empty() {
                                fields.remove("prompt");
                            } else {
                                fields.insert("prompt".into(), prompt.into());
                            }
                            roles.insert(old.into(), role);
                        }
                    }
                    // The snapshot's version is checked first, so an index always
                    // means the entry that the user saw.
                    "removeFallback" | "raiseFallback" => {
                        let list = config["fallback"].as_array_mut().ok_or(Error::Protocol)?;
                        let index = input["index"].as_u64().ok_or(Error::InvalidArgument)? as usize;
                        require(index < list.len())?;
                        if op == "removeFallback" {
                            list.remove(index);
                        } else {
                            require(index > 0)?;
                            list.swap(index, index - 1);
                        }
                    }
                    _ => {
                        let profile = &input["profile"];
                        let picker = string(&input["picker"])?;
                        self.validate_profile(profile)?;
                        if let Some(id) = picker.strip_prefix("task:") {
                            // The picker can outlive a revision made on another device.
                            // Never substitute a newer ticket for the one the user opened.
                            let approval = self.checked_approval(input)?;
                            require(
                                matches!(approval.kind.as_str(), "plan" | "limit")
                                    && self.status == "waiting"
                                    && self.tasks.iter().any(|t| {
                                        t.id == id && t.kind == "work" && t.status == "proposed"
                                    }),
                            )?;
                            q["op"] = "assign".into();
                            q["profile"] = profile.clone();
                            q["task"] = id.into();
                            q["approval"] = approval.id.clone().into();
                            q["revision"] = approval.revision.into();
                        } else if picker == "chat" {
                            require(chat.is_some())?;
                            q["op"] = "profile".into();
                            q["profile"] = profile.clone();
                        } else if picker == "main" {
                            config["main"] = profile.clone();
                        } else if picker == "fallback" {
                            // Choosing a listed model again moves it to the end.
                            let list = config["fallback"].as_array_mut().ok_or(Error::Protocol)?;
                            list.retain(|p| p != profile);
                            require(list.len() < MAX_FALLBACKS)?;
                            list.push(profile.clone());
                        } else {
                            let roles = config["roles"].as_object_mut().ok_or(Error::Protocol)?;
                            if picker == "add" {
                                let name = string(&input["text"])?.trim();
                                require(
                                    valid_role_name(name)
                                        && roles.len() < 32
                                        && !roles.contains_key(name),
                                )?;
                                roles.insert(name.into(), profile.clone());
                            } else {
                                let name =
                                    picker.strip_prefix("role:").ok_or(Error::InvalidArgument)?;
                                let role = roles.get_mut(name).ok_or(Error::StaleGeneration)?;
                                let mut next = profile.clone();
                                if let Some(prompt) = role.get("prompt") {
                                    next["prompt"] = prompt.clone();
                                }
                                *role = next;
                            }
                        }
                    }
                }
                if q["op"] == "settings" {
                    q["settings"] = config;
                }
            }
            "file" | "save" | "diff" | "git" | "apply" => {
                if matches!(op, "file" | "save" | "diff") {
                    let name = string(&input["name"])?;
                    require(model::valid_path(name))?;
                    q["name"] = name.into();
                }
                if let Some(id) = input["workspace"].as_str().filter(|s| !s.is_empty()) {
                    require(matches!(op, "diff" | "git" | "apply") && q.get("target").is_none())?;
                    let work = self
                        .workspaces
                        .iter()
                        .find(|w| w.id == id)
                        .ok_or(Error::StaleGeneration)?;
                    q["workspace"] = work.id.clone().into();
                    if op == "apply" {
                        require(work.status == "review" && input["digest"] == work.digest)?;
                        q["digest"] = work.digest.clone().into();
                    }
                } else {
                    require(op != "apply")?;
                }
                if op == "save" {
                    let rev = string(&input["revision"])?;
                    require(rev.len() == 64 && rev.bytes().all(|b| b.is_ascii_hexdigit()))?;
                    let body = string(&input["text"])?;
                    crate::sftp::validate_vibe_text(
                        body,
                        input["bom"] == true,
                        string(&input["newline"])?,
                    )
                    .map_err(|_| Error::InvalidArgument)?;
                    q["revision"] = rev.into();
                    q["text"] = body.into();
                }
            }
            "module" => {
                for field in ["commit", "current"] {
                    q[field] = string(&input[field])?.into();
                }
            }
            _ => return Err(Error::InvalidArgument),
        }
        // Check the final operation, including /btw and approvals that can resume work.
        if matches!(
            q["op"].as_str(),
            Some("send" | "aside" | "restart" | "decide" | "revise" | "assign")
        ) {
            require(chat.is_none_or(|c| c.archived == 0))?;
        }
        Ok(q)
    }
}
