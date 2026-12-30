//! Only an explicit project visit can start discovery. Regular polls collect
//! completed probes and read account quotas. Background threads never own a DB.
use super::*;
use crate::{observer, process, providers::AGENTS};
use std::collections::{BTreeMap, BTreeSet};
use std::thread::{self, JoinHandle};

fn reserve(db: &Db, q: &Value, agent: &str) -> Result<()> {
    require(q.flag("confirmed"), "approval")?;
    write(db, || {
        for row in db.many(
            "SELECT DISTINCT settings FROM run WHERE status IN ('running','waiting','stopping')",
            [],
        )? {
            let settings = row.decode("settings")?;
            let roles = settings["roles"].as_object().ok_or(Problem("storage"))?;
            require(
                std::iter::once(&settings["main"])
                    .chain(roles.values())
                    .chain(settings["fallback"].list())
                    .all(|p| p["agent"] != agent),
                "busy",
            )?;
        }
        for row in db.many(
            "SELECT profile FROM aside WHERE status IN ('queued','running')",
            [],
        )? {
            require(row.decode("profile")?["agent"] != agent, "busy")?;
        }
        db.execute("DELETE FROM maintenance WHERE started<?", [now() - 300.])?;
        db.execute(
            "INSERT INTO maintenance VALUES(?,?,?)",
            params![agent, q.s("id"), now()],
        )?;
        db.execute("DELETE FROM agent_profile WHERE agent=?", [agent])?;
        Ok(())
    })
}
pub(super) fn maintain(db: &Db, q: &Value, mux: &str) -> Result<()> {
    let key = q.required("project")?;
    let agent = q.required("agent")?;
    require(AGENTS.contains(&agent), "invalid")?;
    let path: String = db.scalar("SELECT path FROM project WHERE id=?", [key])?;
    let op = q.s("op");
    let install = q.flag("install");
    if op == "hook" {
        require(
            q["install"].is_boolean()
                && q.get("detailed").is_none_or(|v| install && v.is_boolean()),
            "invalid",
        )?;
    }
    if op != "probe" {
        reserve(db, q, agent)?;
    }
    let outcome = (|| {
        let inspection = match op {
            "hook" => Some(observer::hook(q, mux)?),
            "update" => {
                observer::update(agent)?;
                None
            }
            _ => None,
        };
        let mut details = observer::discover(agent, Path::new(&path), mux, false, inspection);
        if op == "hook" && !install && !details.flag("installed") && details["error"] == "hook" {
            details["error"] = json!("");
        }
        write(db, || {
            if op == "probe" {
                require(
                    !db.exists("SELECT 1 FROM maintenance WHERE agent=?", [agent])?,
                    "busy",
                )?;
            }
            db.execute(
                "INSERT OR REPLACE INTO agent_profile VALUES(?,?,?)",
                params![key, agent, details.to_string()],
            )?;
            if op == "hook" && install && details["error"] != "helper" {
                // A shared helper was just installed. No other CLI has been verified yet.
                db.execute("DELETE FROM agent_profile WHERE agent<>? AND json_extract(details,'$.error')='helper'",[agent])?;
            }
            Ok(())
        })
    })();
    if op != "probe" {
        db.execute("DELETE FROM maintenance WHERE token=?", [q.s("id")])?;
    }
    outcome
}

struct Check {
    key: String,
    agent: &'static str,
    cwd: PathBuf,
    mux: String,
    before: Option<String>,
    refreshing: bool,
    pending: Option<JoinHandle<Value>>,
    canceled: bool,
}

fn needs_check(profile: &Value, first: bool, after_install: bool) -> bool {
    if profile.flag("active") {
        // Refresh a pre-Fast profile once on foreground entry, never on a poll.
        return first && !after_install && !profile["fastModels"].is_array();
    }
    if after_install {
        matches!(
            profile.s("error"),
            "hook" | "helper" | "repair" | "unchecked"
        )
    } else {
        first
    }
}

