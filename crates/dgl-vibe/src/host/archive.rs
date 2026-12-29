//! Projects can archive answered chats after some quiet days. Only a connected
//! runner looks for them, apart from the requests and at most once per interval.
use super::*;

const INTERVAL: Duration = Duration::from_secs(60);
// A look that finds the store busy is repeated later. It never holds up a client.
const PATIENCE: Duration = Duration::from_millis(250);

// The newest request has to be answered, at a known time, with nothing left to decide.
// Without an activation time the maximum is null, and the chat is never due.
const DUE: &str = "SELECT c.id FROM conversation c JOIN project p ON p.id=c.project
    JOIN run r ON r.rowid=(SELECT rowid FROM run WHERE conversation=c.id ORDER BY rowid DESC LIMIT 1)
    JOIN run_timing m ON m.run=r.id
    WHERE c.archived=0 AND p.archiveDays>0
    AND r.status='done' AND typeof(m.ended)='real' AND m.ended>0
    AND max(m.ended,p.archiveSince,coalesce(c.restored,0))+p.archiveDays*86400.0<=?1
    AND NOT EXISTS(SELECT 1 FROM run WHERE conversation=c.id AND status IN ('running','waiting','stopping'))
    AND NOT EXISTS(SELECT 1 FROM approval a JOIN run u ON u.id=a.run
        WHERE u.conversation=c.id AND a.answer IS NULL)
    AND NOT EXISTS(SELECT 1 FROM workspace w JOIN task t ON t.id=w.task JOIN run u ON u.id=t.run
        WHERE u.conversation=c.id AND coalesce(w.status,'') NOT IN ('clean','applied'))
    AND NOT EXISTS(SELECT 1 FROM aside WHERE conversation=c.id AND status IN ('queued','running'))";

fn sweep(db: &Db, now: f64) -> Result<usize> {
    // Most looks find nothing and need no writer lock.
    if !db.exists(DUE, [now])? {
        return Ok(0);
    }
    // Every condition is checked again under the lock. The new revision makes a
    // request from a device that still shows the chat as open outdated.
    write(db, || {
        Ok(db.execute(
            &format!("UPDATE conversation SET archived=1,revision=revision+1 WHERE id IN ({DUE})"),
            [now],
        )?)
    })
}

#[derive(Default)]
pub(super) struct Keeper {
    looked: Option<Instant>,
}
impl Keeper {
    pub fn tick(&mut self, db: &Db) {
        if self.looked.is_some_and(|at| at.elapsed() < INTERVAL) {
            return;
        }
        self.looked = Some(Instant::now());
        if db.busy_timeout(PATIENCE).is_ok() {
            let _ = sweep(db, now());
        }
        let _ = db.busy_timeout(store::PATIENCE);
    }
}

#[cfg(test)]
mod tests;
