//! Admission. One transaction decides, but never waits for Git: it names the folder
//! it needs to know more about, the answer is read without the lock, and a second
//! pass starts over with every condition checked again.
use super::*;

pub struct Claim {
    pub task: String,
    pub token: String,
}

/// What a pass came to: the manager's next step, or a question for Git.
enum Step {
    Done(bool, Option<Claim>),
    Inspect(Question),
}
struct Question {
    task: String,
    project: PathBuf,
    targets: [String; 2],
    isolate: bool,
    epoch: String,
    since: Instant,
}
struct Answer {
    question: Question,
    source: Result<PathBuf>,
    /// The state to start an isolated copy from, or why the task cannot have one.
    copy: Option<Result<git::Snapshot>>,
}
impl Question {
    fn ask(self) -> Answer {
        let [outer, inner] = &self.targets;
        let source = git::target(&self.project, outer).and_then(|p| git::target(&p, inner));
        let copy = match &source {
            Ok(path) if self.isolate => Some(git::snapshot(path)),
            _ => None,
        };
        Answer {
            question: self,
            source,
            copy,
        }
    }
}

pub fn at_capacity(db: &Db, project: &str, parallel: i64) -> Result<bool> {
    let count: i64 = db.scalar(
        "SELECT count(*) FROM task t JOIN run r ON r.id=t.run
        JOIN conversation c ON c.id=r.conversation WHERE c.project=? AND t.status='running'",
        [project],
    )?;
    Ok(count >= parallel)
}

/// Skip work whose prerequisites cannot be met, and replies after a unanimous vote.
fn leave_out_pointless(db: &Db, run: &str, tasks: &mut [Value]) -> Result<()> {
    if !tasks.iter().any(|t| t["status"] == "queued") {
        return Ok(());
    }
    let mut specs = Vec::new();
    for task in tasks.iter() {
        specs.push(task.decode("spec")?);
    }
    let mut changed = false;
    // A task may be listed before the ones it depends on.
    loop {
        let mut next = None;
        for (i, spec) in specs.iter().enumerate() {
            if tasks[i]["status"] != "queued" || spec["depends"].list().is_empty() {
                continue;
            }
            let before: Vec<_> = (0..specs.len())
                .filter(|n| spec["depends"].list().contains(&specs[*n]["id"]))
                .collect();
            // A missing vote is not agreement. Carry the cause through the
            // whole dependency chain even if a parent was skipped on an earlier tick.
            if before.iter().any(|&n| {
                tasks[n]["status"] == "failed" || tasks[n]["skipped"] == "dependency_failed"
            }) {
                next = Some((i, "dependency_failed"));
                break;
            }
            let done = |n: &usize| tasks[*n]["status"] == "done";
            let result = |n: &usize| -> Result<String> {
                let mut text: String = db.scalar(
                    "SELECT substr(result,1,513) FROM task WHERE id=?",
                    [tasks[*n].s("id")],
                )?;
                // Never turn a truncated sentence into a status or a vote.
                if !text.trim_start().contains('\n') && text.chars().count() > 512 {
                    text.clear();
                }
                Ok(text)
            };
            let mut pointless = before.iter().any(|n| tasks[*n]["status"] == "stopped");
            if spec["options"].is_array() {
                if before.iter().all(done) {
                    let said = before.iter().map(result).collect::<Result<Vec<_>>>()?;
                    let said: Vec<_> = said.iter().map(String::as_str).collect();
                    pointless |= prompt::agreed(&spec["options"], &said);
                }
            } else if spec.get("turn").is_none() {
                for n in before.iter().filter(|n| done(n)) {
                    pointless |= prompt::outcome(&result(n)?) == "blocked";
                }
            }
            if pointless {
                next = Some((
                    i,
                    if spec["options"].is_array() {
                        "agreement"
                    } else {
                        "blocked"
                    },
                ));
                break;
            }
        }
        let Some((i, reason)) = next else { break };
        db.execute(
            "UPDATE task SET status='stopped',skipped=? WHERE id=? AND status='queued'",
            [reason, tasks[i].s("id")],
        )?;
        tasks[i]["status"] = json!("stopped");
        tasks[i]["skipped"] = json!(reason);
        changed = true;
    }
    if changed {
        metrics::stopped(db, run)?;
    }
    Ok(())
}

pub(crate) fn pending_apply(db: &Db, run: &str) -> Result<bool> {
    db.exists(
        "SELECT 1 FROM workspace w JOIN task t ON t.id=w.task
         WHERE t.run=? AND w.status='review' AND w.pending>0",
        [run],
    )
}

