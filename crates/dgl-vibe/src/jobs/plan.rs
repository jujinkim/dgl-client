use super::*;
use crate::store::approval;
use std::collections::HashSet;

/// Plan-local names may recur in a later round. A cycle or a missing
/// dependency leaves no frontier and must never be treated as ready.
pub fn stages<'a>(specs: impl IntoIterator<Item = &'a Value>) -> Result<BTreeMap<String, i64>> {
    let mut graph = BTreeMap::new();
    for spec in specs {
        let name = spec["id"].as_str().ok_or(Problem("plan"))?;
        let deps = spec["depends"].as_array().ok_or(Problem("plan"))?;
        let mut names = HashSet::new();
        for dep in deps.iter() {
            require(names.insert(dep.as_str().ok_or(Problem("plan"))?), "plan")?;
        }
        require(graph.insert(name, names).is_none(), "plan")?;
    }
    let mut stages: BTreeMap<String, i64> = BTreeMap::new();
    while !graph.is_empty() {
        let count = graph.len();
        graph.retain(|name, deps| {
            let mut stage = 0;
            for dep in deps.iter() {
                let Some(previous) = stages.get(*dep) else {
                    return true;
                };
                stage = stage.max(previous + 1);
            }
            stages.insert((*name).to_owned(), stage);
            false
        });
        require(graph.len() < count, "plan")?;
    }
    Ok(stages)
}

fn validate_plan(mut plan: Value, settings: &Value, path: &Path) -> Result<(Vec<Value>, i64)> {
    let parallel = plan
        .get("parallel")
        .unwrap_or(&json!(3))
        .as_i64()
        .ok_or(Problem("plan"))?;
    let tasks = plan["tasks"].as_array_mut().ok_or(Problem("plan"))?;
    require(
        (1..=32).contains(&parallel) && (1..=128).contains(&tasks.len()),
        "plan",
    )?;
    for spec in tasks.iter_mut() {
        require(
            spec.only(&[
                "id", "goal", "depends", "access", "paths", "done", "role", "target",
            ]),
            "plan",
        )?;
        let key = label(&spec["id"], 48)?;
        require(
            key == spec.s("id")
                && settings["roles"].get(spec.s("role")).is_some()
                && matches!(spec.s("access"), "read" | "write"),
            "plan",
        )?;
        label(&spec["goal"], 8192)?;
        label(&spec["done"], 4096)?;
        if spec.get("target").is_none() {
            spec["target"] = json!(".");
        }
        let target = git::target(path, spec.required("target")?)?;
        require((1..=128).contains(&spec["paths"].list().len()), "plan")?;
        for name in spec["paths"].list() {
            git::inside(&target, name.as_str().ok_or(Problem("path"))?)?;
        }
    }
    stages(tasks.iter())?;
    Ok((std::mem::take(tasks), parallel))
}

fn discussion(talk: &Value, settings: &Value) -> Result<Vec<Value>> {
    require(
        settings.flag("discuss") && talk.only(&["topic", "roles", "turns", "options"]),
        "plan",
    )?;
    let topic = label(&talk["topic"], 8192)?;
    let roles = talk["roles"].list();
    let turns = talk
        .get("turns")
        .unwrap_or(&json!(2))
        .as_i64()
        .ok_or(Problem("plan"))?;
    require(
        (2..=4).contains(&roles.len()) && (1..=2).contains(&turns),
        "plan",
    )?;
    let options = &talk["options"];
    if !options.is_null() {
        require((2..=4).contains(&options.list().len()), "plan")?;
        for (i, name) in options.list().iter().enumerate() {
            let text = label(name, 120).map_err(|_| Problem("plan"))?;
            require(
                !text.contains('\n') && !options.list()[..i].contains(name),
                "plan",
            )?;
        }
    }
    let mut tasks = Vec::new();
    for turn in 1..=turns {
        let mut seen = HashSet::new();
        let deps: Vec<_> = roles
            .iter()
            .filter(|_| turn == 2)
            .map(|r| format!("{} 1", r.as_str().unwrap_or_default()))
            .collect();
        for role in roles {
            let role = role.as_str().ok_or(Problem("plan"))?;
            require(
                seen.insert(role) && settings["roles"].get(role).is_some(),
                "plan",
            )?;
            let mut spec = json!({"id":format!("{role} {turn}"),"role":role,"turn":turn,"goal":topic,
                "access":"read","paths":["."],"target":".","done":"","depends":deps});
            if !options.is_null() {
                spec["options"] = options.clone();
            }
            tasks.push(spec);
        }
    }
    Ok(tasks)
}

