//! Read a consistent view under one deferred transaction. Do not probe a CLI
//! or read the working tree while holding the snapshot.
use super::*;
use crate::{observer, providers::AGENTS};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const WEEK: f64 = 7. * 86400.;
pub(super) fn summaries(db: &Db) -> Result<Vec<Value>> {
    // Attribute changes to the request that recorded them. The current Git
    // status of a shared project cannot say which conversation changed it.
    let mut rows = db.many(
        "SELECT c.project,c.id AS conversation,c.name,r.id AS run,coalesce(r.status,'') AS status,
         coalesce(json_extract(r.settings,'$.main.agent'),'') AS agent,
         (SELECT count(*) FROM approval WHERE run=r.id AND answer IS NULL) approvals,
         (SELECT count(*) FROM run u JOIN task old ON old.run=u.id JOIN workspace copy ON copy.task=old.id
             WHERE u.conversation=c.id AND u.id<>r.id AND copy.status='review') previousReviews,
         count(*) FILTER (WHERE w.status='review' AND coalesce(w.pending,0)=0) reviews,
         count(*) FILTER (WHERE w.status='review' AND w.pending>0) applying,
         count(*) FILTER (WHERE w.status='applied') applied,
         count(*) FILTER (WHERE w.task IS NULL AND t.writer=1 AND t.status='done'
             AND CASE WHEN json_valid(t.files) THEN json_array_length(t.files)>0 END) originalChanged,
         count(t.id) total, count(*) FILTER (WHERE t.status='done') done,
         (SELECT time FROM event WHERE conversation=c.id AND kind!='stream' ORDER BY seq DESC LIMIT 1) time,
         (SELECT time FROM event WHERE conversation=c.id AND kind='user' ORDER BY seq DESC LIMIT 1) started
         FROM conversation c LEFT JOIN run r ON r.rowid=(SELECT rowid FROM run WHERE conversation=c.id ORDER BY rowid DESC LIMIT 1)
         LEFT JOIN task t ON t.run=r.id LEFT JOIN workspace w ON w.task=t.id
         WHERE c.archived=0 GROUP BY c.id
         ORDER BY approvals DESC,reviews DESC,r.status IN ('running','waiting','stopping') DESC,
         previousReviews DESC,time DESC LIMIT 500",
        [],
    )?;
    for item in &mut rows {
        // Which questions are open, never what they say.
        let mut asks = if item.i("approvals") > 0 {
            db.many(
                "SELECT a.id,a.kind,coalesce(nullif(json_extract(t.profile,'$.agent'),''),?) AS agent
                 FROM approval a LEFT JOIN task t ON t.id=a.task
                 WHERE a.run=? AND a.answer IS NULL ORDER BY a.rowid",
                [item.s("agent"), item.s("run")],
            )?
        } else {
            vec![]
        };
        // The inbox can follow a review without fabricating an approval
        // ticket or disclosing the copy's path, file names or agent report.
        if item.i("reviews") > 0 && matches!(item.s("status"), "running" | "waiting") {
            for w in jobs::reviews(db, item.s("run"))? {
                asks.push(json!({"id":w["id"],"kind":"review","agent":w["agent"]}));
            }
        }
        // Keep the conversation-wide total for clients predating the split.
        item["reviews"] = json!(item.i("reviews") + item.i("applying") + item.i("previousReviews"));
        item["originalChanged"] = json!(item.i("originalChanged") > 0);
        item.as_object_mut().unwrap().remove("run");
        item["asks"] = Value::Array(asks);
    }
    Ok(rows)
}

