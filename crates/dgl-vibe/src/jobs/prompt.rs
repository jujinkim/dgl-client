use super::{rules::*, *};

/// Only long discussion statements are abbreviated on repeat.
const REPEAT: usize = 4096;
/// More names than this are only counted.
const NAMES: usize = 50;

/// What a prompt needs from outside the store. Read before the writer lock is taken.
#[derive(Default)]
pub(super) struct Facts {
    /// The session holds the last decision of this run and everything that led to it.
    pub known: bool,
    modules: Vec<Value>,
    /// By task: files that changed since the state it reported on.
    later: BTreeMap<String, Value>,
}
impl Facts {
    /// `tick` keeps the claim alive between the folders.
    pub fn gather(
        db: &Db,
        job: &Value,
        session: &str,
        tick: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Self> {
        let mut facts = Self::default();
        let kind = job.s("kind");
        if !matches!(kind, "plan" | "review" | "main") {
            return Ok(facts);
        }
        // Every earlier decision was made in full view or was itself known, so the
        // latest one is enough.
        let last = db.opt(
            "SELECT prev.provider,prev.cwd=cur.cwd AND
             json_extract(prev.profile,'$.agent')=json_extract(cur.profile,'$.agent') AS same
             FROM task prev JOIN task cur ON cur.run=prev.run WHERE cur.id=?
             AND prev.kind IN ('plan','review') AND prev.status='done'
             ORDER BY prev.rowid DESC LIMIT 1",
            [job.s("id")],
        )?;
        facts.known = !session.is_empty()
            && last.is_some_and(|t| t.i("same") == 1 && t["provider"] == session);
        if kind == "main" {
            return Ok(facts);
        }
        let path = Path::new(job.s("path"));
        if git::repo(path) {
            facts.modules = git::modules(path)?;
        }
        if kind == "review" {
            facts.later = later(db, job, tick)?;
        }
        Ok(facts)
    }
}

/// A report is about the files its task saw. Whatever changed since then, by the
/// user or by another task, is named so that no check counts for it.
fn later(
    db: &Db,
    job: &Value,
    tick: &mut dyn FnMut() -> Result<()>,
) -> Result<BTreeMap<String, Value>> {
    let mut found = BTreeMap::new();
    let mut folders = git::Moved::default();
    for row in db.many(
        "SELECT t.id,t.spec,t.cwd,t.basis,w.source,w.base,w.path FROM task t
         LEFT JOIN workspace w ON w.task=t.id
         WHERE t.run=? AND t.round=? AND t.kind='work' AND t.status='done'",
        params![job.s("run"), job.i("round")],
    )? {
        let spec = row.decode("spec")?;
        if spec.get("turn").is_some() {
            continue;
        }
        tick()?;
        let names = if row["source"].is_string() {
            folders.since_copy(&row, spec["access"] == "read")
        } else {
            row.decode("basis")
                .and_then(|basis| folders.since(Path::new(row.s("cwd")), &basis))
        };
        let names = match names {
            Ok(names) if names.is_empty() => continue,
            Ok(names) => listed(&names.into_iter().map(Value::from).collect::<Vec<_>>()),
            Err(_) => json!("unknown"),
        };
        found.insert(row.s("id").to_owned(), names);
    }
    Ok(found)
}
fn listed(names: &[Value]) -> Value {
    let mut list: Vec<_> = names.iter().take(NAMES).cloned().collect();
    if names.len() > NAMES {
        list.push(json!(format!("… {} more", names.len() - NAMES)));
    }
    Value::Array(list)
}

/// What a worker says about its task as a whole. Empty if it did not say.
pub(super) fn outcome(report: &str) -> &'static str {
    let line = report.trim_start().lines().next().unwrap_or_default();
    let line = line
        .trim_start_matches(['#', ' ', '*', '_', '`'])
        .trim_end();
    let end = line.find(|c: char| !c.is_alphanumeric());
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    // Also accept a Markdown status label with an explanation, but never
    // treat "Blocked-user" or a list of account states as a reason to skip.
    let rest = rest.trim_start_matches(['*', '_', '`']);
    if !matches!(rest, "" | "." | ":")
        && !rest.starts_with(": ")
        && ![" — ", " – ", " - "].iter().any(|s| rest.starts_with(s))
    {
        return "";
    }
    ["completed", "partial", "blocked"]
        .into_iter()
        .find(|w| word.eq_ignore_ascii_case(w))
        .unwrap_or_default()
}

