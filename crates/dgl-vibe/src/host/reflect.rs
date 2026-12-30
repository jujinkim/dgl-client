//! The changes of a copy may reach their folder without DGL: an editor, another tool
//! or a commit of the user. Then there is nothing left to review.
//!
//! Git runs on a thread that owns no database and writes to no folder. A connected
//! runner looks after its replies, a manager only for the runs that it drives. Every
//! answer counts by itself: neither a slow repository nor a lost connection takes back
//! what was found before.
use super::*;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};

const INTERVAL: Duration = Duration::from_secs(5);
/// A look at large repositories takes a while. It is followed by a longer pause.
const PAUSE: Duration = Duration::from_secs(60);
/// Files that did not move give the same answer, except for rare changes of Git's
/// own settings. A copy that cannot be verified is not tried more often either.
const RECHECK: Duration = Duration::from_secs(10 * 60);
// Settling a review can wait for the next tick. It never holds up a client.
const PATIENCE: Duration = Duration::from_millis(250);

/// The last answer for a copy that is still to be reviewed.
struct Seen {
    work: Value,
    /// What it was based on. None if the copy or the folder could not be verified.
    evidence: Option<git::Evidence>,
    until: Instant,
    pause: Duration,
}
impl Seen {
    fn holds(&self, work: &Value) -> bool {
        self.work == *work
            && Instant::now() < self.until
            && self
                .evidence
                .as_ref()
                .is_none_or(|evidence| evidence.holds(work))
    }
}

type Found = (Value, git::Evidence);
#[derive(Default)]
struct Look {
    seen: BTreeMap<String, Seen>,
    took: Duration,
}
impl Look {
    fn run(mut self, rows: Vec<Value>, found: &mpsc::Sender<Found>, stop: &AtomicBool) -> Self {
        let start = Instant::now();
        let mut previous = std::mem::take(&mut self.seen);
        for (i, work) in rows.into_iter().enumerate() {
            // The first check was scheduled before the connection could close.
            // A short connection can end before this thread gets CPU time.
            if i != 0 && stop.load(Ordering::Relaxed) {
                break;
            }
            let id = work.s("id").to_owned();
            let last = match previous.remove(&id) {
                Some(seen) if seen.holds(&work) => {
                    self.seen.insert(id, seen);
                    continue;
                }
                last => last,
            };
            let (evidence, pause) = match git::reflected(&work) {
                Ok((true, evidence)) => {
                    let _ = found.send((work, evidence));
                    continue;
                }
                Ok((false, evidence)) => (Some(evidence), RECHECK),
                Err(_) => (
                    None,
                    last.filter(|seen| seen.evidence.is_none())
                        .map_or(INTERVAL, |seen| (seen.pause * 2).min(RECHECK)),
                ),
            };
            let until = Instant::now() + pause;
            self.seen.insert(
                id,
                Seen {
                    work,
                    evidence,
                    until,
                    pause,
                },
            );
        }
        self.took = start.elapsed();
        self
    }
}

/// Copies whose review nobody is working on. An automatic apply that is still alive
/// settles its own, and a writer may be halfway through the same files.
fn waiting(db: &Db, project: Option<&str>) -> Result<Vec<Value>> {
    let mut rows = db.many(
        "SELECT w.* FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
         JOIN conversation c ON c.id=r.conversation
         WHERE w.status='review' AND NOT(coalesce(w.pending,0)>=?1 AND r.status='running')
         AND (?2 IS NULL OR (c.project=?2 AND r.status IN ('running','waiting'))) ORDER BY w.rowid DESC",
        params![now() - store::INTEGRATION, project],
    )?;
    // Take one snapshot for the whole batch. resolve checks current writers under lock.
    if !rows.is_empty() {
        let writers = store::writers(db)?;
        rows.retain(|work| {
            ["source", "path"]
                .iter()
                .all(|field| !store::overlaps(&writers, Path::new(work.s(field))))
        });
    }
    Ok(rows)
}

#[derive(Default)]
pub(super) struct Watch {
    looked: Option<Instant>,
    last: Look,
    found: Vec<Found>,
    running: Option<(JoinHandle<Look>, mpsc::Receiver<Found>)>,
    stop: Arc<AtomicBool>,
}
impl Watch {
    /// Never waits for Git. Without a project it looks at every copy of the account.
    pub fn tick(&mut self, db: &Db, project: Option<&str>) {
        if let Some((_, found)) = &self.running {
            self.found.extend(found.try_iter());
        }
        if self.running.as_ref().is_some_and(|(t, _)| t.is_finished()) {
            self.join();
        }
        let pause = (self.last.took * 4).clamp(INTERVAL, PAUSE);
        let due = self.running.is_none() && self.looked.is_none_or(|at| at.elapsed() >= pause);
        if !due && self.found.is_empty() {
            return;
        }
        if db.busy_timeout(PATIENCE).is_ok() {
            self.settle(db);
            if due {
                let _ = self.look(db, project);
            }
        }
        let _ = db.busy_timeout(store::PATIENCE);
    }
    /// Wait for the thread, and keep what it found up to its end.
    fn join(&mut self) {
        if let Some((thread, found)) = self.running.take() {
            // After a panic, start again without what was known before.
            self.last = thread.join().unwrap_or_default();
            self.found.extend(found.try_iter());
            self.looked = Some(Instant::now());
        }
    }
    /// The connection is over. Finish the current copy and settle what was found, or a
    /// client that only connects for a moment would never get rid of a review.
    pub fn close(&mut self, db: &Db) {
        self.stop.store(true, Ordering::Relaxed);
        self.join();
        self.settle(db);
    }
    fn settle(&mut self, db: &Db) {
        // What moved in the meantime is looked at again. Only a busy store keeps the
        // answers, which are compared with the files once more under the lock. It is
        // awaited once, not for each of them.
        let mut busy = false;
        self.found.retain(|(work, evidence)| {
            busy = busy || write(db, || git::resolve(db, work, evidence)) == Err(Problem("busy"));
            busy
        });
    }
    fn look(&mut self, db: &Db, project: Option<&str>) -> Result<()> {
        self.looked = Some(Instant::now());
        let mut rows = waiting(db, project)?;
        rows.retain(|work| !self.found.iter().any(|(w, _)| w["id"] == work["id"]));
        if rows.is_empty() {
            self.last = Look::default();
            return Ok(());
        }
        let last = std::mem::take(&mut self.last);
        let stop = self.stop.clone();
        let (sender, found) = mpsc::channel();
        let thread = thread::Builder::new().spawn(move || last.run(rows, &sender, &stop))?;
        self.running = Some((thread, found));
        Ok(())
    }
}
impl Drop for Watch {
    /// Let the current copy finish, so that its temporary index is removed.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.join();
    }
}

#[cfg(test)]
mod tests;