/// Some is the final answer. All other decisions enqueue work or wait for approval.
fn finish_plan(db: &Db, job: &Value, answer: &str, settings: &Value) -> Result<Option<String>> {
    let (run, cid, task) = (job.s("run"), job.s("conversation"), job.s("id"));
    let input = answer.trim();
    let fence = "```";
    let input = input
        .strip_prefix("```json")
        .or_else(|| input.strip_prefix(fence))
        .unwrap_or(input);
    // Use the same strict parser as permission cards. A repeated field must
    // not silently replace the proposed access, scope or task list.
    let plan = providers::parse(input.strip_suffix(fence).unwrap_or(input).as_bytes())
        .map_err(|_| Problem("plan"))?;
    let past = db.many(
        "SELECT round,spec,status FROM task WHERE run=? AND kind='work'",
        [run],
    )?;
    // What was left out never cost an agent run.
    let spent = past.iter().filter(|t| t["status"] != "stopped").count();
    let mut talked = BTreeSet::new();
    let mut delegated = false;
    for t in &past {
        if t.decode("spec")?.get("turn").is_some() {
            talked.insert(t.i("round"));
        } else {
            delegated = true;
        }
    }
    // A final answer or direct action must not swallow a conflicting task list
    // or discussion that would have required approval.
    if plan.flag("direct") && !delegated && plan.exact(&["direct"]) {
        add(
            db,
            run,
            job.i("round"),
            "main",
            &json!({}),
            &settings["main"],
            "queued",
        )?;
        event(db, cid, task, "plan", "0")?;
        return Ok(None);
    }
    // Planning can already have answered. An approved plan still has to be carried out.
    let answers = job["kind"] == "review" || settings["proposal"] != "approved";
    if answers && plan.exact(&["complete"]) && !plan.s("complete").is_empty() {
        return Ok(Some(label(&plan["complete"], 131072)?.to_owned()));
    }
    require(
        plan.only(&["tasks", "parallel"]) || plan.exact(&["discuss"]),
        "plan",
    )?;
    let talk = plan["discuss"].clone();
    let (tasks, parallel) = if talk.is_null() {
        validate_plan(plan, settings, Path::new(job.s("path")))?
    } else {
        (discussion(&talk, settings)?, 3)
    };
    let total = spent as i64 + settings.i("previousTasks") + tasks.len() as i64;
    let cap = cap::exceeded(settings, total);
    let over =
        cap.is_some() || parallel > 3 || total > 16 || (!talk.is_null() && talked.len() >= 2);
    let waiting = over
        || !(settings.flag("autoPlan")
            || settings.flag("yolo")
            || settings["proposal"] == "approved");
    let step = job.i("round") + 1;
    for spec in &tasks {
        add(
            db,
            run,
            step,
            "work",
            spec,
            &role::profile(&settings["roles"][spec.s("role")]),
            if waiting { "proposed" } else { "queued" },
        )?;
    }
    db.execute(
        "UPDATE run SET round=?,parallel=?,status=? WHERE id=?",
        params![
            step,
            parallel,
            if waiting { "waiting" } else { "running" },
            run
        ],
    )?;
    if waiting {
        let mut body = json!({"tasks":tasks.len(),"total":total,"parallel":parallel});
        if let Some(cap) = cap {
            body["cap"] = cap.clone();
        }
        approval(db, run, task, if over { "limit" } else { "plan" }, &body)?;
    }
    if talk.is_null() {
        event(db, cid, task, "plan", &tasks.len().to_string())?;
    } else {
        let members: Vec<_> = talk["roles"]
            .list()
            .iter()
            .filter_map(Value::as_str)
            .map(|role| json!({"role":role,"agent":settings["roles"][role]["agent"]}))
            .collect();
        Event {
            exchange: Some(json!({"members":members})),
            ..Default::default()
        }
        .emit(db, cid, task, "discuss", tasks[0].s("goal"))?;
    }
    Ok(None)
}

pub(super) fn finish_main(db: &Db, job: &Value, answer: &str, files: &[String]) -> Result<()> {
    let (run, cid, task, kind) = (
        job.s("run"),
        job.s("conversation"),
        job.s("id"),
        job.s("kind"),
    );
    let settings = job.decode("settings")?;
    mark_notes(db, cid, "unsure", &["sending"])?;
    let left = notes(db, cid)?.into_iter().find(|n| n["state"] == "queued");
    let again = |seq: i64| {
        let spec = if matches!(kind, "main" | "propose") {
            json!({"from":seq})
        } else {
            json!({})
        };
        add(
            db,
            run,
            job.i("round"),
            kind,
            &spec,
            &settings["main"],
            "queued",
        )
    };
    // Never act on a decision made before the most recent user message.
    if let Some(ref note) = left
        && kind != "main"
    {
        if kind == "propose" {
            event(db, cid, task, "assistant", answer)?;
        }
        return again(note.i("seq"));
    }
    if kind == "propose" {
        event(db, cid, task, "assistant", answer)?;
        db.execute("UPDATE run SET status='waiting' WHERE id=?", [run])?;
        approval(
            db,
            run,
            task,
            "proposal",
            &json!({"files":&files[..files.len().min(20)]}),
        )?;
        return Ok(());
    }
    if matches!(kind, "plan" | "review") {
        let Some(result) = finish_plan(db, job, answer, &settings)? else {
            return Ok(());
        };
        event(db, cid, task, "assistant", &result)?;
    } else {
        event(db, cid, task, "assistant", answer)?;
    }
    if let Some(note) = left {
        again(note.i("seq"))?;
    } else {
        db.execute("UPDATE run SET status='done' WHERE id=?", [run])?;
        metrics::ended(db, run)?;
    }
    Ok(())
}