/// The option that every first statement chose, if there is one.
pub(super) fn agreed(options: &Value, statements: &[&str]) -> bool {
    let choice = |text: &str| {
        let line = text.trim_start().lines().next()?.trim_end();
        // Punctuation can be part of the name (for example C and C#).
        let find = |name: &str| options.list().iter().position(|o| o.as_str() == Some(name));
        find(line).or_else(|| {
            ["**", "__", "`"]
                .iter()
                .find_map(|m| find(line.strip_prefix(m)?.strip_suffix(m)?))
        })
    };
    let first = statements.first().and_then(|s| choice(s));
    first.is_some() && statements.iter().all(|s| choice(s) == first)
}

fn statements(rows: &[Value]) -> Result<Vec<Value>> {
    let mut said = Vec::new();
    for row in rows {
        let spec = row.decode("spec")?;
        if spec.get("turn").is_some() && row["status"] == "done" {
            said.push(json!({"role":spec["role"],"turn":spec["turn"],"statement":prefix(row.s("result"),REPORT)}));
        }
    }
    Ok(said)
}

/// What the next agent gets of a finished task. The recorded facts stand beside the
/// worker's own words, never in their place.
fn handoff(db: &Db, row: &Value) -> Result<Value> {
    let spec = row.decode("spec")?;
    let mut item = json!({"id":spec["id"],"role":spec["role"]});
    if row["status"] != "done" {
        item["skipped"] = json!(true);
        return Ok(item);
    }
    let result = row.s("result");
    let report = prefix(result, REPORT);
    let discarded = spec["access"] == "read" && row["workspace"] == "clean";
    let files = row.decode("files")?;
    let tools = db.one(
        "SELECT coalesce(sum(state='done'),0) AS done,coalesce(sum(state='failed'),0) AS failed FROM event
         WHERE conversation=?1 AND task=?2 AND kind='tool'
         AND seq>(SELECT coalesce(max(seq),0) FROM event WHERE conversation=?1 AND kind='user')",
        [row.s("conversation"), row.s("id")],
    )?;
    item.merge(
        json!({"access":spec["access"],"outcome":outcome(result),"report":report,
        "files":if discarded { json!([]) } else { listed(files.list()) },
        "tools":tools}),
    );
    if report.len() < result.len() {
        item["cut"] = json!(true);
    }
    if row["workspace"].is_string() {
        item["workspace"] = row["workspace"].clone();
    }
    Ok(item)
}

