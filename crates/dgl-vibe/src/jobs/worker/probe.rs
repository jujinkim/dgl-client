//! Checks of the other roles' CLIs, beside the start of the main one. No thread here
//! owns the database or its task: the worker applies the results, and only while it
//! still holds its claim.
use super::*;
use crate::providers::check::{self, Evidence, Source};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

struct Stop(Arc<AtomicBool>);
impl Sink for Stop {
    fn tick(&mut self, _force: bool) -> Result<()> {
        require(!self.0.load(Ordering::Relaxed), "stale")
    }
}

type Check = Result<(Value, Source)>;
enum Step {
    /// The saved evidence does not answer the question. A CLI is starting.
    Cold,
    Done(Check, f64),
}
struct Job {
    agent: String,
    steps: mpsc::Receiver<Step>,
    thread: thread::JoinHandle<()>,
    cold: bool,
    done: Option<(Check, f64)>,
}
impl Job {
    fn wait(
        &mut self,
        until: impl Fn(&Self) -> bool,
        tick: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        while !until(self) {
            tick()?;
            match self.steps.recv_timeout(Duration::from_millis(100)) {
                Ok(Step::Cold) => self.cold = true,
                Ok(Step::Done(check, ms)) => self.done = Some((check, ms)),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(_) => self.done = Some((Err(Problem("interrupted")), 0.)),
            }
        }
        Ok(())
    }
}

/// At most one check per provider, so never more than three at once.
#[derive(Default)]
pub(super) struct Probes {
    stop: Arc<AtomicBool>,
    jobs: Vec<Job>,
}
impl Drop for Probes {
    // A worker leaves no CLI behind, also when the user stops it.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for job in self.jobs.drain(..) {
            let _ = job.thread.join();
        }
    }
}
impl Probes {
    pub fn has(&self, agent: &str) -> bool {
        self.jobs.iter().any(|j| j.agent == agent)
    }
    fn add(
        &mut self,
        agent: String,
        check: impl FnOnce(&str, &mut dyn Sink, &mut dyn FnMut()) -> Check + Send + 'static,
    ) -> Result<()> {
        let (tx, steps) = mpsc::channel();
        let (name, mut sink) = (agent.clone(), Stop(self.stop.clone()));
        let thread = thread::Builder::new().spawn(move || {
            let start = Instant::now();
            let result = check(&name, &mut sink, &mut || {
                let _ = tx.send(Step::Cold);
            });
            let _ = tx.send(Step::Done(result, start.elapsed().as_secs_f64() * 1000.));
        })?;
        self.jobs.push(Job {
            agent,
            steps,
            thread,
            cold: false,
            done: None,
        });
        Ok(())
    }
}

fn session(agent: &str, path: &Path, mux: &str, sink: &mut dyn Sink) -> Result<(Value, String)> {
    let routes = observer::routes(agent, mux)?;
    let mut client = Session::new(agent, path, Options::default())?;
    let models = client.start(&routes, sink)?;
    // Codex uses its login file on both sides of the cache lookup. The
    // app-server account is still required and verified for a real session.
    let login = if agent == "Codex" {
        String::new()
    } else {
        client.account().to_owned()
    };
    Ok((models, login))
}

