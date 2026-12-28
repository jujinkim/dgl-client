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
        let next = self
            .previews
            .iter_mut()
            .filter(|p| {
                p.refreshed
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(850))
            })
            .min_by_key(|p| p.refreshed)?;
        next.refreshed = Some(Instant::now());
        Some(json!({"op":"snapshot","project":next.project,"conversation":next.conversation}))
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
        if state.chat().is_none()
            || slot
                .snapshot
                .as_ref()
                .is_some_and(|old| old.seq > state.seq)
        {
            return;
        }
        state.rebuild_messages(
            slot.snapshot
                .as_ref()
                .map_or(&[], |s| s.messages.as_slice()),
        );
        for event in &mut state.events {
            localize_event(&event.kind, &event.state, &mut event.body);
        }
        for task in &mut state.tasks {
            task.error = error(&task.error).into();
        }
        for a in &mut state.approvals {
            localize_approval(&a.kind, &mut a.body);
        }
        for message in &mut state.messages {
            localize_event(&message.role, &message.state, &mut message.body);
        }
        let mut view = VibeHostOverview {
            project: state.project,
            conversation: state.conversation,
            messages: state.messages,
            events: state.events,
            tasks: state.tasks,
            approvals: state.approvals,
            status: state.status,
            seq: state.seq,
            version: slot.snapshot.as_ref().map_or(0, |s| s.version),
            ..Default::default()
        };
        if slot.snapshot.as_ref() != Some(&view) {
            // Disjoint from command versions, still representable as a Kotlin Long.
            view.version = (rand::random::<u64>() >> 2) | (1 << 62);
            slot.snapshot = Some(view);
        }
    }
}

impl Client {
    /// Renew alongside overview() for a visible, unfocused tab. The result
    /// contains display data only. It cannot be used to issue commands.
    pub fn preview(
        &self,
        project: &str,
        conversation: &str,
        after: u64,
    ) -> Option<VibeHostOverview> {
        let mut board = self.board.lock().unwrap();
        board.expire_previews();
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
            return slot
                .snapshot
                .as_ref()
                .filter(|s| s.version != after)
                .cloned();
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
            "events":[{"seq":1,"kind":"assistant","body":"second"}],"ack":"other","connected":true});
        board.accept_preview(6, &request, reply.clone());
        board.accept_preview(5, &json!({"project":"p","conversation":"c"}), reply.clone());
        assert!(board.previews[0].snapshot.is_none());
        board.accept_preview(5, &request, reply);
        assert_eq!(board.version, version);
        assert_eq!(board.snapshot.ack, "primary");
        assert_eq!(board.snapshot.conversation, "a");
        drop(board);
        let view = client.preview("p", "b", 0).unwrap();
        assert_eq!(view.messages[0].body, "second");
        assert!(!view.connected && view.ack.is_empty() && view.version != version);
        assert!(client.preview("p", "b", view.version).is_none());
        client.disconnect();
        assert!(client.preview("p", "b", 0).is_none());
    }
}
