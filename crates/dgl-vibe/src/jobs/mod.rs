//! Durable jobs. A request contains a frozen copy of its profiles and permissions.
//! Every mutation below runs inside the caller's immediate transaction.
mod aside;
pub(crate) mod cap;
mod plan;
mod prompt;
mod quiet;
mod rules;
mod scheduler;
mod wait;
mod worker;
pub use aside::ask_aside;
pub use plan::{assign, decide, stages};
pub(crate) use quiet::{QUIET, observe};
pub(crate) use scheduler::pending_apply;
pub use scheduler::{at_capacity, interrupted, schedule};
pub use wait::{decision, reviews};
pub use worker::worker;

use crate::{
    common::*,
    git, metrics, observer, providers, role,
    store::{self, Event, event, mark_notes, notes},
};
use std::collections::{BTreeMap, BTreeSet};

const REQUEST: usize = 32768;
const REPORT: usize = 4096;
const WORKER_TIMEOUT: f64 = 90.0;
type Broken = BTreeMap<String, &'static str>;

pub fn checks(db: &Db, key: &str) -> Result<Value> {
    let mut map = json!({});
    for row in db.many(
        "SELECT agent,details FROM agent_profile WHERE project=?",
        [key],
    )? {
        let mut value = row.decode("details")?;
        require(value.is_object(), "storage")?;
        value["agent"] = row["agent"].clone();
        map[row.s("agent")] = value;
    }
    observer::retain_current(&mut map);
    Ok(map)
}

fn validate(db: &Db, profile: &Value, checked: &Value) -> Result<()> {
    require(profile.is_object(), "unchecked")?;
    let agent = profile.s("agent");
    require(
        providers::AGENTS.contains(&agent)
            && profile.only(&["agent", "model", "effort"])
            && profile.get("effort").is_none_or(Value::is_string),
        "model",
    )?;
    let details = &checked[agent];
    require(!details.is_null(), "unchecked")?;
    if !details.flag("active") || !details.flag("login") {
        return Err(observer::code(details.s("error"), "unchecked"));
    }
    require(
        !db.exists("SELECT 1 FROM maintenance WHERE agent=?", [agent])?,
        "busy",
    )?;
    providers::matching(profile, &details["models"])
}
pub fn validate_profile(db: &Db, key: &str, profile: &Value) -> Result<()> {
    validate(db, profile, &checks(db, key)?)
}

pub fn level(settings: &Value) -> i64 {
    if settings.flag("orchestrate") {
        1 + settings.flag("discuss") as i64
    } else if settings.flag("native") {
        3
    } else {
        0
    }
}
pub fn validate_settings(db: &Db, key: &str, settings: &Value, previous: &Value) -> Result<()> {
    // A broken existing profile can be edited or removed one at a time.
    let checked = checks(db, key)?;
    if settings["main"] != previous["main"] {
        validate(db, &settings["main"], &checked)?;
    }
    let roles = settings["roles"].as_object().ok_or(Problem("invalid"))?;
    require(roles.len() <= 32, "invalid")?;
    for (name, p) in roles {
        let old = &previous["roles"][name];
        if old.is_null() {
            require(role::valid_name(name), "invalid")?;
        }
        if let Some(prompt) = p.get("prompt") {
            require(prompt.as_str().is_some_and(role::valid_prompt), "invalid")?;
        }
        let profile = role::profile(p);
        // Editing guidance or renaming an existing role makes no new model choice.
        let renamed = old.is_null()
            && previous["roles"].as_object().is_some_and(|before| {
                before
                    .iter()
                    .any(|(key, value)| !roles.contains_key(key) && value == p)
            });
        if !renamed && (old.is_null() || profile != role::profile(old)) {
            validate(db, &profile, &checked)?;
        }
    }
    let fallback = settings["fallback"].as_array().ok_or(Problem("invalid"))?;
    require(fallback.len() <= 8, "invalid")?;
    for (i, p) in fallback.iter().enumerate() {
        require(!fallback[..i].contains(p), "invalid")?;
        if !previous["fallback"].list().contains(p) {
            validate(db, p, &checked)?;
        }
    }
    for field in [
        "orchestrate",
        "discuss",
        "native",
        "autoPlan",
        "isolate",
        "autoApply",
    ] {
        require(settings[field].is_boolean(), "invalid")?;
    }
    require(
        settings["autoArchiveDays"]
            .as_i64()
            .is_some_and(|days| (0..=15).contains(&days)),
        "invalid",
    )?;
    require(cap::valid(&settings["yoloCap"]), "invalid")?;
    Ok(())
}

