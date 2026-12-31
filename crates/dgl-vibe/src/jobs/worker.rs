use super::*;
use crate::metrics::Trace;
use crate::providers::{
    Effect, FastState, Inquiry, Mode, Options, Pulse, Session, Sink, check,
    quota::{self, Tokens},
};
use lineage::Kept;
use std::thread;
mod lineage;
mod probe;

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
    /// Last value handed to this attempt, distinct from provider confirmation.
    fast_offered: Option<bool>,
    meter: Meter,
    buffer: String,
    tools: BTreeMap<String, i64>,
    last: f64,
    asked: f64,
    waits: BTreeMap<String, f64>,
    tried: Vec<Value>,
    reason: Option<Problem>,
    connecting: bool,
    sent: bool,
    unfinished: Option<String>,
    isolated: bool,
    before: Option<git::Files>,
    base: String,
    /// The folder as this task saw it, for whoever reads its report.
    basis: Value,
    probes: probe::Probes,
    /// The predecessor's session was refused. It is not tried again.
    renew: bool,
    continuing: bool,
    kept: Option<Kept>,
    /// Only while a turn is open. Written with the next heartbeat.
    heard: Option<f64>,
    replied: Option<f64>,
}

impl<'a> Worker<'a> {
    fn new(db: &'a Db, job: Value) -> Result<Self> {
        let chosen = job.decode("profile")?;
        Ok(Self {
            db,
            sessions: job.decode("sessions")?,
            fast_offered: None,
            job,
            profile: chosen.clone(),
            chosen,
            meter: Meter::default(),
            buffer: String::new(),
            tools: BTreeMap::new(),
            last: 0.,
            asked: 0.,
            waits: BTreeMap::new(),
            tried: Vec::new(),
            reason: None,
            connecting: false,
            sent: false,
            unfinished: None,
            isolated: false,
            before: None,
            base: String::new(),
            basis: Value::Null,
            probes: Default::default(),
            renew: false,
            continuing: false,
            kept: None,
            heard: None,
            replied: None,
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

    fn begin_fast(&mut self) -> Result<Option<bool>> {
        self.fast_offered = None;
        if !self.main() {
            return Ok(None);
        }
        let checked = checks(self.db, self.job.s("project"))?;
        if !crate::fast::models(&checked[self.agent()]).contains(&self.profile.s("model")) {
            return Ok(None);
        }
        let db = self.db;
        let enabled = write(db, || {
            self.checkpoint()?;
            let choice = db
                .one("SELECT fast FROM conversation WHERE id=?", [self.cid()])?
                .decode("fast")?
                .flag(self.agent());
            db.execute(
                "UPDATE task SET fastRequested=?,fastApplied=NULL,fastCooldown=0 WHERE id=?",
                params![choice, self.id()],
            )?;
            Ok(choice)
        })?;
        self.fast_offered = Some(enabled);
        Ok(self.fast_offered)
    }

    fn fast_session(&self, session: &str) -> Result<Value> {
        require(
            self.main() && self.fast_offered.is_some() && !session.is_empty(),
            "stale",
        )?;
        let row = self.db.one(
            "SELECT c.sessions,c.fast,t.profile FROM task t JOIN run r ON r.id=t.run
             JOIN conversation c ON c.id=r.conversation WHERE t.id=? AND t.token=?
             AND t.run=? AND c.id=? AND t.provider=? AND t.status='running' AND r.status='running'",
            [
                self.id(),
                self.job.s("token"),
                self.job.s("run"),
                self.cid(),
                session,
            ],
        )?;
        require(
            row.decode("profile")? == self.profile
                && row.decode("sessions")?[self.session_key()] == session,
            "stale",
        )?;
        row.decode("fast")
    }

    // Every visible effect rechecks ownership inside the same writer lock.
    fn checkpoint(&mut self) -> Result<()> {
        self.last = now();
        let changed = self.db.execute(
            "UPDATE task SET heartbeat=?,heard=?,replied=? WHERE id=? AND token=? AND status='running'
            AND run IN (SELECT id FROM run WHERE status='running')",
            params![
                self.last,
                self.heard,
                self.replied,
                self.id(),
                self.job.s("token")
            ],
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
    fn pulse(&mut self, sign: Pulse) {
        match sign {
            // Before the prompt there is no turn that could be silent.
            Pulse::Output => self.heard = self.heard.map(|_| now()),
            Pulse::Asked => self.replied = self.replied.or_else(|| Some(now())),
            Pulse::Replied => self.replied = Some(now()),
            Pulse::Unsupported => self.replied = None,
        }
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
    fn ask(&mut self, request: Inquiry<'_>, open: &mut dyn FnMut() -> Result<()>) -> Result<Value> {
        open()?;
        let (kind, body, display) = match request {
            Inquiry::Permission(details) => {
                let encoded = details.to_string();
                require(encoded.len() < 65536, "large")?;
                ("permission", details, encoded)
            }
            Inquiry::Question(form) => ("question", &json!({"form":form}), form.display()),
        };
        let db = self.db;
        let key = write(db, || {
            self.checkpoint()?;
            let key = store::approval(db, self.job.s("run"), self.id(), kind, body)?;
            event(db, self.cid(), self.id(), kind, &display)?;
            Ok(key)
        })?;
        let since = Instant::now();
        let answer = (|| loop {
            open()?;
            self.tick(false)?;
            let answer = db.one("SELECT answer FROM approval WHERE id=?", [&key])?;
            if !answer["answer"].is_null() {
                // The agent waited for the user until now.
                self.pulse(Pulse::Output);
                self.tick(true)?;
                open()?;
                return answer.decode("answer");
            }
            thread::sleep(Duration::from_millis(250));
        })();
        *self.waits.entry(kind.to_owned()).or_default() += since.elapsed().as_secs_f64() * 1000.;
        answer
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
                "UPDATE task SET provider=?1,fastApplied=CASE WHEN provider=?1 THEN fastApplied END,
                 fastCooldown=CASE WHEN provider=?1 THEN fastCooldown ELSE 0 END WHERE id=?2",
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
    fn take_fast(&mut self, session: &str) -> Result<Option<bool>> {
        let enabled = self.fast_session(session)?.flag(self.agent());
        if self.fast_offered == Some(enabled) {
            return Ok(None);
        }
        self.fast_offered = Some(enabled);
        Ok(Some(enabled))
    }
    fn fast_applied(&mut self, session: &str, enabled: bool) -> Result<()> {
        self.fast_state(session, FastState::Applied(enabled))
    }
    fn fast_state(&mut self, session: &str, state: FastState) -> Result<()> {
        let db = self.db;
        write(db, || {
            self.checkpoint()?;
            self.fast_session(session)?;
            db.execute(
                "UPDATE task SET fastApplied=?,fastCooldown=? WHERE id=?",
                params![state.applied(), state == FastState::Cooldown, self.id()],
            )?;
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
        check::forget(agent, Path::new(self.job.s("path")));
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

    fn move_to(&mut self, target: Value, reason: Problem) -> Result<()> {
        let db = self.db;
        let was_writer = self.job.i("writer") != 0;
        let writer =
            was_writer || !readonly(self.job.s("kind"), &self.job.decode("spec")?, &target);
        let partial = loop {
            let result = write(db, || {
                self.checkpoint()?;
                if writer && !was_writer && store::writer_waits(db, Path::new(self.job.s("cwd")))? {
                    return Ok(None);
                }
                let partial: String =
                    db.scalar("SELECT result FROM task WHERE id=?", [self.id()])?;
                let model = self.profile.s("model");
                db.execute("UPDATE event SET agent=?,model=? WHERE conversation=? AND task=? AND agent IS NULL",
                    [self.agent(),model,self.cid(),self.id()])?;
                store::close_tools(db, self.cid(), self.id(), Some("stopped"))?;
                db.execute("UPDATE task SET profile=?,origin=coalesce(origin,?),writer=?,result='',provider='',crew=0,
                    fastRequested=NULL,fastApplied=NULL,fastCooldown=0 WHERE id=?",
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
        self.fast_offered = None;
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
            // Others may write while this task reads, so only the start is certain.
            if self.job["kind"] == "work" && self.job.decode("spec")?.get("turn").is_none() {
                self.basis = git::changed_files(path)
                    .map_or(Value::Null, |files| git::basis(&files, &git::head(path)));
            }
            git::Files::new()
        });
        Ok(())
    }
    fn prepare(&mut self, trace: &mut Trace) -> Result<()> {
        if self.isolated || self.before.is_some() {
            return Ok(());
        }
        let db = self.db;
        if let Some(work) = db.opt("SELECT * FROM workspace WHERE task=?", [self.id()])? {
            self.tick(true)?;
            let admin = trace.measure("isolate", json!({}), || git::create(&work))?;
            write(db, || {
                self.checkpoint()?;
                db.execute(
                    "UPDATE workspace SET admin=?,status='working' WHERE task=?",
                    params![admin, self.id()],
                )?;
                Ok(())
            })?;
            // This copy already has an immutable baseline. The sealed diff
            // supplies its file list even if the provider hid index entries.
            self.isolated = true;
            return Ok(());
        }
        trace.measure("baseline", json!({}), || self.baseline())
    }
    fn attempt(&mut self, settings: &mut Value, trace: &mut Trace) -> Result<String> {
        self.sent = false;
        self.kept = None;
        (self.heard, self.replied) = (None, None);
        if self.probes.has(self.agent()) {
            // A fallback to a role's CLI. Not every CLI can run twice at the same time.
            self.collect_probes(settings, trace)?;
        }
        self.connecting = true;
        let routes = trace.measure("routes", json!({"agent":self.agent()}), || {
            self.routes(self.agent())
        })?;
        self.connecting = false;
        self.prepare(trace)?;
        let main = self.main();
        let read_only = requests_read(self.job.s("kind"), &self.job.decode("spec")?);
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
        let follow = if self.job["kind"] == "work" && self.job.i("round") > 1 {
            trace.measure("lineage", json!({}), || {
                lineage::follow(self.db, &self.job, &self.profile, mode.name())
            })?
        } else {
            None
        };
        let (session, account) = match &follow {
            _ if main => (
                self.sessions.s(&self.session_key()).to_owned(),
                String::new(),
            ),
            Some(f) if !self.renew => (f.session.clone(), f.account.clone()),
            _ => Default::default(),
        };
        let resume = !session.is_empty();
        self.continuing = resume && !main;
        let kept = lineage::keep(self.db, &self.job, self.agent(), mode.name())?;
        let fast = self.begin_fast()?;
        self.connecting = true;
        let mut client = trace.measure("spawn", json!({"agent":self.agent()}), || {
            Session::new(
                self.agent(),
                Path::new(self.job.s("cwd")),
                Options {
                    profile: self.profile.clone(),
                    fast,
                    session,
                    read_only,
                    proposing: self.job["kind"] == "propose",
                    native,
                    mode,
                    metered: true,
                    inbox: main,
                    account,
                    ..Default::default()
                },
            )
        })?;
        let db = self.db;
        let result = (|| {
            let models = trace.measure(
                "start",
                json!({"agent":self.agent(),"resume":resume}),
                || client.start(&routes, self),
            )?;
            if client.effective != mode {
                self.emit(Effect::Mode(client.effective))?;
            }
            self.connecting = false;
            if self.job["kind"] == "plan" {
                self.collect_probes(settings, trace)?;
                self.remove_roles(settings, self.outdated(settings, self.agent(), &models))?;
                if settings["roles"].as_object().is_some_and(|m| m.is_empty()) {
                    return Ok(r#"{"direct":true}"#.into());
                }
            }
            let (mut request, turns) = trace.measure("context", json!({}), || {
                // Git may take long in a large folder. Nobody else waits for that.
                let job = self.job.clone();
                let held = if main && resume {
                    self.sessions.s(&self.session_key()).to_owned()
                } else {
                    String::new()
                };
                let facts = prompt::Facts::gather(db, &job, &held, &mut || self.tick(true))?;
                write(db, || {
                    self.checkpoint()?;
                    let request = prompt::instruction(db, &self.job, native, &facts)?;
                    let turns = if main {
                        prompt::missed(db, &self.job, self.agent(), self.profile != self.chosen)?
                    } else {
                        vec![]
                    };
                    if main {
                        mark_notes(db, self.cid(), "sent", &["queued", "sending"])?;
                    }
                    Ok((request, turns))
                })
            })?;
            if !turns.is_empty() || self.unfinished.is_some() {
                let context =
                    json!({"turns":turns,"unfinished":self.unfinished.as_deref().unwrap_or("")});
                request = format!("{}{context}\n\n{request}", rules::HANDOFF);
            }
            let mut fields = json!({"agent":self.agent()});
            if let Some(follow) = &follow {
                request = follow.introduce(resume, request);
                let why = if self.renew { "refused" } else { follow.why };
                fields["follow"] = json!(if resume { "session" } else { "brief" });
                fields["why"] = json!(why);
            }
            fields["bytes"] = json!(request.len());
            self.sent = true;
            self.heard = Some(now());
            let last = trace.measure("prompt", fields, || client.prompt(&request, self));
            self.heard = None;
            trace.sent(client.calls, client.steers, std::mem::take(&mut self.waits));
            let last = last?;
            self.kept = kept.map(|k| k.ended(client.identity(), client.context));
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
        trace.measure("close", json!({"agent":self.agent()}), || {
            drop(client);
            Ok(())
        })?;
        result
    }

    fn answer(&mut self, settings: &mut Value, trace: &mut Trace) -> Result<String> {
        loop {
            let reason = match self.attempt(settings, trace) {
                Ok(answer) => return Ok(answer),
                // The earlier session cannot go on. Nothing of this task was sent to it, so
                // the same agent starts over with the brief, once.
                Err(Problem(code @ ("resume" | "provider" | "interrupted")))
                    if self.continuing && !self.sent =>
                {
                    self.renew = true;
                    trace.measure(
                        "recover",
                        json!({"agent":self.agent(),"reason":code}),
                        || self.tick(true),
                    )?;
                    continue;
                }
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
            trace.measure("fallback", json!({"reason":reason.0}), || {
                self.move_to(target, reason)
            })?;
        }
    }

    fn execute(&mut self, trace: &mut Trace) -> Result<()> {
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
            let cause = reason.unwrap_or(Problem("unchecked"));
            trace.measure("fallback", json!({"reason":cause.0}), || {
                self.move_to(target, cause)
            })?;
        }
        if self.job["kind"] == "plan" {
            self.probes = self.start_probes(&settings)?;
        }
        let answer = self.answer(&mut settings, trace)?;
        self.tick(true)?;
        let path = Path::new(self.job.s("cwd"));
        let mut files = if !self.isolated && self.job.i("writer") == 1 {
            let (files, after) = trace.measure("changes", json!({}), || {
                git::changes(
                    path,
                    self.before.as_ref().ok_or(Problem("stale"))?,
                    &self.base,
                )
            })?;
            if !self.main() {
                self.basis = git::basis(&after, &git::head(path));
            }
            files
        } else {
            Vec::new()
        };
        let kept = match &self.kept {
            Some(kept) => kept.seal(Path::new(self.job.s("cwd")), &files),
            None => Value::Null,
        };
        let work = write(db, || {
            self.checkpoint()?;
            let work = db.opt("SELECT * FROM workspace WHERE task=?", [self.id()])?;
            require(self.isolated == work.is_some(), "stale")?;
            if let Some(ref work) = work {
                files = trace.measure("gitReview", json!({}), || git::review(db, work))?;
            }
            let answer = prefix(&answer, 131072);
            db.execute(
                "UPDATE task SET status='done',fastCooldown=0,result=?,files=?,basis=? WHERE id=? AND token=?",
                params![
                    answer,
                    json!(&files[..files.len().min(500)]).to_string(),
                    // A copy is compared with its own starting point instead.
                    if work.is_some() || self.basis.is_null() {
                        String::new()
                    } else {
                        self.basis.to_string()
                    },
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
                lineage::save(db, &self.job, kept)?;
            }
            trace.save(db, self.id())?;
            Ok(work.is_some())
        })?;
        if work && settings.flag("autoApply") {
            write(db, || {
                let work = db.one("SELECT * FROM workspace WHERE task=?", [self.id()])?;
                // Only the sealed diff decides eligibility. The reporting list
                // is truncated and may omit paths hidden in the copy's index.
                if work["status"] == "review" && work.f("pending") > 0. {
                    match trace.measure("apply", json!({}), || git::automatic(db, &work, None)) {
                        Ok(()) | Err(Problem("stale")) => (),
                        Err(e) if db.is_autocommit() => return Err(e),
                        Err(_) => {
                            event(db, self.cid(), self.id(), "conflict", work.s("path"))?;
                        }
                    }
                    trace.save(db, self.id())?;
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
    let mut trace = Trace::default();
    if let Err(e) = owner.execute(&mut trace) {
        if e.0 != "stale" {
            check::forget(owner.agent(), Path::new(owner.job.s("path")));
        }
        write(db, || {
            if db.exists(
                "SELECT 1 FROM task WHERE id=? AND token=? AND status='running'",
                [task, owner.job.s("token")],
            )? {
                if BROKEN.contains(&e.0) {
                    owner.invalidate(owner.agent(), e.0)?;
                }
                fail(db, task, e.0)?;
                trace.save(db, task)?;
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
    fn fast_follows_the_actual_main_provider_and_only_its_live_session() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut w = owner(&f)?;
        assert_eq!(w.begin_fast()?, None);
        f.fast_models()?;
        assert_eq!(w.begin_fast()?, Some(false));
        assert_eq!(w.fast_applied("thread", true), Err(Problem("stale")));
        w.save_session("thread")?;
        w.fast_applied("thread", false)?;
        db.execute(
            "UPDATE conversation SET fast=json_object('Codex',json('true'))",
            [],
        )?;
        assert_eq!(w.take_fast("foreign"), Err(Problem("stale")));
        assert_eq!(w.take_fast("thread")?, Some(true));
        assert_eq!(w.take_fast("thread")?, None);
        assert!(w.take()?.is_none());
        let fast = || db.one("SELECT fastRequested,fastApplied FROM task", []);
        assert_eq!(fast()?["fastApplied"], 0);
        w.fast_applied("thread", true)?;
        assert_eq!(fast()?["fastApplied"], 1);
        w.move_to(profile("Claude"), Problem("usage_limit"))?;
        assert!(fast()?["fastApplied"].is_null());
        assert_eq!(w.begin_fast()?, Some(false));
        w.save_session("second")?;
        assert_eq!(w.fast_applied("thread", true), Err(Problem("stale")));
        assert_eq!(w.take_fast("second")?, None);
        w.move_to(profile("Codex"), Problem("usage_limit"))?;
        assert_eq!(w.begin_fast()?, Some(true));
        w.save_session("thread")?;
        assert_eq!(fast()?["fastRequested"], 1);
        assert!(fast()?["fastApplied"].is_null());
        db.execute("UPDATE conversation SET sessions='{}'", [])?;
        assert_eq!(w.fast_applied("thread", false), Err(Problem("stale")));
        w.save_session("thread")?;
        db.execute("UPDATE task SET token='new-owner'", [])?;
        assert_eq!(w.take_fast("thread"), Err(Problem("stale")));
        assert_eq!(w.fast_applied("thread", true), Err(Problem("stale")));
        assert!(fast()?["fastApplied"].is_null());
        Ok(())
    }

    #[test]
    fn fast_observations_are_atomic_and_expire_with_the_session_and_task() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut w = owner(&f)?;
        f.fast_models()?;
        w.move_to(profile("Claude"), Problem("usage_limit"))?;
        w.begin_fast()?;
        w.save_session("one")?;
        let status = || db.one("SELECT fastApplied,fastCooldown FROM task", []);
        let unknown = json!({"fastApplied":null,"fastCooldown":0});
        let cooldown = json!({"fastApplied":0,"fastCooldown":1});
        w.fast_state("one", FastState::Cooldown)?;
        assert_eq!(status()?, cooldown);
        w.fast_applied("one", false)?;
        assert_eq!(status()?, json!({"fastApplied":0,"fastCooldown":0}));
        w.fast_state("one", FastState::Cooldown)?;
        w.fast_state("one", FastState::Unknown)?;
        assert_eq!(status()?, unknown);
        w.fast_applied("one", true)?;
        w.fast_state("one", FastState::Unknown)?;
        assert_eq!(status()?, unknown);
        w.fast_state("one", FastState::Cooldown)?;
        w.save_session("two")?;
        assert_eq!(
            w.fast_state("one", FastState::Cooldown),
            Err(Problem("stale"))
        );
        assert_eq!(status()?, unknown);
        w.fast_state("two", FastState::Cooldown)?;
        w.begin_fast()?;
        assert_eq!(status()?, unknown);
        w.fast_state("two", FastState::Cooldown)?;
        w.move_to(profile("Codex"), Problem("usage_limit"))?;
        assert_eq!(status()?, unknown);
        w.move_to(profile("Claude"), Problem("usage_limit"))?;
        w.begin_fast()?;
        w.save_session("three")?;
        w.fast_state("three", FastState::Cooldown)?;
        write(db, || fail(db, w.id(), "provider"))?;
        assert_eq!(status()?["fastCooldown"], 0);
        Ok(())
    }

    #[test]
    fn fast_never_spills_into_unsupported_models_or_role_tasks() -> Result<()> {
        let f = Fixture::new()?;
        let mut w = owner(&f)?;
        f.db.execute(
            "UPDATE conversation SET fast=json_object('Codex',json('true'))",
            [],
        )?;
        assert_eq!(w.begin_fast()?, None); // pre-Fast profile
        f.fast_models()?;
        w.profile["model"] = json!("other");
        assert_eq!(w.begin_fast()?, None);
        w.profile = profile("Codex");
        w.job["kind"] = json!("work");
        assert_eq!(w.begin_fast()?, None);
        Ok(())
    }

    #[test]
    fn silence_counts_only_inside_an_open_turn_and_not_while_the_user_is_asked() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut w = owner(&f)?;
        let seen = || db.one("SELECT heard,replied FROM task", []);
        // The start has its own time limit, and its messages open no turn.
        w.pulse(Pulse::Output);
        w.tick(true)?;
        assert_eq!(seen()?, json!({"heard":null,"replied":null}));
        w.heard = Some(1.);
        w.pulse(Pulse::Asked);
        w.tick(true)?;
        assert_eq!(seen()?["heard"], 1.);
        assert!(seen()?.f("replied") > 1.);
        // Another request does not make up for a reply that never came.
        w.replied = Some(2.);
        w.pulse(Pulse::Asked);
        assert_eq!(w.replied, Some(2.));
        w.pulse(Pulse::Replied);
        assert!(w.replied > Some(2.));
        assert_eq!(w.heard, Some(1.));
        w.pulse(Pulse::Unsupported);
        assert_eq!(w.replied, None);
        let details = json!({"command":"cargo test"});
        let mut open = || {
            db.execute("UPDATE approval SET answer='true'", [])?;
            Ok(())
        };
        w.ask(Inquiry::Permission(&details), &mut open)?;
        assert!(seen()?.f("heard") > 1.);
        Ok(())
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
