//! Side questions have separate claims. They cannot grant permissions, steer
//! the original session, or persist a replacement provider session.
use super::*;
use crate::providers::{Options, Session, Sink, quota::Tokens};

const QUESTION_PREVIEW: usize = 240;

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
            exchange: Some(json!({"question":prefix(item.s("body"),QUESTION_PREVIEW)})),
            state: failed.then_some("failed"),
        }
        .emit(db, item.s("conversation"), "", "reply", text)?;
    }
    Ok(())
}

// Keep the question and conclusion when an example or a log fills the middle.
fn excerpt(text: &str, limit: usize) -> String {
    if text.chars().nth(limit).is_none() {
        return text.to_owned();
    }
    let head = limit / 2;
    format!("{}…{}", prefix(text, head), suffix(text, limit - head - 1))
}

fn recent_exchanges(db: &Db, cid: &str, before: i64) -> Result<Vec<Value>> {
    // The v1 journal stores only a preview on each reply. The scheduler answers
    // one question per chat in FIFO order, so read the two successful streams
    // in that order. A queued question can predate the previous reply.
    const PAIRS: i64 = 8;
    let questions = db.many(
        "SELECT e.seq,e.body FROM aside a JOIN event e ON e.seq=a.question AND e.conversation=a.conversation
         WHERE a.conversation=? AND a.status='done' AND a.question<? ORDER BY a.question DESC LIMIT ?",
        params![cid, before, PAIRS],
    )?;
    let Some(oldest) = questions.last() else {
        return Ok(Vec::new());
    };
    let replies = db.many(
        "SELECT seq,body,exchange FROM event WHERE conversation=? AND kind='reply'
         AND coalesce(state,'')='' AND seq>? ORDER BY seq DESC LIMIT ?",
        params![cid, oldest.i("seq"), PAIRS],
    )?;
    let mut remaining = 12_288;
    let mut pairs = Vec::new();
    for (q, r) in questions.iter().zip(replies) {
        let preview = prefix(q.s("body"), QUESTION_PREVIEW);
        if r.i("seq") <= q.i("seq") || r.decode("exchange")?["question"] != preview {
            break;
        }
        let question = excerpt(q.s("body"), 2048);
        let answer = excerpt(r.s("body"), 4096);
        let size = question.chars().count() + answer.chars().count();
        if size > remaining {
            break;
        }
        remaining -= size;
        pairs.push(json!({"question":question,"answer":answer}));
    }
    pairs.reverse();
    Ok(pairs)
}