fn participants(db: &Db, project: &str, settings: &Value) -> Result<Broken> {
    let checked = checks(db, project)?;
    if let Err(err) = validate(db, &settings["main"], &checked)
        && (err.0 == "busy"
            || settings["main"].is_null()
            || !settings["fallback"]
                .list()
                .iter()
                .any(|p| validate(db, p, &checked).is_ok()))
    {
        return Err(err);
    }
    let mut broken = Broken::new();
    if settings.flag("orchestrate") {
        for (role, p) in settings["roles"].as_object().ok_or(Problem("invalid"))? {
            match validate(db, &role::profile(p), &checked) {
                Err(Problem("busy")) => return Err(Problem("busy")),
                Ok(()) | Err(Problem("unchecked")) => (),
                Err(err) => {
                    broken.insert(role.clone(), err.0);
                }
            }
        }
    }
    Ok(broken)
}

fn leave_out(
    db: &Db,
    run: &str,
    cid: &str,
    task: &str,
    settings: &mut Value,
    broken: Broken,
) -> Result<()> {
    let roles = settings["roles"]
        .as_object_mut()
        .ok_or(Problem("invalid"))?;
    for (role, reason) in broken {
        let p = roles.remove(&role).ok_or(Problem("invalid"))?;
        Event {
            profile: Some(&p),
            ..Event::default()
        }
        .emit(
            db,
            cid,
            task,
            "fallback",
            &json!({"from":p["agent"],"role":role,"reason":reason}).to_string(),
        )?;
    }
    let count = roles.len();
    settings["orchestrate"] = json!(settings.flag("orchestrate") && count > 0);
    settings["discuss"] = json!(settings.flag("discuss") && count > 1);
    db.execute(
        "UPDATE run SET settings=? WHERE id=?",
        params![settings.to_string(), run],
    )?;
    Ok(())
}

fn add(
    db: &Db,
    run: &str,
    round: i64,
    kind: &str,
    spec: &Value,
    profile: &Value,
    status: &str,
) -> Result<()> {
    let id = uid();
    db.execute(
        "INSERT INTO task(id,run,round,kind,spec,profile,status) VALUES(?,?,?,?,?,?,?)",
        params![
            id,
            run,
            round,
            kind,
            spec.to_string(),
            profile.to_string(),
            status
        ],
    )?;
    metrics::created(db, &id, status, spec)
}
fn first_step(settings: &Value) -> &'static str {
    if settings.flag("orchestrate") {
        "plan"
    } else {
        "main"
    }
}

#[derive(Default)]
pub struct Submission<'a> {
    pub target: Option<&'a str>,
    pub revision: Option<&'a Value>,
    pub yolo: bool,
    pub propose: bool,
}

pub fn submit(
    db: &Db,
    project: &Value,
    chat: &Value,
    goal: &Value,
    options: Submission<'_>,
) -> Result<()> {
    require(chat.i("archived") == 0, "stale")?;
    let mut settings;
    let propose;
    if let Some(old) = options.revision {
        settings = old.decode("settings")?;
        let count: i64 = db.scalar(
            "SELECT count(*) FROM task WHERE run=? AND kind='work' AND status='done'",
            [old.s("id")],
        )?;
        settings["previousTasks"] = json!(settings.i("previousTasks") + count);
        propose = settings.get("proposal").is_some();
    } else {
        settings = project.decode("settings")?;
        settings["yoloCap"] = cap::read(project);
        if chat["profile"].is_string() {
            settings["main"] = chat.decode("profile")?;
        }
        let level = chat.i("orchestrate");
        settings.merge(
            json!({"orchestrate":matches!(level,1|2),"discuss":level==2,"native":level==3,
            "yolo":options.yolo,"target":options.target.unwrap_or(".")}),
        );
        propose = options.propose;
    }
    if settings.get("target").is_none() {
        settings["target"] = json!(".");
    }
    // Baseline for changes while waiting. A new main turn reads the latest choice,
    // including after a plan revision or a switch to a fallback provider.
    let fast = chat.decode("fast")?;
    if fast.as_object().is_some_and(|choices| !choices.is_empty()) {
        settings["fast"] = fast;
    } else if let Some(fields) = settings.as_object_mut() {
        fields.remove("fast");
    }
    git::target(Path::new(project.s("path")), settings.required("target")?)?;
    if propose {
        settings["proposal"] = json!("open");
    }
    let broken = participants(db, project.s("id"), &settings)?;
    let run = uid();
    let cid = chat.s("id");
    db.execute(
        "INSERT INTO run(id,conversation,goal,settings,status) VALUES(?,?,?,?,'running')",
        params![run, cid, label(goal, REQUEST)?, settings.to_string()],
    )?;
    let seq = event(db, cid, "", "user", goal.as_str().unwrap_or_default())?;
    metrics::submitted(db, &run, seq)?;
    leave_out(db, &run, cid, "", &mut settings, broken)?;
    add(
        db,
        &run,
        0,
        if propose {
            "propose"
        } else {
            first_step(&settings)
        },
        &json!({}),
        &settings["main"],
        "queued",
    )
}