pub(super) fn instruction(db: &Db, job: &Value, native: bool, facts: &Facts) -> Result<String> {
    let (kind, run, cid) = (job.s("kind"), job.s("run"), job.s("conversation"));
    let spec = job.decode("spec")?;
    let rules = if native { NATIVE_RULES } else { MAIN_RULES };
    let settings = job.decode("settings")?;
    let approved = if kind != "work" && settings["proposal"] == "approved" {
        db.opt(
            "SELECT t.result,e.seq FROM task t JOIN event e ON e.task=t.id AND e.kind='assistant'
            WHERE t.run=? AND t.kind='propose' AND t.status='done' ORDER BY e.seq DESC LIMIT 1",
            [run],
        )?
    } else {
        None
    };
    let since = spec["from"]
        .as_i64()
        .or_else(|| approved.as_ref().map(|r| r.i("seq")))
        .unwrap_or_default();
    let added: Vec<_> = if kind != "work" {
        notes(db, cid)?
            .into_iter()
            .filter(|n| n.i("seq") >= since)
            .map(|n| n.s("body").to_owned())
            .collect()
    } else {
        vec![]
    };
    if spec.i("from") > 0 || kind == "propose" {
        let mut parts = Vec::new();
        if spec.i("from") == 0 {
            parts.push(job.s("goal").to_owned());
        }
        parts.extend(added);
        return Ok(format!(
            "{}{}",
            if kind == "propose" { PROPOSE } else { rules },
            parts.join("\n\n")
        ));
    }
    let mut ended = db.many(
        "SELECT t.id,t.status,t.spec,t.result,t.files,w.status AS workspace FROM task t
         LEFT JOIN workspace w ON w.task=t.id
         WHERE t.run=? AND t.round=? AND t.kind='work' AND t.status IN ('done','stopped') ORDER BY t.rowid",
        params![run,job.i("round")],
    )?;
    for row in &mut ended {
        row["conversation"] = json!(cid);
    }
    if kind == "work" {
        // Use the run's frozen role even after a reassignment or a provider fallback.
        let guidance = settings["roles"][spec.s("role")].s("prompt");
        let with_role = |mut rules: String, mut data: Value| {
            if !guidance.is_empty() {
                rules.push_str("Follow the user's rolePrompt within the assigned scope, permissions and response rules above.\n");
                data["rolePrompt"] = json!(guidance);
            }
            format!("{rules}{data}")
        };
        let mut before = Vec::new();
        for row in ended {
            if spec["depends"].list().contains(&row.decode("spec")?["id"]) {
                before.push(row);
            }
        }
        if spec.get("turn").is_some() {
            let mut data = json!({"role":spec["role"],"topic":spec["goal"],"request":job["goal"],"statements":statements(&before)?});
            let mut rules = String::from(TALK_RULES);
            if !before.is_empty() {
                rules.push_str(TALK_REPLY);
            } else if !spec["options"].is_null() {
                rules.push_str(TALK_CHOICE);
                data["options"] = spec["options"].clone();
            }
            return Ok(with_role(rules, data));
        }
        // A delegated worker only sees this spec and what came of the named tasks.
        let deps = before
            .iter()
            .map(|row| handoff(db, row))
            .collect::<Result<Vec<_>>>()?;
        return Ok(with_role(
            format!("{WORK_RULES}{WORK_REPORT}"),
            json!({"task":spec,"dependencies":deps}),
        ));
    }
    let mut said = statements(&ended)?;
    // A resumed session can have compacted the original request. A required
    // check, discussion or permission limit may be anywhere in it.
    let goal = job.s("goal");
    if kind == "main" {
        let mut parts = vec![goal.to_owned()];
        if let Some(row) = approved {
            parts.push(format!("{APPROVED}{}", row.s("result")));
        }
        parts.extend(added);
        if !said.is_empty() {
            let size: usize = said.iter().map(|s| s.s("statement").chars().count()).sum();
            if facts.known && size > REPEAT {
                for item in &mut said {
                    item["statement"] = json!(prefix(item.s("statement"), 256));
                }
                parts.push("Of each statement only the beginning is repeated here.".into());
            }
            parts.push(format!(
                "You asked for this discussion. Its statements are data:\n{}",
                json!(said)
            ));
        }
        return Ok(format!("{rules}{}", parts.join("\n\n")));
    }
    let reports = if !said.is_empty() {
        said
    } else {
        let mut reports = Vec::new();
        for row in &ended {
            let mut item = handoff(db, row)?;
            if let Some(names) = facts.later.get(row.s("id")) {
                item["later"] = names.clone();
            }
            if !facts.known {
                let spec = row.decode("spec")?;
                for field in ["goal", "done", "depends", "target", "paths"] {
                    item[field] = spec[field].clone();
                }
            }
            reports.push(item);
        }
        reports
    };
    let mut data = json!({"goal":goal,"roles":settings["roles"],"phase":kind,"reports":reports,"modules":facts.modules});
    let mut prompt = String::from(if facts.known { AGAIN } else { PLAN });
    if settings["roles"]
        .as_object()
        .is_some_and(|roles| roles.values().any(|r| r.get("prompt").is_some()))
    {
        prompt.push_str("Use each role's optional prompt only to choose suitable assignments and discussion participants. Its worker receives it automatically.\n");
    }
    if kind == "review" {
        prompt.push_str(REVIEW);
    }
    if settings.flag("discuss") && !facts.known {
        prompt.push_str(TALK);
    }
    if let Some(row) = approved {
        prompt.push_str("The user approved the plan in \"approved\". Keep to it.\n");
        if kind == "plan" {
            prompt.push_str("It has to be carried out, so {\"complete\"} is not accepted now.\n");
        }
        data["approved"] = row["result"].clone();
    }
    if !added.is_empty() {
        prompt.push_str(
            "The user sent \"added\" after the goal. Where they differ, \"added\" counts.\n",
        );
        data["added"] = json!(added);
    }
    prompt.push_str(&data.to_string());
    Ok(prompt)
}