fn admit(db: &Db, project: &Value, run: &Value, answer: &mut Option<Answer>) -> Result<Step> {
    let none = Ok(Step::Done(true, None));
    let (rid, cid) = (run.s("id"), run.s("conversation"));
    let mut tasks = db.many(
        "SELECT t.id,t.kind,t.spec,t.profile,t.status,t.skipped,m.reason FROM task t
        LEFT JOIN task_timing m ON m.task=t.id WHERE t.run=? AND t.round=? ORDER BY t.rowid",
        params![rid, run.i("round")],
    )?;
    leave_out_pointless(db, rid, &mut tasks)?;
    let settings = run.decode("settings")?;
    // In a run that goes on, a stopped task is one that was left out.
    if tasks.iter().any(|t| t["kind"] == "work")
        && tasks
            .iter()
            .all(|t| matches!(t.s("status"), "done" | "stopped" | "failed"))
    {
        // A completed sibling may still be applying its changes.
        if pending_apply(db, rid)? {
            return none;
        }
        // Never give the lead an incomplete set of reports to approve or retry.
        if tasks.iter().any(|t| t["status"] == "failed") {
            stop(db, rid, true)?;
            return none;
        }
        add(
            db,
            rid,
            run.i("round"),
            "review",
            &json!({}),
            &settings["main"],
            "queued",
        )?;
        return none;
    }
    if at_capacity(db, project.s("id"), run.i("parallel"))? {
        for task in tasks.iter().filter(|t| t["status"] == "queued") {
            metrics::waiting(db, task, "slots")?;
        }
        return none;
    }
    let mut finished = BTreeSet::new();
    let mut reviewing = BTreeSet::new();
    for task in &tasks {
        if task["kind"] == "work" && task["status"] == "done" {
            let name = task.decode("spec")?.s("id").to_owned();
            if db.exists(
                "SELECT 1 FROM workspace WHERE task=? AND status='review'",
                [task.s("id")],
            )? {
                reviewing.insert(name);
            } else {
                finished.insert(name);
            }
        }
    }
    let mut needs_review = false;
    let mut waiting_for_writer = false;
    for task in tasks.iter().filter(|t| t["status"] == "queued") {
        let id = task.s("id");
        let spec = task.decode("spec")?;
        let profile = task.decode("profile")?;
        let deps = spec["depends"].list();
        if !deps
            .iter()
            .all(|v| v.as_str().is_some_and(|s| finished.contains(s)))
        {
            let review = deps.iter().all(|d| {
                d.as_str()
                    .is_some_and(|s| finished.contains(s) || reviewing.contains(s))
            });
            needs_review |= review;
            metrics::waiting(db, task, if review { "review" } else { "depends" })?;
            continue;
        }
        let mut since = Instant::now();
        let targets = [&settings, &spec].map(|v| v["target"].as_str().unwrap_or(".").to_owned());
        let generation = project.s("generation");
        let project = Path::new(project.s("path"));
        // Verified below. A name that leads nowhere has no writer either.
        let mut source = project.to_owned();
        for name in targets.iter().filter(|t| *t != ".") {
            source.push(name);
        }
        let writer = !readonly(task.s("kind"), &spec, &profile);
        if writer && store::writer_waits(db, &source)? {
            waiting_for_writer = true;
            metrics::waiting(db, task, "writer")?;
            continue;
        }
        // A CLI that cannot be held to reading gets its own copy as well. It sees one
        // unchanging state there, and whatever it writes stays there.
        let isolate = writer && task["kind"] == "work" && settings.flag("isolate");
        let mut copy = None;
        if isolate || targets.iter().any(|t| t != ".") {
            let epoch = store::epoch(db, &source)?;
            match answer.take() {
                // An apply since then means that the snapshot misses its changes.
                Some(a) if a.question.task == id && a.question.epoch == epoch => {
                    (source, copy, since) = (a.source?, a.copy, a.question.since);
                }
                _ => {
                    return Ok(Step::Inspect(Question {
                        task: id.to_owned(),
                        project: project.to_owned(),
                        targets,
                        isolate,
                        epoch,
                        since,
                    }));
                }
            }
        }
        let delegated = task["kind"] == "work" && spec.get("turn").is_none();
        let folder = match copy {
            Some(Ok(from)) => git::allocate(db, id, &source, &from, generation)?,
            Some(Err(reason)) => {
                Event {
                    exchange: Some(json!({"reason":reason.0})),
                    ..Default::default()
                }
                .emit(db, cid, id, "sequential", path_text(&source)?)?;
                source
            }
            None => source,
        };
        let token = uid();
        db.execute(
            "UPDATE task SET cwd=?,writer=?,status='running',token=?,heartbeat=? WHERE id=?",
            params![path_text(&folder)?, writer, token, now(), id],
        )?;
        metrics::admitted(db, id, since)?;
        if delegated {
            let lead = db.one(
                "SELECT profile FROM task WHERE run=? AND kind IN ('plan','review') AND status='done'
                 ORDER BY rowid DESC LIMIT 1",
                [rid],
            )?.decode("profile")?;
            let exchange = json!({"peer":profile["agent"],"name":spec["id"],"role":spec["role"],"done":spec["done"],"depends":deps});
            Event {
                profile: Some(&lead),
                exchange: Some(exchange),
                state: None,
            }
            .emit(db, cid, id, "delegate", spec.s("goal"))?;
        }
        return Ok(Step::Done(
            true,
            Some(Claim {
                task: id.to_owned(),
                token,
            }),
        ));
    }
    // Only the user can advance this round. Keep the queue intact, just like
    // a plan awaiting approval. Applying a dependency wakes admission again.
    if needs_review
        && !waiting_for_writer
        && !tasks.iter().any(|t| t["status"] == "running")
        && !pending_apply(db, rid)?
    {
        db.execute(
            "UPDATE run SET status='waiting',reviewDeadline=? WHERE id=?",
            params![now() + store::DECISION_SECONDS, rid],
        )?;
    }
    none
}

