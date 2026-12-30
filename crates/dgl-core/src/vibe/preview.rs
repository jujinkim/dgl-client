//! Read-only views of other visible conversations. One extra snapshot per poll,
//! on the existing pipe. These reads never select a target or consume an ack.
use super::*;

pub(super) struct Preview {
    project: String,
    conversation: String,
    leased: Instant,
    refreshed: Option<Instant>,
    snapshot: Option<VibeHostOverview>,
}

impl Preview {
    fn matches(&self, project: &str, conversation: &str) -> bool {
        self.project == project && self.conversation == conversation
    }
}

/// What a view of one conversation shows, without the host's own state.
fn page(state: VibeHostOverview) -> VibeHostOverview {
    VibeHostOverview {
        seq: state.detail_seq(),
        conversations: state.chat().cloned().into_iter().collect(),
        project: state.project,
        conversation: state.conversation,
        fast: state.fast,
        messages: state.messages,
        events: state.events,
        older: state.older,
        tasks: state.tasks,
        approvals: state.approvals,
        decision: state.decision,
        review_task: state.review_task,
        review_reason: state.review_reason,
        applying: state.applying,
        workspaces: state.workspaces,
        run: state.run,
        status: state.status,
        target: state.target,
        ..Default::default()
    }
}

impl Preview {
    fn store(&mut self, mut view: VibeHostOverview) {
        view.version = self.snapshot.as_ref().map_or(0, |s| s.version);
        if self.snapshot.as_ref() != Some(&view) {
            // Disjoint from command versions, still representable as a Kotlin Long.
            view.version = (rand::random::<u64>() >> 2) | (1 << 62);
            self.snapshot = Some(view);
        }
    }
}

impl Board {
    fn expire_previews(&mut self) {
        self.previews
            .retain(|p| p.leased.elapsed() < Duration::from_secs(4));
    }

    pub(super) fn next_preview(&mut self) -> Option<Value> {
        self.expire_previews();
        if self.pending.is_some() || self.busy || !self.snapshot.installed {
            return None;
        }
        let open = &self.snapshot;
        let next = self
            .previews
            .iter_mut()
            // The subscription itself already reads the open conversation.
            .filter(|p| self.summary || !p.matches(&open.project, &open.conversation))
            .filter(|p| {
                p.refreshed
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(850))
            })
            .min_by_key(|p| p.refreshed)?;
        next.refreshed = Some(Instant::now());
        let mut request =
            json!({"op":"snapshot","project":next.project,"conversation":next.conversation});
        // The runner leaves a long report out unless its task is named.
        if let Some(task) = self.selected_tasks.get(&next.conversation) {
            request["resultTask"] = task.clone().into();
        }
        Some(request)
    }

    /// The detail subscription takes over the loaded pages, keeping the lease.
    /// A later preview must start from that detail, even if paging didn't change seq.
    pub(super) fn take_preview(
        &mut self,
        detail: &VibeHostOverview,
    ) -> Result<Option<VibeHostOverview>> {
        let Some(slot) = self
            .previews
            .iter_mut()
            .find(|p| p.matches(&detail.project, &detail.conversation))
        else {
            return Ok(None);
        };
        if slot.snapshot.as_ref().is_some_and(|p| p.seq > detail.seq) {
            return Err(Error::StaleGeneration);
        }
        Ok(slot.snapshot.take())
    }

    /// The open conversation is about to be replaced. If it stays visible, its view goes on
    /// from what was shown, including the older pages that a new snapshot leaves out.
    pub(super) fn leave_open(&mut self) {
        let open = &self.snapshot;
        if let Some(slot) = self
            .previews
            .iter_mut()
            .find(|p| p.matches(&open.project, &open.conversation))
            // Home advances the host sequence but leaves the chat detail behind.
            // An existing preview has continued that chat since the last detail.
            && slot.snapshot.is_none()
        {
            slot.store(page(open.clone()));
        }
    }

    pub(super) fn accept_preview(&mut self, generation: u64, request: &Value, reply: Value) {
        if self.generation != Some(generation)
            || reply.get("requestId").is_some()
            || reply["installed"] != true
            || reply["project"] != request["project"]
            || reply["conversation"] != request["conversation"]
        {
            return;
        }
        let Ok(mut state) = serde_json::from_value::<VibeHostOverview>(reply) else {
            return;
        };
        let Some(slot) = self
            .previews
            .iter_mut()
            .find(|p| p.matches(&state.project, &state.conversation))
        else {
            return;
        };
        // Home can start polling the open chat without replacing it first.
        let open = &self.snapshot;
        let same = slot.matches(&open.project, &open.conversation);
        let known = slot.snapshot.as_ref().or_else(|| same.then_some(open));
        if state.chat().is_none()
            || (same && open.seq > state.seq)
            || known.is_some_and(|old| old.seq > state.seq)
        {
            return;
        }
        let (events, messages) = known.map_or((&[][..], &[][..]), |s| (&s.events, &s.messages));
        state.older = merge_page(events, &mut state.events, None, state.older);
        state.rebuild_messages(messages);
        slot.store(page(state));
    }
}

