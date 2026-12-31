//! Human decisions belong to the request that asked for them. The manager
//! resolves timeouts under the same writer lock as a reply from a client.
use super::*;

/// Only copies needed by queued work in this round. A terminal task can leave
/// a copy for later inspection without ever blocking another task.
pub fn reviews(db: &Db, run: &str) -> Result<Vec<Value>> {
    db.many(
        "SELECT w.id,w.task,coalesce(nullif(w.reviewReason,''),'unverified') reason,
            json_extract(t.spec,'$.id') name,json_extract(t.profile,'$.agent') agent
         FROM task t JOIN workspace w ON w.task=t.id JOIN run r ON r.id=t.run
         WHERE t.run=? AND t.round=r.round AND t.kind='work' AND t.status='done'
         AND r.status IN ('running','waiting') AND w.status='review' AND coalesce(w.pending,0)=0
         AND EXISTS(SELECT 1 FROM task q, json_each(q.spec,'$.depends') d
            WHERE q.run=t.run AND q.round=t.round AND q.status='queued'
            AND d.value=json_extract(t.spec,'$.id'))
         ORDER BY t.rowid",
        [run],
    )
}

/// The next time limit uses the request's own permission choice. Both the
/// progress strip and side questions must agree with the manager.
pub fn decision(db: &Db, run: &Value) -> Result<Value> {
    let yolo = run.decode("settings")?.flag("yolo");
    if run.f("reviewDeadline") > 0. && run["status"] == "waiting" {
        return Ok(json!({"deadline":run["reviewDeadline"],
            "action":if yolo {"apply"} else {"stop"}}));
    }
    let Some(a) = db.opt(
        "SELECT a.kind,a.body,a.deadline,t.kind AS step,t.spec FROM approval a JOIN task t ON a.task=t.id
         WHERE a.run=? AND a.answer IS NULL AND a.deadline IS NOT NULL ORDER BY a.deadline,a.rowid LIMIT 1",
        [run.s("id")],
    )? else { return Ok(Value::Null); };
    Ok(json!({"deadline":a["deadline"],
        "action":if allow(&a, yolo)? {"approve"} else {"decline"}}))
}

fn allow(a: &Value, yolo: bool) -> Result<bool> {
    Ok(yolo
        && match a.s("kind") {
            "question" => false,
            "permission" => !requests_read(a.s("step"), &a.decode("spec")?),
            "plan" | "proposal" => true,
            // Over a blocking cap only the user can let the request go on.
            "limit" => a.decode("body")?["cap"]["mode"] != "block",
            _ => false,
        })
}

pub(super) fn expire(db: &Db, project: &str) -> Result<()> {
    let at = now();
    // A ticket from an older runner gets a full interval on first observation.
    db.execute(
        "UPDATE approval SET deadline=? WHERE answer IS NULL AND deadline IS NULL AND run IN
         (SELECT r.id FROM run r JOIN conversation c ON c.id=r.conversation
          WHERE c.project=? AND r.status IN ('running','waiting'))",
        params![at + store::DECISION_SECONDS, project],
    )?;
    for a in db.many(
        "SELECT a.id,a.run,a.task,a.kind,a.body,a.revision,r.settings,t.kind AS step,t.spec
         FROM approval a JOIN run r ON r.id=a.run JOIN conversation c ON c.id=r.conversation
         JOIN task t ON t.id=a.task AND t.run=r.id
         WHERE c.project=? AND a.answer IS NULL AND a.deadline<=?
         AND ((r.status='waiting' AND a.kind IN ('plan','proposal','limit'))
            OR (r.status='running' AND t.status='running' AND a.kind IN ('question','permission')))",
        params![project, at],
    )? {
        // Never invent an answer to an agent's question or grant a read-only
        // step a tool permission. A normal denial is delivered to the CLI.
        let allow = allow(&a, a.decode("settings")?.flag("yolo"))?;
        let q = json!({"approval":a["id"],"revision":a["revision"],"answer":allow});
        match plan::answer_ticket(db, &q, true) {
            Ok(()) | Err(Problem("stale")) => (),
            Err(e) => return Err(e),
        }
    }
    for run in db.many(
        "SELECT r.id,r.settings,r.conversation FROM run r JOIN conversation c ON c.id=r.conversation
         WHERE c.project=? AND r.status='waiting' AND r.reviewDeadline<=?",
        params![project, at],
    )? {
        let id = run.s("id");
        let copies = reviews(db, id)?;
        if copies.is_empty() || !run.decode("settings")?.flag("yolo") {
            event(db, run.s("conversation"), "", "failed", "review_timeout")?;
            stop(db, id, false)?;
            continue;
        }
        // Hand the exact sealed copies to the normal recovery path. It checks
        // generation, ownership, digest, HEAD and every destination again,
        // outside this transaction. A crash here cannot lose the decision.
        db.execute("UPDATE run SET status='running',reviewDeadline=NULL WHERE id=?", [id])?;
        for copy in copies {
            db.execute(
                "UPDATE workspace SET pending=1,reviewReason='timeout' WHERE id=?",
                [copy.s("id")],
            )?;
            Event { state: Some("timeout"), ..Default::default() }
                .emit(db, run.s("conversation"), copy.s("task"), "approved", "")?;
        }
    }
    Ok(())
}