/// A worker that died between its report and its apply may have written some of
/// the files. Applying again finishes that, or leaves the tree for a decision.
fn recover(db: &Db, key: &str, generation: &str) -> Result<()> {
    for work in db.many(
        "SELECT w.*,r.conversation,t.run AS request FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
         JOIN conversation c ON c.id=r.conversation JOIN project p ON p.id=c.project
         WHERE p.id=? AND p.generation=? AND r.status='running'
         AND w.status='review' AND w.pending>0 AND w.pending<?",
        params![key, generation, now() - store::INTEGRATION],
    )? {
        write(db, || {
            match git::automatic(db, &work, Some(generation)) {
                Err(e) if db.is_autocommit() => Err(e),
                Ok(()) | Err(Problem("stale")) => Ok(()),
                // A deadline is a single decision. A conflict or a busy
                // destination must not start another wait/auto-apply cycle.
                Err(_) if work["reviewReason"] == "timeout" => {
                    event(db, work.s("conversation"), work.s("task"), "failed", "review_conflict")?;
                    stop(db, work.s("request"), false)
                }
                // Another writer may finish before the next recovery tick.
                Err(Problem("busy")) => Ok(()),
                Err(_) => event(
                    db,
                    work.s("conversation"),
                    work.s("task"),
                    "conflict",
                    work.s("path"),
                )
                .map(|_| ()),
            }
        })?;
    }
    Ok(())
}

/// Inspect outside the lock. A replacement manager must still own the project,
/// and neither it nor an exit notification may settle a changed workspace row.
fn settle(db: &Db, work: &Value, generation: Option<&str>) -> Result<()> {
    let clean = store::unlocked(db, || Ok(git::untouched(work).unwrap_or(false)))?;
    if let Some(generation) = generation {
        require(db.exists(
            "SELECT 1 FROM task t JOIN run r ON r.id=t.run JOIN conversation c ON c.id=r.conversation
             JOIN project p ON p.id=c.project WHERE t.id=? AND p.generation=? AND t.status IN ('failed','stopped')",
            [work.s("task"), generation],
        )?, "stale")?;
    }
    if db
        .opt("SELECT * FROM workspace WHERE id=?", [work.s("id")])?
        .as_ref()
        == Some(work)
        && !store::busy(db, Path::new(work.s("path")))?
    {
        // Leave uncertain copies visible. Inspect them at most once per manager.
        db.execute(
            "UPDATE workspace SET status=?,owner=? WHERE id=?",
            [
                if clean { "clean" } else { work.s("status") },
                generation.unwrap_or(work.s("owner")),
                work.s("id"),
            ],
        )?;
    }
    Ok(())
}

/// No crash window requeues a claim. The child atomically consumes the token,
/// and stale workers cannot subsequently write through a replacement manager.
pub fn schedule(db: &Db, key: &str, generation: &str) -> Result<(bool, Option<Claim>)> {
    recover(db, key, generation)?;
    let mut answer = None;
    for _ in 0..4 {
        match pass(db, key, generation, &mut answer)? {
            Step::Done(busy, claim) => return Ok((busy, claim)),
            Step::Inspect(question) => answer = Some(question.ask()),
        }
    }
    // The folder keeps changing hands. Look again on the next tick.
    Ok((true, None))
}