impl Worker<'_> {
    pub(super) fn start_probes(&self, settings: &Value) -> Result<Probes> {
        let agents: BTreeSet<_> = settings["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, p)| p.s("agent"))
            .filter(|agent| *agent != self.agent())
            .collect();
        let known = checks(self.db, self.job.s("project"))?;
        let mux = self.job.decode("mux")?;
        let mut probes = Probes::default();
        for agent in agents {
            let path = PathBuf::from(self.job.s("path"));
            // Maintenance, a changed setup or a failed job removes or changes this row.
            let known = known[agent]
                .flag("active")
                .then(|| known[agent].to_string());
            let mux = mux[0].as_str().ok_or(Problem("mux"))?.to_owned();
            probes.add(agent.to_owned(), move |agent, sink, cold| {
                let mut start = |sink: &mut dyn Sink| session(agent, &path, &mux, sink);
                let Some(known) = known else {
                    cold();
                    return Ok((start(sink)?.0, Source::New));
                };
                Evidence::new(agent, &path, &format!("{mux}\n{known}")).obtain(
                    sink,
                    &|| check::account(agent, &path),
                    cold,
                    &mut start,
                )
            })?;
        }
        Ok(probes)
    }

    /// Wait for what is still missing and leave out the roles whose CLI is not usable.
    pub(super) fn collect_probes(&mut self, settings: &mut Value, trace: &mut Trace) -> Result<()> {
        let mut probes = std::mem::take(&mut self.probes);
        if probes.jobs.is_empty() {
            return Ok(());
        }
        trace.measure("check", json!({"agents":probes.jobs.len()}), || {
            probes
                .jobs
                .iter_mut()
                .try_for_each(|j| j.wait(|j| j.cold || j.done.is_some(), &mut || self.tick(false)))
        })?;
        // An error below drops `probes`, which stops and reaps the remaining checks.
        while let Some(job) = probes.jobs.first_mut() {
            let agent = job.agent.clone();
            if job.cold {
                // One span for every CLI that was started. It holds what the worker still
                // had to wait, `checked` how long the check itself took beside it.
                let mut owned = Ok(());
                let _ = trace.measure("probe", json!({"agent":agent}), || {
                    owned = job
                        .wait(|j| j.done.is_some(), &mut || self.tick(false))
                        .and_then(|_| self.tick(true));
                    owned?;
                    match &job.done {
                        Some((Err(e), _)) => Err(*e),
                        _ => Ok(()),
                    }
                });
                owned?;
            }
            let (check, ms) = job.done.take().ok_or(Problem("stale"))?;
            let source = match &check {
                Err(_) => "failed",
                Ok((_, Source::New)) => "new",
                Ok((_, Source::Cached)) => "cached",
                Ok((_, Source::Shared)) => "shared",
            };
            let fields = json!({"agent":agent,"source":source,"workMs":ms});
            trace.measure("checked", fields, || Ok(()))?;
            let broken = match check {
                Ok((models, _)) => self.outdated(settings, &agent, &models),
                Err(e) => self.broken(settings, &agent, e)?,
            };
            self.remove_roles(settings, broken)?;
            let _ = probes.jobs.remove(0).thread.join();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metrics, test_support::*};

    fn planner(f: &Fixture) -> Result<(Worker<'_>, Value)> {
        let mut settings = settings();
        settings["roles"]["other"] = profile("Grok");
        f.db.execute("UPDATE project SET settings=?", [settings.to_string()])?;
        submit(
            &f.db,
            &f.project()?,
            &f.chat("c", 2)?,
            &json!("goal"),
            Submission::default(),
        )?;
        let ticket = schedule(&f.db, "p", "manager")?.1.unwrap();
        let job = claim(&f.db, &ticket.task, &ticket.token)?.unwrap();
        let settings = job.decode("settings")?;
        Ok((Worker::new(&f.db, job)?, settings))
    }
    fn found(cold: &mut dyn FnMut(), ms: u64, result: Result<Value>) -> Check {
        cold();
        thread::sleep(Duration::from_millis(ms));
        Ok((result?, Source::New))
    }

    #[test]
    fn checks_overlap_and_only_the_owner_removes_broken_roles() -> Result<()> {
        let f = Fixture::new()?;
        let (mut w, mut settings) = planner(&f)?;
        let barrier = Arc::new(std::sync::Barrier::new(2));
        for (agent, result) in [
            ("Claude", Ok(json!({"fixture":["high"]}))),
            ("Grok", Err(Problem("login"))),
        ] {
            let barrier = barrier.clone();
            w.probes.add(agent.into(), move |_, _, cold| {
                // Only reached by both when they run at the same time.
                barrier.wait();
                found(cold, 20, result)
            })?;
        }
        assert!(w.probes.has("Grok") && !w.probes.has("Codex"));
        let mut trace = Trace::default();
        w.collect_probes(&mut settings, &mut trace)?;
        assert!(settings["roles"].get("other").is_none());
        assert!(settings["roles"].get("builder").is_some());
        write(&f.db, || trace.save(&f.db, w.id()))?;
        let task = json!({"id":w.id(),"status":"running","kind":"plan"});
        let result = metrics::snapshot(&f.db, &f.run()?, &[task])?;
        assert_eq!(result["phases"]["probe"]["peak"], 1);
        let spans = result["tasks"][w.id()]["spans"].clone();
        let of = |kind: &str| spans.list().iter().filter(|s| s["kind"] == kind).count();
        assert_eq!((of("check"), of("probe"), of("checked")), (1, 2, 2));
        // Nothing is left to wait for.
        w.collect_probes(&mut settings, &mut trace)
    }

    #[test]
    fn a_stopped_plan_stops_and_reaps_every_check() -> Result<()> {
        let f = Fixture::new()?;
        let (mut w, mut settings) = planner(&f)?;
        let live = Arc::new(std::sync::atomic::AtomicUsize::new(2));
        for agent in ["Claude", "Grok"] {
            let live = live.clone();
            w.probes.add(agent.into(), move |_, sink, cold| {
                cold();
                let result = loop {
                    if let Err(e) = sink.tick(false) {
                        break Err(e);
                    }
                    thread::sleep(Duration::from_millis(5));
                };
                live.fetch_sub(1, Ordering::SeqCst);
                result
            })?;
        }
        f.db.execute("UPDATE run SET status='stopping'", [])?;
        let result = w.collect_probes(&mut settings, &mut Trace::default());
        assert_eq!(result, Err(Problem("stale")));
        assert_eq!(live.load(Ordering::SeqCst), 0);
        assert_eq!(settings["roles"].as_object().unwrap().len(), 3);
        assert_eq!(
            f.count("SELECT count(*) FROM event WHERE kind='fallback'")?,
            0
        );
        Ok(())
    }
}
