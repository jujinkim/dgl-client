//! Live chat feedback is a projection of the selected run, never a history event.
//! In particular, neither an unrelated busy operation nor a tool start is a new run.
use super::{VibeHostOverview, VibeProgress, VibeTask, agent_model};

fn summary(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

fn names<'a>(tasks: impl IntoIterator<Item = &'a VibeTask>) -> String {
    let mut agents = Vec::new();
    for task in tasks {
        let field = |key: &str| task.profile[key].as_str().unwrap_or_default();
        let agent = agent_model(field("agent"), field("model"));
        if !agent.is_empty() && !agents.contains(&agent) {
            agents.push(agent);
        }
    }
    agents.join(", ")
}

impl VibeHostOverview {
    /// Also used by the desktop immediately after a request is accepted locally.
    /// The operation is meaningful only until the receipt is resolved.
    pub fn update_progress(&mut self, operation: &str) {
        self.progress = None;
        if !self.connected {
            return;
        }
        if self.busy {
            let phase = match operation {
                // What is added to a running request does not hide how far that is.
                "send" if self.running() => None,
                "send" | "restart" | "revise" | "decide" => Some("vibe.sending"),
                "stop" => Some("vibe.stopping"),
                _ => None,
            };
            if let Some(phase) = phase {
                self.progress = Some(VibeProgress {
                    phase: phase.into(),
                    animated: true,
                    ..Default::default()
                });
                return;
            }
        }
        if self.running() {
            self.progress = Some(self.run_progress());
        }
    }

