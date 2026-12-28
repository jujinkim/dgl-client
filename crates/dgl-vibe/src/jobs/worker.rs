use super::*;
use crate::providers::{
    Effect, Mode, Options, Session, Sink,
    quota::{self, Tokens},
};
use std::thread;

const BROKEN: &[&str] = &[
    "login",
    "inactive",
    "hook",
    "repair",
    "helper",
    "hooks_disabled",
    "startup_hook",
    "permission_mode",
    "codex_hooks",
    "codex_session",
    "agy_session",
    "missing",
    "old",
    "model",
    "no_models",
    "config",
    "json",
    "symlink",
    "version_failed",
    "version_timeout",
    "version_timeout_macos",
];

#[derive(Default)]
pub(super) struct Meter {
    pending: Option<Tokens>,
    at: f64,
}
impl Meter {
    pub fn record(&mut self, db: &Db, job: &Value, p: &Value, spent: Tokens) -> Result<()> {
        self.pending = Some(spent);
        if now() - self.at >= 2. {
            self.save(db, job, p)?;
        }
        Ok(())
    }
    pub fn save(&mut self, db: &Db, job: &Value, p: &Value) -> Result<()> {
        if let Some(n) = self.pending.take() {
            self.at = now();
            db.execute(
                "INSERT OR REPLACE INTO spend VALUES(?,?,?,?,?,?,?,?)",
                params![
                    job.s("id"),
                    p.s("agent"),
                    p.s("model"),
                    job.s("conversation"),
                    self.at,
                    n.input,
                    n.cached,
                    n.output
                ],
            )?;
        }
        Ok(())
    }
}
pub(super) fn refused(db: &Db, profile: &Value, resets: f64) -> Result<()> {
    let (agent, model) = (profile.s("agent"), profile.s("model"));
    db.execute("INSERT OR IGNORE INTO quota(agent) VALUES(?)", [agent])?;
    let limits = db
        .one("SELECT limits FROM quota WHERE agent=?", [agent])?
        .decode("limits")?;
    let scope = if providers::capabilities(agent).per_model {
        model
    } else {
        ""
    };
    let until = if resets > 0. {
        resets
    } else {
        quota::exhausted(&limits, model).unwrap_or_default()
    };
    store::block(db, agent, scope, until)
}

struct Worker<'a> {
    db: &'a Db,
    job: Value,
    chosen: Value,
    profile: Value,
    sessions: Value,
    meter: Meter,
    buffer: String,
    tools: BTreeMap<String, i64>,
    last: f64,
    asked: f64,
    tried: Vec<Value>,
    reason: Option<Problem>,
    connecting: bool,
    sent: bool,
    unfinished: Option<String>,
    before: Option<git::Files>,
    base: String,
}

impl<'a> Worker<'a> {
    fn new(db: &'a Db, job: Value) -> Result<Self> {
        let chosen = job.decode("profile")?;
        Ok(Self {
            db,
            sessions: job.decode("sessions")?,
            job,
            profile: chosen.clone(),
            chosen,
            meter: Meter::default(),
            buffer: String::new(),
            tools: BTreeMap::new(),
            last: 0.,
            asked: 0.,
            tried: Vec::new(),
            reason: None,
            connecting: false,
            sent: false,
            unfinished: None,
            before: None,
            base: String::new(),
        })
    }
    fn id(&self) -> &str {
        self.job.s("id")
    }
    fn cid(&self) -> &str {
        self.job.s("conversation")
    }
    fn agent(&self) -> &str {
        self.profile.s("agent")
    }
    fn session_key(&self) -> String {
        json!([self.agent(), self.job["path"]]).to_string()
    }
    fn main(&self) -> bool {
        self.job["kind"] != "work"
    }

