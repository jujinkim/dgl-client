//! Project the selected run's optional metrics into the same small view for
//! GPUI and Compose. Never put raw spans, credentials or extra rows in the log.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn request(q: &mut Value) {
    if q["op"] == "snapshot"
        && q["summary"] != true
        && q["project"].as_str().is_some_and(|p| !p.is_empty())
        && (q["latest"] == true || q["conversation"].as_str().is_some_and(|c| !c.is_empty()))
    {
        q["metrics"] = true.into();
    }
}

// No mutation ever carries the extension or enters this retry path.
pub(super) fn rejected(q: &Value, reply: &Value) -> bool {
    q["op"] == "snapshot"
        && q["metrics"] == true
        && reply["installed"] == true
        && reply.get("requestId") == q.get("id")
        && reply.get("projects").is_none()
        && matches!(reply["error"].as_str(), Some("invalid" | "large"))
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| (0.0..1e15).contains(n))
}

fn duration(ms: f64) -> String {
    let n = ms.round() as u64;
    match n {
        0 if ms > 0. => "<1 ms".into(),
        0..1000 => format!("{n} ms"),
        1000..60000 => format!("{:.2} s", ms / 1000.),
        _ => format!("{:02}:{:02}", n / 60000, n / 1000 % 60),
    }
}

pub(super) fn clock_offset(metrics: &Value) -> i64 {
    agent::now_ms() as i64
        - (number(&metrics["sampled"]).unwrap_or_default() * 1000.).round() as i64
}

impl VibeTimeLine {
    fn fixed(text: String) -> Self {
        Self {
            text,
            since_ms: None,
        }
    }

    // Compare live intervals by their stable start, not the advancing sample.
    // Only convert host time to device time on delivery, after version checks.
    fn measured(label: &str, ms: &Value, live: bool, sample: &Value) -> Self {
        let Some(ms) = number(ms) else {
            return Self::fixed(format!("{label}  —"));
        };
        if live && let Some(at) = number(sample) {
            return Self {
                text: label.into(),
                since_ms: Some((at * 1000. - ms).round() as i64),
            };
        }
        Self::fixed(format!("{label}  {}", duration(ms)))
    }

    pub fn display(&self, now_ms: u64) -> String {
        let Some(start) = self.since_ms else {
            return self.text.clone();
        };
        let seconds = (now_ms as i64).saturating_sub(start).max(0) / 1000;
        format!("{}  {:02}:{:02}", self.text, seconds / 60, seconds % 60)
    }
}

impl VibeHostOverview {
    pub(super) fn prepare_timing(&mut self, offset: i64) {
        if let Some(decision) = &mut self.decision {
            decision.deadline += offset as f64 / 1000.;
        }
        for quiet in self.tasks.iter_mut().filter_map(|t| t.quiet.as_mut()) {
            quiet.since += offset as f64 / 1000.;
        }
        // A setting may have changed since the run. Label it as the current
        // project preference and never use it to decide a task's actual mode.
        let preference = self
            .selected()
            .and_then(|p| p.settings["isolate"].as_bool());
        let Some(timing) = &mut self.timing else {
            return;
        };
        if let Some(enabled) = preference {
            timing.steps.push(VibeTimeLine::fixed(format!(
                "{} {}  ·  {}  ·  {}",
                t("vibe.import_current"),
                t("vibe.project"),
                t("vibe.isolate"),
                t(if enabled { "vibe.on" } else { "vibe.off" })
            )));
        }
        for line in std::iter::once(&mut timing.summary)
            .chain(&mut timing.steps)
            .chain(timing.tasks.values_mut().flatten())
        {
            if let Some(start) = &mut line.since_ms {
                *start += offset;
            }
        }
    }

    pub fn run_timing(&self) -> Option<&VibeTiming> {
        self.timing
            .as_ref()
            .filter(|timing| self.connected && !self.run.is_empty() && timing.run == self.run)
    }

