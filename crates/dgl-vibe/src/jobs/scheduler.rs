use super::*;

pub struct Claim {
    pub task: String,
    pub token: String,
}

pub fn at_capacity(db: &Db, project: &str, parallel: i64) -> Result<bool> {
    let count: i64 = db.scalar(
        "SELECT count(*) FROM task t JOIN run r ON r.id=t.run
        JOIN conversation c ON c.id=r.conversation WHERE c.project=? AND t.status='running'",
        [project],
    )?;
    Ok(count >= parallel)
}

fn admit(db: &Db, project: &Value, run: &Value) -> Result<Option<Claim>> {
    let (rid, cid) = (run.s("id"), run.s("conversation"));
    let tasks = db.many(
        "SELECT id,kind,spec,profile,status FROM task WHERE run=? AND round=? ORDER BY rowid",
        params![rid, run.i("round")],
    )?;
    let settings = run.decode("settings")?;
    if tasks.iter().any(|t| t["kind"] == "work") && tasks.iter().all(|t| t["status"] == "done") {
        add(
            db,
            rid,
            run.i("round"),
            "review",
            &json!({}),
            &settings["main"],
            "queued",
        )?;
        return Ok(None);
    }
    if at_capacity(db, project.s("id"), run.i("parallel"))? {
        return Ok(None);
    }
    let mut finished = BTreeSet::new();
    for task in &tasks {
        if task["kind"] == "work"
            && task["status"] == "done"
            && !db.exists(
                "SELECT 1 FROM workspace WHERE task=? AND status='review'",
                [task.s("id")],
            )?
        {
            finished.insert(task.decode("spec")?.s("id").to_owned());
        }
    }
    for task in tasks.iter().filter(|t| t["status"] == "queued") {
        let id = task.s("id");
        let spec = task.decode("spec")?;
        let profile = task.decode("profile")?;
        let deps = spec["depends"].list();
        if !deps
            .iter()
            .all(|v| v.as_str().is_some_and(|s| finished.contains(s)))
        {
            continue;
        }
        let root = git::target(
            Path::new(project.s("path")),
            settings["target"].as_str().unwrap_or("."),
        )?;
        let source = git::target(&root, spec["target"].as_str().unwrap_or("."))?;
        let writer = !readonly(task.s("kind"), &spec, &profile);
        if writer && store::busy(db, &source)? {
            continue;
        }
        let delegated = task["kind"] == "work" && spec.get("turn").is_none();
        let folder = if writer && delegated && settings.flag("isolate") {
            if deps.is_empty() && git::isolatable(&source)? {
                git::allocate(db, id, &source)?
            } else {
                event(db, cid, id, "sequential", path_text(&source)?)?;
                source
            }
        } else {
            source
        };
        let token = uid();
        db.execute(
            "UPDATE task SET cwd=?,writer=?,status='running',token=?,heartbeat=? WHERE id=?",
            params![path_text(&folder)?, writer, token, now(), id],
        )?;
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
        return Ok(Some(Claim {
            task: id.to_owned(),
            token,
        }));
    }
    Ok(None)
}

/// No crash window requeues a claim. The child atomically consumes the token,
/// and stale workers cannot subsequently write through a replacement manager.
pub fn schedule(db: &Db, key: &str, generation: &str) -> Result<(bool, Option<Claim>)> {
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
                return Ok((
                    true,
                    Some(Claim {
                        task: task.to_owned(),
                        token,
                    }),
                ));
            }
        }
        for job in db.many("SELECT t.id FROM task t JOIN run r ON t.run=r.id JOIN conversation c ON c.id=r.conversation
            WHERE c.project=? AND t.status='running' AND t.heartbeat<?",params![key,now()-WORKER_TIMEOUT])? {
            fail(db,job.s("id"),"interrupted")?;
        }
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
                    match admit(db, &project, run) {
                        Ok(claim) => {
                            db.execute_batch("RELEASE admit")?;
                            if claim.is_some() {
                                return Ok((true, claim));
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
        Ok((!active.is_empty() || !asides.is_empty(), None))
    })
}

pub fn interrupted(db: &Db, key: &str) -> Result<()> {
    write(db, || {
        if db.exists("SELECT 1 FROM task WHERE id=?", [key])? {
            fail(db, key, "interrupted")
        } else {
            aside::finish(db, key, "interrupted", true)
        }
    })
}