#[derive(Default)]
pub(super) struct Monitor {
    visited: BTreeSet<String>,
    checks: Vec<Check>,
    quotas: BTreeMap<&'static str, JoinHandle<Result<Value>>>,
    sampled: Option<Instant>,
}
impl Monitor {
    fn dispatch(&mut self) -> Result<()> {
        let count = self.checks.iter().filter(|c| c.pending.is_some()).count();
        for item in self
            .checks
            .iter_mut()
            .filter(|c| c.pending.is_none() && !c.canceled)
            .take(AGENTS.len().saturating_sub(count))
        {
            let (agent, cwd, mux) = (item.agent, item.cwd.clone(), item.mux.clone());
            item.pending = Some(
                thread::Builder::new()
                    .spawn(move || observer::discover(agent, &cwd, &mux, true, None))?,
            );
        }
        Ok(())
    }

    pub fn collect(&mut self, db: &Db, q: &Value) -> Result<()> {
        // A separate archive read must not wait for a writer to save probe results.
        if q["op"] == "archivedChats" {
            return Ok(());
        }
        let wait = if q["op"] == "update" {
            q.s("agent")
        } else {
            ""
        };
        for i in (0..self.checks.len()).rev() {
            let item = &mut self.checks[i];
            if item.agent == q.s("agent")
                && (matches!(q.s("op"), "hook" | "update")
                    || (q["op"] == "probe" && q["project"] == item.key))
            {
                item.canceled = true;
            }
            if let Some(thread) = &item.pending {
                if !thread.is_finished() && item.agent != wait {
                    continue;
                }
            } else if !item.canceled {
                continue;
            }
            let item = self.checks.remove(i);
            let Some(details) = item
                .pending
                .and_then(|t| t.join().ok())
                // A failed background upgrade cannot disable an existing connection.
                .filter(|details| !item.canceled && (!item.refreshing || details.flag("active")))
            else {
                continue;
            };
            write(db, || {
                let scope = [item.key.as_str(), item.agent];
                let prior = db.opt(
                    "SELECT details FROM agent_profile WHERE project=? AND agent=?",
                    scope,
                )?;
                if prior.as_ref().map(|r| r.s("details")) != item.before.as_deref()
                    || db.exists("SELECT 1 FROM maintenance WHERE agent=?", [item.agent])?
                {
                    return Ok(());
                }
                let mut current = json!({(item.agent):details});
                observer::retain_current(&mut current);
                if current.get(item.agent).is_some() {
                    db.execute(
                        "INSERT OR REPLACE INTO agent_profile VALUES(?,?,?)",
                        params![item.key, item.agent, details.to_string()],
                    )?;
                }
                Ok(())
            })?;
        }
        self.dispatch()?;
        for agent in AGENTS {
            if self
                .quotas
                .get(agent)
                .is_some_and(|t| t.is_finished() || wait == agent)
                && let Some(thread) = self.quotas.remove(agent)
                && let Ok(Ok(limits)) = thread.join()
                && !limits.list().is_empty()
            {
                write(db, || store::save_limits(db, agent, &limits))?;
            }
        }
        Ok(())
    }

    fn discover(
        &mut self,
        db: &Db,
        state: &Value,
        mux: &str,
        installed: Option<&str>,
    ) -> Result<()> {
        let key = state.s("project");
        let first = self.visited.insert(key.to_owned());
        let path = selected(state).ok_or(Problem("stale"))?.s("path");
        for agent in AGENTS {
            let profile = state["agents"].list().iter().find(|p| p["agent"] == agent);
            if installed == Some(agent)
                || self
                    .checks
                    .iter()
                    .any(|c| !c.canceled && c.key == key && c.agent == agent)
            {
                continue;
            }
            if let Some(profile) = profile
                && !needs_check(profile, first, installed.is_some())
            {
                continue;
            }
            if process::executable(&agent.to_ascii_lowercase()).is_none() {
                continue;
            }
            let before = db
                .opt(
                    "SELECT details FROM agent_profile WHERE project=? AND agent=?",
                    [key, agent],
                )?
                .map(|row| row.s("details").to_owned());
            self.checks.push(Check {
                key: key.to_owned(),
                agent,
                cwd: path.into(),
                mux: mux.to_owned(),
                before,
                refreshing: profile.is_some_and(|p| p.flag("active")),
                pending: None,
                canceled: false,
            });
        }
        self.dispatch()
    }

