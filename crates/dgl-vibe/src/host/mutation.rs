//! A mutation and its receipt share one transaction, except for effects outside
//! SQLite. Those reserve the ID *before* the effect so recovery never repeats it.
use super::*;
use crate::jobs::Submission;
use std::fmt::Write;

pub(super) fn defaults() -> Value {
    json!({"main":null,"roles":{},"orchestrate":true,"discuss":false,"native":false,"isolate":false,
        "autoPlan":false,"autoApply":false,"fallback":[],"autoArchiveDays":0,
        "yoloCap":jobs::cap::default()})
}
/// What the settings column holds. The later settings have columns of their own.
fn stored(mut settings: Value) -> String {
    let fields = settings.as_object_mut().unwrap();
    fields.remove("autoArchiveDays");
    fields.remove("yoloCap");
    settings.to_string()
}

fn fingerprint(q: &Value) -> String {
    // Existing receipts used Python json.dumps(sort_keys=True, ensure_ascii=True).
    // Keep the spaces, UTF-16 escapes and key order, including on a mixed fleet.
    fn string(out: &mut String, s: &str) {
        for c in json!(s).to_string().encode_utf16() {
            if c < 127 {
                out.push(c as u8 as char);
            } else {
                let _ = write!(out, "\\u{c:04x}");
            }
        }
    }
    fn emit(out: &mut String, v: &Value) {
        match v {
            Value::Array(items) => {
                out.push('[');
                for (i, value) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    emit(out, value);
                }
                out.push(']');
            }
            Value::Object(map) => {
                out.push('{');
                let mut fields = map.iter().collect::<Vec<_>>();
                fields.sort_unstable_by_key(|(key, _)| *key);
                for (i, (key, value)) in fields.into_iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    string(out, key);
                    out.push_str(": ");
                    emit(out, value);
                }
                out.push('}');
            }
            Value::String(s) => string(out, s),
            _ => out.push_str(&v.to_string()),
        }
    }
    let mut out = String::new();
    emit(&mut out, q);
    digest(out)
}

pub(super) fn mutation(db: &Db, q: &Value, mux: &[String]) -> Result<Value> {
    let id = q.s("id");
    require(valid_id(id), "invalid")?;
    let hash = fingerprint(q);
    let op = q.s("op");
    let external = matches!(op, "probe" | "hook" | "update");
    let complete = |result: Value| {
        db.execute(
            "UPDATE request SET result=? WHERE id=?",
            params![result.to_string(), id],
        )?;
        Ok(result)
    };
    let cached = write(db, || {
        if let Some(row) = db.opt("SELECT * FROM request WHERE id=?", [id])? {
            require(row.s("fingerprint") == hash, "stale")?;
            require(!row.s("result").is_empty(), "uncertain")?;
            return Ok(Some(row.decode("result")?));
        }
        db.execute(
            "INSERT INTO request(id,fingerprint) VALUES(?,?)",
            params![id, hash],
        )?;
        if external || matches!(op, "save" | "apply" | "module") {
            return Ok(None);
        }
        complete(change(db, q, mux)?).map(Some)
    })?;
    if let Some(result) = cached {
        return Ok(result);
    }
    if external {
        discovery::maintain(db, q, &mux[0])?;
        return write(db, || {
            complete(json!({"project":q["project"],"conversation":q.s("conversation")}))
        });
    }
    // Re-read all revisions, lock status and the live files under the writer lock.
    write(db, || complete(change(db, q, mux)?))
}

fn collaboration(level: &Value) -> Result<i64> {
    level
        .as_bool()
        .map(i64::from)
        .or_else(|| level.as_i64())
        .filter(|n| (0..=3).contains(n))
        .ok_or(Problem("invalid"))
}