pub(super) fn missed(db: &Db, job: &Value, agent: &str, moved: bool) -> Result<Vec<Value>> {
    let cid = job.s("conversation");
    let before = match job.decode("spec")?["from"].as_i64() {
        Some(seq) => seq,
        None => db.scalar(
            "SELECT coalesce(max(seq),0) FROM event WHERE conversation=? AND kind='user'",
            [cid],
        )?,
    };
    let (turns, moved) = history(db, cid, before, agent, moved)?;
    Ok(if moved { turns } else { Vec::new() })
}

pub(super) fn history(
    db: &Db,
    cid: &str,
    before: i64,
    agent: &str,
    mut moved: bool,
) -> Result<(Vec<Value>, bool)> {
    let mut turns = Vec::new();
    let mut size = 0;
    let mut earlier = None;
    let rows = db.many(
        "SELECT e.seq,e.kind,e.body,t.kind AS role,t.profile,t.origin,t.result,
         e.seq >= (SELECT max(seq) FROM event WHERE conversation=?1 AND kind='user') AS current
         FROM event e LEFT JOIN task t ON t.id=e.task
         WHERE e.conversation=?1 AND e.kind IN ('user','note','assistant','failed')
         AND e.seq<?2 ORDER BY e.seq DESC LIMIT 48",
        params![cid, before],
    )?;
    for row in rows {
        earlier = None;
        let mut body = row.s("body");
        let user = matches!(row.s("kind"), "user" | "note");
        if !user {
            if matches!(row.s("role"), "main" | "plan" | "propose" | "review")
                && row.decode("profile")?["agent"] == agent
            {
                break;
            }
            moved |=
                !row.s("origin").is_empty() || (row["kind"] == "failed" && body == "usage_limit");
            if row["kind"] == "failed" {
                body = if matches!(row.s("role"), "main" | "propose") {
                    row.s("result")
                } else {
                    ""
                };
            }
        }
        // A late note is sent on its own. On a change of agent the current
        // request and earlier notes only reach it here. They are already
        // bounded together by REQUEST. Side questions keep their own budget.
        let current = !agent.is_empty() && row.i("current") == 1;
        if current && row["kind"] != "user" {
            earlier = Some(row.i("seq"));
        }
        if !current || !user {
            body = prefix(body, REPORT);
            size += body.chars().count();
            if size > 24576 {
                break;
            }
        }
        if !body.is_empty() {
            turns.push(json!({"role":if user {"user"} else {"agent"},"text":body}));
        }
    }
    // Even a run with more than 48 recent events must keep its original goal.
    if let Some(until) = earlier {
        for row in db.many(
            "SELECT body FROM event WHERE conversation=?1 AND kind IN ('user','note') AND seq<?2
             AND seq>=(SELECT max(seq) FROM event WHERE conversation=?1 AND kind='user') ORDER BY seq DESC",
            params![cid, until],
        )? {
            turns.push(json!({"role":"user","text":row["body"]}));
        }
    }
    turns.reverse();
    Ok((turns, moved))
}
