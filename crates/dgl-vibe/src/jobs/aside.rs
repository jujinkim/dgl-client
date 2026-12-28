//! Side questions have separate claims. They cannot grant permissions, steer
//! the original session, or persist a replacement provider session.
use super::*;
use crate::providers::{Options, Session, Sink, quota::Tokens};

pub fn ask_aside(db: &Db, project: &Value, chat: &Value, text: &Value) -> Result<()> {
    let cid = chat.s("id");
    require(chat.i("archived") == 0, "stale")?;
    let count: i64 = db.scalar(
        "SELECT count(*) FROM aside WHERE conversation=? AND status IN ('queued','running')",
        [cid],
    )?;
    require(count < 4, "busy")?;
    let current = db.opt(
        "SELECT t.profile FROM task t JOIN run r ON r.id=t.run WHERE r.conversation=?
         AND r.status IN ('running','waiting','stopping') AND t.kind IN ('main','plan','review','propose')
         AND t.status IN ('running','done') ORDER BY t.rowid DESC LIMIT 1",
        [cid],
    )?;
    let p = if let Some(task) = current {
        task.decode("profile")?
    } else if chat["profile"].is_string() {
        chat.decode("profile")?
    } else {
        project.decode("settings")?["main"].clone()
    };
    validate_profile(db, project.s("id"), &p)?;
    require(
        store::blocked(db, p.s("agent"), p.s("model"))? == 0.,
        "usage_limit",
    )?;
    let seq = Event {
        state: Some("queued"),
        ..Default::default()
    }
    .emit(db, cid, "", "aside", label(text, 8192)?)?;
    db.execute(
        "INSERT INTO aside(id,conversation,question,profile) VALUES(?,?,?,?)",
        params![uid(), cid, seq, p.to_string()],
    )?;
    Ok(())
}

pub(super) fn finish(db: &Db, key: &str, text: &str, failed: bool) -> Result<()> {
    if let Some(item) = db.opt(
        "SELECT a.*,e.body FROM aside a JOIN event e ON e.seq=a.question
        WHERE a.id=? AND a.status IN ('queued','running')",
        [key],
    )? {
        let status = if failed { "failed" } else { "done" };
        db.execute("UPDATE aside SET status=? WHERE id=?", [status, key])?;
        db.execute(
            "UPDATE event SET state=? WHERE seq=?",
            params![status, item.i("question")],
        )?;
        Event {
            profile: Some(&item.decode("profile")?),
            exchange: Some(json!({"question":prefix(item.s("body"),240)})),
            state: failed.then_some("failed"),
        }
        .emit(db, item.s("conversation"), "", "reply", text)?;
    }
    Ok(())
}

fn progress(db: &Db, cid: &str) -> Result<Value> {
    let Some(run) = db.opt(
        "SELECT * FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1",
        [cid],
    )?
    else {
        return Ok(json!({"status":"idle"}));
    };
    let id = run.s("id");
    let rows = db.many(
        "SELECT kind,spec,profile,status,result FROM task WHERE run=? ORDER BY rowid",
        [id],
    )?;
    let writing = rows
        .iter()
        .find(|t| matches!(t.s("kind"), "main" | "propose") && t["status"] == "running")
        .map_or("", |t| suffix(t.s("result"), 2048));
    let mut tasks = Vec::new();
    for t in &rows[rows.len().saturating_sub(32)..] {
        let mut task =
            json!({"step":t["kind"],"agent":t.decode("profile")?["agent"],"status":t["status"]});
        let spec = t.decode("spec")?;
        for key in ["role", "goal"] {
            if let Some(text) = spec[key].as_str() {
                task[key] = json!(prefix(text, 300));
            }
        }
        tasks.push(task);
    }
    let tools: Vec<_> = db.many(
        "SELECT e.body,e.state FROM event e JOIN task t ON t.id=e.task
         WHERE e.conversation=? AND t.run=? AND e.kind='tool' ORDER BY e.seq DESC LIMIT 20",
        [cid, id],
    )?.iter().rev().map(|t| {
        json!({"tool":prefix(t.s("body"),200),"state":t["state"].as_str().unwrap_or("unknown")})
    }).collect();
    let added: Vec<_> = notes(db, cid)?
        .into_iter()
        .map(|n| prefix(n.s("body"), 1024).to_owned())
        .collect();
    let waiting: Vec<_> = db
        .many(
            "SELECT kind FROM approval WHERE run=? AND answer IS NULL",
            [id],
        )?
        .into_iter()
        .map(|mut a| a["kind"].take())
        .collect();
    Ok(
        json!({"status":run["status"],"request":prefix(run.s("goal"),4096),"added":added,"waiting":waiting,
        "tasks":tasks,"tools":tools,"writing":writing}),
    )
}