    /// Home and historical events do not belong to the current request.
    pub fn log_timing(&self, event: &VibeEvent) -> Option<Vec<VibeTimeLine>> {
        let timing = self.run_timing()?;
        if event.kind == "user" && timing.user_seq == Some(event.seq) {
            return Some(vec![timing.summary.clone()]);
        }
        let rows = timing.tasks.get(&event.task)?;
        let task = self.tasks.iter().find(|task| task.id == event.task)?;
        let name = [task.spec.role.clone(), profile_label(&task.profile)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        Some(
            std::iter::once(name)
                .filter(|s| !s.is_empty())
                .map(VibeTimeLine::fixed)
                .chain(rows.iter().cloned())
                .collect(),
        )
    }
}

fn reason(name: &str) -> Option<&'static str> {
    Some(t(match name {
        "queue" => "vibe.queued",
        "approval" => "vibe.waiting",
        "depends" => "vibe.depends",
        "writer" => "vibe.writer",
        "review" => "vibe.wait_review",
        "slots" => "vibe.slots",
        "permission" => "vibe.wait_permission",
        "question" => "vibe.wait_answer",
        _ => return None,
    }))
}

fn waits(map: &Value, totals: &mut BTreeMap<&'static str, f64>) {
    if let Some(values) = map.as_object() {
        for (key, value) in values {
            if let (Some(label), Some(ms)) = (reason(key), number(value)) {
                *totals.entry(label).or_default() += ms;
            }
        }
    }
}