pub(super) fn home_page(db: &Db, before: i64) -> Result<Value> {
    require(before > 0, "invalid")?;
    let mut rows = db.many(
        "SELECT e.seq,e.time,e.kind,e.task,coalesce(nullif(e.agent,''),json_extract(t.profile,'$.agent'),'') AS agent,
         CASE WHEN e.kind='sequential' THEN e.exchange END AS exchange,
         coalesce(e.state,'') AS state,substr(e.body,1,240) body,length(e.body)>240 AS truncated,c.project,e.conversation,c.name AS conversationName
         FROM event e JOIN conversation c ON c.id=e.conversation LEFT JOIN task t ON e.task=t.id
         WHERE e.kind!='stream' AND e.seq<? ORDER BY e.seq DESC LIMIT 121",
        [before],
    )?;
    let mut result = json!({"installed":true,"homeOlder":rows.len()>120});
    rows.truncate(120);
    for e in &mut rows {
        e["truncated"] = json!(e.i("truncated") != 0);
        if e["exchange"].is_string() {
            e["exchange"] = e.decode("exchange")?;
        } else {
            e.as_object_mut().unwrap().remove("exchange");
        }
    }
    rows.reverse();
    result["events"] = Value::Array(rows);
    Ok(result)
}

pub(super) fn home_bodies(db: &Db, seqs: &Value) -> Result<Value> {
    let seqs = seqs.list();
    require(
        (1..=120).contains(&seqs.len())
            && seqs.iter().all(|v| v.as_i64().is_some_and(|seq| seq > 0)),
        "invalid",
    )?;
    store::read(db, || {
        let (mut events, mut missing, mut bytes) = (vec![], vec![], 0);
        for seq in seqs {
            let Some(row) = db.opt(
                "SELECT e.seq,e.body,c.project,e.conversation FROM event e
                JOIN conversation c ON c.id=e.conversation WHERE e.seq=? AND e.kind!='stream'",
                [seq.as_i64()],
            )?
            else {
                missing.push(seq);
                continue;
            };
            bytes += row.s("body").len();
            if !events.is_empty() && bytes > 512000 {
                break;
            }
            events.push(row);
        }
        let mut result = json!({"installed":true,"missing":missing});
        result["events"] = Value::Array(events);
        Ok(result)
    })
}

pub(super) fn in_use(db: &Db) -> Result<Vec<&'static str>> {
    let mut active = vec![];
    for agent in AGENTS {
        if db.exists(
            "SELECT 1 FROM agent_profile WHERE agent=? AND json_extract(details,'$.active')=1",
            [agent],
        )? {
            active.push(agent);
        }
    }
    Ok(active)
}

fn usage(db: &Db, cid: &str) -> Result<Value> {
    let now = now();
    let mut spent = json!({});
    for (name, filter, param) in [
        (
            "chat",
            "conversation=?",
            rusqlite::types::Value::Text(cid.to_owned()),
        ),
        ("hours", "time>=?", (now - 5. * 3600.).into()),
        ("week", "time>=?", (now - WEEK).into()),
    ] {
        for mut row in db.many(
            &format!(
                "SELECT agent,sum(input) AS input,sum(cached) AS cached,sum(output) AS output
            FROM spend WHERE {filter} GROUP BY agent"
            ),
            [param],
        )? {
            let agent = row.as_object_mut().unwrap().remove("agent").unwrap();
            spent[agent.as_str().ok_or(Problem("storage"))?][name] = row;
        }
    }
    let active = in_use(db)?;
    let quota = db.many("SELECT * FROM quota", [])?;
    let mut result = vec![];
    for agent in AGENTS {
        let row = quota
            .iter()
            .find(|r| r["agent"] == agent)
            .unwrap_or(&Value::Null);
        if !active.contains(&agent) && spent.get(agent).is_none() && row.f("sampled") < now - WEEK {
            continue;
        }
        let mut held = BTreeSet::new();
        let mut latest = 0f64;
        let blocked = row.decode("blocked")?;
        if let Some(models) = blocked.as_object() {
            for (model, entry) in models {
                if let Some(until) = entry[0].as_f64().filter(|t| *t > now) {
                    held.insert(model.as_str());
                    latest = latest.max(until);
                }
            }
        }
        if held.contains("") {
            held.clear();
        }
        let limits = if row.is_null() {
            json!([])
        } else {
            row.decode("limits")?
        };
        let mut item = json!({"agent":agent,"limits":limits,"sampled":row.f("sampled"),"blocked":latest,"blockedModels":held});
        item.merge(spent[agent].take());
        result.push(item);
    }
    Ok(Value::Array(result))
}