    fn quotas(&mut self, db: &Db, force: bool) -> Result<()> {
        if !force
            && self
                .sampled
                .is_some_and(|when| when.elapsed() < Duration::from_secs(5))
        {
            return Ok(());
        }
        self.sampled = Some(Instant::now());
        for agent in snapshot::in_use(db)? {
            if self.quotas.contains_key(agent) {
                continue;
            }
            let claimed = write(db, || {
                if db.exists("SELECT 1 FROM maintenance WHERE agent=?", [agent])? {
                    return Ok(false);
                }
                db.execute("INSERT OR IGNORE INTO quota(agent) VALUES(?)", [agent])?;
                let last: f64 = db.scalar(
                    "SELECT coalesce(max(time),0) FROM spend WHERE agent=?",
                    [agent],
                )?;
                let now = now();
                let age = if force {
                    10.
                } else if now - last >= 5. {
                    60.
                } else {
                    300.
                };
                let retry = if force { 10. } else { 300. };
                let updated = db.execute(
                    "UPDATE quota SET tried=? WHERE agent=?
                     AND (tried < ? OR (tried < ? AND ? > sampled))",
                    params![now, agent, now - retry, now - age, last],
                )?;
                Ok(updated > 0)
            })?;
            if claimed {
                self.quotas.insert(
                    agent,
                    thread::Builder::new().spawn(move || observer::sample(agent))?,
                );
            }
        }
        Ok(())
    }