    fn run_progress(&self) -> VibeProgress {
        // Permission and question callbacks keep a worker in "running" while
        // blocked. Other workers in the same plan may still be doing work.
        let blocked = |task: &VibeTask| self.approvals.iter().any(|a| a.task == task.id);
        let active: Vec<_> = self
            .tasks
            .iter()
            .filter(|task| task.status == "running" && task.wait.is_empty() && !blocked(task))
            .collect();
        let queued = self
            .tasks
            .iter()
            .filter(|task| task.status == "queued")
            .min_by_key(|task| match task.wait.as_str() {
                "review" => 0,
                "" => 1,
                "depends" => 3,
                _ => 2,
            });
        // A tool may be silent for long. A CLI that no longer answers is a reason
        // to look even then. Neither says for certain that the task hangs.
        let silent: Vec<_> = active
            .iter()
            .copied()
            .filter(|t| {
                t.quiet
                    .as_ref()
                    .is_some_and(|q| !q.tool || q.alive == Some(false))
            })
            .collect();
        let (phase, agents, animated) = if self.status == "stopping" {
            ("vibe.stopping", names(active.iter().copied()), true)
        } else if let Some(request) = self.approvals.first() {
            let phase = match request.kind.as_str() {
                _ if self.approvals.iter().any(|a| a.kind != request.kind) => "vibe.attention",
                "question" => "vibe.wait_answer",
                "plan" | "proposal" => "vibe.wait_plan",
                "limit" => "vibe.wait_limit",
                "permission" => "vibe.wait_permission",
                _ => "vibe.waiting",
            };
            (
                phase,
                names(self.tasks.iter().filter(|task| blocked(task))),
                !active.is_empty(),
            )
        } else if self.applying && active.is_empty() {
            ("vibe.applying", String::new(), true)
        } else if !self.review_task.is_empty() && active.is_empty() {
            ("vibe.wait_review", self.review_task.clone(), false)
        } else if self.status == "waiting" {
            ("vibe.waiting", String::new(), false)
        } else if !silent.is_empty() {
            let working = active.len() > silent.len();
            ("vibe.no_response", names(silent.iter().copied()), working)
        } else if let Some(task) = active.first() {
            let phase = match task.kind.as_str() {
                "plan" => "vibe.planning",
                "propose" if task.result.is_empty() => "vibe.proposing",
                "review" => "vibe.reviewing",
                "main" | "propose" if !task.result.is_empty() && task.crew == 0 => {
                    "vibe.responding"
                }
                "work" if task.spec.turn > 0 => "vibe.discussing",
                _ => "vibe.working",
            };
            (phase, names(active.iter().copied()), true)
        } else if let Some(task) = queued {
            let phase = match task.wait.as_str() {
                "review" => "vibe.wait_review",
                "depends" => "vibe.depends",
                "slots" => "vibe.slots",
                "writer" => "vibe.writer",
                _ => "vibe.preparing",
            };
            (phase, names([task]), task.wait.is_empty())
        } else {
            // The manager may be between the final worker and the review.
            ("vibe.preparing", String::new(), true)
        };

        let mut detail = Vec::new();
        let deadline = self.decision.as_ref().and_then(|d| {
            if !d.deadline.is_finite() || d.deadline <= 0. || self.status == "stopping" {
                return None;
            }
            detail.push(
                crate::i18n::t(match d.action.as_str() {
                    "apply" => "vibe.timeout_apply",
                    "stop" => "vibe.timeout_stop",
                    "approve" => "vibe.timeout_approve",
                    "decline" => "vibe.timeout_decline",
                    _ => return None,
                })
                .to_owned(),
            );
            Some(d.deadline)
        });
        if self.status == "running" {
            if !silent.is_empty() {
                let mut hint = crate::i18n::t(
                    // The worst answer counts, then the lack of one.
                    match silent
                        .iter()
                        .filter_map(|t| t.quiet.as_ref())
                        .map(|q| q.alive)
                        .min_by_key(|alive| match alive {
                            Some(false) => 0,
                            None => 1,
                            Some(true) => 2,
                        })
                        .flatten()
                    {
                        Some(true) => "vibe.quiet_alive",
                        Some(false) => "vibe.quiet_mute",
                        None => "vibe.quiet_unknown",
                    },
                )
                .to_owned();
                if phase != "vibe.no_response" {
                    hint = format!(
                        "{} ({})  {hint}",
                        crate::i18n::t("vibe.no_response"),
                        names(silent.iter().copied())
                    );
                }
                detail.push(hint);
            } else if active.iter().any(|t| t.quiet.is_some()) {
                detail.push(crate::i18n::t("vibe.quiet_tool").to_owned());
            }
        }
        if phase == "vibe.wait_review" {
            detail.push(
                crate::i18n::t(match self.review_reason.as_str() {
                    "scope" => "vibe.review_scope",
                    "manual" => "vibe.review_manual",
                    "conflict" => "vibe.conflict",
                    _ => "vibe.review_needed",
                })
                .to_owned(),
            );
        }
        if self.approvals.len() > 1 {
            detail.push(crate::tr!("vibe.pending_requests", self.approvals.len()));
        }
        if self.tasks.len() > 1 {
            let done = self
                .tasks
                .iter()
                .filter(|task| task.status == "done")
                .count();
            detail.push(crate::tr!("vibe.completed_tasks", done, self.tasks.len()));
            let failed = self
                .tasks
                .iter()
                .filter(|task| task.status == "failed")
                .count();
            if failed > 0 {
                detail.push(crate::tr!("vibe.failed_tasks", failed));
            }
            if !active.is_empty() && self.status == "running" {
                let mut working = crate::tr!("vibe.active_tasks", active.len());
                if !self.approvals.is_empty() {
                    let workers = names(active.iter().copied());
                    if !workers.is_empty() {
                        working.push_str(&format!(" ({workers})"));
                    }
                }
                detail.push(working);
            }
        }

        let crew: u32 = active.iter().map(|task| task.crew).sum();
        if crew > 0 && self.status == "running" {
            detail.push(crate::tr!("vibe.crew", crew));
        }

        // This is the latest start. Its row in the chat says whether it has ended.
        // Never copy earlier runs, tool output or approval payloads here.
        if self.status == "running" && !active.is_empty() {
            let latest_tool = self
                .events
                .iter()
                .rev()
                .take_while(|event| event.kind != "user")
                .filter(|event| event.kind == "tool" && !event.task.is_empty())
                .find_map(|event| {
                    let task = active.iter().find(|task| task.id == event.task)?;
                    Some((event, *task))
                });
            if let [task] = active.as_slice() {
                if task.writes_reply() && !task.result.is_empty() && task.crew == 0 {
                    detail.push(crate::tr!(
                        "vibe.response_chars",
                        task.result.chars().count()
                    ));
                } else if latest_tool.is_none() && task.kind == "work" && !task.spec.goal.is_empty()
                {
                    detail.push(summary(&task.spec.goal));
                }
            }
            if let Some((event, task)) = latest_tool {
                let mut tool = summary(&event.body);
                if !tool.is_empty() {
                    // One worker is already named beside the phase.
                    if active.len() > 1 {
                        tool = format!("{}  {tool}", names([task]));
                    }
                    detail.push(crate::tr!("vibe.last_tool", tool));
                }
            }
        }
        // Prefer the runner's measured age on the device clock. Older
        // snapshots only have wall times from the host.
        let started = self
            .run_timing()
            .and_then(|m| m.summary.since_ms)
            .map(|start| start as f64 / 1000.)
            .or_else(|| {
                self.summaries
                    .iter()
                    .find(|s| s.project == self.project && s.conversation == self.conversation)
                    .and_then(|s| s.started)
            })
            .or_else(|| {
                self.events
                    .iter()
                    .rev()
                    .find(|e| e.kind == "user")
                    .and_then(|e| e.time)
            })
            .filter(|start| start.is_finite() && *start > 0.);
        // Beside this notice the clock tells how long nothing has come.
        let started = if phase == "vibe.no_response" {
            silent
                .iter()
                .filter_map(|t| t.quiet.as_ref())
                .map(|q| q.since)
                .min_by(f64::total_cmp)
        } else {
            started
        };
        VibeProgress {
            phase: phase.into(),
            agents,
            detail: detail.join("  ·  "),
            deadline,
            started,
            animated,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::vibe::*;
    use serde_json::json;

    fn view() -> VibeHostOverview {
        serde_json::from_value(json!({
            "connected":true,"installed":true,"project":"p","conversation":"c","status":"running","run":"r",
            "events":[{"seq":1,"kind":"user","time":10.25,"body":"goal"}],
            "tasks":[{"id":"a","status":"running","kind":"main","profile":{"agent":"Codex"}}]
        })).unwrap()
    }

    #[test]
    fn receipts_are_transient_and_scoped_to_the_active_detail() {
        let client = Client::default();
        let mut board = client.board.lock().unwrap();
        board
            .accept(
                json!({"project":"p","installed":true, "progress":{"phase":"fake"}}),
                &json!({"op":"snapshot"}),
                1,
            )
            .unwrap();
        board.busy = true;
        board.busy_op = "file".into();
        drop(board);
        assert!(client.overview(0, false).unwrap().progress.is_none());
        let mut board = client.board.lock().unwrap();
        board.busy_op = "send".into();
        drop(board);
        let s = client.overview(0, false).unwrap();
        assert!(s.messages.is_empty() && s.ack.is_empty());
        assert_eq!(s.progress.unwrap().phase, "vibe.sending");
        let mut board = client.board.lock().unwrap();
        board
            .accept(
                serde_json::to_value(view()).unwrap(),
                &json!({"op":"send", "id":"sent"}),
                1,
            )
            .unwrap();
        drop(board);
        let s = client.overview(0, false).unwrap();
        assert_eq!(s.ack, "sent");
        assert_eq!(s.messages.len(), 1);
        assert_eq!(s.progress.unwrap().phase, "vibe.working");
        assert!(client.overview(0, true).unwrap().progress.is_none());
        client.disconnect();
        assert!(client.overview(0, false).unwrap().progress.is_none());
    }

    #[test]
    fn phase_and_details_follow_only_the_current_run() {
        let mut s = view();
        s.summaries.push(VibeSummary {
            started: Some(1.),
            conversation: "other".into(),
            ..Default::default()
        });
        s.events.push(VibeEvent {
            kind: "tool".into(),
            task: "old".into(),
            body: "old command".into(),
            ..Default::default()
        });
        for (kind, phase) in [
            ("plan", "vibe.planning"),
            ("propose", "vibe.proposing"),
            ("review", "vibe.reviewing"),
            ("main", "vibe.working"),
        ] {
            s.tasks[0].kind = kind.into();
            s.update_progress("");
            let p = s.progress.as_ref().unwrap();
            assert_eq!(p.phase, phase);
            assert_eq!(p.started, Some(10.25));
            assert_eq!(p.agents, "Codex");
            assert!(p.animated && p.detail.is_empty());
        }
        s.events.push(VibeEvent {
            kind: "tool".into(),
            task: "a".into(),
            body: "Read   src/lib.rs\nextra".into(),
            ..Default::default()
        });
        s.tasks[0].result = "오늘🙂".into();
        s.update_progress("");
        let p = s.progress.clone().unwrap();
        assert_eq!(p.phase, "vibe.responding");
        assert!(p.detail.contains("Read src/lib.rs"));
        assert!(p.detail.contains(&crate::tr!("vibe.response_chars", 3)));
        assert!(!p.detail.contains("extra"));
        // The CLI's own agents go on after the main agent has said something.
        s.tasks[0].crew = 2;
        s.update_progress("");
        let busy = s.progress.clone().unwrap();
        assert_eq!(busy.phase, "vibe.working");
        assert!(busy.detail.contains(&crate::tr!("vibe.crew", 2)));
        assert!(!busy.detail.contains(&crate::tr!("vibe.response_chars", 3)));
        s.tasks[0].crew = 0;
        s.tasks[0].kind = "propose".into();
        s.update_progress("");
        assert_eq!(s.progress.as_ref().unwrap(), &p);
        // Another message on its way does not hide the work it is added to.
        s.busy = true;
        for (operation, phase) in [("send", "vibe.responding"), ("stop", "vibe.stopping")] {
            s.update_progress(operation);
            assert_eq!(s.progress.as_ref().unwrap().phase, phase);
        }
        s.busy = false;
        s.status = "stopping".into();
        s.update_progress("");
        assert_eq!(s.progress.as_ref().unwrap().phase, "vibe.stopping");
        for status in ["done", "failed", "stopped", ""] {
            s.status = status.into();
            s.update_progress("");
            assert!(s.progress.is_none());
        }
    }

    #[test]
    fn running_agents_and_the_last_tool_are_named_with_their_model() {
        let mut s = view();
        s.tasks[0].profile = json!({"agent":"Claude","model":"opus","effort":"high"});
        s.events.push(VibeEvent {
            seq: 2,
            kind: "tool".into(),
            task: "a".into(),
            body: "cargo test".into(),
            agent: "Claude".into(),
            model: "opus".into(),
            ..Default::default()
        });
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(p.agents, "Claude · opus");
        assert_eq!(p.detail, crate::tr!("vibe.last_tool", "cargo test"));
        // The same CLI with another model is another worker, and so is the tool's owner.
        for (id, agent, model) in [("b", "Claude", "sonnet"), ("c", "Agy", "")] {
            s.tasks.push(VibeTask {
                id: id.into(),
                kind: "work".into(),
                status: "running".into(),
                profile: json!({"agent":agent,"model":model}),
                ..Default::default()
            });
        }
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(p.agents, "Claude · opus, Claude · sonnet, AGY");
        let tool = crate::tr!("vibe.last_tool", "Claude · opus  cargo test");
        assert!(p.detail.ends_with(&tool), "{}", p.detail);
        // Finished and streaming messages name the model that wrote them.
        s.tasks[0].result = "partial".into();
        s.build_messages();
        let authors: Vec<_> = s.messages.iter().map(VibeMessage::author).collect();
        assert_eq!(authors, ["", "Claude · opus", "Claude · opus"]);
        s.events[1].model = "sonnet".into();
        let prior = s.messages.clone();
        s.rebuild_messages(&prior);
        assert_eq!(s.messages[1].author(), "Claude · sonnet");
    }

    #[test]
    fn failed_roles_are_counted_separately_from_skipped_and_running_work() {
        let mut s = view();
        s.tasks[0].kind = "work".into();
        for (id, status) in [("b", "failed"), ("c", "stopped"), ("d", "failed")] {
            s.tasks.push(VibeTask {
                id: id.into(),
                kind: "work".into(),
                status: status.into(),
                ..Default::default()
            });
        }
        s.update_progress("");
        let p = s.progress.unwrap();
        assert!(p.animated);
        assert_eq!(p.phase, "vibe.working");
        assert!(p.detail.contains(&crate::tr!("vibe.failed_tasks", 2)));
        assert!(p.detail.contains(&crate::tr!("vibe.active_tasks", 1)));
    }

    #[test]
    fn a_tool_runs_only_with_its_task_and_waits_for_its_approval() {
        let mut s = view();
        for (seq, task, state) in [
            (2, "a", "done"),
            (3, "a", "running"),
            (4, "old", "running"),
            (5, "a", ""),
        ] {
            s.events.push(VibeEvent {
                seq,
                kind: "tool".into(),
                task: task.into(),
                state: state.into(),
                ..Default::default()
            });
        }
        let states = |s: &mut VibeHostOverview| {
            // As on every poll, the parsed messages are reused where nothing changed.
            let prior = s.messages.clone();
            s.rebuild_messages(&prior);
            let tools = s.messages.iter().filter(|m| m.role == "tool");
            tools.map(|m| m.state.clone()).collect::<Vec<_>>()
        };
        assert_eq!(states(&mut s), ["done", "running", "", ""]);
        assert_eq!(s.messages[2].tool_state(true), "running");
        assert_eq!(s.messages[2].tool_state(false), "");
        assert_eq!(s.messages[1].tool_state(false), "done");
        s.approvals = vec![VibeApproval {
            task: "a".into(),
            kind: "permission".into(),
            ..Default::default()
        }];
        assert_eq!(states(&mut s), ["done", "waiting", "", ""]);
        s.approvals.clear();
        s.events[2].state = "failed".into();
        assert_eq!(states(&mut s), ["done", "failed", "", ""]);
        s.events[2].state = "running".into();
        s.tasks[0].status = "done".into();
        assert_eq!(states(&mut s), ["done", "", "", ""]);
    }

    #[test]
    fn a_review_has_a_deadline_and_never_looks_like_a_running_worker() {
        let mut s: VibeHostOverview = serde_json::from_value(json!({
            "connected":true,"status":"waiting","reviewTask":"tabs","reviewReason":"scope",
            "decision":{"deadline":200.0,"action":"apply"},
            "tasks":[{"status":"queued","wait":"review","kind":"work"}]
        }))
        .unwrap();
        s.prepare_timing(1500);
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(p.deadline, Some(201.5));
        assert_eq!(p.phase, "vibe.wait_review");
        assert_eq!(p.agents, "tabs");
        assert!(!p.animated);
        assert!(p.detail.contains(t("vibe.review_scope")));
        assert!(p.detail.contains(t("vibe.timeout_apply")));
        s.status = "running".into();
        s.decision = None;
        s.applying = true;
        s.review_task.clear();
        s.update_progress("");
        let p = s.progress.unwrap();
        assert!(p.animated);
        assert_eq!(p.phase, "vibe.applying");
        assert_eq!(p.deadline, None);
    }

    #[test]
    fn silence_is_a_notice_with_its_own_clock_and_a_long_tool_is_not() {
        let mut s = view();
        let quiet = |tool, alive| {
            Some(VibeQuiet {
                since: 100.,
                tool,
                alive,
            })
        };
        for (alive, hint) in [
            (Some(true), "vibe.quiet_alive"),
            (Some(false), "vibe.quiet_mute"),
            (None, "vibe.quiet_unknown"),
        ] {
            s.tasks[0].quiet = quiet(false, alive);
            let mut shown = s.clone();
            shown.prepare_timing(1500);
            shown.update_progress("");
            let p = shown.progress.unwrap();
            assert_eq!(p.phase, "vibe.no_response");
            assert_eq!(p.started, Some(101.5));
            assert_eq!(p.agents, "Codex");
            assert!(!p.animated && p.detail.starts_with(t(hint)));
        }
        for alive in [Some(true), None] {
            s.tasks[0].quiet = quiet(true, alive);
            s.update_progress("");
            let p = s.progress.as_ref().unwrap();
            assert_eq!(p.phase, "vibe.working");
            assert_eq!(p.started, Some(10.25));
            assert!(p.animated && p.detail.starts_with(t("vibe.quiet_tool")));
        }
        // A CLI that answers nothing is suspicious even while its tool runs.
        s.tasks[0].quiet = quiet(true, Some(false));
        s.tasks.push(VibeTask {
            id: "b".into(),
            kind: "work".into(),
            status: "running".into(),
            profile: json!({"agent":"Claude"}),
            ..Default::default()
        });
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(
            (p.phase.as_str(), p.agents.as_str()),
            ("vibe.no_response", "Codex")
        );
        assert!(p.animated); // Claude still works.
        // A request of the user's own comes first, but does not hide the silence.
        s.approvals = vec![VibeApproval {
            task: "b".into(),
            kind: "question".into(),
            ..Default::default()
        }];
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(p.phase, "vibe.wait_answer");
        assert!(p.detail.contains(t("vibe.no_response")) && p.detail.contains("Codex"));
        s.status = "stopping".into();
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert_eq!(p.phase, "vibe.stopping");
        assert!(!p.detail.contains(t("vibe.quiet_mute")));
    }

    #[test]
    fn an_approval_pauses_only_its_worker_and_queue_reasons_stay_distinct() {
        let mut s = view();
        for (kind, phase) in [
            ("permission", "vibe.wait_permission"),
            ("question", "vibe.wait_answer"),
            ("plan", "vibe.wait_plan"),
            ("proposal", "vibe.wait_plan"),
            ("limit", "vibe.wait_limit"),
        ] {
            s.approvals = vec![VibeApproval {
                task: "a".into(),
                kind: kind.into(),
                ..Default::default()
            }];
            s.update_progress("");
            let p = s.progress.as_ref().unwrap();
            assert_eq!(p.phase, phase);
            assert!(!p.animated);
        }
        s.approvals[0].kind = "permission".into();
        s.tasks.push(VibeTask {
            id: "b".into(),
            kind: "work".into(),
            status: "running".into(),
            profile: json!({"agent":"Claude"}),
            ..Default::default()
        });
        s.update_progress("");
        let p = s.progress.as_ref().unwrap();
        assert!(p.animated && p.detail.contains("Claude"));
        assert_eq!(p.agents, "Codex");
        assert!(p.detail.contains(&crate::tr!("vibe.active_tasks", 1)));
        s.approvals.clear();
        s.tasks[0].status = "done".into();
        s.tasks[1].status = "queued".into();
        for (wait, phase) in [
            ("", "vibe.preparing"),
            ("depends", "vibe.depends"),
            ("writer", "vibe.writer"),
            ("review", "vibe.wait_review"),
            ("slots", "vibe.slots"),
        ] {
            s.tasks[1].wait = wait.into();
            s.update_progress("");
            let p = s.progress.as_ref().unwrap();
            assert_eq!(p.phase, phase);
            assert_eq!(p.animated, wait.is_empty());
            assert!(p.detail.contains(&crate::tr!("vibe.completed_tasks", 1, 2)));
        }
    }
}