fn validate_flags(q: &Value, first: bool) -> Result<()> {
    require(
        q.get("fast").is_none() && (q["op"] == "fast" || q.get("enabled").is_none()),
        "invalid",
    )?;
    if let Some(initial) = q.get("initial") {
        require(
            first
                && initial.only(&["profile", "orchestrate", "fast"])
                && initial.as_object().is_some_and(|obj| !obj.is_empty()),
            "invalid",
        )?;
        if let Some(profile) = initial.get("profile") {
            let keys = ["agent", "model", "effort"];
            require(
                profile.exact(&keys) && keys.iter().all(|k| profile[*k].is_string()),
                "model",
            )?;
        }
        if let Some(level) = initial.get("orchestrate") {
            collaboration(level)?;
        }
    }
    if let Some(yolo) = q.get("yolo") {
        require(
            yolo.is_boolean() && matches!(q.s("op"), "send" | "restart"),
            "invalid",
        )?;
    }
    if let Some(plan) = q.get("plan") {
        require(plan.is_boolean() && q["op"] == "send", "invalid")?;
    }
    Ok(())
}

fn register(db: &Db, q: &Value, mux: &[String]) -> Result<Value> {
    let importing = q["op"] == "importSession";
    let dir = mux::folder(if importing { &q["path"] } else { &q["text"] })?;
    let path = path_text(&dir)?;
    if importing {
        require(q["path"] == path, "stale")?;
        if let Some(project) = db.opt("SELECT id FROM project WHERE path=?", [path])? {
            return Ok(json!({"project":project["id"],"conversation":"","latest":true}));
        }
    }
    let key = uid();
    let default = json!(dir.file_name().and_then(|n| n.to_str()).unwrap_or(path));
    let name = label(q.get("name").filter(|v| *v != "").unwrap_or(&default), 120)?;
    db.execute(
        "INSERT INTO project(id,name,path,settings,mux) VALUES(?,?,?,?,?)",
        params![
            key,
            name,
            path,
            stored(defaults()),
            serde_json::to_string(mux)?
        ],
    )?;
    Ok(json!({"project":key,"conversation":""}))
}

fn update_settings(db: &Db, q: &Value, project: &Value) -> Result<()> {
    let mut settings = q["settings"].clone();
    let mut previous = project.decode("settings")?;
    let days = project.i("archiveDays");
    previous["autoArchiveDays"] = json!(days);
    previous["yoloCap"] = jobs::cap::read(project);
    let defaults = defaults();
    let fields = settings.as_object_mut().ok_or(Problem("invalid"))?;
    for field in [
        "fallback",
        "discuss",
        "native",
        "autoArchiveDays",
        "yoloCap",
    ] {
        fields
            .entry(field)
            .or_insert_with(|| previous.get(field).unwrap_or(&defaults[field]).clone());
    }
    require(
        fields.len() == defaults.as_object().unwrap().len()
            && fields.keys().all(|field| defaults.get(field).is_some()),
        "invalid",
    )?;
    jobs::validate_settings(db, project.s("id"), &settings, &previous)?;
    // Turning it on starts a fresh period for every chat. Changing the days does not.
    let next = settings.i("autoArchiveDays");
    let since = match (days, next) {
        (_, 0) => None,
        (0, _) => Some(now()),
        _ => project["archiveSince"].as_f64(),
    };
    db.execute(
        "UPDATE project SET yoloCap=?,settings=?,archiveDays=?,archiveSince=? WHERE id=?",
        params![
            settings["yoloCap"].to_string(),
            stored(settings),
            next,
            since,
            project.s("id")
        ],
    )?;
    Ok(())
}