    // Every visible effect rechecks ownership inside the same writer lock.
    fn checkpoint(&mut self) -> Result<()> {
        self.last = now();
        let changed = self.db.execute(
            "UPDATE task SET heartbeat=? WHERE id=? AND token=? AND status='running'
            AND run IN (SELECT id FROM run WHERE status='running')",
            params![self.last, self.id(), self.job.s("token")],
        )?;
        require(changed == 1, "stale")?;
        if !self.buffer.is_empty() {
            self.db.execute(
                "UPDATE task SET result=substr(result || ?,1,131072) WHERE id=?",
                params![self.buffer, self.id()],
            )?;
            self.buffer.clear();
            self.touch()?;
        }
        Ok(())
    }
    fn touch(&self) -> Result<()> {
        self.db.execute(
            "INSERT INTO event(conversation,task,kind,body) VALUES(?,?,'stream','')",
            [self.cid(), self.id()],
        )?;
        Ok(())
    }
}

impl Sink for Worker<'_> {
    fn tick(&mut self, force: bool) -> Result<()> {
        if force || now() - self.last >= 0.25 {
            write(self.db, || self.checkpoint())?;
        }
        Ok(())
    }
    fn emit(&mut self, e: Effect<'_>) -> Result<()> {
        if let Effect::Delta(text) = e {
            self.buffer.push_str(text);
            return self.tick(false);
        }
        let db = self.db;
        write(db, || {
            self.checkpoint()?;
            match e {
                Effect::Crew(count) => {
                    db.execute(
                        "UPDATE task SET crew=? WHERE id=?",
                        params![count as i64, self.id()],
                    )?;
                    self.touch()?;
                }
                Effect::End(key, state) => {
                    if let Some(seq) = self.tools.remove(key) {
                        db.execute("UPDATE event SET state=? WHERE seq=?", params![state, seq])?;
                    }
                }
                Effect::Tool(key, name) => {
                    let seq = Event {
                        state: Some("running"),
                        ..Default::default()
                    }
                    .emit(db, self.cid(), self.id(), "tool", name)?;
                    self.tools.insert(key.to_owned(), seq);
                }
                Effect::Mode(mode) => {
                    event(db, self.cid(), self.id(), "mode", mode.name())?;
                }
                Effect::Delta(_) => unreachable!(),
            }
            Ok(())
        })
    }
    fn ask(
        &mut self,
        kind: &str,
        body: &Value,
        open: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        open()?;
        let encoded = body.to_string();
        require(encoded.len() < 65536, "large")?;
        let db = self.db;
        let key = write(db, || {
            self.checkpoint()?;
            let key = store::approval(db, self.job.s("run"), self.id(), kind, body)?;
            event(db, self.cid(), self.id(), kind, &encoded)?;
            Ok(key)
        })?;
        loop {
            open()?;
            self.tick(false)?;
            let answer = db.one("SELECT answer FROM approval WHERE id=?", [&key])?;
            if !answer["answer"].is_null() {
                self.tick(true)?;
                open()?;
                return answer.decode("answer");
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
    fn take(&mut self) -> Result<Option<(i64, String)>> {
        if now() - self.asked < 0.5 {
            return Ok(None);
        }
        self.asked = now();
        let db = self.db;
        if !db.exists(
            "SELECT 1 FROM event WHERE conversation=? AND kind='note' AND state='queued'",
            [self.cid()],
        )? {
            return Ok(None);
        }
        write(db, || {
            self.checkpoint()?;
            let Some(note) = notes(db, self.cid())?
                .into_iter()
                .find(|n| n["state"] == "queued")
            else {
                return Ok(None);
            };
            let seq = note.i("seq");
            db.execute("UPDATE event SET state='sending' WHERE seq=?", [seq])?;
            let intro = match self.job.s("kind") {
                "plan" | "review" => rules::ADDED_PLAN,
                "propose" => rules::ADDED_PROPOSE,
                _ => "",
            };
            Ok(Some((seq, format!("{intro}{}", note.s("body")))))
        })
    }
    fn settle(&mut self, seq: i64, taken: bool) -> Result<()> {
        let db = self.db;
        write(db, || {
            self.checkpoint()?;
            db.execute(
                "UPDATE event SET state=? WHERE seq=? AND conversation=? AND state='sending'",
                params![if taken { "sent" } else { "queued" }, seq, self.cid()],
            )?;
            Ok(())
        })
    }
    fn save_session(&mut self, session: &str) -> Result<()> {
        providers::identifier(&json!(session))?;
        let db = self.db;
        write(db, || {
            self.checkpoint()?;
            db.execute(
                "UPDATE task SET provider=? WHERE id=?",
                [session, self.id()],
            )?;
            if self.main() {
                let key = self.session_key();
                self.sessions[key] = json!(session);
                db.execute(
                    "UPDATE conversation SET sessions=? WHERE id=?",
                    params![self.sessions.to_string(), self.cid()],
                )?;
            }
            Ok(())
        })
    }
    fn limits(&mut self, limits: &Value) -> Result<()> {
        write(self.db, || {
            store::save_limits(self.db, self.agent(), limits)
        })
    }
    fn tokens(&mut self, value: Tokens) -> Result<()> {
        self.meter.record(self.db, &self.job, &self.profile, value)
    }
}

impl Worker<'_> {
    fn obstacle(&self, p: &Value, checked: &Value) -> Result<Option<Problem>> {
        match validate(self.db, p, checked) {
            Err(Problem("unchecked")) if p == &self.chosen => (),
            Err(e) => return Ok(Some(e)),
            Ok(()) => (),
        }
        let blocked = store::blocked(self.db, p.s("agent"), p.s("model"))?;
        Ok((blocked > 0.).then_some(Problem("usage_limit")))
    }
    fn next_profile(&self, settings: &Value) -> Result<Option<Value>> {
        let checked = checks(self.db, self.job.s("project"))?;
        for p in std::iter::once(&self.chosen).chain(settings["fallback"].list()) {
            if !self.tried.contains(p) && self.obstacle(p, &checked)?.is_none() {
                return Ok(Some(p.clone()));
            }
        }
        // With no alternatives, let the chosen CLI recheck its previous refusal.
        Ok((!self.tried.contains(&self.chosen)).then(|| self.chosen.clone()))
    }

    fn remove_roles(&mut self, settings: &mut Value, broken: Broken) -> Result<()> {
        if broken.is_empty() {
            return Ok(());
        }
        let db = self.db;
        write(db, || {
            self.checkpoint()?;
            leave_out(
                db,
                self.job.s("run"),
                self.cid(),
                self.id(),
                settings,
                broken,
            )
        })?;
        self.job["settings"] = json!(settings.to_string());
        Ok(())
    }

    fn outdated(&self, settings: &Value, agent: &str, models: &Value) -> Broken {
        settings["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, p)| p["agent"] == agent)
            .filter_map(|(role, p)| {
                providers::matching(p, models)
                    .err()
                    .map(|e| (role.clone(), e.0))
            })
            .collect()
    }
    fn invalidate(&self, agent: &str, code: &str) -> Result<()> {
        let key = [self.job.s("project"), agent];
        if let Some(row) = self.db.opt(
            "SELECT details FROM agent_profile WHERE project=? AND agent=?",
            key,
        )? {
            let mut details = row.decode("details")?;
            details.merge(json!({"active":false,"login":false,"error":code,"models":{}}));
            self.db.execute(
                "UPDATE agent_profile SET details=? WHERE project=? AND agent=?",
                params![details.to_string(), key[0], key[1]],
            )?;
        }
        Ok(())
    }
    fn broken(&mut self, settings: &Value, agent: &str, e: Problem) -> Result<Broken> {
        require(e.0 != "stale", "stale")?;
        if BROKEN.contains(&e.0) {
            write(self.db, || {
                self.checkpoint()?;
                self.invalidate(agent, e.0)
            })?;
        }
        Ok(settings["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, p)| p["agent"] == agent)
            .map(|(name, _)| (name.clone(), e.0))
            .collect())
    }

    fn routes(&self, agent: &str) -> Result<Value> {
        let mux = self.job.decode("mux")?;
        observer::routes(agent, mux[0].as_str().ok_or(Problem("mux"))?)
    }
    fn probe(&mut self, settings: &mut Value) -> Result<()> {
        let agents: BTreeSet<_> = settings["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, p)| p.s("agent").to_owned())
            .collect();
        for agent in agents {
            if agent == self.agent() {
                continue;
            }
            let attempt = (|| {
                let routes = self.routes(&agent)?;
                Session::new(&agent, Path::new(self.job.s("path")), Options::default())?
                    .start(&routes, self)
            })();
            let broken = match attempt {
                Ok(models) => self.outdated(settings, &agent, &models),
                Err(e) => self.broken(settings, &agent, e)?,
            };
            self.remove_roles(settings, broken)?;
        }
        Ok(())
    }

    fn move_to(&mut self, target: Value, reason: Problem) -> Result<()> {
        let db = self.db;
        let was_writer = self.job.i("writer") != 0;
        let writer =
            was_writer || !readonly(self.job.s("kind"), &self.job.decode("spec")?, &target);
        let partial = loop {
            let result = write(db, || {
                self.checkpoint()?;
                if writer && !was_writer && store::busy(db, Path::new(self.job.s("cwd")))? {
                    return Ok(None);
                }
                let partial: String =
                    db.scalar("SELECT result FROM task WHERE id=?", [self.id()])?;
                let model = self.profile.s("model");
                db.execute("UPDATE event SET agent=?,model=? WHERE conversation=? AND task=? AND agent IS NULL",
                    [self.agent(),model,self.cid(),self.id()])?;
                store::close_tools(db, self.cid(), self.id(), Some("stopped"))?;
                db.execute("UPDATE task SET profile=?,origin=coalesce(origin,?),writer=?,result='',provider='',crew=0 WHERE id=?",
                    params![target.to_string(),self.profile.to_string(),writer,self.id()])?;
                let until = store::blocked(db, self.agent(), model)?;
                event(
                    db,
                    self.cid(),
                    self.id(),
                    "fallback",
                    &json!({"from":self.agent(),"to":target,"reason":reason.0,"until":until})
                        .to_string(),
                )?;
                Ok(Some(partial))
            })?;
            if let Some(value) = result {
                break value;
            }
            thread::sleep(Duration::from_millis(500));
        };
        self.profile = target;
        self.tools.clear();
        if self.sent {
            self.unfinished = Some(suffix(&partial, 8192).to_owned());
        }
        if writer && !was_writer {
            self.job["writer"] = json!(1);
            self.baseline()?;
        }
        Ok(())
    }

    fn baseline(&mut self) -> Result<()> {
        let path = Path::new(self.job.s("cwd"));
        self.before = Some(if self.job.i("writer") == 1 {
            self.base = git::head(path);
            git::changed_files(path)?
        } else {
            git::Files::new()
        });
        Ok(())
    }
    fn prepare(&mut self) -> Result<()> {
        if self.before.is_some() {
            return Ok(());
        }
        let db = self.db;
        if let Some(work) = db.opt("SELECT * FROM workspace WHERE task=?", [self.id()])? {
            self.tick(true)?;
            let admin = git::create(&work)?;
            write(db, || {
                self.checkpoint()?;
                db.execute(
                    "UPDATE workspace SET admin=?,status='working' WHERE task=?",
                    params![admin, self.id()],
                )?;
                Ok(())
            })?;
        }
        self.baseline()
    }
    fn attempt(&mut self, settings: &mut Value) -> Result<String> {
        self.sent = false;
        self.connecting = true;
        let routes = self.routes(self.agent())?;
        self.connecting = false;
        self.prepare()?;
        let main = self.main();
        let session = if main {
            self.sessions.s(&self.session_key()).to_owned()
        } else {
            String::new()
        };
        let read_only = self.job["kind"] == "propose"
            || readonly(self.job.s("kind"), &self.job.decode("spec")?, &self.profile);
        let native = self.job["kind"] == "main"
            && level(settings) == 3
            && providers::capabilities(self.agent()).parallel;
        let mode = if read_only {
            Mode::Ask
        } else if settings.flag("yolo") {
            Mode::Yolo
        } else {
            Mode::Auto
        };
        self.connecting = true;
        let mut client = Session::new(
            self.agent(),
            Path::new(self.job.s("cwd")),
            Options {
                profile: self.profile.clone(),
                session,
                read_only,
                native,
                mode,
                metered: true,
                inbox: main,
                ..Default::default()
            },
        )?;
        let db = self.db;
        let result = (|| {
            let models = client.start(&routes, self)?;
            if client.effective != mode {
                self.emit(Effect::Mode(client.effective))?;
            }
            self.connecting = false;
            if self.job["kind"] == "plan" {
                self.remove_roles(settings, self.outdated(settings, self.agent(), &models))?;
                if settings["roles"].as_object().is_some_and(|m| m.is_empty()) {
                    return Ok(r#"{"direct":true}"#.into());
                }
            }
            let (mut request, turns) = write(db, || {
                self.checkpoint()?;
                let request = prompt::instruction(db, &self.job, native)?;
                let turns = if main {
                    prompt::missed(db, &self.job, self.agent(), self.profile != self.chosen)?
                } else {
                    vec![]
                };
                if main {
                    mark_notes(db, self.cid(), "sent", &["queued", "sending"])?;
                }
                Ok((request, turns))
            })?;
            if !turns.is_empty() || self.unfinished.is_some() {
                let context =
                    json!({"turns":turns,"unfinished":self.unfinished.as_deref().unwrap_or("")});
                request = format!("{}{context}\n\n{request}", rules::HANDOFF);
            }
            self.sent = true;
            let last = client.prompt(&request, self)?;
            Ok(if self.job["kind"] == "main" {
                client.answers.join("\n\n")
            } else {
                last
            })
        })();
        if result == Err(Problem("usage_limit")) {
            write(db, || {
                self.checkpoint()?;
                refused(db, &self.profile, client.resets)
            })?;
        }
        self.meter.save(db, &self.job, &self.profile)?;
        result
    }

    fn answer(&mut self, settings: &mut Value) -> Result<String> {
        loop {
            let reason = match self.attempt(settings) {
                Ok(answer) => return Ok(answer),
                // Once input has left the host, only an explicit final provider
                // refusal allows another attempt. Never replay an uncertain turn.
                Err(e) if self.connecting || matches!(e.0, "usage_limit" | "login") => e,
                Err(e) => return Err(e),
            };
            let agent = self.agent().to_owned();
            let broken = self.broken(settings, &agent, reason)?;
            self.reason.get_or_insert(reason);
            self.tried.push(self.profile.clone());
            let Some(target) = self.next_profile(settings)? else {
                self.profile = self.chosen.clone();
                return Err(self.reason.unwrap_or(reason));
            };
            if self.job["kind"] == "plan" && reason.0 != "usage_limit" {
                self.remove_roles(settings, broken)?;
            }
            self.move_to(target, reason)?;
        }
    }

    fn execute(&mut self) -> Result<()> {
        self.tick(true)?;
        let db = self.db;
        let mut settings = self.job.decode("settings")?;
        let reason = self.obstacle(&self.chosen, &checks(db, self.job.s("project"))?)?;
        let target = self.next_profile(&settings)?.ok_or(Problem("unchecked"))?;
        self.job["path"] = json!(git::target(
            Path::new(self.job.s("path")),
            settings["target"].as_str().unwrap_or(".")
        )?);
        if target != self.chosen {
            self.reason = reason;
            self.move_to(target, reason.unwrap_or(Problem("unchecked")))?;
        }
        if self.job["kind"] == "plan" {
            self.probe(&mut settings)?;
        }
        let answer = self.answer(&mut settings)?;
        self.tick(true)?;
        let path = Path::new(self.job.s("cwd"));
        let files = if self.job.i("writer") == 1 {
            git::changes(
                path,
                self.before.as_ref().ok_or(Problem("stale"))?,
                &self.base,
            )?
        } else {
            Vec::new()
        };
        let work = write(db, || {
            self.checkpoint()?;
            let work = db.opt("SELECT * FROM workspace WHERE task=?", [self.id()])?;
            if let Some(ref work) = work {
                git::review(db, work)?;
            }
            let answer = prefix(&answer, 131072);
            db.execute(
                "UPDATE task SET status='done',result=?,files=? WHERE id=? AND token=?",
                params![
                    answer,
                    json!(&files[..files.len().min(500)]).to_string(),
                    self.id(),
                    self.job.s("token")
                ],
            )?;
            store::close_tools(db, self.cid(), self.id(), None)?;
            if self.main() {
                plan::finish_main(db, &self.job, answer, &files)?;
            } else {
                let spec = self.job.decode("spec")?;
                let mut exchange = json!({"name":spec["id"],"role":spec["role"]});
                let kind = if let Some(turn) = spec.get("turn") {
                    exchange["turn"] = turn.clone();
                    "statement"
                } else {
                    exchange["peer"] = settings["main"]["agent"].clone();
                    "report"
                };
                let mut report = prefix(answer, REPORT).to_owned();
                if report.len() < answer.len() {
                    report.push_str("\n\n…");
                }
                Event {
                    profile: Some(&self.profile),
                    exchange: Some(exchange),
                    state: None,
                }
                .emit(db, self.cid(), self.id(), kind, &report)?;
            }
            Ok(work.is_some())
        })?;
        if work
            && settings.flag("autoApply")
            && files.len() < 50000
            && git::in_scope(&files, &self.job.decode("spec")?["paths"])
        {
            write(db, || {
                let work = db.one("SELECT * FROM workspace WHERE task=?", [self.id()])?;
                if work["status"] == "review"
                    && db.exists(
                        "SELECT 1 FROM run WHERE id=? AND status='running'",
                        [self.job.s("run")],
                    )?
                    && git::apply(db, &work, work.s("digest")).is_err()
                {
                    event(db, self.cid(), self.id(), "conflict", work.s("path"))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

fn claim(db: &Db, task: &str, token: &str) -> Result<Option<Value>> {
    let owner = uid();
    if token.is_empty()
        || db.execute(
            "UPDATE task SET token=? WHERE id=? AND token=? AND status='running'",
            [&owner, task, token],
        )? != 1
    {
        return Ok(None);
    }
    db.opt("SELECT t.*,r.conversation,r.goal,r.settings,c.sessions,c.project,p.path,p.mux FROM task t
        JOIN run r ON r.id=t.run JOIN conversation c ON c.id=r.conversation JOIN project p ON p.id=c.project
        WHERE t.id=? AND t.token=? AND t.status='running'",[task,&owner])
}

pub fn worker(db: &Db, task: &str, token: &str) -> Result<()> {
    if db.exists("SELECT 1 FROM aside WHERE id=?", [task])? {
        return aside::answer(db, task, token);
    }
    let Some(job) = claim(db, task, token)? else {
        return Ok(());
    };
    let mut owner = Worker::new(db, job)?;
    if let Err(e) = owner.execute() {
        write(db, || {
            if db.exists(
                "SELECT 1 FROM task WHERE id=? AND token=? AND status='running'",
                [task, owner.job.s("token")],
            )? {
                if BROKEN.contains(&e.0) {
                    owner.invalidate(owner.agent(), e.0)?;
                }
                fail(db, task, e.0)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn owner(f: &Fixture) -> Result<Worker<'_>> {
        submit(
            &f.db,
            &f.project()?,
            &f.chat("c", 0)?,
            &json!("goal"),
            Submission::default(),
        )?;
        let ticket = schedule(&f.db, "p", "manager")?.1.unwrap();
        assert!(claim(&f.db, &ticket.task, "wrong")?.is_none());
        let job = claim(&f.db, &ticket.task, &ticket.token)?.unwrap();
        assert!(claim(&f.db, &ticket.task, &ticket.token)?.is_none());
        Worker::new(&f.db, job)
    }

    #[test]
    fn one_use_claim_gates_late_callbacks_and_agent_memory() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut w = owner(&f)?;
        w.save_session("first")?;
        w.emit(Effect::Delta("open"))?;
        w.tick(true)?;
        db.execute("UPDATE task SET token='other'", [])?;
        assert_eq!(w.save_session("late"), Err(Problem("stale")));
        assert_eq!(w.emit(Effect::Crew(3)), Err(Problem("stale")));
        assert_eq!(w.emit(Effect::Tool("key", "call")), Err(Problem("stale")));
        let chat = db.one("SELECT sessions FROM conversation", [])?;
        assert!(chat.s("sessions").contains("first") && !chat.s("sessions").contains("late"));
        assert_eq!(db.one("SELECT result FROM task", [])?["result"], "open");
        assert_eq!(f.count("SELECT count(*) FROM event WHERE kind='tool'")?, 0);
        Ok(())
    }

    #[test]
    fn tool_completion_is_final_and_an_unreported_end_is_never_done() -> Result<()> {
        let f = Fixture::new()?;
        let mut w = owner(&f)?;
        w.emit(Effect::Tool("a", "one"))?;
        w.emit(Effect::Tool("b", "two"))?;
        w.emit(Effect::End("a", Some("failed")))?;
        w.emit(Effect::End("a", Some("done")))?;
        w.emit(Effect::End("unknown", Some("done")))?;
        interrupted(&f.db, w.id())?;
        let tools =
            f.db.many("SELECT state FROM event WHERE kind='tool' ORDER BY seq", [])?;
        assert_eq!(
            tools,
            vec![json!({"state":"failed"}), json!({"state":"stopped"})]
        );
        Ok(())
    }

    #[test]
    fn mark_before_sending_and_requeue_only_an_explicit_refusal() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut w = owner(&f)?;
        let run = f.run()?;
        add_note(db, run.s("id"), "c", &json!("more"))?;
        let (seq, text) = w.take()?.unwrap();
        assert_eq!(text, "more");
        assert_eq!(notes(db, "c")?[0]["state"], "sending");
        w.asked = 0.;
        assert!(w.take()?.is_none());
        w.settle(seq, false)?;
        assert_eq!(notes(db, "c")?[0]["state"], "queued");
        w.asked = 0.;
        assert_eq!(w.take()?.unwrap().0, seq);
        add_note(db, run.s("id"), "c", &json!("later"))?;
        stop(db, run.s("id"), false)?;
        assert_eq!(w.settle(seq, true), Err(Problem("stale")));
        let rows = notes(db, "c")?;
        assert_eq!(rows[0]["state"], "unsure");
        assert_eq!(rows[1]["state"], "unsent");
        assert_eq!(carry(db, "c", "goal")?, "goal\n\nmore\n\nlater");
        assert!(notes(db, "c")?.iter().all(|v| v["state"] == "sent"));
        Ok(())
    }

    #[test]
    fn fallback_skips_unchanged_broken_or_blocked_profiles() -> Result<()> {
        let f = Fixture::new()?;
        let mut w = owner(&f)?;
        let mut settings = settings();
        settings["fallback"] = json!([profile("Codex"), profile("Grok"), profile("Claude")]);
        w.tried.push(w.chosen.clone());
        assert_eq!(w.next_profile(&settings)?, Some(profile("Claude")));
        refused(&f.db, &profile("Claude"), now() + 600.)?;
        assert_eq!(w.next_profile(&settings)?, None);
        assert_eq!(store::blocked(&f.db, "Codex", "fixture")?, 0.);
        Ok(())
    }
}
