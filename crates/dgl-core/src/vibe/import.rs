//! A one-time copy of another project's agents. The candidates come from the snapshot of one
//! host account, so neither a project of another host nor the open project can be a source.
use super::request::set_level;
use super::*;
use std::collections::BTreeMap;

/// Everything a copy takes over. All other settings of the open project stay as they are.
#[derive(serde::Serialize)]
struct Setup {
    main: Value,
    roles: BTreeMap<String, Value>,
    fallback: Vec<Value>,
    level: u8,
}
impl Setup {
    fn of(settings: &Value) -> Self {
        Self {
            main: settings["main"].clone(),
            roles: settings["roles"]
                .as_object()
                .map(|roles| roles.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default(),
            fallback: settings["fallback"].as_array().cloned().unwrap_or_default(),
            level: collaboration_level(settings),
        }
    }
}

fn item(kind: &str, name: String, current: Value, next: Value) -> VibeImportItem {
    let state = match (current.is_null(), next.is_null()) {
        _ if current == next => "kept",
        (true, _) => "added",
        (_, true) => "removed",
        _ => "changed",
    };
    VibeImportItem {
        kind: kind.into(),
        name,
        state: state.into(),
        current,
        next,
        error: String::new(),
    }
}

impl VibeHostOverview {
    /// Why the open project cannot use this model. The host checks it again before it saves.
    fn unusable(&self, profile: &Value) -> String {
        if self.validate_profile(profile).is_ok() {
            return String::new();
        }
        let name = profile["agent"].as_str().unwrap_or_default();
        if self.checking_agents.iter().any(|a| a == name) {
            return t("vibe.discovering").into();
        }
        match self.agents.iter().find(|a| a.agent == name) {
            Some(a) if a.active => Some(t("vibe.model_error").into()),
            Some(a) => a.error.clone().filter(|e| !e.is_empty()),
            None => None,
        }
        .unwrap_or_else(|| t("vibe.unchecked").into())
    }