fn start(db: &Db, q: &Value, project: &Value, first: bool) -> Result<String> {
    let title = if first {
        let words = label(&q["text"], 32768)?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        prefix(&words, 80).to_owned()
    } else {
        label(&q["text"], 120)?.to_owned()
    };
    let initial = &q["initial"];
    let level = match initial.get("orchestrate") {
        Some(choice) => collaboration(choice)?,
        None => jobs::level(&project.decode("settings")?),
    };
    let profile = initial.get("profile").map(Value::to_string);
    let fast = match initial.get("fast") {
        Some(choices) => crate::fast::initial(db, project.s("id"), choices)?,
        None => json!({}),
    };
    let cid = uid();
    db.execute("INSERT INTO conversation(id,project,name,orchestrate,profile,revision,fast) VALUES(?,?,?,?,?,?,?)",
        params![cid,project.s("id"),title,level,profile,first,fast.to_string()])?;
    if first {
        let chat = db.one("SELECT * FROM conversation WHERE id=?", [&cid])?;
        send(db, q, project, &chat)?;
    }
    Ok(cid)
}

fn send(db: &Db, q: &Value, project: &Value, chat: &Value) -> Result<()> {
    let mut options = Submission {
        yolo: q.flag("yolo"),
        propose: q.flag("plan"),
        ..Default::default()
    };
    if q["op"] == "restart" {
        require(q.flag("confirmed"), "approval")?;
        let last = db.one(
            "SELECT id,goal,settings,status FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1",
            [chat.s("id")],
        )?;
        require(
            matches!(last.s("status"), "failed" | "stopped") && q["run"] == last["id"],
            "stale",
        )?;
        let settings = last.decode("settings")?;
        options.propose = settings.get("proposal").is_some();
        options.target = settings.get("target").and_then(Value::as_str);
        let goal = json!(jobs::carry(db, chat.s("id"), last.s("goal"))?);
        jobs::submit(db, project, chat, &goal, options)
    } else {
        if q.get("target").is_some() {
            options.target = Some(q.required("target")?);
        }
        jobs::submit(db, project, chat, &q["text"], options)
    }
}

fn decision(db: &Db, q: &Value, project: &Value, chat: &Value) -> Result<()> {
    let cid = chat.s("id");
    let approval = q.required("approval")?;
    db.one(
        "SELECT a.id FROM approval a JOIN run r ON r.id=a.run
        WHERE a.id=? AND r.conversation=? AND r.status IN ('running','waiting')",
        [approval, cid],
    )?;
    match q.s("op") {
        "decide" => jobs::decide(db, q),
        "assign" => jobs::assign(db, q, project.s("id")),
        _ => {
            let ticket = db.one(
                "SELECT r.id,r.goal,r.settings,a.kind FROM approval a JOIN run r ON r.id=a.run
                 WHERE a.id=? AND a.revision=? AND a.answer IS NULL AND a.kind IN ('plan','limit','proposal')
                 AND r.status='waiting'",
                params![approval,q["revision"].as_i64()],
            )?;
            let note = label(&q["text"], 8192)?;
            if ticket["kind"] == "proposal" {
                return jobs::add_note(db, ticket.s("id"), cid, &json!(note));
            }
            let goal = jobs::carry(db, cid, ticket.s("goal"))?;
            let mut reject = q.clone();
            reject["answer"] = json!(false);
            jobs::decide(db, &reject)?;
            let goal = json!(format!("{goal}\nPlan revision requested: {note}"));
            jobs::submit(
                db,
                project,
                chat,
                &goal,
                Submission {
                    revision: Some(&ticket),
                    ..Default::default()
                },
            )
        }
    }
}