fn pass(db: &Db, key: &str, generation: &str, answer: &mut Option<Answer>) -> Result<Step> {
    write(db, || {
        let project = db.one(
            "SELECT * FROM project WHERE id=? AND generation=?",
            [key, generation],
        )?;
        // Keep well inside the 90s lease without forcing a WAL write every tick.
        if now() - project.f("heartbeat") >= 10.0 {
            db.execute(
                "UPDATE project SET heartbeat=? WHERE id=?",
                params![now(), key],
            )?;
        }
        let asides = db.many(
            "SELECT a.id,a.conversation,a.status,a.heartbeat FROM aside a JOIN conversation c ON c.id=a.conversation
             WHERE c.project=? AND a.status IN ('queued','running') ORDER BY a.question",
            [key],
        )?;
        let mut answering = BTreeSet::new();
        for item in asides.iter().filter(|a| a["status"] == "running") {
            if item.f("heartbeat") < now() - WORKER_TIMEOUT {
                aside::finish(db, item.s("id"), "interrupted", true)?;
            } else {
                answering.insert(item.s("conversation"));
            }
        }
        for item in &asides {
            if item["status"] == "queued" && !answering.contains(item.s("conversation")) {
                let token = uid();
                let task = item.s("id");
                db.execute(
                    "UPDATE aside SET status='running',token=?,heartbeat=? WHERE id=?",
                    params![token, now(), task],
                )?;
                db.execute("UPDATE event SET state='running' WHERE seq=(SELECT question FROM aside WHERE id=?)",[task])?;
                return Ok(Step::Done(
                    true,
                    Some(Claim {
                        task: task.to_owned(),
                        token,
                    }),
                ));
            }
        }
        for job in db.many("SELECT t.id FROM task t JOIN run r ON t.run=r.id JOIN conversation c ON c.id=r.conversation
            WHERE c.project=?1 AND t.status='running' AND t.heartbeat<?2-CASE WHEN EXISTS
            (SELECT 1 FROM workspace w WHERE w.task=t.id AND w.status='creating') THEN ?3 ELSE 0 END",
            params![key,now()-WORKER_TIMEOUT,git::CREATING])? {
            fail(db,job.s("id"),"interrupted")?;
            if let Some(work) = db.opt("SELECT * FROM workspace WHERE task=? AND status='creating'", [job.s("id")])?
                && matches!(Path::new(work.s("path")).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                db.execute("UPDATE workspace SET status='clean' WHERE id=?", [work.s("id")])?;
            }
        }
        // A timeout alone does not mean our child has exited. A new manager
        // cannot reap the old one's children, including previously failed jobs.
        for work in db.many(
            "SELECT w.* FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
             JOIN conversation c ON c.id=r.conversation WHERE c.project=? AND w.owner<>?
             AND w.status IN ('creating','working') AND t.status IN ('failed','stopped')",
            [key, generation],
        )? {
            if !store::busy(db, Path::new(work.s("path")))? {
                settle(db, &work, Some(generation))?;
                return Ok(Step::Done(true, None)); // Re-read admission state next time.
            }
        }
        wait::expire(db, key)?;
        let active = db.many(
            "SELECT r.* FROM run r JOIN conversation c ON c.id=r.conversation
            WHERE c.project=? AND r.status IN ('running','waiting','stopping') ORDER BY r.rowid",
            [key],
        )?;
        for run in &active {
            match run.s("status") {
                "stopping" => stop(db, run.s("id"), false)?,
                "running" => {
                    // Failed admission cannot leave a partially allocated task running.
                    db.execute_batch("SAVEPOINT admit")?;
                    match admit(db, &project, run, answer) {
                        Ok(step) => {
                            db.execute_batch("RELEASE admit")?;
                            if !matches!(step, Step::Done(_, None)) {
                                return Ok(step);
                            }
                        }
                        Err(_) => {
                            db.execute_batch("ROLLBACK TO admit; RELEASE admit")?;
                            stop(db, run.s("id"), true)?;
                            event(db, run.s("conversation"), "", "conflict", "")?;
                        }
                    }
                }
                _ => (),
            }
        }
        Ok(Step::Done(!active.is_empty() || !asides.is_empty(), None))
    })
}

/// The process of this task or question has ended.
pub fn interrupted(db: &Db, key: &str) -> Result<()> {
    write(db, || {
        if db.exists("SELECT 1 FROM task WHERE id=?", [key])? {
            fail(db, key, "interrupted")?;
            if let Some(work) = db.opt("SELECT * FROM workspace WHERE task=?", [key])? {
                if work.f("pending") > 0. {
                    db.execute("UPDATE workspace SET pending=1 WHERE task=?", [key])?;
                } else if matches!(work.s("status"), "creating" | "working")
                    && !store::busy(db, Path::new(work.s("path")))?
                {
                    settle(db, &work, None)?;
                }
            }
            Ok(())
        } else {
            aside::finish(db, key, "interrupted", true)
        }
    })
}

#[cfg(test)]
mod tests;