impl Client {
    /// Renew alongside overview() for a visible, unfocused tab. The result
    /// contains display data only. It cannot be used to issue commands.
    /// A tab that is about to lose focus keeps its loaded pages if this is called
    /// before the next conversation is selected.
    pub fn preview(
        &self,
        project: &str,
        conversation: &str,
        after: u64,
    ) -> Option<VibeHostOverview> {
        let mut board = self.board.lock().unwrap();
        board.expire_previews();
        let offset = board.clock_offset_ms;
        if conversation.is_empty()
            || conversation.len() > 256
            || board.generation.is_none()
            || !board.snapshot.projects.iter().any(|p| p.id == project)
        {
            return None;
        }
        if let Some(slot) = board
            .previews
            .iter_mut()
            .find(|p| p.matches(project, conversation))
        {
            slot.leased = Instant::now();
            let mut view = slot
                .snapshot
                .as_ref()
                .filter(|s| s.version != after)?
                .clone();
            // Progress is only shown for a connected host. The reader knows whether it is one.
            view.connected = true;
            view.prepare_timing(offset);
            view.update_progress("");
            view.connected = false;
            localize(&mut view);
            return Some(view);
        }
        if board.previews.len() < 16 {
            board.previews.push(Preview {
                project: project.into(),
                conversation: conversation.into(),
                leased: Instant::now(),
                refreshed: None,
                snapshot: None,
            });
        }
        None
    }
}