struct Aside<'a> {
    db: &'a Db,
    job: Value,
    profile: Value,
    meter: worker::Meter,
    end: Instant,
    last: f64,
    sent: bool,
}
impl Sink for Aside<'_> {
    fn tick(&mut self, force: bool) -> Result<()> {
        if force || now() - self.last >= 0.5 {
            self.last = now();
            require(Instant::now() < self.end, "timeout")?;
            require(
                self.db.execute(
                    "UPDATE aside SET heartbeat=? WHERE id=? AND token=? AND status='running'",
                    params![self.last, self.job.s("id"), self.job.s("token")],
                )? == 1,
                "stale",
            )?;
        }
        Ok(())
    }
    fn limits(&mut self, value: &Value) -> Result<()> {
        write(self.db, || {
            store::save_limits(self.db, self.profile.s("agent"), value)
        })
    }
    fn tokens(&mut self, value: Tokens) -> Result<()> {
        self.meter.record(self.db, &self.job, &self.profile, value)
    }
}
impl Aside<'_> {
    fn execute(&mut self) -> Result<String> {
        let run = self.db.opt(
            "SELECT settings FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1",
            [self.job.s("conversation")],
        )?;
        let settings = run.unwrap_or_default().decode("settings")?;
        let path = git::target(
            Path::new(self.job.s("path")),
            settings["target"].as_str().unwrap_or("."),
        )?;
        let agent = self.profile.s("agent");
        if providers::capabilities(agent).forkable {
            let key = json!([agent, path]).to_string();
            let sessions = self.job.decode("sessions")?;
            let id = sessions.s(&key);
            if !id.is_empty() {
                match self.attempt(&path, id) {
                    Err(Problem("resume" | "provider" | "interrupted")) if !self.sent => (),
                    result => return result,
                }
            }
        }
        self.attempt(&path, "")
    }
    fn attempt(&mut self, path: &Path, session: &str) -> Result<String> {
        self.tick(true)?;
        let agent = self.profile.s("agent");
        let mux = self.job.decode("mux")?;
        let routes = observer::routes(agent, mux[0].as_str().ok_or(Problem("mux"))?)?;
        let mut client = Session::new(
            agent,
            path,
            Options {
                profile: self.profile.clone(),
                session: session.to_owned(),
                read_only: true,
                metered: true,
                fork: true,
                ..Default::default()
            },
        )?;
        let result = (|| {
            client.start(&routes, self)?;
            let cid = self.job.s("conversation");
            let turns = if session.is_empty() {
                prompt::history(self.db, cid, self.job.i("question"), "", false)?.0
            } else {
                vec![]
            };
            let context = json!({"progress":progress(self.db,cid)?,"turns":turns});
            self.tick(true)?;
            self.sent = true;
            client.prompt(
                &format!("{}{context}\n\n{}", rules::ASIDE, self.job.s("body")),
                self,
            )
        })();
        if result == Err(Problem("usage_limit")) {
            self.tick(true)?;
            write(self.db, || {
                worker::refused(self.db, &self.profile, client.resets)
            })?;
        }
        self.meter.save(self.db, &self.job, &self.profile)?;
        result
    }
}

pub(super) fn answer(db: &Db, key: &str, token: &str) -> Result<()> {
    let claim = uid();
    if token.is_empty()
        || db.execute(
            "UPDATE aside SET token=? WHERE id=? AND token=? AND status='running'",
            [&claim, key, token],
        )? != 1
    {
        return Ok(());
    }
    let result = (|| {
        let job = db.one(
            "SELECT a.*,e.body,c.sessions,c.project,p.path,p.mux FROM aside a JOIN event e ON e.seq=a.question
             JOIN conversation c ON c.id=a.conversation JOIN project p ON p.id=c.project WHERE a.id=?",
            [key],
        )?;
        Aside {
            db,
            profile: job.decode("profile")?,
            job,
            meter: Default::default(),
            end: Instant::now() + Duration::from_secs(300),
            last: 0.,
            sent: false,
        }
        .execute()
    })();
    write(db, || {
        if db.exists("SELECT 1 FROM aside WHERE id=? AND token=?", [key, &claim])? {
            match result {
                Ok(text) => finish(db, key, &text, false)?,
                Err(e) => finish(db, key, e.0, true)?,
            }
        }
        Ok(())
    })
}