fn checked_agents(db: &Db, key: &str) -> Result<Value> {
    let profiles = jobs::checks(db, key)?;
    let mut agents = vec![];
    if let Value::Object(map) = profiles {
        for (agent, mut profile) in map {
            if profile["error"] == "helper" && observer::recorder(&agent) {
                // A previous runner may have rejected a compatible recorder.
                profile.merge(json!({"error":"unchecked","active":false,"models":{}}));
                profile.as_object_mut().unwrap().remove("token");
            }
            agents.push(profile);
        }
    }
    Ok(Value::Array(agents))
}

fn events(db: &Db, cid: &str, before: i64, state: &mut Value) -> Result<()> {
    let mut stmt = db.prepare_cached(
        "SELECT e.seq,e.task,e.kind,e.body,e.time,
         coalesce(nullif(e.agent,''),json_extract(t.profile,'$.agent'),'') AS agent,
         CASE WHEN coalesce(e.agent,'')='' THEN coalesce(json_extract(t.profile,'$.model'),'') ELSE coalesce(e.model,'') END AS model,
         coalesce(e.state,'') AS state,e.exchange FROM event e
         LEFT JOIN task t ON t.id=e.task WHERE e.conversation=? AND e.kind!='stream'
         AND e.seq<? ORDER BY e.seq DESC LIMIT 301",
    )?;
    let rows = stmt.query_map(params![cid, before], store::row)?;
    let mut bytes = 0;
    let mut entries = Vec::new();
    for row in rows {
        let mut row = row?;
        bytes += row.s("body").len() + row.s("exchange").len();
        if (!entries.is_empty() && bytes > 512000) || entries.len() == 300 {
            state["older"] = json!(true);
            break;
        }
        row["exchange"] = row.decode("exchange")?;
        entries.push(row);
    }
    entries.reverse();
    state["events"] = Value::Array(entries);
    Ok(())
}