#[cfg(feature = "vibe-test-support")]
impl TestRunner {
    pub fn preview(&self, reply: Value) {
        let mut board = self.0.vibe().board.lock().unwrap();
        // Advance one polling interval without sleeping or changing the read order.
        for slot in &mut board.previews {
            if let Some(at) = &mut slot.refreshed {
                *at -= Duration::from_secs(1);
            }
        }
        let request = board.next_preview().expect("a visible chat to refresh");
        assert_eq!(request["conversation"], reply["conversation"]);
        board.accept_preview(self.0.state().generation.connection, &request, reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_snapshots_cannot_retarget_the_board_or_acknowledge_an_action() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        board
            .accept(
                json!({"installed":true,"project":"p","projects":[{"id":"p"}],
            "conversation":"a","conversations":[{"id":"a"}]}),
                &json!({"op":"snapshot"}),
                5,
            )
            .unwrap();
        board.snapshot.ack = "primary".into();
        let version = board.version;
        drop(board);
        assert!(client.preview("p", "b", 0).is_none());
        let mut board = client.board.lock().unwrap();
        let request = board.next_preview().unwrap();
        assert_eq!(
            request,
            json!({"op":"snapshot","project":"p","conversation":"b"})
        );
        let reply = json!({"installed":true,"project":"p","conversation":"b","conversations":[{"id":"b"}],
            "fast":{"Codex":{"enabled":true,"models":["m"]}},
            "status":"waiting","reviewTask":"tabs","reviewReason":"scope",
            "decision":{"deadline":120,"action":"stop"},
            "events":[{"seq":1,"kind":"assistant","body":"second"}],"ack":"other","connected":true});
        board.accept_preview(6, &request, reply.clone());
        board.accept_preview(5, &json!({"project":"p","conversation":"c"}), reply.clone());
        assert!(board.previews[0].snapshot.is_none());
        board.accept_preview(5, &request, reply);
        assert_eq!(board.version, version);
        assert_eq!(board.snapshot.ack, "primary");
        assert_eq!(board.snapshot.conversation, "a");
        assert!(board.snapshot.fast.is_empty());
        board.clock_offset_ms = 1500;
        drop(board);
        let view = client.preview("p", "b", 0).unwrap();
        let progress = view.progress.as_ref().unwrap();
        assert_eq!(progress.phase, "vibe.wait_review");
        assert_eq!(progress.deadline, Some(121.5));
        // Reading the same projection twice must not apply clock skew twice.
        assert_eq!(client.preview("p", "b", 0).unwrap().progress, view.progress);
        assert_eq!(view.messages[0].body, "second");
        assert!(view.fast["Codex"].enabled);
        assert!(!view.connected && view.ack.is_empty() && view.version != version);
        assert!(client.preview("p", "b", view.version).is_none());
        client.disconnect();
        assert!(client.preview("p", "b", 0).is_none());
    }

    #[test]
    fn home_preview_continues_the_open_chat_without_mixing_histories() {
        let client = Client::default();
        let reply = |project: &str, chat: &str, seq: u64, ids: &[u64], older: bool| {
            let events = ids
                .iter()
                .map(|n| json!({"seq":n,"kind":"user","body":n.to_string()}))
                .collect::<Vec<_>>();
            json!({"installed":true,"projects":[{"id":"p"},{"id":"q"}],"project":project,
                "conversation":chat,"conversations":[{"id":chat}],"seq":seq,"events":events,"older":older})
        };
        let seqs = |s: &VibeHostOverview| s.messages.iter().map(|m| m.seq).collect::<Vec<_>>();
        let latest = reply("p", "a", 9, &[8, 9], true);
        let mut board = client.board.lock().unwrap();
        board
            .receive(latest.clone(), &json!({"op":"snapshot"}), 5)
            .unwrap();
        let older = board.prepare(&json!({"op":"older"})).unwrap();
        assert_eq!(older["before"], 8);
        board
            .receive(reply("p", "a", 9, &[3, 4], false), &older, 5)
            .unwrap();
        drop(board);

        // The desktop subscribes to Home before renewing the neighboring tab.
        let open = client.overview(0, true).unwrap();
        assert_eq!(seqs(&open), [3, 4, 8, 9]);
        assert!(!open.older);
        assert!(client.preview("p", "a", 0).is_none());
        let mut board = client.board.lock().unwrap();
        let home = board.scope();
        assert_eq!(home["summary"], true);
        board
            .receive(reply("p", "a", 9, &[7], false), &home, 5)
            .unwrap();
        let request = board.next_preview().unwrap();
        board.accept_preview(5, &request, latest);
        drop(board);
        let first = client.preview("p", "a", 0).unwrap();
        assert_eq!(seqs(&first), [3, 4, 8, 9]);
        assert!(!first.older);

        let mut board = client.board.lock().unwrap();
        let mut update = reply("p", "a", 10, &[8, 9, 10], true);
        update["events"][1]["body"] = "edited".into();
        board.accept_preview(5, &request, update);
        board.accept_preview(5, &request, reply("p", "a", 9, &[9], false));
        assert_eq!(board.snapshot.home_events[0].seq, 7);
        assert_eq!(seqs(&board.snapshot), [3, 4, 8, 9]);
        drop(board);
        let updated = client.preview("p", "a", first.version).unwrap();
        assert_eq!(seqs(&updated), [3, 4, 8, 9, 10]);
        assert_eq!(updated.messages[3].body, "edited");
        assert!(!updated.older);

        // The preview can also be ahead of the primary subscription. A stale
        // detail must not consume it, even if it passes the host sequence check.
        let stale = reply("p", "a", 9, &[9], false);
        assert_eq!(
            client.board.lock().unwrap().receive(stale, &request, 5),
            Err(Error::StaleGeneration)
        );
        assert_eq!(client.preview("p", "a", 0).unwrap(), updated);

        // Resume on a tail that no longer includes the edited event, then return
        // to Home. Neither handoff may revert to the detail cached before Home.
        client.overview(0, false);
        let mut board = client.board.lock().unwrap();
        board
            .receive(reply("p", "a", 10, &[10], true), &request, 5)
            .unwrap();
        assert_eq!(seqs(&board.snapshot), [3, 4, 8, 9, 10]);
        assert_eq!(board.snapshot.messages[3].body, "edited");
        assert!(!board.snapshot.older);
        // A gap can be filled in the foreground without changing seq.
        board
            .receive(reply("p", "a", 11, &[11], true), &request, 5)
            .unwrap();
        let older = board.prepare(&json!({"op":"older"})).unwrap();
        assert_eq!(older["before"], 11);
        board
            .receive(reply("p", "a", 11, &[10], true), &older, 5)
            .unwrap();
        assert!(!board.snapshot.older);
        drop(board);
        client.overview(0, true);

        for (project, chat) in [("p", "b"), ("q", "a")] {
            assert!(client.preview(project, chat, 0).is_none());
            let mut board = client.board.lock().unwrap();
            let other = board.next_preview().unwrap();
            board.accept_preview(5, &other, reply(project, chat, 11, &[9], true));
            drop(board);
            let view = client.preview(project, chat, 0).unwrap();
            assert_eq!(seqs(&view), [9]);
            assert!(view.older);
        }

        // A Home poll may have advanced the host sequence without updating its chat.
        let mut board = client.board.lock().unwrap();
        board
            .receive(reply("p", "a", 14, &[14], false), &home, 5)
            .unwrap();
        assert_eq!((board.snapshot.seq, board.snapshot.detail_seq()), (14, 11));
        assert_eq!(
            board.receive(reply("p", "a", 13, &[13], true), &request, 5),
            Err(Error::StaleGeneration)
        );
        board.accept_preview(5, &request, reply("p", "a", 14, &[14], true));
        drop(board);
        client.overview(0, false);
        let mut board = client.board.lock().unwrap();
        board
            .receive(
                reply("p", "b", 14, &[9], false),
                &json!({"op":"snapshot","project":"p","conversation":"b"}),
                5,
            )
            .unwrap();
        assert_eq!(seqs(&board.snapshot), [9]);
        drop(board);
        let left = client.preview("p", "a", updated.version).unwrap();
        assert_eq!(seqs(&left), [3, 4, 8, 9, 10, 11, 14]);
        assert_eq!(cursor(&left.events).unwrap(), 14);

        // A complete replacement is authoritative, even if it is shorter.
        client
            .board
            .lock()
            .unwrap()
            .accept_preview(5, &request, reply("p", "a", 15, &[15], false));
        let replaced = client.preview("p", "a", left.version).unwrap();
        assert_eq!(seqs(&replaced), [15]);
        assert!(!replaced.older);
    }

    #[test]
    fn a_visible_conversation_keeps_its_loaded_pages_when_the_open_one_changes() {
        let client = Client::default();
        let reply = |chat: &str, events: Value, older: bool| {
            json!({"installed":true,"project":"p","projects":[{"id":"p"}],"conversation":chat,
                "conversations":[{"id":"a","name":"First"},{"id":"b","name":"Second"}],
                "events":events,"older":older,"seq":9,"status":"running","run":"r",
                "tasks":[{"id":"t","kind":"main","status":"running"}]})
        };
        let event = |seq: u64| json!({"seq":seq,"kind":"user","body":format!("{seq}")});
        let seqs = |s: &VibeHostOverview| s.messages.iter().map(|m| m.seq).collect::<Vec<_>>();
        let select = |chat: &str| json!({"op":"snapshot","project":"p","conversation":chat});
        let mut board = client.board.lock().unwrap();
        board
            .accept(
                reply("a", json!([event(8), event(9)]), true),
                &select("a"),
                5,
            )
            .unwrap();
        let older = json!({"op":"older","before":8});
        board
            .accept(reply("a", json!([event(3), event(4)]), false), &older, 5)
            .unwrap();
        board.selected_tasks.insert("a".into(), "t".into());
        assert_eq!(seqs(&board.snapshot), [3, 4, 8, 9]);
        drop(board);

        // The tab is still the open one when it loses focus. That is not read twice.
        assert!(client.preview("p", "a", 0).is_none());
        let mut board = client.board.lock().unwrap();
        assert!(board.next_preview().is_none());
        board
            .accept(reply("b", json!([event(5)]), false), &select("b"), 5)
            .unwrap();
        assert_eq!(seqs(&board.snapshot), [5]);
        drop(board);
        let left = client.preview("p", "a", 0).unwrap();
        assert_eq!(seqs(&left), [3, 4, 8, 9]);
        assert_eq!(left.chat().unwrap().name, "First");
        assert_eq!(left.run, "r");
        assert!(left.progress.is_some() && !left.connected && !left.older);

        // A later read returns only the last page, which never drops what is shown.
        let mut board = client.board.lock().unwrap();
        let request = board.next_preview().unwrap();
        assert_eq!(request["conversation"], "a");
        assert_eq!(request["resultTask"], "t");
        let last = json!([event(8), event(9), event(10)]);
        board.accept_preview(5, &request, reply("a", last.clone(), true));
        drop(board);
        let view = client.preview("p", "a", left.version).unwrap();
        assert_eq!(seqs(&view), [3, 4, 8, 9, 10]);
        assert!(!view.older);

        let mut board = client.board.lock().unwrap();
        board
            .accept(reply("a", last, true), &select("a"), 5)
            .unwrap();
        assert_eq!(seqs(&board.snapshot), [3, 4, 8, 9, 10]);
        assert!(!board.snapshot.older);
    }
}