fn progress(db: &Db, cid: &str, follow_up: bool) -> Result<Value> {
    let Some(run) = db.opt(
        "SELECT * FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1",
        [cid],
    )?
    else {
        return Ok(json!({"status":"idle"}));
    };
    let id = run.s("id");
    let rows = db.many(
        "SELECT id,kind,spec,profile,status,heard,replied,coalesce(crew,0) crew,substr(result,-2048) result FROM task
         WHERE run=? ORDER BY rowid DESC LIMIT ?",
        params![id, if follow_up { 8 } else { 32 }],
    )?;
    let writing = rows
        .iter()
        .find(|t| matches!(t.s("kind"), "main" | "propose") && t["status"] == "running")
        .map_or("", |t| t.s("result"));
    let mut tasks = Vec::new();
    for t in rows.iter().rev() {
        let mut task =
            json!({"step":t["kind"],"agent":t.decode("profile")?["agent"],"status":t["status"]});
        let spec = t.decode("spec")?;
        for key in ["role", "goal"] {
            if let Some(text) = spec[key].as_str() {
                task[key] = json!(prefix(text, 300));
            }
        }
        if let Some(quiet) = quiet::observe(db, cid, t)? {
            task["silentSeconds"] = json!((now() - quiet.f("since")).max(0.) as u64);
            task["toolRunning"] = quiet["tool"].clone();
            task["cliResponds"] = quiet["alive"].clone();
        }
        tasks.push(task);
    }
    let tools: Vec<_> = db.many(
        "SELECT e.body,e.state FROM event e JOIN task t ON t.id=e.task
         WHERE e.conversation=? AND t.run=? AND e.kind='tool' ORDER BY e.seq DESC LIMIT ?",
        params![cid, id, if follow_up { 6 } else { 20 }],
    )?.iter().rev().map(|t| {
        json!({"tool":prefix(t.s("body"),200),"state":t["state"].as_str().unwrap_or("unknown")})
    }).collect();
    let added = notes(db, cid)?;
    let start = if follow_up {
        added.len().saturating_sub(4)
    } else {
        0
    };
    let added: Vec<_> = added[start..]
        .iter()
        .map(|n| excerpt(n.s("body"), if follow_up { 512 } else { 1024 }))
        .collect();
    let waiting: Vec<_> = db
        .many(
            "SELECT kind FROM approval WHERE run=? AND answer IS NULL",
            [id],
        )?
        .into_iter()
        .map(|mut a| a["kind"].take())
        .collect();
    let request = excerpt(run.s("goal"), if follow_up { 2048 } else { 4096 });
    let mut data = json!({"status":run["status"],"request":request,"added":added,"waiting":waiting,
        "tasks":tasks,"tools":tools,"writing":writing});
    if matches!(run.s("status"), "running" | "waiting") {
        let mut decision = wait::decision(db, &run)?;
        if decision.is_object() {
            decision["secondsRemaining"] =
                json!((decision.f("deadline") - now()).max(0.).ceil() as u64);
            data["timeout"] = decision;
        }
        data["changeReviews"] = Value::Array(wait::reviews(db, id)?);
        data["applying"] = json!(scheduler::pending_apply(db, id)?);
    }
    if follow_up
        && let Some(row) = db.opt(
            "SELECT e.body FROM event e JOIN task t ON t.id=e.task
             WHERE e.conversation=? AND t.run=? AND e.kind='assistant' ORDER BY e.seq DESC LIMIT 1",
            [cid, id],
        )?
    {
        data["answer"] = json!(excerpt(row.s("body"), 2048));
    }
    Ok(data)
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
        let btw = store::read(self.db, || {
            recent_exchanges(self.db, self.job.s("conversation"), self.job.i("question"))
        })?;
        let agent = self.profile.s("agent");
        if btw.is_empty() && providers::capabilities(agent).forkable {
            let key = json!([agent, path]).to_string();
            let sessions = self.job.decode("sessions")?;
            let id = sessions.s(&key);
            if !id.is_empty() {
                match self.attempt(&path, id, &btw) {
                    Err(Problem("resume" | "provider" | "interrupted")) if !self.sent => (),
                    result => return result,
                }
            }
        }
        self.attempt(&path, "", &btw)
    }
    fn attempt(&mut self, path: &Path, session: &str, btw: &[Value]) -> Result<String> {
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
                // With no source ID this requests an empty, non-persistent
                // session on Codex and Claude. Only the first question forks.
                fork: true,
                ..Default::default()
            },
        )?;
        let result = (|| {
            client.start(&routes, self)?;
            let cid = self.job.s("conversation");
            let context = store::read(self.db, || {
                let turns = if session.is_empty() && btw.is_empty() {
                    prompt::history(self.db, cid, self.job.i("question"), "", false)?.0
                } else {
                    vec![]
                };
                let progress = progress(self.db, cid, !btw.is_empty())?;
                Ok(json!({"btw":btw,"progress":progress,"turns":turns}))
            })?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    fn enqueue(f: &Fixture, chat: &Value, question: &str) -> Result<Value> {
        ask_aside(&f.db, &f.project()?, chat, &json!(question))?;
        f.db.one(
            "SELECT id,question FROM aside WHERE conversation=? ORDER BY question DESC LIMIT 1",
            [chat.s("id")],
        )
    }

    #[test]
    fn follow_up_distinguishes_a_manual_review_from_an_automatic_apply() -> Result<()> {
        let f = Fixture::new()?;
        f.chat("c", 1)?;
        let db = &f.db;
        db.execute_batch(
            r#"
            INSERT INTO run(id,conversation,status,settings,goal,round)
                VALUES('r','c','running','{"yolo":false}','goal',1);
            INSERT INTO task(id,run,round,kind,status,profile,spec) VALUES
                ('a','r',1,'work','done','{"agent":"Claude"}','{"id":"tabs","depends":[]}'),
                ('b','r',1,'work','queued','{"agent":"Codex"}','{"id":"test","depends":["tabs"]}');
            INSERT INTO workspace(id,task,status,reviewReason,path,pending)
                VALUES('copy','a','review','scope','PRIVATE',1);
        "#,
        )?;
        let p = progress(db, "c", true)?;
        assert_eq!(p["applying"], true);
        assert_eq!(p["changeReviews"], json!([]));
        db.execute("UPDATE workspace SET pending=0", [])?;
        db.execute(
            "UPDATE run SET status='waiting',reviewDeadline=?",
            [now() + 120.],
        )?;
        for follow in [false, true] {
            let p = progress(db, "c", follow)?;
            assert_eq!(p["waiting"], json!([]));
            assert_eq!(p["changeReviews"][0]["name"], "tabs");
            assert_eq!(p["changeReviews"][0]["reason"], "scope");
            assert_eq!(p["timeout"]["action"], "stop");
            assert!((1..=120).contains(&p["timeout"].i("secondsRemaining")));
            assert!(!p.to_string().contains("PRIVATE"));
        }
        Ok(())
    }

    #[test]
    fn a_side_question_gets_the_facts_about_a_silent_task() -> Result<()> {
        let f = Fixture::new()?;
        f.chat("c", 0)?;
        let db = &f.db;
        db.execute_batch(
            r#"
            INSERT INTO run(id,conversation,status,settings,goal) VALUES('r','c','running','{}','goal');
            INSERT INTO task(id,run,kind,status,profile,spec) VALUES
                ('a','r','main','running','{"agent":"Codex"}','{}');
        "#,
        )?;
        // An older runner did not measure. That is not the same as no silence.
        assert!(progress(db, "c", false)?["tasks"][0]["silentSeconds"].is_null());
        db.execute("UPDATE task SET heard=?", [now() - 700.])?;
        event(db, "c", "a", "tool", "cargo test")?;
        db.execute("UPDATE event SET state='running'", [])?;
        for (replied, responds) in [
            (None, json!(null)),
            (Some(now() - 100.), json!(true)),
            (Some(now() - 400.), json!(false)),
        ] {
            db.execute("UPDATE task SET replied=?", [replied])?;
            let task = progress(db, "c", true)?["tasks"][0].take();
            assert!((700..710).contains(&task.i("silentSeconds")));
            assert_eq!(task["toolRunning"], true);
            assert_eq!(task["cliResponds"], responds);
        }
        Ok(())
    }

    #[test]
    fn queued_questions_see_completed_pairs_even_when_their_previews_match() -> Result<()> {
        let f = Fixture::new()?;
        let db = &f.db;
        let chat = f.chat("c", 0)?;
        event(db, "c", "", "user", "main")?;
        let same = "질".repeat(240);
        let first = enqueue(&f, &chat, &format!("{same} A"))?;
        let failed = enqueue(&f, &chat, "skip this")?;
        let next = enqueue(&f, &chat, &format!("{same} B"))?;
        let last = enqueue(&f, &chat, "and then?")?;
        assert!(recent_exchanges(db, "c", last.i("question"))?.is_empty());
        finish(db, first.s("id"), "one", false)?;
        finish(db, failed.s("id"), "interrupted", true)?;
        let other = enqueue(&f, &f.chat("other", 0)?, "private")?;
        finish(db, other.s("id"), "other answer", false)?;
        finish(db, next.s("id"), "two", false)?;
        let reopened = store::open_path(&f.db_path)?;
        assert_eq!(
            recent_exchanges(&reopened, "c", last.i("question"))?,
            [
                json!({"question":format!("{same} A"),"answer":"one"}),
                json!({"question":format!("{same} B"),"answer":"two"}),
            ]
        );
        assert_eq!(
            prompt::history(db, "c", i64::MAX, "", true)?.0,
            [json!({"role":"user","text":"main"})]
        );
        Ok(())
    }

    #[test]
    fn recent_pairs_have_a_fixed_budget_and_keep_both_ends_of_long_text() -> Result<()> {
        let f = Fixture::new()?;
        let chat = f.chat("c", 0)?;
        for i in 0..10 {
            let item = enqueue(&f, &chat, &format!("q{i}"))?;
            finish(&f.db, item.s("id"), "answer", false)?;
        }
        let short = recent_exchanges(&f.db, "c", i64::MAX)?;
        assert_eq!(short.len(), 8);
        assert_eq!(short[0]["question"], "q2");
        assert_eq!(short[7]["question"], "q9");
        for i in 0..3 {
            let item = enqueue(&f, &chat, &format!("시작{} {i}?", "🦀".repeat(3000)))?;
            finish(
                &f.db,
                item.s("id"),
                &format!("답{} {i}!", "가".repeat(8000)),
                false,
            )?;
        }
        let long = recent_exchanges(&f.db, "c", i64::MAX)?;
        assert_eq!(long.len(), 2);
        for (i, pair) in long.iter().enumerate() {
            let (q, a) = (pair.s("question"), pair.s("answer"));
            assert_eq!((q.chars().count(), a.chars().count()), (2048, 4096));
            assert!(q.starts_with("시작") && q.ends_with(&format!("{}?", i + 1)));
            assert!(a.starts_with("답") && a.ends_with(&format!("{}!", i + 1)));
        }
        Ok(())
    }
}