fn whole_request(db: &Db, cid: &str, goal: &str) -> Result<String> {
    let mut text = goal.to_owned();
    for note in notes(db, cid)? {
        text.push_str("\n\n");
        text.push_str(note.s("body"));
    }
    Ok(text)
}
pub fn carry(db: &Db, cid: &str, goal: &str) -> Result<String> {
    let text = whole_request(db, cid, goal)?;
    mark_notes(db, cid, "sent", &["queued", "unsent", "unsure"])?;
    Ok(text)
}
pub fn add_note(db: &Db, run: &str, cid: &str, text: &Value) -> Result<()> {
    let item = db.one(
        "SELECT goal,status,round,settings FROM run WHERE id=?",
        [run],
    )?;
    require(matches!(item.s("status"), "running" | "waiting"), "busy")?;
    // A note on a proposal asks for a new plan. Like a direct reply it must
    // not supersede an expired decision before the next manager tick.
    if item["status"] == "waiting" {
        require(!db.exists(
            "SELECT 1 FROM approval WHERE run=? AND kind='proposal' AND answer IS NULL AND deadline<=?",
            params![run, now()],
        )?, "stale")?;
    }
    let text = label(text, REQUEST)?;
    require(
        whole_request(db, cid, item.s("goal"))?.chars().count() + text.chars().count() + 2
            <= REQUEST,
        "large",
    )?;
    let seq = Event {
        state: Some("queued"),
        ..Default::default()
    }
    .emit(db, cid, "", "note", text)?;
    if db.execute(
        "UPDATE approval SET answer='false' WHERE run=? AND kind='proposal' AND answer IS NULL",
        [run],
    )? > 0
    {
        db.execute("UPDATE run SET status='running' WHERE id=?", [run])?;
        add(
            db,
            run,
            item.i("round"),
            "propose",
            &json!({"from":seq}),
            &item.decode("settings")?["main"],
            "queued",
        )?;
    }
    Ok(())
}
// Always request the restriction. Only a CLI that can enforce it may share a
// folder with writers without isolation.
pub fn requests_read(kind: &str, spec: &Value) -> bool {
    matches!(kind, "propose" | "plan" | "review") || (kind == "work" && spec["access"] == "read")
}
pub fn readonly(kind: &str, spec: &Value, profile: &Value) -> bool {
    requests_read(kind, spec) && providers::capabilities(profile.s("agent")).read_only
}

pub fn stop(db: &Db, run: &str, failed: bool) -> Result<()> {
    db.execute(
        "UPDATE run SET status=?,reviewDeadline=NULL WHERE id=? AND status IN ('running','waiting','stopping')",
        [if failed { "failed" } else { "stopping" }, run],
    )?;
    db.execute(
        "UPDATE workspace SET pending=0 WHERE pending>0 AND task IN (SELECT id FROM task WHERE run=?)",
        [run],
    )?;
    db.execute(
        "UPDATE task SET status='stopped' WHERE run=? AND status IN ('proposed','queued')",
        [run],
    )?;
    db.execute(
        "UPDATE approval SET answer='false' WHERE run=? AND answer IS NULL",
        [run],
    )?;
    let cid: String = db.scalar("SELECT conversation FROM run WHERE id=?", [run])?;
    mark_notes(db, &cid, "unsent", &["queued"])?;
    mark_notes(db, &cid, "unsure", &["sending"])?;
    db.execute(
        "UPDATE run SET status='stopped' WHERE id=?1 AND status='stopping'
        AND NOT EXISTS(SELECT 1 FROM task WHERE run=?1 AND status='running')",
        [run],
    )?;
    metrics::stopped(db, run)
}
fn fail(db: &Db, task: &str, code: &str) -> Result<()> {
    let job = db.one("SELECT run,kind,status FROM task WHERE id=?", [task])?;
    if job["status"] != "running" {
        return Ok(());
    }
    let rid = job.s("run");
    let run = db.one("SELECT conversation,status FROM run WHERE id=?", [rid])?;
    let stopped = matches!(run.s("status"), "stopping" | "failed");
    db.execute(
        "UPDATE task SET status=?,error=?,fastCooldown=0 WHERE id=?",
        [
            if stopped { "stopped" } else { "failed" },
            if stopped { "" } else { code },
            task,
        ],
    )?;
    store::close_tools(db, run.s("conversation"), task, Some("stopped"))?;
    if !stopped {
        event(db, run.s("conversation"), task, "failed", code)?;
        // A role owns only its own questions. Keep the lease, notes and pending
        // applies of its siblings until the scheduler has drained this round.
        if job["kind"] == "work"
            && run["status"] == "running"
            && (db.exists(
                "SELECT 1 FROM task WHERE run=? AND status IN ('queued','running')",
                [rid],
            )? || scheduler::pending_apply(db, rid)?)
        {
            db.execute(
                "UPDATE approval SET answer='false' WHERE task=? AND answer IS NULL",
                [task],
            )?;
            return metrics::stopped(db, rid);
        }
    }
    stop(db, rid, !stopped)
}

#[cfg(test)]
mod tests;
