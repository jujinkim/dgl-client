//! Silence is an observation, never a verdict: a long build and long reasoning are
//! as quiet as a hung CLI. Nothing here stops a task. The user decides.
use super::*;

/// Running tasks without output for this long are pointed out.
pub(crate) const QUIET: f64 = 600.;
/// The CLI is asked for its limits every two minutes, also while a tool runs.
/// Missing more than two replies in a row means that the process does not answer.
const REPLY: f64 = 300.;

/// How long a running task has produced nothing. None while no turn is open, for
/// tasks of an older runner, and while the user has yet to answer the agent.
pub(crate) fn observe(db: &Db, cid: &str, task: &Value) -> Result<Option<Value>> {
    let heard = task.f("heard");
    if task["status"] != "running"
        || heard <= 0.
        || db.exists(
            "SELECT 1 FROM approval WHERE task=? AND answer IS NULL",
            [task.s("id")],
        )?
    {
        return Ok(None);
    }
    let tool = task.i("crew") > 0
        || db.exists(
            "SELECT 1 FROM event WHERE conversation=? AND task=? AND kind='tool' AND state='running'",
            [cid, task.s("id")],
        )?;
    let alive = task["replied"].as_f64().map(|at| now() - at < REPLY);
    Ok(Some(json!({"since":heard,"tool":tool,"alive":alive})))
}