    fn import(&self, target: &VibeProject, source: &VibeProject) -> VibeImport {
        let (old, new) = (Setup::of(&target.settings), Setup::of(&source.settings));
        let mut items = vec![item(
            "main",
            String::new(),
            old.main.clone(),
            new.main.clone(),
        )];
        let names: std::collections::BTreeSet<_> =
            old.roles.keys().chain(new.roles.keys()).collect();
        for name in names {
            let at = |roles: &BTreeMap<String, Value>| roles.get(name).cloned().unwrap_or_default();
            items.push(item("role", name.clone(), at(&old.roles), at(&new.roles)));
        }
        for i in 0..old.fallback.len().max(new.fallback.len()) {
            let at = |list: &[Value]| list.get(i).cloned().unwrap_or_default();
            let name = (i + 1).to_string();
            items.push(item("fallback", name, at(&old.fallback), at(&new.fallback)));
        }
        items.push(item(
            "level",
            String::new(),
            old.level.into(),
            new.level.into(),
        ));
        for item in &mut items {
            // As on the host, a choice this project already made is not checked again.
            // Moving a listed fallback agent is no new choice either.
            let known = item.kind == "fallback" && old.fallback.contains(&item.next);
            if item.kind != "level" && !known && matches!(item.state.as_str(), "added" | "changed")
            {
                if item.kind == "role" {
                    let next = role::profile(&item.next);
                    if next != role::profile(&item.current) {
                        item.error = self.unusable(&next);
                    }
                } else {
                    item.error = self.unusable(&item.next);
                }
            }
        }
        let changed = items.iter().any(|item| item.state != "kept");
        let blocked = items.iter().any(|item| !item.error.is_empty());
        // What the user compared, on both sides. Neither a new chat nor a change of any other
        // setting makes a preview outdated, although both raise the project's revision.
        let seen = json!([target.id, old, source.id, new]).to_string();
        VibeImport {
            project: source.id.clone(),
            name: source.name.clone(),
            path: source.path.clone(),
            token: Sha256::digest(seen.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            ready: changed && !blocked,
            notice: match (changed, blocked) {
                (false, _) => t("vibe.import_same"),
                (_, true) => t("vibe.import_blocked"),
                _ => "",
            }
            .into(),
            items,
        }
    }

    /// Also used by isolated fixtures. Nothing is saved until one of the previews is applied.
    pub fn build_imports(&mut self) {
        self.imports = self.selected().map_or_else(Vec::new, |target| {
            self.projects
                .iter()
                // Without a main agent there is nothing to take over yet.
                .filter(|p| p.id != target.id && p.settings["main"].is_object())
                .map(|source| self.import(target, source))
                .collect()
        });
    }

    /// The complete settings of the open project after the copy. The caller adds its revision.
    pub(super) fn imported(&self, source: &str, token: &str) -> Result<Value> {
        let target = self.selected().ok_or(Error::NotReady)?;
        let source = self
            .projects
            .iter()
            .find(|p| p.id == source && p.id != target.id && p.settings["main"].is_object())
            .ok_or(Error::InvalidArgument)?;
        let preview = self.import(target, source);
        if preview.token != token {
            return Err(Error::StaleGeneration);
        }
        if !preview.ready {
            return Err(Error::NotReady);
        }
        let mut config = target.settings.clone();
        if !config.is_object() {
            return Err(Error::Protocol);
        }
        let setup = Setup::of(&source.settings);
        config["main"] = setup.main;
        config["roles"] = json!(setup.roles);
        config["fallback"] = setup.fallback.into();
        set_level(&mut config, setup.level.into());
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Language, text_in};

    fn profile(agent: &str, model: &str, effort: &str) -> Value {
        json!({"agent":agent,"model":model,"effort":effort})
    }
    fn state() -> VibeHostOverview {
        let (codex, claude) = (
            profile("Codex", "gpt", "high"),
            profile("Claude", "sonnet", ""),
        );
        serde_json::from_value(json!({
            "installed":true, "project":"target", "conversation":"chat",
            "conversations":[{"id":"chat","revision":4,"orchestrate":0,"profile":claude}],
            "projects":[
                {"id":"target","name":"Target","path":"/t","revision":7,"settings":{
                    "main":claude, "roles":{"docs":claude,"review":claude}, "fallback":[claude],
                    "orchestrate":false, "discuss":false, "native":true,
                    "isolate":true, "autoPlan":true, "autoApply":false, "autoArchiveDays":7}},
                {"id":"source","name":"Source","path":"/s","revision":2,"settings":{
                    "main":codex, "roles":{"review":codex,"test":claude}, "fallback":[codex,claude],
                    "orchestrate":true, "discuss":true, "native":false,
                    "isolate":false, "autoPlan":false, "autoApply":true, "autoArchiveDays":1}},
                {"id":"empty","name":"Empty","path":"/e","settings":{"main":null,"roles":{},"fallback":[]}}],
            "agents":[{"agent":"Codex","active":true,"models":{"gpt":["high"]}},
                      {"agent":"Claude","active":true,"models":{"sonnet":["high"]}}]
        }))
        .unwrap()
    }
    fn preview(state: &VibeHostOverview) -> VibeImport {
        let mut state = state.clone();
        state.build_imports();
        assert_eq!(state.imports.len(), 1);
        state.imports.remove(0)
    }
    fn apply(token: &str) -> Value {
        json!({"op":"importSettings","source":"source","token":token,"confirmed":true})
    }

    #[test]
    fn role_guidance_is_visible_in_the_comparison_and_included_in_the_token() {
        let mut state = state();
        let mut role = state.projects[0].settings["roles"]["review"].clone();
        role["prompt"] = "Review recovery".into();
        state.projects[1].settings["roles"]["review"] = role.clone();
        state.projects[1].settings["roles"]["test"]["prompt"] = "Cover retries".into();
        let shown = preview(&state);
        assert!(shown.ready);
        let row = shown.items.iter().find(|i| i.name == "review").unwrap();
        assert_eq!(row.state, "changed");
        assert_eq!(row.next, role);
        assert_eq!(
            state.prepare(&apply(&shown.token)).unwrap()["settings"]["roles"]["review"],
            role
        );
        state.projects[1].settings["roles"]["review"]["prompt"] = "Review logs".into();
        assert_eq!(
            state.prepare(&apply(&shown.token)),
            Err(Error::StaleGeneration)
        );
    }

    #[test]
    fn a_copy_takes_only_the_agents_and_leaves_every_other_setting_and_chat() {
        let state = state();
        let shown = preview(&state);
        assert_eq!(
            (&*shown.project, &*shown.name, &*shown.path),
            ("source", "Source", "/s")
        );
        assert!(shown.ready && shown.notice.is_empty());
        let rows: Vec<_> = shown
            .items
            .iter()
            .map(|i| (&*i.kind, &*i.name, &*i.state))
            .collect();
        assert_eq!(
            rows,
            [
                ("main", "", "changed"),
                ("role", "docs", "removed"),
                ("role", "review", "changed"),
                ("role", "test", "added"),
                ("fallback", "1", "changed"),
                ("fallback", "2", "added"),
                ("level", "", "changed"),
            ]
        );
        assert_eq!(
            (&shown.items[6].current, &shown.items[6].next),
            (&json!(3), &json!(2))
        );
        let request = state.prepare(&apply(&shown.token)).unwrap();
        let (old, new) = (&state.projects[0].settings, &state.projects[1].settings);
        let mut expected = old.clone();
        for key in [
            "main",
            "roles",
            "fallback",
            "orchestrate",
            "discuss",
            "native",
        ] {
            expected[key] = new[key].clone();
        }
        assert_eq!(request["op"], "settings");
        assert_eq!(request["project"], "target");
        assert_eq!(request["conversation"], "chat");
        assert_eq!(request["projectRevision"], 7);
        assert_eq!(request["settings"], expected);
        assert_eq!(request["settings"]["isolate"], true);
        assert_eq!(request["settings"]["autoPlan"], true);
        assert_eq!(request["settings"]["autoApply"], false);
        assert_eq!(request["settings"]["autoArchiveDays"], 7);
        assert!(request.get("profile").is_none() && request.get("level").is_none());
    }

    #[test]
    fn only_another_configured_project_of_this_host_can_be_copied_after_a_confirmation() {
        let state = state();
        let token = preview(&state).token;
        for source in ["target", "empty", "project-of-another-host", ""] {
            let mut request = apply(&token);
            request["source"] = source.into();
            assert_eq!(
                state.prepare(&request),
                Err(Error::InvalidArgument),
                "{source}"
            );
        }
        let mut request = apply(&token);
        request.as_object_mut().unwrap().remove("confirmed");
        assert_eq!(state.prepare(&request), Err(Error::InvalidArgument));
        let mut nothing = state.clone();
        nothing.project.clear();
        nothing.build_imports();
        assert!(nothing.imports.is_empty());
        assert_eq!(nothing.prepare(&apply(&token)), Err(Error::InvalidArgument));
    }

    #[test]
    fn a_preview_is_only_outdated_once_what_it_showed_has_changed() {
        let state = state();
        let request = apply(&preview(&state).token);
        let mut newer = state.clone();
        // Another chat in either project, or a setting that is not copied.
        newer.projects[0].revision = 9;
        newer.projects[1].revision = 5;
        newer.projects[0].settings["isolate"] = false.into();
        newer.projects[0].settings["autoArchiveDays"] = 0.into();
        newer.projects[1].settings["autoArchiveDays"] = 15.into();
        let q = newer.prepare(&request).unwrap();
        assert_eq!(q["projectRevision"], 9);
        assert_eq!(q["settings"]["isolate"], false);
        assert_eq!(q["settings"]["autoArchiveDays"], 0);
        for (project, key, value) in [
            (0, "main", profile("Codex", "gpt", "")),
            (0, "roles", json!({})),
            (1, "roles", json!({})),
            (
                1,
                "fallback",
                json!([
                    profile("Claude", "sonnet", ""),
                    profile("Codex", "gpt", "high")
                ]),
            ),
            (1, "discuss", false.into()),
        ] {
            let mut changed = state.clone();
            changed.projects[project].settings[key] = value;
            assert_eq!(
                changed.prepare(&request),
                Err(Error::StaleGeneration),
                "{project} {key}"
            );
        }
        let mut moved = state.clone();
        moved.projects.push(VibeProject {
            id: "other".into(),
            ..state.projects[0].clone()
        });
        moved.project = "other".into();
        assert_eq!(moved.prepare(&request), Err(Error::StaleGeneration));
    }

    #[test]
    fn one_unusable_model_blocks_the_whole_copy_and_names_the_reason() {
        let mut state = state();
        let request = apply(&preview(&state).token);
        let errors = |state: &VibeHostOverview| -> Vec<String> {
            let shown = preview(state);
            assert!(!shown.ready);
            assert_eq!(shown.notice, t("vibe.import_blocked"));
            assert_eq!(state.prepare(&request), Err(Error::NotReady));
            shown.items.into_iter().map(|i| i.error).collect()
        };
        // The unusable model is in every slot that would change. Claude is chosen already.
        state.agents[0].models.clear();
        let missing = t("vibe.model_error");
        assert_eq!(errors(&state), [missing, "", missing, "", missing, "", ""]);
        state.agents[0].active = false;
        state.agents[0].error = Some("sign in first".into());
        assert_eq!(errors(&state)[0], "sign in first");
        state.checking_agents = vec!["Codex".into()];
        assert_eq!(errors(&state)[0], t("vibe.discovering"));
        state.checking_agents.clear();
        state.agents.remove(0);
        assert_eq!(errors(&state)[0], t("vibe.unchecked"));
        // Without a check of Claude, only the new role needs one. The host has the same rule.
        state.agents.clear();
        let unchecked = t("vibe.unchecked");
        assert_eq!(
            errors(&state),
            [unchecked, "", unchecked, unchecked, unchecked, "", ""]
        );
    }

    #[test]
    fn an_equal_setup_has_nothing_to_apply() {
        let mut state = state();
        state.projects[1].settings = state.projects[0].settings.clone();
        state.projects[1].settings["autoApply"] = true.into();
        let shown = preview(&state);
        assert!(!shown.ready && shown.items.iter().all(|i| i.state == "kept"));
        assert_eq!(shown.notice, t("vibe.import_same"));
        assert_eq!(state.prepare(&apply(&shown.token)), Err(Error::NotReady));
    }

    #[test]
    fn a_refused_or_lost_copy_keeps_the_settings_and_is_never_sent_again() {
        let mut b = Board::default();
        let mut snapshot = serde_json::to_value(state()).unwrap();
        b.receive(snapshot.clone(), &b.scope(), 1).unwrap();
        let before = b.snapshot.projects.clone();
        let mut q = b.prepare(&apply(&preview(&b.snapshot).token)).unwrap();
        q["id"] = "copy".into();
        assert_eq!(b.snapshot.projects, before);
        for code in ["stale", "model"] {
            b.busy = true;
            let reply = json!({"installed":true,"requestId":"copy","error":code});
            b.receive(reply, &q, 1).unwrap();
            assert!(!b.busy && b.snapshot.ack.is_empty());
            assert_eq!((b.error.as_str(), &b.snapshot.projects), (code, &before));
        }
        b.busy = true;
        b.pending = Some(q.clone());
        b.invalidate();
        assert_eq!((b.error.as_str(), b.pending.is_none()), ("uncertain", true));
        // A new connection needs its own snapshot first.
        assert_eq!(b.prepare(&apply("")), Err(Error::NotReady));
        b.receive(snapshot.clone(), &b.scope(), 2).unwrap();
        snapshot["projects"][0]["settings"] = q["settings"].clone();
        snapshot["requestId"] = "copy".into();
        b.receive(snapshot, &q, 2).unwrap();
        assert_eq!(b.snapshot.ack, "copy");
        assert_eq!(b.snapshot.projects[1], before[1]);
        assert_eq!(b.snapshot.conversations[0].profile["agent"], "Claude");
    }

    #[test]
    fn only_the_open_workspace_receives_previews() {
        let client = Client::default();
        let snapshot = serde_json::to_value(state()).unwrap();
        {
            let mut b = client.board.lock().unwrap();
            let scope = b.scope();
            b.receive(snapshot, &scope, 1).unwrap();
        }
        let open = client.overview(0, false).unwrap();
        assert_eq!(open.imports, [preview(&open)]);
        let sent = serde_json::to_value(&open).unwrap();
        assert_eq!(sent["imports"][0]["items"][1]["next"], Value::Null);
        assert!(client.overview(0, true).unwrap().imports.is_empty());
        client.disconnect();
        assert!(client.overview(0, false).unwrap().imports.is_empty());
    }

    #[test]
    fn both_apps_share_the_texts_of_the_preview() {
        let korean = |key| text_in(Language::korean(), key);
        assert_eq!(korean("vibe.import_project"), "타 프로젝트에서 불러오기");
        // The state of an item is the end of its key.
        for key in [
            "vibe.import_added",
            "vibe.import_apply",
            "vibe.import_changed",
            "vibe.import_current",
            "vibe.import_empty",
            "vibe.import_kept",
            "vibe.import_next",
            "vibe.import_note",
            "vibe.import_removed",
            "vibe.import_unset",
        ] {
            assert_ne!(korean(key), text_in(Language::english(), key));
            assert_ne!(korean(key), text_in(Language::japanese(), key));
        }
    }
}
