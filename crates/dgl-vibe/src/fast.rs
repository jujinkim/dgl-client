//! Composer choices belong to a conversation. Only the current main worker can
//! report what its provider actually applied. Never expose its resume ID or token.
use crate::{common::*, jobs, providers::AGENTS};

pub fn models(details: &Value) -> Vec<&str> {
    if !details.flag("active") || !details.flag("login") {
        return vec![];
    }
    details["fastModels"]
        .list()
        .iter()
        .filter_map(Value::as_str)
        .filter(|model| details["models"][*model].is_array())
        .collect()
}

pub fn initial(db: &Db, project: &str, choices: &Value) -> Result<Value> {
    let map = choices.as_object().ok_or(Problem("invalid"))?;
    require(!map.is_empty(), "invalid")?;
    let checked = jobs::checks(db, project)?;
    for (agent, on) in map {
        require(
            on.is_boolean()
                && AGENTS.contains(&agent.as_str())
                && !models(&checked[agent]).is_empty(),
            "invalid",
        )?;
    }
    Ok(choices.clone())
}

fn current(db: &Db, cid: &str) -> Result<Value> {
    if cid.is_empty() {
        return Ok(Value::Null);
    }
    db.one(
        "SELECT c.fast,r.id AS run,r.status,json_extract(r.settings,'$.fast') AS baseline,
            t.id AS task,t.token,t.provider,t.fastRequested,t.fastApplied,t.fastCooldown,
            json_extract(t.profile,'$.agent') AS agent,json_extract(t.profile,'$.model') AS model
         FROM conversation c LEFT JOIN run r ON r.conversation=c.id
            AND r.status IN ('running','waiting','stopping')
         LEFT JOIN task t ON t.run=r.id AND t.kind!='work' AND t.status='running'
         WHERE c.id=?",
        [cid],
    )
}

fn target(turn: &Value, agent: &str) -> String {
    if turn["agent"] != agent {
        return String::new();
    }
    digest(
        json!([
            turn["run"],
            turn["task"],
            turn["token"],
            agent,
            turn["model"],
            turn["provider"]
        ])
        .to_string(),
    )
}

pub fn change(db: &Db, q: &Value, project: &Value, chat: &Value) -> Result<()> {
    require(
        q.only(&[
            "op",
            "id",
            "project",
            "conversation",
            "projectRevision",
            "conversationRevision",
            "agent",
            "enabled",
            "run",
            "session",
            "resultTask",
        ]) && AGENTS.contains(&q.s("agent"))
            && q["enabled"].is_boolean(),
        "invalid",
    )?;
    let agent = q.s("agent");
    let turn = current(db, chat.s("id"))?;
    require(
        chat.i("archived") == 0
            && q["projectRevision"] == project["revision"]
            && turn["status"] != "stopping"
            && q["run"] == turn.s("run")
            && q["session"] == target(&turn, agent),
        "stale",
    )?;
    let mut choices = chat.decode("fast")?;
    // Always allow revoking a saved choice after a provider disappears.
    if q.flag("enabled") || !choices.flag(agent) {
        let checked = jobs::checks(db, project.s("id"))?;
        require(!models(&checked[agent]).is_empty(), "model")?;
    }
    choices[agent] = q["enabled"].clone();
    db.execute(
        "UPDATE conversation SET fast=? WHERE id=?",
        params![choices.to_string(), chat.s("id")],
    )?;
    Ok(())
}

pub fn view(db: &Db, cid: &str, agents: &Value) -> Result<Value> {
    let turn = current(db, cid)?;
    let choices = turn.decode("fast")?;
    let baseline = turn.decode("baseline")?;
    let mut result = json!({});
    for agent in AGENTS {
        let supported = agents
            .list()
            .iter()
            .find(|a| a["agent"] == agent)
            .map(models)
            .unwrap_or_default();
        let active = turn["agent"] == agent;
        if supported.is_empty()
            && choices.get(agent).is_none()
            && !(active && turn["fastRequested"].is_number())
        {
            continue;
        }
        let enabled = choices.flag(agent);
        let applied = if active && !turn.s("provider").is_empty() {
            turn["fastApplied"].as_i64().map(|value| value == 1)
        } else {
            None
        };
        let cooldown = agent == "Claude"
            && applied == Some(false)
            && turn["status"] == "running"
            && turn.i("fastCooldown") == 1;
        let requested = if active && turn["fastRequested"].is_number() {
            turn.i("fastRequested") == 1
        } else {
            baseline.flag(agent)
        };
        result[agent] = json!({
            "models":supported, "enabled":enabled, "applied":applied, "cooldown":cooldown,
            "pending":!cooldown && !turn.s("run").is_empty() && enabled != applied.unwrap_or(requested),
            "model":if active { turn.s("model") } else { "" }, "session":target(&turn, agent)
        });
    }
    Ok(result)
}
