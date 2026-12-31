//! A single read of any project in the current host subscription. Its receipt
//! and conversation rows belong only to this page, never to the selected chat.
use super::*;

impl Board {
    pub(super) fn start_archived_chats(&mut self, request: &Value, id: &str) -> Result<()> {
        if self
            .pending
            .as_ref()
            .is_some_and(|r| r["op"] != "archivedChats")
        {
            return Err(Error::NotReady);
        }
        self.archived_chats = Some(VibeArchivedChats {
            id: id.into(),
            project: request["project"]
                .as_str()
                .ok_or(Error::InvalidArgument)?
                .into(),
            loading: true,
            ..Default::default()
        });
        Ok(())
    }

    pub(super) fn clear_archived_chats(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|r| r["op"] == "archivedChats")
        {
            self.pending = None;
        }
        if self.archived_chats.take().is_some() {
            self.changed();
        }
    }

    pub(super) fn accept_archived_chats(&mut self, mut reply: Value, request: &Value) {
        if !self.subscribed() {
            self.clear_archived_chats();
            return;
        }
        let Some(result) = &mut self.archived_chats else {
            return;
        };
        if !result.loading || request["id"] != result.id || request["project"] != result.project {
            return;
        }
        result.loading = false;
        result.failed = true;
        if reply["installed"] == true
            && reply.get("error").is_none()
            && reply["requestId"] == result.id
            && reply["project"] == result.project
            && let Ok(chats) =
                serde_json::from_value::<Vec<VibeConversation>>(reply["conversations"].take())
            && chats.iter().all(|c| !c.id.is_empty() && c.archived == 1)
        {
            result.conversations = chats;
            result.failed = false;
        }
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Value {
        json!({"installed":true,"project":"p","conversation":"c",
            "projects":[{"id":"p","revision":7,"settings":{"roles":{},"autoPlan":true,"isolate":false}},
                        {"id":"other","revision":3,"settings":{"autoArchiveDays":15}}],
            "conversations":[{"id":"c","revision":5},{"id":"old","archived":1,"lastCompletedAt":null}],
            "detail":{"document":{"file":"src/main.rs","text":"open","revision":"edit"}},
            "events":[{"seq":1,"kind":"user","body":"start"}],"seq":1,
            "tasks":[{"id":"t","status":"running"}],"run":"r","status":"running"})
    }

    fn board() -> Board {
        let mut b = Board {
            requested: Some(Instant::now()),
            ..Default::default()
        };
        b.receive(snapshot(), &b.scope(), 4).unwrap();
        b.snapshot.ack = "sent".into();
        b
    }

    fn read(b: &mut Board, project: &str, id: &str) -> Value {
        let input = json!({"op":"archivedChats","project":project});
        let mut request = b.prepare(&input).unwrap();
        assert_eq!(request, input);
        request["id"] = id.into();
        b.start_archived_chats(&request, id).unwrap();
        request
    }

    fn reply(project: &str, id: &str) -> Value {
        json!({"installed":true,"project":project,"requestId":id,
            "conversations":[{"id":"past","archived":1,"revision":8,"lastCompletedAt":1700000000.25}]})
    }

    #[test]
    fn old_and_current_chat_rows_keep_unknown_and_fractional_completion_times() {
        let mut b = board();
        assert!(b.snapshot.archived_chats.is_none());
        assert!(
            b.snapshot
                .conversations
                .iter()
                .all(|c| c.last_completed_at.is_none())
        );
        assert_eq!(b.snapshot.selected().unwrap().auto_archive_days(), 0);
        assert_eq!(b.snapshot.projects[1].auto_archive_days(), 15);
        let mut newer = snapshot();
        newer["conversations"][0]["lastCompletedAt"] = json!(1700000000.125);
        newer["archivedChats"] = json!({"id":"unsolicited","project":"p"});
        b.receive(newer, &b.scope(), 4).unwrap();
        assert!(b.snapshot.archived_chats.is_none());
        assert_eq!(
            b.snapshot.chat().unwrap().last_completed_at,
            Some(1700000000.125)
        );
        let wire = serde_json::to_value(&b.snapshot).unwrap();
        assert_eq!(wire["conversations"][0]["lastCompletedAt"], 1700000000.125);
        assert!(wire["conversations"][1]["lastCompletedAt"].is_null());
    }

    #[test]
    fn a_yolo_cap_replaces_only_itself_and_needs_a_runner_that_knows_it() {
        let mut b = board();
        let change = json!({"op":"yoloCap","mode":"block","tasks":96});
        assert_eq!(b.prepare(&change), Err(Error::NotReady));
        assert_eq!(b.snapshot.projects[0].yolo_cap(), None);
        b.snapshot.projects[0].settings["yoloCap"] = json!({"mode":"warn","tasks":48});
        assert_eq!(b.snapshot.projects[0].yolo_cap(), Some(("warn", 48)));
        let mut expected = b.snapshot.projects[0].settings.clone();
        expected["yoloCap"] = json!({"mode":"block","tasks":96});
        let q = b.prepare(&change).unwrap();
        assert_eq!((&q["op"], &q["settings"]), (&json!("settings"), &expected));
        for invalid in [
            json!({"op":"yoloCap","mode":"block"}),
            json!({"op":"yoloCap","mode":"other","tasks":48}),
            json!({"op":"yoloCap","mode":"warn","tasks":15}),
            json!({"op":"yoloCap","mode":"warn","tasks":513}),
            json!({"op":"yoloCap","mode":"warn","tasks":48,"project":"other"}),
        ] {
            assert_eq!(b.prepare(&invalid), Err(Error::InvalidArgument));
        }
    }

    #[test]
    fn auto_archive_replaces_only_the_checked_projects_days() {
        let mut b = board();
        let change = |days: Value| json!({"op":"autoArchive","days":days});
        let previous = b.snapshot.selected().unwrap().settings.clone();
        for days in 0..=15 {
            let q = b.prepare(&change(days.into())).unwrap();
            let mut expected = previous.clone();
            expected["autoArchiveDays"] = days.into();
            assert_eq!(
                q,
                json!({"op":"settings","project":"p","projectRevision":7,
                "conversation":"c","conversationRevision":5,"settings":expected})
            );
        }
        assert_eq!(b.snapshot.selected().unwrap().settings, previous);
        for days in [
            json!(-1),
            json!(16),
            json!(1.5),
            json!(true),
            json!("7"),
            Value::Null,
        ] {
            assert_eq!(b.prepare(&change(days)), Err(Error::InvalidArgument));
        }
        for invalid in [
            json!({"op":"autoArchive"}),
            json!({"op":"autoArchive","days":1,"project":"other"}),
            json!({"op":"autoArchive","days":1,"projectRevision":99}),
            json!({"op":"autoArchive","days":1,"settings":{}}),
            json!({"op":"toggle","field":"autoArchiveDays"}),
        ] {
            assert_eq!(b.prepare(&invalid), Err(Error::InvalidArgument));
        }
        b.snapshot.projects[0].settings["autoArchiveDays"] = 12.into();
        for op in [
            json!({"op":"toggle","field":"autoPlan"}),
            json!({"op":"collaborate","level":2}),
        ] {
            assert_eq!(b.prepare(&op).unwrap()["settings"]["autoArchiveDays"], 12);
        }
        let op = change(0.into());
        assert!(!b.current(b.version - 1, &op));
        b.summary = true;
        assert_eq!(b.prepare(&op), Err(Error::NotReady));
        b.summary = false;
        b.snapshot.project.clear();
        assert!(b.prepare(&op).is_err());
        b.invalidate();
        assert_eq!(b.prepare(&op), Err(Error::NotReady));
    }

    #[test]
    fn archived_chats_cannot_start_or_resume_work_but_can_be_restored() {
        let mut b = board();
        b.snapshot.conversations[0].archived = 1;
        b.snapshot.approvals.push(VibeApproval {
            id: "plan".into(),
            kind: "plan".into(),
            revision: 2,
            ..Default::default()
        });
        let send = json!({"op":"send","text":"more","project":"p","conversation":"c"});
        assert!(b.current(b.version - 1, &send));
        for input in [
            send,
            json!({"op":"send","text":" /btw question"}),
            json!({"op":"decide","approval":"plan","revision":2,"answer":true}),
            json!({"op":"revise","approval":"plan","revision":2,"text":"change"}),
        ] {
            assert_eq!(b.prepare(&input), Err(Error::InvalidArgument));
        }
        b.snapshot.status = "failed".into();
        let restart = json!({"op":"restart","confirmed":true,"run":"r"});
        assert_eq!(b.prepare(&restart), Err(Error::InvalidArgument));
        assert!(
            b.prepare(&json!({"op":"send","text":"new","plan":true}))
                .is_err()
        );
        let restore = json!({"op":"archive"});
        assert!(!b.current(b.version - 1, &restore));
        for extra in [
            json!({"op":"archive","project":"other","conversation":"past"}),
            json!({"op":"archive","conversationRevision":4}),
        ] {
            assert_eq!(b.prepare(&extra), Err(Error::InvalidArgument));
        }
        let mut q = b.prepare(&restore).unwrap();
        assert_eq!(
            q,
            json!({"op":"archive","project":"p","conversation":"c",
            "projectRevision":7,"conversationRevision":5})
        );
        q["id"] = "restore".into();
        b.receive(
            json!({"installed":true,"requestId":"restore","error":"stale"}),
            &q,
            4,
        )
        .unwrap();
        assert_eq!(b.snapshot.ack, "sent");
        assert!(b.prepare(&restart).is_err());
        let mut restored = snapshot();
        restored["status"] = "failed".into();
        restored["requestId"] = "restore2".into();
        restored["conversations"][0]["revision"] = 6.into();
        q["id"] = "restore2".into();
        b.receive(restored, &q, 4).unwrap();
        assert_eq!(b.snapshot.ack, "restore2");
        assert_eq!(b.prepare(&restart).unwrap()["conversationRevision"], 6);
    }

    #[test]
    fn archive_read_is_scoped_to_a_listed_project_and_preserves_the_active_workspace() {
        let mut b = board();
        for input in [
            json!({"op":"archivedChats"}),
            json!({"op":"archivedChats","project":""}),
            json!({"op":"archivedChats","project":"foreign"}),
            json!({"op":"archivedChats","project":"p","id":"spoof"}),
            json!({"op":"archivedChats","project":"other","conversation":"c"}),
        ] {
            assert_eq!(b.prepare(&input), Err(Error::InvalidArgument));
        }
        b.selected_tasks.insert("c".into(), "t".into());
        let before = b.snapshot.clone();
        let request = read(&mut b, "other", "list");
        b.busy = true;
        let pending = json!({"op":"send","id":"draft","text":"next"});
        b.pending = Some(pending.clone());
        let mut data = reply("other", "list");
        data["ack"] = "draft".into();
        b.receive(data, &request, 4).unwrap();
        assert_eq!(b.snapshot, before);
        assert_eq!(b.scope()["task"], "t");
        assert!(b.busy && b.error.is_empty());
        assert_eq!(b.pending, Some(pending));
        let page = b.archived_chats.unwrap();
        assert!(!page.loading && !page.failed);
        assert_eq!(page.project, "other");
        assert_eq!(page.conversations[0].last_completed_at, Some(1700000000.25));
    }

    #[test]
    fn home_without_a_selection_exposes_the_read_only_until_the_subscription_changes() {
        let client = Client::default();
        client.overview(0, true);
        let mut b = client.board.lock().unwrap();
        let home = json!({"installed":true,"projects":[{"id":"p"}]});
        let scope = b.scope();
        b.receive(home, &scope, 4).unwrap();
        assert!(!b.detail_ready);
        let q = read(&mut b, "p", "fromHome");
        b.receive(reply("p", "fromHome"), &q, 4).unwrap();
        drop(b);
        let view = client.overview(0, true).unwrap();
        assert!(view.project.is_empty() && view.conversations.is_empty() && view.ack.is_empty());
        let wire = serde_json::to_value(&view).unwrap();
        let page = &wire["archivedChats"];
        assert_eq!(page["id"], "fromHome");
        assert_eq!(page["project"], "p");
        assert_eq!(page["loading"], false);
        assert_eq!(page["failed"], false);
        assert_eq!(page["conversations"][0]["lastCompletedAt"], 1700000000.25);
        let detail = client.overview(view.version, false).unwrap();
        assert!(detail.archived_chats.is_none());
        let late = read(&mut client.board.lock().unwrap(), "p", "fromPanel");
        client.overview(0, true);
        let mut b = client.board.lock().unwrap();
        b.receive(reply("p", "fromPanel"), &late, 4).unwrap();
        assert!(b.archived_chats.is_none());
    }

    #[cfg(feature = "vibe-test-support")]
    #[test]
    fn connection_queues_the_latest_archive_read_without_displacing_actions() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let host = serde_json::from_value(json!({"id":"test","alias":"test",
            "hostname":"localhost","username":"test","credentialRef":"test"}))
        .unwrap();
        let (conn, runner) = Connection::vibe_fixture(host, &runtime);
        let overview = || conn.vibe().overview(0, false).unwrap();
        runner.reply(snapshot());
        let list = json!({"op":"archivedChats","project":"other"});
        let version = overview().version;
        conn.vibe_request(version, list.clone()).unwrap();
        assert_eq!(
            conn.vibe_request(version, list.clone()),
            Err(Error::StaleGeneration)
        );
        let id = conn.vibe_request(overview().version, list.clone()).unwrap();
        let loading = overview();
        assert!(!loading.busy && loading.ack.is_empty());
        let page = loading.archived_chats.unwrap();
        assert!(page.loading && !page.failed && page.conversations.is_empty());
        assert_eq!(page.id, id);
        let request = runner.reply(reply("other", &id));
        assert_eq!(
            request,
            json!({"op":"archivedChats","project":"other","id":id})
        );
        assert_eq!(
            overview().archived_chats.unwrap().conversations[0].id,
            "past"
        );
        conn.vibe_request(overview().version, list.clone()).unwrap();
        let send = conn
            .vibe_request(overview().version, json!({"op":"send","text":"next"}))
            .unwrap();
        assert!(overview().archived_chats.is_none());
        assert_eq!(
            conn.vibe_request(overview().version, list),
            Err(Error::NotReady)
        );
        assert_eq!(runner.reply(snapshot())["id"], send);
        assert_eq!(overview().ack, send);
        conn.close();
        runtime.block_on(conn.join());
    }

    #[test]
    fn only_the_latest_archive_read_in_the_same_subscription_and_generation_can_finish() {
        let mut b = board();
        let old = read(&mut b, "other", "old");
        let new = read(&mut b, "p", "new");
        let version = b.version;
        b.receive(reply("other", "old"), &old, 4).unwrap();
        assert_eq!(
            b.receive(reply("p", "new"), &new, 3),
            Err(Error::StaleGeneration)
        );
        let mut wrong = new.clone();
        wrong["project"] = "other".into();
        b.receive(reply("other", "new"), &wrong, 4).unwrap();
        assert!(b.archived_chats.as_ref().unwrap().loading);
        assert_eq!(b.version, version);
        b.receive(reply("p", "new"), &new, 4).unwrap();
        let done = b.archived_chats.clone();
        b.receive(reply("other", "old"), &old, 4).unwrap();
        b.receive(json!({"requestId":"new","error":"stale"}), &new, 4)
            .unwrap();
        assert_eq!(b.archived_chats, done);
        let last = read(&mut b, "other", "last");
        b.requested = Some(Instant::now() - Duration::from_secs(8));
        b.receive(reply("other", "last"), &last, 4).unwrap();
        assert!(b.archived_chats.is_none());
        assert_eq!(
            b.prepare(&json!({"op":"archivedChats","project":"p"})),
            Err(Error::NotReady)
        );
        b.requested = Some(Instant::now());
        let request = read(&mut b, "other", "pending");
        b.invalidate();
        assert!(b.archived_chats.is_none());
        b.receive(snapshot(), &b.scope(), 5).unwrap();
        assert_eq!(
            b.receive(reply("other", "pending"), &request, 4),
            Err(Error::StaleGeneration)
        );
        assert!(b.archived_chats.is_none());
    }

    #[test]
    fn a_removed_project_or_a_restored_chat_invalidates_its_archive_list() {
        let mut b = board();
        let read_other = read(&mut b, "other", "removed");
        let mut current = snapshot();
        current["projects"].as_array_mut().unwrap().pop();
        b.receive(current, &b.scope(), 4).unwrap();
        b.receive(reply("other", "removed"), &read_other, 4)
            .unwrap();
        assert!(b.archived_chats.is_none());

        let read_here = read(&mut b, "p", "here");
        b.receive(reply("p", "here"), &read_here, 4).unwrap();
        let mut opened = snapshot();
        opened["conversation"] = "past".into();
        opened["conversations"] = reply("p", "here")["conversations"].take();
        b.receive(opened.clone(), &b.scope(), 4).unwrap();
        assert!(b.archived_chats.is_some());
        let mut restore = b.prepare(&json!({"op":"archive"})).unwrap();
        restore["id"] = "restore".into();
        opened["requestId"] = "restore".into();
        opened["conversations"][0]["archived"] = 0.into();
        opened["conversations"][0]["revision"] = 9.into();
        b.receive(opened, &restore, 4).unwrap();
        assert!(b.archived_chats.is_none());
        assert_eq!(b.snapshot.ack, "restore");
    }

    #[test]
    fn invalid_archive_replies_fail_locally_and_an_empty_list_is_a_success() {
        let mut b = board();
        let before = b.snapshot.clone();
        for (key, bad) in [
            ("installed", json!(false)),
            ("requestId", json!("another")),
            ("project", json!("p")),
            ("error", json!("invalid")),
            ("conversations", Value::Null),
            ("conversations", json!([{"id":"active","archived":0}])),
        ] {
            let request = read(&mut b, "other", "read");
            let mut data = reply("other", "read");
            data[key] = bad;
            b.receive(data, &request, 4).unwrap();
            let result = b.archived_chats.as_ref().unwrap();
            assert!(!result.loading && result.failed && result.conversations.is_empty());
            assert!(b.error.is_empty() && !b.busy);
            assert_eq!(b.snapshot, before);
        }
        let request = read(&mut b, "other", "empty");
        let mut data = reply("other", "empty");
        data["conversations"] = json!([]);
        b.receive(data, &request, 4).unwrap();
        let result = b.archived_chats.as_ref().unwrap();
        assert!(!result.loading && !result.failed && result.conversations.is_empty());
    }
}