    pub fn start(
        &mut self,
        db: &Db,
        state: &mut Value,
        q: &Value,
        mux: &str,
        discover: bool,
    ) -> Result<()> {
        if !state.s("project").is_empty() && state.get("agents").is_some() && !q.flag("summary") {
            if discover && matches!(q.s("op"), "register" | "importSession" | "snapshot") {
                self.discover(db, state, mux, None)?;
            }
            if q["op"] == "hook" && q.flag("install") && self.visited.contains(state.s("project")) {
                self.discover(db, state, mux, Some(q.s("agent")))?;
            }
            state["checkingAgents"] = json!(
                self.checks
                    .iter()
                    .filter(|c| !c.canceled && c.key == state.s("project"))
                    .map(|c| c.agent)
                    .collect::<Vec<_>>()
            );
        }
        if state.get("usage").is_some() {
            self.quotas(db, q["op"] == "usage")?;
            state["checkingUsage"] = json!(self.quotas.keys().collect::<Vec<_>>());
        }
        Ok(())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // No new jobs after EOF. Let each running probe reap its CLI process.
        for item in &mut self.checks {
            if let Some(thread) = item.pending.take() {
                let _ = thread.join();
            }
        }
        for thread in std::mem::take(&mut self.quotas).into_values() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    fn fast_discovery_upgrades_legacy_profiles_without_repeating_empty_results() -> Result<()> {
        let f = Fixture::new()?;
        let old = jobs::checks(&f.db, "p")?["Codex"].clone();
        assert!(needs_check(&old, true, false));
        assert!(!needs_check(&old, false, false));
        assert!(!needs_check(&old, true, true));
        for result in [
            json!({"error":"timeout"}),
            json!({"active":true,"login":true,"models":{"fixture":[]},"fastModels":[]}),
        ] {
            let success = result.flag("active");
            let mut monitor = Monitor::default();
            let done = thread::spawn(move || result);
            while !done.is_finished() {
                thread::yield_now();
            }
            monitor.checks.push(Check {
                key: "p".into(),
                agent: "Codex",
                cwd: f.path.clone(),
                mux: "fixture".into(),
                before: Some(
                    f.db.scalar("SELECT details FROM agent_profile WHERE agent='Codex'", [])?,
                ),
                refreshing: true,
                pending: Some(done),
                canceled: false,
            });
            monitor.collect(&f.db, &json!({"op":"snapshot"}))?;
            let current = jobs::checks(&f.db, "p")?["Codex"].clone();
            assert!(current.flag("active"));
            assert_eq!(needs_check(&current, true, false), !success);
        }
        Ok(())
    }

    #[test]
    fn changing_an_installation_requires_consent_and_idle_profiles() -> Result<()> {
        let f = Fixture::new()?;
        let cmd = json!({"id":uid(),"op":"update","agent":"Claude","project":"p"});
        assert_eq!(reserve(&f.db, &cmd, "Claude"), Err(Problem("approval")));
        let approved = json!({"id":uid(),"confirmed":true});
        f.chat("chat", 0)?;
        f.db.execute(
            "INSERT INTO run(id,conversation,status,settings,goal) VALUES('r','chat','waiting',?,'test')",
            [settings().to_string()],
        )?;
        assert_eq!(reserve(&f.db, &approved, "Claude"), Err(Problem("busy")));
        assert_eq!(f.count("SELECT count(*) FROM maintenance")?, 0);
        assert_eq!(f.count("SELECT count(*) FROM agent_profile")?, 2);
        f.db.execute("UPDATE run SET status='done'", [])?;
        reserve(&f.db, &approved, "Claude")?;
        assert_eq!(
            f.count("SELECT count(*) FROM agent_profile WHERE agent='Claude'")?,
            0
        );
        assert_eq!(
            f.count("SELECT count(*) FROM agent_profile WHERE agent='Codex'")?,
            1
        );
        assert_eq!(f.count("SELECT count(*) FROM maintenance")?, 1);
        Ok(())
    }

    #[test]
    fn an_archive_read_leaves_completed_quota_checks_for_the_next_poll() -> Result<()> {
        let f = Fixture::new()?;
        let mut monitor = Monitor::default();
        let done = thread::spawn(|| Ok(json!([{"scope":"fixture","used":10.0}])));
        while !done.is_finished() {
            thread::yield_now();
        }
        monitor.quotas.insert("Codex", done);
        let before = f.db.total_changes();
        monitor.collect(&f.db, &json!({"op":"archivedChats","project":"p"}))?;
        assert_eq!(f.db.total_changes(), before);
        monitor.collect(&f.db, &json!({"op":"snapshot","project":"p"}))?;
        assert_eq!(
            f.count("SELECT count(*) FROM quota WHERE agent='Codex'")?,
            1
        );
        Ok(())
    }

    #[test]
    fn an_old_automatic_result_cannot_overwrite_explicit_checks_or_maintenance() -> Result<()> {
        let f = Fixture::new()?;
        for scenario in ["manual", "other_client", "maintenance"] {
            let previous: String =
                f.db.scalar("SELECT details FROM agent_profile WHERE agent='Codex'", [])?;
            let mut monitor = Monitor::default();
            let done = thread::spawn(|| json!({"error":"old"}));
            while !done.is_finished() {
                thread::yield_now();
            }
            monitor.checks.push(Check {
                key: "p".into(),
                agent: "Codex",
                cwd: f.path.clone(),
                mux: "fixture".into(),
                before: Some(previous),
                refreshing: false,
                pending: Some(done),
                canceled: false,
            });
            let mut cmd = json!({"op":"snapshot"});
            match scenario {
                "manual" => cmd = json!({"op":"probe","project":"p","agent":"Codex"}),
                "other_client" => {
                    f.db.execute(
                        "UPDATE agent_profile SET details='{}' WHERE agent='Codex'",
                        [],
                    )?;
                }
                _ => {
                    f.db.execute(
                        "INSERT INTO maintenance VALUES('Codex','update',?)",
                        [now()],
                    )?;
                }
            }
            monitor.collect(&f.db, &cmd)?;
            assert!(monitor.checks.is_empty());
            let after =
                f.db.one("SELECT details FROM agent_profile WHERE agent='Codex'", [])?;
            assert_ne!(after.decode("details")?["error"], "old");
        }
        Ok(())
    }
}