fn task_lines(
    task: &VibeTask,
    timing: &Value,
    workspace: Option<&VibeChanges>,
    workspaces_known: bool,
    sample: &Value,
    live: bool,
) -> Vec<VibeTimeLine> {
    let mut lines = Vec::new();
    let pending = live && timing["finished"].is_null();
    let running = pending && task.status == "running";
    let queued = pending && matches!(task.status.as_str(), "queued" | "proposed");
    let started = number(&timing["started"]).is_some();
    let spans = timing["spans"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if timing.is_object() {
        lines.push(VibeTimeLine::measured(
            &format!("▶ {}", t("vibe.log_task")),
            &timing["executionMs"],
            running,
            sample,
        ));
        lines.push(VibeTimeLine::measured(
            "⏳",
            &timing["waitMs"],
            queued,
            sample,
        ));
    }
    // Before admission the runner's most recent observed wait bucket may
    // differ from the current condition in task.wait. Show that condition
    // separately. Prompt waits are inside execution, never added to queue time.
    let mut before = BTreeMap::new();
    let mut during = BTreeMap::new();
    if !queued {
        waits(&timing["waits"], &mut before);
    }
    let mut sessions = vec![];
    let mut isolation = None;
    for span in spans {
        match span["kind"].as_str() {
            Some("prompt") => waits(&span["waits"], &mut during),
            Some("start") if span["error"].is_null() => {
                if let Some(resume) = span["resume"].as_bool() {
                    let agent = span["agent"].as_str().unwrap_or_default();
                    sessions.push(format!("{agent} {}", if resume { "✓" } else { "×" }));
                }
            }
            Some("isolate") => {
                isolation = Some(if span["error"].is_null() {
                    "✓"
                } else {
                    t("vibe.failed")
                })
            }
            _ => (),
        }
    }
    for (prefix, totals) in [("⏳", before), ("▶", during)] {
        if totals.is_empty() {
            continue;
        }
        let parts = totals
            .into_iter()
            .map(|(label, ms)| format!("{label}  {}", duration(ms)))
            .collect::<Vec<_>>();
        lines.push(VibeTimeLine::fixed(format!(
            "{prefix}  {}",
            parts.join("  ·  ")
        )));
    }
    if started
        || workspace.is_some()
        || !spans.is_empty()
        || number(&timing["executionMs"]).is_some()
    {
        // Creation can fail or be abandoned. A clean row after interruption
        // alone is not evidence that the worker used a separate directory.
        let tree = isolation.unwrap_or_else(|| match workspace.map(|w| w.status.as_str()) {
            Some("working" | "review" | "applied") => "✓",
            Some("clean") if task.status == "done" => "✓",
            Some("creating") if running => "…",
            None if workspaces_known
                && !task.cwd.is_empty()
                && started
                && timing["isolateMs"].is_null() =>
            {
                "×"
            }
            _ => "—",
        });
        let session = if sessions.is_empty() {
            "—".into()
        } else {
            sessions.join(" → ")
        };
        lines.push(VibeTimeLine::fixed(format!(
            "Git worktree  {tree}  ·  {} {}  {session}",
            t("common.session"),
            t("vibe.resume")
        )));
        for (key, name) in [("isolateMs", "isolate"), ("applyMs", "apply")] {
            if let Some(ms) = number(&timing[key]) {
                lines.push(VibeTimeLine::fixed(format!("{name}  {}", duration(ms))));
            }
        }
    }
    lines
}

fn steps(state: &VibeHostOverview, m: &Value, live: bool) -> Vec<VibeTimeLine> {
    let mut lines = vec![];
    let mut rounds = BTreeSet::new();
    let active: BTreeSet<_> = state
        .tasks
        .iter()
        .filter(|t| live && t.status == "running")
        .map(|t| {
            (
                t.kind.as_str(),
                u64::from(t.round),
                u64::from(t.spec.turn),
                u64::from(t.stage),
            )
        })
        .collect();
    for stage in m["stages"].as_array().into_iter().flatten() {
        let Some(kind) = stage["kind"].as_str() else {
            continue;
        };
        let Some(round) = stage["round"].as_u64() else {
            continue;
        };
        let turn = stage["turn"].as_u64().unwrap_or_default();
        let index = stage["stage"].as_u64().unwrap_or_default();
        let mut label = String::new();
        if round > 0 {
            rounds.insert(round);
            label = format!("{} {round}  ·  ", t("vibe.round"));
        }
        label.push_str(&match kind {
            "plan" => t("vibe.plan").into(),
            "propose" => t("vibe.proposal").into(),
            "main" => t("vibe.main").into(),
            "review" => t("vibe.review").into(),
            "work" if turn > 0 => format!("{} {turn}", t("vibe.discussion")),
            "work" => format!("{} {}", t("vibe.graph"), index.saturating_add(1)),
            _ => continue,
        });
        lines.push(VibeTimeLine::measured(
            &label,
            &stage["elapsedMs"],
            active.contains(&(kind, round, turn, index)),
            &m["sampled"],
        ));
    }
    if !rounds.is_empty() {
        lines.insert(
            0,
            VibeTimeLine::fixed(format!("{} × {}", t("vibe.round"), rounds.len())),
        );
    }
    // These are union times for recorded spans only. Do not sum overlapping
    // workers or substitute zero for phases still buffered by a live worker.
    let phases = [
        "check",
        "probe",
        "routes",
        "isolate",
        "baseline",
        "lineage",
        "spawn",
        "start",
        "context",
        "prompt",
        "recover",
        "fallback",
        "close",
        "changes",
        "gitReview",
        "apply",
    ]
    .into_iter()
    .filter_map(|key| {
        number(&m["phases"][key]["busyMs"]).map(|ms| format!("{key}  {}", duration(ms)))
    })
    .collect::<Vec<_>>();
    if !phases.is_empty() {
        lines.push(VibeTimeLine::fixed(phases.join("  ·  ")));
    }
    lines
}

pub(super) fn project(
    state: &VibeHostOverview,
    m: &Value,
    workspaces_known: bool,
) -> Option<VibeTiming> {
    if state.run.is_empty() || m["version"] != 1 || m["run"] != state.run {
        return None;
    }
    let live = state.running() && m["ended"].is_null();
    let mut header = vec![];
    if let Some(n) = m["running"].as_u64().filter(|n| live || *n == 0) {
        header.push(crate::tr!("vibe.active_tasks", n));
    }
    if let Some(peak) = m["execution"]["peak"].as_u64()
        && (peak > 0 || m["complete"] == true || live && m["running"] == 0)
    {
        header.push(format!("max {peak}"));
    }
    header.push("⏱".into());
    let summary =
        VibeTimeLine::measured(&header.join("  ·  "), &m["elapsedMs"], live, &m["sampled"]);
    let workspaces: BTreeMap<_, _> = state.workspaces.iter().map(|w| (&w.task, w)).collect();
    let tasks = state
        .tasks
        .iter()
        .filter_map(|task| {
            let data = &m["tasks"][&task.id];
            let lines = task_lines(
                task,
                data,
                workspaces.get(&task.id).copied(),
                workspaces_known,
                &m["sampled"],
                live,
            );
            (!lines.is_empty()).then(|| (task.id.clone(), lines))
        })
        .collect();
    Some(VibeTiming {
        run: state.run.clone(),
        complete: !live && m["complete"] == true,
        user_seq: m["userSeq"].as_u64(),
        summary,
        steps: steps(state, m, live),
        tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(sample: f64) -> Value {
        json!({
            "installed":true,"project":"p","conversation":"c","run":"r","seq":3,"status":"running",
            "projects":[{"id":"p","path":"/src","settings":{"isolate":true}}],
            "conversations":[{"id":"c","orchestrate":2}],
            "tasks":[{"id":"a","kind":"work","round":1,"spec":{"id":"x","role":"author"},
                "profile":{"agent":"Codex","model":"model-a"},"status":"running","cwd":"/src"},
                {"id":"b","kind":"work","round":1,"stage":1,"status":"queued","wait":"writer"}],
            "workspaces":[{"id":"old","task":"other","status":"working"}],
            "events":[{"seq":1,"kind":"user","body":"old"},{"seq":2,"kind":"user","body":"current"},
                      {"seq":3,"kind":"delegate","task":"a","body":"task"}],
            "metrics":{"version":1,"run":"r","userSeq":2,"started":10.,"sampled":sample,
                "elapsedMs":(sample-10.)*1000.,"running":1,"execution":{"peak":1,"busyMs":sample*1000.},
                "stages":[{"round":1,"stage":0,"kind":"work","elapsedMs":(sample-12.)*1000.}],
                "tasks":{"a":{"started":12.,"executionMs":(sample-12.)*1000.,"waitMs":1250.,
                        "waits":{"slots":1000.,"queue":250.},"spans":null},
                    "b":{"created":11.,"started":null,"executionMs":null,"waitMs":(sample-11.)*1000.,
                         "waits":{"depends":(sample-11.)*1000.}}}}
        })
    }

    fn request() -> Value {
        json!({"op":"snapshot","project":"p","conversation":"c","metrics":true})
    }

    #[test]
    fn only_selected_details_opt_in_and_snapshot_clocks_do_not_invalidate_the_list() {
        let client = Client::default();
        let mut b = client.board.lock().unwrap();
        assert!(b.scope().get("metrics").is_none());
        b.receive(snapshot(13.), &request(), 1).unwrap();
        assert_eq!(b.scope()["metrics"], true);
        for input in [
            json!({"op":"snapshot","latest":true}),
            json!({"op":"task","task":"a"}),
        ] {
            assert_eq!(b.prepare(&input).unwrap()["metrics"], true);
        }
        b.summary = true;
        assert!(b.scope().get("metrics").is_none());
        b.summary = false;
        let version = b.version;
        let poll = b.scope();
        for n in 1..=100 {
            b.receive(snapshot(13. + n as f64 * 0.9), &poll, 1).unwrap();
        }
        assert_eq!(b.version, version);
        assert_eq!(b.snapshot.events.len(), 3);
        assert_eq!(b.snapshot.messages.len(), 3);
        assert!(b.pending.is_none());
        let clocks = b.snapshot.timing.as_ref().unwrap();
        assert_eq!(clocks.summary.since_ms, Some(10000));
        assert_eq!(clocks.steps.last().unwrap().since_ms, Some(12000));
        assert_eq!(clocks.tasks["b"][1].since_ms, Some(11000));
        assert!(clocks.tasks["b"][0].text.ends_with('—'));
        assert!(
            clocks.tasks["a"]
                .iter()
                .any(|l| l.text.contains("Git worktree  ×"))
        );
        drop(b);
        assert!(client.overview(version, false).is_none());
        let view = client.overview(0, false).unwrap();
        let now = agent::now_ms();
        assert!(
            view.run_timing()
                .unwrap()
                .summary
                .display(now)
                .ends_with("01:33")
        );
        assert!(view.log_timing(&view.events[0]).is_none());
        assert!(
            view.log_timing(&view.events[1]).unwrap()[0]
                .text
                .contains("max 1")
        );
        let info = view
            .log_timing(&view.events[2])
            .unwrap()
            .iter()
            .map(|line| line.display(now))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(info.contains("author") && info.contains("model-a") && info.contains("01:31"));
        assert!(info.contains(t("vibe.slots")) && info.ends_with('—'));
        let preference = &view.run_timing().unwrap().steps.last().unwrap().text;
        assert!(preference.contains(t("vibe.isolate")) && preference.ends_with(t("vibe.on")));
        let mut b = client.board.lock().unwrap();
        let send = b.prepare(&json!({"op":"send","text":"message"})).unwrap();
        assert!(send.get("metrics").is_none());
        let mut changed = snapshot(104.);
        changed["tasks"][1]["wait"] = "review".into();
        b.receive(changed, &poll, 1).unwrap();
        assert_eq!(b.version, version + 1);
    }

    #[test]
    fn finished_metrics_freeze_and_failed_resume_does_not_count_as_reuse() {
        let mut reply = snapshot(20.);
        reply["status"] = "done".into();
        for task in reply["tasks"].as_array_mut().unwrap() {
            task["status"] = "done".into();
        }
        reply["workspaces"] = json!([{"task":"a","status":"applied"}]);
        let m = &mut reply["metrics"];
        m["complete"] = true.into();
        m["ended"] = 20.into();
        m["running"] = 0.into();
        m["execution"]["peak"] = 2.into();
        m["tasks"]["a"]["isolateMs"] = 0.1.into();
        m["tasks"]["a"]["applyMs"] = 0.into();
        m["tasks"]["a"]["spans"] = json!([
            {"kind":"start","agent":"Codex","resume":true,"error":"resume"},
            {"kind":"start","agent":"Claude","resume":false,"error":null},
            {"kind":"prompt","waits":{"permission":80,"question":90},"session":"secret"}
        ]);
        m["tasks"]["b"] = json!({"started":13.,"executionMs":0.,"waitMs":null,
            "spans":[{"kind":"start","agent":"Agy","resume":true,"error":null}]});
        m["phases"] = json!({"prompt":{"busyMs":1001,"sumMs":2000},"probe":{"busyMs":null}});
        m["stages"] = json!([{"round":0,"kind":"plan","elapsedMs":2000},
            {"round":1,"kind":"work","turn":1,"elapsedMs":2500},
            {"round":1,"kind":"work","turn":2,"elapsedMs":2500},
            {"round":2,"kind":"review","elapsedMs":3000}]);
        let mut board = Board::default();
        board.receive(reply.clone(), &request(), 1).unwrap();
        let timing = board.snapshot.timing.as_ref().unwrap();
        assert_eq!(timing.summary.display(0), timing.summary.display(u64::MAX));
        assert!(timing.summary.text.ends_with("10.00 s") && timing.summary.text.contains("max 2"));
        assert!(timing.steps[0].text.ends_with("× 2"));
        assert_eq!(timing.steps.last().unwrap().text, "prompt  1.00 s");
        let text = |id: &str| {
            timing.tasks[id]
                .iter()
                .map(|l| l.display(0))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(text("a").contains("Git worktree  ✓"));
        assert!(text("a").contains("Claude ×") && !text("a").contains("Codex ✓"));
        assert!(text("a").contains("80 ms") && text("a").contains("90 ms"));
        assert!(text("a").contains("isolate  <1 ms") && text("a").contains("apply  0 ms"));
        assert!(
            text("b").contains("Agy ✓") && text("b").contains("0 ms") && text("b").contains('—')
        );
        let json = serde_json::to_string(&board.snapshot).unwrap();
        assert!(!json.contains("secret") && !json.contains("spans") && !json.contains("sampled"));
        let version = board.version;
        reply["metrics"]["sampled"] = 450.into();
        board.receive(reply.clone(), &request(), 1).unwrap();
        let poll = board.scope();
        assert!(poll.get("metrics").is_none());
        reply.as_object_mut().unwrap().remove("metrics");
        board.receive(reply.clone(), &poll, 1).unwrap();
        assert_eq!(board.version, version);
        assert!(board.snapshot.timing.is_some());
        reply["run"] = "next".into();
        board.receive(reply, &poll, 1).unwrap();
        assert!(board.snapshot.timing.is_none());
        assert_eq!(board.scope()["metrics"], true);
    }

    #[test]
    fn creation_and_failures_do_not_infer_isolation_or_session_reuse() {
        let mut b = Board::default();
        let mut state = snapshot(13.);
        let mode = |board: &Board| {
            board.snapshot.timing.as_ref().unwrap().tasks["a"]
                .iter()
                .find(|row| row.text.contains("Git worktree"))
                .unwrap()
                .text
                .clone()
        };
        state.as_object_mut().unwrap().remove("workspaces");
        b.receive(state.clone(), &request(), 1).unwrap();
        assert!(mode(&b).contains("Git worktree  —"));
        state["workspaces"] = json!([{"task":"a","status":"creating"}]);
        b.receive(state.clone(), &request(), 1).unwrap();
        assert!(mode(&b).contains("Git worktree  …"));
        state["workspaces"][0]["status"] = "working".into();
        b.receive(state.clone(), &request(), 1).unwrap();
        assert!(mode(&b).contains("Git worktree  ✓"));
        state["workspaces"][0]["status"] = "clean".into();
        state["status"] = "failed".into();
        state["tasks"][0]["status"] = "failed".into();
        state["metrics"]["elapsedMs"] = Value::Null;
        state["metrics"]["tasks"]["a"]["spans"] = json!([
            {"kind":"isolate","error":"conflict"},{"kind":"start","resume":true,"error":"login"}
        ]);
        b.receive(state, &request(), 1).unwrap();
        assert!(mode(&b).contains(t("vibe.failed")) && !mode(&b).contains('✓'));
        let summary = &b.snapshot.timing.as_ref().unwrap().summary;
        assert!(summary.text.ends_with('—') && summary.since_ms.is_none());
    }

    #[test]
    fn only_rejected_opt_in_reads_can_fall_back_to_plain_snapshots() {
        let mut q = request();
        q["id"] = "read".into();
        for err in ["invalid", "large"] {
            let mut reply = json!({"installed":true,"requestId":"read","error":err});
            assert!(rejected(&q, &reply));
            reply["requestId"] = "old".into();
            assert!(!rejected(&q, &reply));
        }
        q["op"] = "send".into();
        assert!(!rejected(
            &q,
            &json!({"installed":true,"requestId":"read","error":"large"})
        ));
    }

    #[test]
    fn unsupported_metrics_stale_runs_and_reconnects_never_reuse_old_clocks() {
        let client = Client::default();
        let mut b = client.board.lock().unwrap();
        for bad in [
            Value::Null,
            json!("invalid"),
            json!({"version":2,"run":"r"}),
            json!({"version":1,"run":"other"}),
        ] {
            b.receive(snapshot(13.), &request(), 1).unwrap();
            assert!(b.snapshot.timing.is_some());
            let mut old = snapshot(14.);
            old["metrics"] = bad;
            old["timing"] = json!({"summary":{"text":"fake"}});
            b.receive(old, &request(), 1).unwrap();
            assert!(b.snapshot.timing.is_none());
            assert_eq!(b.snapshot.tasks.len(), 2);
        }
        b.receive(snapshot(15.), &request(), 1).unwrap();
        drop(b);
        client.disconnect();
        assert!(client.overview(0, false).unwrap().run_timing().is_none());
        let mut b = client.board.lock().unwrap();
        let mut old = snapshot(16.);
        old.as_object_mut().unwrap().remove("metrics");
        let poll = b.scope();
        b.receive(old, &poll, 2).unwrap();
        assert!(b.snapshot.timing.is_none());
        assert!(b.receive(snapshot(17.), &request(), 1).is_err());
        b.receive(snapshot(18.), &request(), 2).unwrap();
        assert!(b.snapshot.timing.is_some());
    }
}