fn change(db: &Db, q: &Value, mux: &[String]) -> Result<Value> {
    let op = q.s("op");
    let key = q.s("project");
    let mut cid = q.s("conversation").to_owned();
    let first = op == "send" && cid.is_empty();
    validate_flags(q, first)?;
    if matches!(op, "register" | "importSession") {
        return register(db, q, mux);
    }
    let (project, chat) = context(db, q)?;
    let path = Path::new(project.s("path"));
    if op == "save" {
        require(
            q.s("workspace").is_empty() && q.s("target").is_empty(),
            "path",
        )?;
        require(!store::busy(db, path)?, "busy")?;
        let revision = editor::save(
            path,
            q.required("name")?,
            q.required("revision")?,
            q.required("text")?,
        )?;
        return Ok(json!({"project":key,"conversation":cid,"saved":revision}));
    }
    if first || matches!(op, "settings" | "renameProject" | "new" | "module") {
        require(q["projectRevision"] == project["revision"], "stale")?;
        db.execute("UPDATE project SET revision=revision+1 WHERE id=?", [key])?;
        match op {
            "settings" => update_settings(db, q, &project)?,
            "renameProject" => {
                db.execute(
                    "UPDATE project SET name=? WHERE id=?",
                    [label(&q["text"], 120)?, key],
                )?;
            }
            "module" => {
                require(q.flag("confirmed") && !store::busy(db, path)?, "busy")?;
                git::submodule(
                    path,
                    q.required("target")?,
                    q.required("commit")?,
                    q.required("current")?,
                )?;
            }
            _ => cid = start(db, q, &project, first)?,
        }
    } else if op == "apply" {
        require(q.flag("confirmed"), "approval")?;
        let work = workspace(db, q)?;
        git::apply(db, &work, q.required("digest")?)?;
    } else if matches!(op, "decide" | "assign" | "revise") {
        decision(db, q, &project, &chat)?;
    } else {
        require(
            chat.is_object() && q["conversationRevision"] == chat["revision"],
            "stale",
        )?;
        db.execute(
            "UPDATE conversation SET revision=revision+1 WHERE id=?",
            [&cid],
        )?;
        let active = db.opt(
            "SELECT id FROM run WHERE conversation=? AND status IN ('running','waiting','stopping')",
            [&cid],
        )?;
        match op {
            "fast" => crate::fast::change(db, q, &project, &chat)?,
            "rename" => {
                db.execute(
                    "UPDATE conversation SET name=? WHERE id=?",
                    [label(&q["text"], 120)?, &cid],
                )?;
            }
            "profile" => {
                jobs::validate_profile(db, key, &q["profile"])?;
                db.execute(
                    "UPDATE conversation SET profile=? WHERE id=?",
                    params![q["profile"].to_string(), cid],
                )?;
            }
            "orchestrate" => {
                let mode = match q.get("level") {
                    Some(v) => collaboration(v)?,
                    None => i64::from(chat.i("orchestrate") == 0),
                };
                db.execute(
                    "UPDATE conversation SET orchestrate=? WHERE id=?",
                    params![mode, cid],
                )?;
            }
            "archive" => {
                require(active.is_none(), "busy")?;
                db.execute(
                    "UPDATE conversation SET archived=1-archived WHERE id=?",
                    [&cid],
                )?;
            }
            "delete" => {
                require(q.flag("confirmed") && active.is_none(), "busy")?;
                require(!db.exists("SELECT 1 FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
                    WHERE r.conversation=? AND w.status NOT IN ('clean','applied')",[&cid])?,"conflict")?;
                db.execute("DELETE FROM conversation WHERE id=?", [&cid])?;
                cid.clear();
            }
            "aside" => jobs::ask_aside(db, &project, &chat, &q["text"])?,
            "send" if active.is_some() => {
                require(!q.flag("plan") && q.s("target").is_empty(), "busy")?;
                jobs::add_note(db, active.as_ref().unwrap().s("id"), &cid, &q["text"])?;
            }
            "send" | "restart" => {
                require(active.is_none(), "busy")?;
                send(db, q, &project, &chat)?;
            }
            "stop" => {
                let run = active.ok_or(Problem("stale"))?;
                require(run["id"] == q["run"], "stale")?;
                jobs::stop(db, run.s("id"), false)?;
            }
            _ => return Err(Problem("invalid")),
        }
    }
    Ok(json!({"project":key,"conversation":cid}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compatible_with_old_request_receipts() {
        let q = json!({"z":"가😀\n\t\"/\x1b\x7f","a":[true,null,1234,{"a":"z","b":false}]});
        assert_eq!(
            fingerprint(&q),
            "c034ca2963402e7b852e422d503bdb0d29b09b6141767c32be1b954e0f3ca859"
        );
    }
}