fn tasks(db: &Db, q: &Value, state: &Value, run: &Value, root: &Path) -> Result<Value> {
    let selected = q
        .get("task")
        .or_else(|| q.get("resultTask"))
        .and_then(Value::as_str);
    let mut tasks = db.many(
        "SELECT id,coalesce(round,0) AS round,kind,spec,profile,origin,status,skipped,error,files,cwd,heard,replied,
        CASE WHEN status='running' THEN coalesce(crew,0) ELSE 0 END AS crew,
        CASE WHEN id=? OR (kind IN ('main','propose') AND status='running') OR length(result)<=8192
            THEN result ELSE '' END AS result
        FROM task WHERE run=? ORDER BY rowid",
        params![selected, run.s("id")],
    )?;
    let mut plans = BTreeMap::<i64, Vec<&Value>>::new();
    let mut finished = BTreeMap::new();
    for task in &mut tasks {
        for field in ["spec", "profile", "files", "origin"] {
            task[field] = task.decode(field)?;
        }
        if task["kind"] == "work" {
            task["access"] = json!(if jobs::requests_read("work", &task["spec"]) {
                "read"
            } else {
                "write"
            });
            plans
                .entry(task.i("round"))
                .or_default()
                .push(&task["spec"]);
            if task["status"] == "done" {
                finished.insert(
                    (task.i("round"), task["spec"].s("id").to_owned()),
                    task.s("id").to_owned(),
                );
            }
        }
    }
    let mut stages = BTreeMap::new();
    for (step, specs) in plans {
        stages.insert(step, jobs::stages(specs)?);
    }
    let waiting = state["workspaces"]
        .list()
        .iter()
        .filter(|w| w["status"] == "review")
        .map(|w| w.s("task"))
        .collect::<BTreeSet<_>>();
    let approvals = state["approvals"]
        .list()
        .iter()
        .map(|a| (a.s("task"), a.s("kind")))
        .collect::<BTreeMap<_, _>>();
    let full =
        run["status"] == "running" && jobs::at_capacity(db, state.s("project"), run.i("parallel"))?;
    for task in &mut tasks {
        let step = task.i("round");
        if task["kind"] == "work" {
            task["stage"] = json!(stages[&step][task["spec"].s("id")]);
        }
        let wait = match task.s("status") {
            "proposed" => "approval",
            "running" => approvals.get(task.s("id")).copied().unwrap_or_default(),
            "queued" => {
                let spec = &task["spec"];
                let deps = spec["depends"]
                    .list()
                    .iter()
                    .map(|dep| finished.get(&(step, dep.as_str().unwrap_or_default().to_owned())))
                    .collect::<Vec<_>>();
                if deps.iter().any(Option::is_none) {
                    "depends"
                } else if deps
                    .iter()
                    .flatten()
                    .any(|id| waiting.contains(id.as_str()))
                {
                    "review"
                } else if full {
                    "slots"
                } else if !jobs::readonly(task.s("kind"), spec, &task["profile"])
                    && store::writer_waits(
                        db,
                        &root.join(state.s("target")).join(spec.s("target")),
                    )?
                {
                    "writer"
                } else {
                    ""
                }
            }
            _ => "",
        };
        if !wait.is_empty() {
            task["wait"] = json!(wait);
        }
        // Only what is pointed out leaves the host. The time of every output
        // would make each snapshot differ from the one before.
        if task.f("heard") > 0.
            && now() - task.f("heard") >= jobs::QUIET
            && let Some(quiet) = jobs::observe(db, state.s("conversation"), task)?
        {
            task["quiet"] = quiet;
        }
        let fields = task.as_object_mut().unwrap();
        fields.remove("heard");
        fields.remove("replied");
    }
    Ok(Value::Array(tasks))
}

/// The chats of a project, or only the archived ones. The time belongs to the newest
/// answered request, whatever happened since. It is null if that one was not timed.
pub(super) fn chats(db: &Db, key: &str, archived: bool) -> Result<Vec<Value>> {
    let mut chats = db.many(
        "SELECT c.id,c.name,c.archived,c.revision,c.orchestrate,c.profile,
        (SELECT status FROM run WHERE conversation=c.id ORDER BY rowid DESC LIMIT 1) AS status,
        (SELECT CASE WHEN typeof(m.ended)='real' AND m.ended>0 THEN m.ended END
            FROM run r LEFT JOIN run_timing m ON m.run=r.id WHERE r.conversation=c.id AND r.status='done'
            ORDER BY r.rowid DESC LIMIT 1) AS lastCompletedAt
        FROM conversation c WHERE c.project=? AND (c.archived<>0 OR NOT ?) ORDER BY c.archived,
        (SELECT max(seq) FROM event WHERE conversation=c.id) DESC,c.rowid DESC",
        params![key, archived],
    )?;
    for c in &mut chats {
        c["profile"] = c.decode("profile")?;
    }
    Ok(chats)
}