pub fn decide(db: &Db, q: &Value) -> Result<()> {
    answer_ticket(db, q, false)
}

pub(super) fn answer_ticket(db: &Db, q: &Value, expired: bool) -> Result<()> {
    let item = db.one(
        "SELECT * FROM approval WHERE id=? AND answer IS NULL AND revision=?",
        params![q.required("approval")?, q["revision"].as_i64()],
    )?;
    let (kind, run, task) = (item.s("kind"), item.s("run"), item.s("task"));
    require(
        expired == (item.f("deadline") > 0. && item.f("deadline") <= now()),
        "stale",
    )?;
    require(
        matches!(
            kind,
            "permission" | "question" | "plan" | "limit" | "proposal"
        ),
        "stale",
    )?;
    if matches!(kind, "permission" | "question") {
        require(
            db.exists(
                "SELECT 1 FROM task t JOIN run r ON r.id=t.run WHERE t.id=? AND t.run=?
            AND t.status='running' AND r.status='running' AND t.heartbeat>=?",
                params![task, run, now() - WORKER_TIMEOUT],
            )?,
            "stale",
        )?;
    }
    let mut display = String::new();
    let answer = if kind == "question" && q["answer"] != false {
        if let Some(form) = crate::store::question_form(&item)? {
            let parsed = form.answer(&q["answer"]).ok_or(Problem("invalid"))?;
            display = form.labels(&parsed).join(", ");
            json!(parsed)
        } else {
            display = label(&q["answer"], 8192)?.to_owned();
            json!(display)
        }
    } else {
        require(q["answer"].is_boolean(), "invalid")?;
        q["answer"].clone()
    };
    db.execute(
        "UPDATE approval SET answer=? WHERE id=?",
        params![answer.to_string(), item.s("id")],
    )?;
    let cid: String = db.scalar("SELECT conversation FROM run WHERE id=?", [run])?;
    let receipt = if !display.is_empty() {
        "answer"
    } else if answer == true {
        "approved"
    } else {
        "declined"
    };
    // The receipt stays in the chat after the card with the cap is gone.
    if expired && kind == "limit" {
        let cap = &item.decode("body")?["cap"]["tasks"];
        if cap.is_i64() {
            display = cap.to_string();
        }
    }
    Event {
        state: expired.then_some("timeout"),
        ..Default::default()
    }
    .emit(db, &cid, task, receipt, &display)?;
    if kind == "proposal" && answer == true {
        let row = db.one("SELECT * FROM run WHERE id=? AND status='waiting'", [run])?;
        let mut settings = row.decode("settings")?;
        settings["proposal"] = json!("approved");
        db.execute(
            "UPDATE run SET status='running',settings=? WHERE id=?",
            params![settings.to_string(), run],
        )?;
        add(
            db,
            run,
            row.i("round"),
            first_step(&settings),
            &json!({}),
            &settings["main"],
            "queued",
        )?;
    } else if matches!(kind, "plan" | "limit" | "proposal") {
        if answer == true {
            metrics::approved(db, run)?;
            db.execute(
                "UPDATE task SET status='queued' WHERE run=? AND status='proposed'",
                [run],
            )?;
            db.execute(
                "UPDATE run SET status='running' WHERE id=? AND status='waiting'",
                [run],
            )?;
        } else {
            stop(db, run, false)?;
        }
    }
    Ok(())
}

pub fn assign(db: &Db, q: &Value, project: &str) -> Result<()> {
    let a = db.one(
        "SELECT a.id,a.run,r.round FROM approval a JOIN run r ON r.id=a.run WHERE a.id=?
         AND a.answer IS NULL AND a.revision=? AND a.kind IN ('plan','limit') AND r.status='waiting'
         AND (a.deadline IS NULL OR a.deadline>?)",
        params![q.required("approval")?, q["revision"].as_i64(), now()],
    )?;
    validate_profile(db, project, &q["profile"])?;
    let n = db.execute(
        "UPDATE task SET profile=? WHERE id=? AND run=? AND round=? AND kind='work' AND status='proposed'",
        params![q["profile"].to_string(),q.required("task")?,a.s("run"),a.i("round")],
    )?;
    require(n == 1, "stale")?;
    db.execute(
        "UPDATE approval SET revision=revision+1,deadline=? WHERE id=?",
        params![now() + store::DECISION_SECONDS, a.s("id")],
    )?;
    Ok(())
}