pub(super) fn snapshot(db: &Db, q: &Value) -> Result<Value> {
    let mut projects = db.many(
        "SELECT id,name,path,settings,revision,archiveDays,yoloCap FROM project ORDER BY name",
        [],
    )?;
    for p in &mut projects {
        let mut settings = mutation::defaults();
        settings.merge(p.decode("settings")?);
        settings["yoloCap"] = jobs::cap::read(p);
        p.as_object_mut().unwrap().remove("yoloCap");
        settings["autoArchiveDays"] = p.as_object_mut().unwrap().remove("archiveDays").unwrap();
        p["settings"] = settings;
    }
    let selected = projects.iter().find(|p| p["id"] == q["project"]);
    let (key, mut cid) = if selected.is_some() {
        (q.s("project"), q.s("conversation"))
    } else {
        ("", "")
    };
    let root = selected.map(|p| PathBuf::from(p.s("path")));
    let seq: i64 = db.scalar(
        "SELECT coalesce(max(seq),0) FROM sqlite_sequence WHERE name='event'",
        [],
    )?;
    let before = seq.saturating_add(1);
    let mut state = json!({"installed":true,"project":key,"conversation":cid,"conversations":[],"agents":[],"tasks":[],
        "approvals":[],"events":[],"workspaces":[],"seq":seq});
    state["projects"] = Value::Array(projects);
    state["summaries"] = Value::Array(summaries(db)?);
    if q.flag("summary") || key.is_empty() {
        state["usage"] = usage(db, cid)?;
        if q.flag("summary") {
            state.merge(home_page(db, before)?);
        }
        return Ok(state);
    }
    state["agents"] = checked_agents(db, key)?;
    let chats = chats(db, key, false)?;
    if q.flag("latest") {
        cid = chats
            .iter()
            .find(|c| c.i("archived") == 0)
            .map_or("", |c| c.s("id"));
    }
    state["usage"] = usage(db, cid)?;
    let cid = if chats.iter().any(|c| c["id"] == cid) {
        cid.to_owned()
    } else {
        String::new()
    };
    state["conversation"] = json!(cid);
    state["conversations"] = Value::Array(chats);
    state["fast"] = crate::fast::view(db, &cid, &state["agents"])?;
    if cid.is_empty() {
        return Ok(state);
    }
    let Some(run) = db.opt(
        "SELECT id,status,settings,parallel,reviewDeadline FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1",
        [&cid],
    )?
        else { return Ok(state); };
    let settings = run.decode("settings")?;
    let target = settings["target"].as_str().unwrap_or(".");
    state.merge(json!({"run":run["id"],"status":run["status"],"target":target}));
    let mut approvals = db.many(
        "SELECT id,task,kind,body,revision FROM approval
        WHERE run=? AND answer IS NULL",
        [run.s("id")],
    )?;
    for item in &mut approvals {
        if let Some(form) = crate::store::question_form(item)? {
            item["body"] = json!(form.display());
            item["form"] = json!(form);
        }
    }
    state["approvals"] = Value::Array(approvals);
    let mut copies = db.many(
        "SELECT w.id,w.task,w.path,w.status,w.digest,w.source,w.base FROM workspace w
        JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run WHERE r.conversation=?
        AND (r.id=? OR w.status IN ('review','working','creating')) ORDER BY w.rowid",
        [cid.as_str(), run.s("id")],
    )?;
    if matches!(run.s("status"), "running" | "waiting") {
        if run.f("reviewDeadline") > 0. || !state["approvals"].list().is_empty() {
            state["decision"] = jobs::decision(db, &run)?;
        }
        if copies.iter().any(|w| w["status"] == "review") {
            let reviews = jobs::reviews(db, run.s("id"))?;
            // Clients open the first copy awaiting review. Do not lead them
            // to an unrelated copy from an older request.
            copies.sort_by_key(|w| {
                reviews
                    .iter()
                    .position(|r| r["id"] == w["id"])
                    .unwrap_or(usize::MAX)
            });
            if let Some(first) = reviews.first() {
                state["reviewTask"] = first["name"].clone();
                state["reviewReason"] = first["reason"].clone();
            } else if jobs::pending_apply(db, run.s("id"))? {
                state["applying"] = json!(true);
            }
        }
    }
    state["workspaces"] = Value::Array(copies);
    state["tasks"] = tasks(db, q, &state, &run, &root.ok_or(Problem("stale"))?)?;
    if q.flag("metrics") {
        state["metrics"] = crate::metrics::snapshot(db, &run, state["tasks"].list())?;
    }
    events(
        db,
        &cid,
        q["before"].as_i64().filter(|v| *v > 0).unwrap_or(before),
        &mut state,
    )?;
    Ok(state)
}
