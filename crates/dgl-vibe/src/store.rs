//! Shared v1 database. A single immediate transaction serializes admission, saves
//! and decisions from any number of independently connected clients.
use crate::common::*;
use rusqlite::{
    OpenFlags, OptionalExtension, Params, Row, Transaction, TransactionBehavior, types::ValueRef,
};

/// How long a request waits for another writer.
pub const PATIENCE: Duration = Duration::from_secs(8);

pub fn open() -> Result<Db> {
    private_dir(&ROOT)?;
    open_path(&ROOT.join("vibe.sqlite"))
}

pub fn open_path(path: &Path) -> Result<Db> {
    require(
        !path.symlink_metadata().is_ok_and(|m| linked(&m)),
        "storage",
    )?;
    // macOS's /var and /tmp can themselves be links. Pin the resolved parent,
    // keep SQLITE_OPEN_NOFOLLOW on the actual database and its sidecars.
    let path = dunce::canonicalize(path.parent().ok_or(Problem("storage"))?)?
        .join(path.file_name().ok_or(Problem("storage"))?);
    let db = Db::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(PATIENCE)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")?;
    db.set_prepared_statement_cache_capacity(64);
    write(&db, || {
        db.execute_batch(include_str!("schema.sql"))?;
        for (table, name, definition) in [
            ("conversation", "profile", "TEXT"),
            // Per-chat choices outlive provider sessions. Old workers know neither
            // the requested value nor the value confirmed for their turn.
            ("conversation", "fast", "TEXT DEFAULT '{}'"),
            ("task", "fastRequested", "INTEGER"),
            ("task", "fastApplied", "INTEGER"),
            ("task", "fastCooldown", "INTEGER NOT NULL DEFAULT 0"),
            ("event", "time", "REAL"),
            ("event", "agent", "TEXT"),
            ("task", "origin", "TEXT"),
            ("task", "crew", "INTEGER DEFAULT 0"),
            // The state of the folder that a task without a copy reported on.
            ("task", "basis", "TEXT DEFAULT ''"),
            ("task", "skipped", "TEXT DEFAULT ''"),
            // When the open turn last produced something, and when its CLI last
            // answered a request that has nothing to do with the turn.
            ("task", "heard", "REAL"),
            ("task", "replied", "REAL"),
            ("event", "exchange", "TEXT"),
            ("event", "model", "TEXT"),
            ("event", "state", "TEXT"),
            // The user's commit under a snapshot, the process that made the tree,
            // and when its automatic apply was last seen alive.
            ("workspace", "head", "TEXT DEFAULT ''"),
            ("workspace", "owner", "TEXT DEFAULT ''"),
            ("workspace", "pending", "REAL DEFAULT 0"),
            ("workspace", "reviewReason", "TEXT DEFAULT ''"),
            ("run", "reviewDeadline", "REAL"),
            ("approval", "deadline", "REAL"),
            // Beside the settings, because an older runner refuses fields that it does
            // not know and would drop them with its next save.
            ("project", "archiveDays", "INTEGER DEFAULT 0"),
            ("project", "archiveSince", "REAL"),
            ("project", "yoloCap", "TEXT DEFAULT ''"),
            ("conversation", "restored", "REAL"),
        ] {
            if !db.exists(
                "SELECT 1 FROM pragma_table_info(?) WHERE name=?",
                [table, name],
            )? {
                db.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {name} {definition}"
                ))?;
            }
        }
        db.execute_batch("CREATE INDEX IF NOT EXISTS event_conversation ON event(conversation,seq);
            CREATE INDEX IF NOT EXISTS task_run ON task(run);
            CREATE INDEX IF NOT EXISTS pending_approval ON approval(run,deadline) WHERE answer IS NULL;
            CREATE INDEX IF NOT EXISTS run_conversation ON run(conversation);
            CREATE INDEX IF NOT EXISTS aside_conversation ON aside(conversation);
            CREATE INDEX IF NOT EXISTS note_queue ON event(conversation) WHERE kind='note' AND state='queued';
            CREATE INDEX IF NOT EXISTS spend_time ON spend(time);
            CREATE INDEX IF NOT EXISTS spend_conversation ON spend(conversation);
            -- Also dates what an older runner on this host brings back.
            CREATE TRIGGER IF NOT EXISTS conversation_restored AFTER UPDATE OF archived ON conversation
            WHEN OLD.archived<>0 AND NEW.archived=0 BEGIN
                UPDATE conversation SET restored=(julianday('now')-2440587.5)*86400.0 WHERE id=NEW.id;
            END;
            -- A confirmed apply or an exact match in the original can come from
            -- another client, including an older runner. Wake only this round.
            -- Plan approvals have proposed tasks, never a queued dependent.
            CREATE TRIGGER IF NOT EXISTS resume_after_review AFTER UPDATE OF status ON workspace
            WHEN OLD.status='review' AND NEW.status='applied' BEGIN
                UPDATE run SET status='running',reviewDeadline=NULL
                WHERE id=(SELECT run FROM task WHERE id=NEW.task) AND status='waiting'
                AND reviewDeadline IS NOT NULL
                AND NOT EXISTS(SELECT 1 FROM approval a WHERE a.run=run.id AND a.answer IS NULL)
                AND EXISTS(SELECT 1 FROM task q JOIN task t ON t.id=NEW.task
                    JOIN json_each(q.spec,'$.depends') d ON d.value=json_extract(t.spec,'$.id')
                    WHERE q.run=run.id AND q.round=run.round AND q.round=t.round AND q.status='queued');
            END;")?;
        Ok(())
    })?;
    Ok(db)
}

pub fn write<T>(db: &Db, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let value = op()?;
    tx.commit()?;
    Ok(value)
}

/// Let every other process write during slow host work inside `write`. This commits
/// what the caller did so far, so call it only where that part stands on its own,
/// and check every row again afterwards.
pub fn unlocked<T>(db: &Db, op: impl FnOnce() -> Result<T>) -> Result<T> {
    if db.is_autocommit() {
        return op();
    }
    db.execute_batch("COMMIT")?;
    let result = op();
    let mut lock = db.execute_batch("BEGIN IMMEDIATE");
    for _ in 0..3 {
        if lock.is_ok() {
            break;
        }
        lock = db.execute_batch("BEGIN IMMEDIATE");
    }
    lock?;
    result
}

pub fn read<T>(db: &Db, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let tx = db.unchecked_transaction()?;
    let value = op()?;
    tx.commit()?;
    Ok(value)
}

pub(super) fn row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let stmt = row.as_ref();
    let mut fields = serde_json::Map::new();
    for i in 0..stmt.column_count() {
        let value = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => Value::from(n),
            ValueRef::Real(n) => Value::from(n),
            ValueRef::Text(_) => Value::String(row.get(i)?),
            ValueRef::Blob(_) => return Err(rusqlite::Error::InvalidQuery),
        };
        fields.insert(stmt.column_name(i)?.to_owned(), value);
    }
    Ok(Value::Object(fields))
}

pub trait DbExt {
    fn scalar<T: rusqlite::types::FromSql>(&self, sql: &str, args: impl Params) -> Result<T>;
    fn many(&self, sql: &str, args: impl Params) -> Result<Vec<Value>>;
    fn one(&self, sql: &str, args: impl Params) -> Result<Value>;
    fn opt(&self, sql: &str, args: impl Params) -> Result<Option<Value>>;
    fn exists(&self, sql: &str, args: impl Params) -> Result<bool>;
}
impl DbExt for Db {
    fn scalar<T: rusqlite::types::FromSql>(&self, sql: &str, args: impl Params) -> Result<T> {
        Ok(self
            .prepare_cached(sql)?
            .query_row(args, |row| row.get(0))?)
    }
    fn many(&self, sql: &str, args: impl Params) -> Result<Vec<Value>> {
        Ok(self
            .prepare_cached(sql)?
            .query_map(args, row)?
            .collect::<rusqlite::Result<_>>()?)
    }
    fn one(&self, sql: &str, args: impl Params) -> Result<Value> {
        Ok(self.prepare_cached(sql)?.query_row(args, row)?)
    }
    fn opt(&self, sql: &str, args: impl Params) -> Result<Option<Value>> {
        Ok(self.prepare_cached(sql)?.query_row(args, row).optional()?)
    }
    fn exists(&self, sql: &str, args: impl Params) -> Result<bool> {
        Ok(self.prepare_cached(sql)?.exists(args)?)
    }
}

// A null agent/model belongs to the task until a fallback freezes that attribution.
#[derive(Default)]
pub struct Event<'a> {
    pub profile: Option<&'a Value>,
    pub exchange: Option<Value>,
    pub state: Option<&'a str>,
}
impl Event<'_> {
    pub fn emit(&self, db: &Db, cid: &str, task: &str, kind: &str, body: &str) -> Result<i64> {
        let profile = self.profile.unwrap_or(&Value::Null);
        db.execute(
            "INSERT INTO event(conversation,task,kind,body,time,agent,model,exchange,state)
            VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                cid,
                task,
                kind,
                prefix(body, 131072),
                now(),
                profile["agent"].as_str(),
                profile["model"].as_str(),
                self.exchange.as_ref().map(Value::to_string),
                self.state
            ],
        )?;
        Ok(db.last_insert_rowid())
    }
}

pub fn event(db: &Db, cid: &str, task: &str, kind: &str, body: &str) -> Result<i64> {
    Event::default().emit(db, cid, task, kind, body)
}
pub fn close_tools(db: &Db, cid: &str, task: &str, state: Option<&str>) -> Result<()> {
    db.execute(
        "UPDATE event SET state=? WHERE conversation=? AND task=? AND state='running'",
        params![state, cid, task],
    )?;
    Ok(())
}
pub fn notes(db: &Db, cid: &str) -> Result<Vec<Value>> {
    db.many("SELECT seq,body,state FROM event WHERE conversation=?1 AND kind='note' AND seq>
        (SELECT coalesce(max(seq),0) FROM event WHERE conversation=?1 AND kind='user') ORDER BY seq",[cid])
}
pub fn mark_notes(db: &Db, cid: &str, state: &str, before: &[&str]) -> Result<()> {
    for n in notes(db, cid)? {
        if before.contains(&n.s("state")) {
            db.execute(
                "UPDATE event SET state=? WHERE seq=?",
                params![state, n.i("seq")],
            )?;
        }
    }
    Ok(())
}
// Old workers stored raw provider questions. Only a DGL form has this envelope.
pub fn question_form(item: &Value) -> Result<Option<crate::question::QuestionForm>> {
    if item["kind"] != "question" {
        return Ok(None);
    }
    let mut body = item.decode("body")?;
    if !body.exact(&["form"]) {
        return Ok(None);
    }
    let form: crate::question::QuestionForm = serde_json::from_value(body["form"].take())?;
    require(form.valid(), "protocol")?;
    Ok(Some(form))
}

/// Host wall clock: a client disconnect or a manager restart must not restart the wait.
pub const DECISION_SECONDS: f64 = 30. * 60.;

pub fn approval(db: &Db, run: &str, task: &str, kind: &str, body: &Value) -> Result<String> {
    let id = uid();
    db.execute(
        "INSERT INTO approval(id,run,task,kind,body,deadline) VALUES(?,?,?,?,?,?)",
        params![
            id,
            run,
            task,
            kind,
            body.to_string(),
            now() + DECISION_SECONDS
        ],
    )?;
    Ok(id)
}
pub fn overlaps(rows: &[Value], path: &Path) -> bool {
    if rows.is_empty() {
        return false;
    }
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    rows.iter().any(|row| {
        let used = Path::new(row.s("path"));
        let used = dunce::canonicalize(used).unwrap_or_else(|_| used.to_owned());
        path.starts_with(&used) || used.starts_with(&path)
    })
}
/// A task may write anywhere in its folder. The paths in its plan are a model's
/// promise, so they never allow a second writer in the same or a nested folder.
pub fn writers(db: &Db) -> Result<Vec<Value>> {
    db.many(
        "SELECT cwd AS path FROM task WHERE writer=1 AND status='running'",
        [],
    )
}
pub fn busy(db: &Db, path: &Path) -> Result<bool> {
    Ok(overlaps(&writers(db)?, path))
}

/// An automatic apply that has not been seen for this long lost its worker.
pub const INTEGRATION: f64 = 60.;
/// Finished work is on its way into this folder and goes before the next writer.
pub fn integrating(db: &Db, path: &Path) -> Result<bool> {
    let rows = db.many(
        "SELECT w.source AS path FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
         WHERE w.status='review' AND w.pending>=? AND r.status='running'",
        [now() - INTEGRATION],
    )?;
    Ok(overlaps(&rows, path))
}
/// Admission and fallback must give a pending integration the same priority.
pub fn writer_waits(db: &Db, path: &Path) -> Result<bool> {
    Ok(busy(db, path)? || integrating(db, path)?)
}
/// Changes with every apply. Whatever was read from the folder before is outdated.
pub fn epoch(db: &Db, source: &Path) -> Result<String> {
    Ok(db
        .opt(
            "SELECT digest FROM applied WHERE source=?",
            [path_text(source)?],
        )?
        .map_or_else(String::new, |row| row.s("digest").to_owned()))
}

pub fn blocked(db: &Db, agent: &str, model: &str) -> Result<f64> {
    let Some(row) = db.opt("SELECT blocked FROM quota WHERE agent=?", [agent])? else {
        return Ok(0.);
    };
    let held = row.decode("blocked")?;
    Ok(["", model]
        .into_iter()
        .filter_map(|key| held[key][0].as_f64())
        .filter(|n| *n > now())
        .fold(0., f64::max))
}
pub fn block(db: &Db, agent: &str, model: &str, resets: f64) -> Result<()> {
    let time = now();
    let until = if resets > 0. {
        resets.clamp(time + 60., time + 8. * 86400.)
    } else {
        time + 900.
    };
    let mut held = db
        .one("SELECT blocked FROM quota WHERE agent=?", [agent])?
        .decode("blocked")?;
    held[model] = json!([until, time]);
    db.execute(
        "UPDATE quota SET blocked=? WHERE agent=?",
        params![held.to_string(), agent],
    )?;
    Ok(())
}
pub fn save_limits(db: &Db, agent: &str, limits: &Value) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO quota(agent) VALUES(?)", [agent])?;
    let mut held = db
        .one("SELECT blocked FROM quota WHERE agent=?", [agent])?
        .decode("blocked")?;
    let time = now();
    held.as_object_mut()
        .ok_or(Problem("storage"))?
        .retain(|model, entry| {
            entry[0].as_f64().unwrap_or(0.) > time
                && (time - entry[1].as_f64().unwrap_or(0.) < 60.
                    || crate::providers::quota::exhausted(limits, model).is_some())
        });
    db.execute(
        "UPDATE quota SET limits=?,sampled=?,tried=?,blocked=? WHERE agent=?",
        params![limits.to_string(), time, time, held.to_string(), agent],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_fresh_quota_sample_only_clears_a_matching_expired_hold() -> Result<()> {
        let f = crate::test_support::Fixture::new()?;
        let db = &f.db;
        let limit = json!([{"scope":"pro","used":100.0}]);
        save_limits(db, "Agy", &limit)?;
        block(db, "Agy", "pro", now() + 3600.)?;
        assert!(blocked(db, "Agy", "pro")? > now());
        assert_eq!(blocked(db, "Agy", "basic")?, 0.);
        save_limits(db, "Agy", &json!([]))?;
        assert!(blocked(db, "Agy", "pro")? > now());
        let older = json!({"pro":[now()+3600.,now()-61.],"basic":[now()+3600.,now()-61.]});
        db.execute(
            "UPDATE quota SET blocked=? WHERE agent='Agy'",
            [older.to_string()],
        )?;
        save_limits(db, "Agy", &limit)?;
        assert!(blocked(db, "Agy", "pro")? > now());
        assert_eq!(blocked(db, "Agy", "basic")?, 0.);
        save_limits(db, "Agy", &json!([{"scope":"pro","used":10.0}]))?;
        assert_eq!(blocked(db, "Agy", "pro")?, 0.);
        Ok(())
    }

    #[test]
    fn unlocked_work_keeps_what_came_before_and_takes_the_lock_again() -> Result<()> {
        let f = crate::test_support::Fixture::new()?;
        let other = open_path(&f.db_path)?;
        let add = |db: &Db, id: &str| db.execute("INSERT INTO request(id) VALUES(?)", [id]);
        let result = write(&f.db, || {
            add(&f.db, "before")?;
            unlocked(&f.db, || {
                assert!(other.exists("SELECT 1 FROM request WHERE id='before'", [])?);
                write(&other, || Ok(add(&other, "meanwhile")?))
            })?;
            assert!(!f.db.is_autocommit());
            add(&f.db, "after")?;
            Err::<(), _>(Problem("stale"))
        });
        assert_eq!(result, Err(Problem("stale")));
        assert_eq!(f.count("SELECT count(*) FROM request")?, 2);
        assert!(!f.db.exists("SELECT 1 FROM request WHERE id='after'", [])?);
        // An error of the work itself still leaves the caller under the lock.
        write(&f.db, || {
            let failed = unlocked(&f.db, || Err::<(), _>(Problem("git")));
            assert_eq!(failed, Err(Problem("git")));
            assert!(!f.db.is_autocommit());
            Ok(())
        })?;
        assert_eq!(unlocked(&f.db, || Ok(f.db.is_autocommit())), Ok(true));
        Ok(())
    }

    #[test]
    fn a_writer_owns_its_folder_and_every_folder_inside_and_around_it() -> Result<()> {
        let f = crate::test_support::Fixture::new()?;
        let used = f.path.join("a/b");
        std::fs::create_dir_all(&used)?;
        std::fs::create_dir(f.path.join("a/bc"))?;
        f.db.execute(
            "INSERT INTO task(id,status,writer,cwd) VALUES('t','running',1,?)",
            [path_text(&used)?],
        )?;
        for (path, blocked) in [
            ("a/b", true),
            ("a", true),
            ("", true),
            ("a/b/new", true),
            ("a/bc", false),
        ] {
            assert_eq!(busy(&f.db, &f.path.join(path))?, blocked, "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&used, f.path.join("alias"))?;
            assert!(busy(&f.db, &f.path.join("alias"))?);
        }
        f.db.execute("UPDATE task SET writer=0", [])?;
        assert!(!busy(&f.db, &used)?);
        Ok(())
    }

    #[test]
    fn fast_cooldown_defaults_to_false_for_existing_tasks() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("vibe.sqlite");
        let db = Db::open(&path)?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch(
            "ALTER TABLE task ADD COLUMN fastRequested INTEGER;
             ALTER TABLE task ADD COLUMN fastApplied INTEGER;
             INSERT INTO task(id,fastRequested,fastApplied) VALUES('old',1,0);",
        )?;
        drop(db);
        let migrated = open_path(&path)?;
        assert_eq!(
            migrated.one(
                "SELECT fastRequested,fastApplied,fastCooldown FROM task",
                []
            )?,
            json!({"fastRequested":1,"fastApplied":0,"fastCooldown":0})
        );
        Ok(())
    }

    #[test]
    fn migrate_v1_in_place_under_concurrent_opens() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("vibe.sqlite");
        {
            let db = Db::open(&path).unwrap();
            db.execute_batch(include_str!("schema.sql")).unwrap();
            db.execute_batch(
                "INSERT INTO project(id,settings) VALUES('p','{\"main\":null}');
                INSERT INTO conversation(id,project,revision) VALUES('c','p',3);
                INSERT INTO conversation(id,project,archived,revision) VALUES('d','p',1,4);
                INSERT INTO event(conversation,kind,body) VALUES('c','user','existing');",
            )
            .unwrap();
        }
        let db = open_path(&path).unwrap();
        assert_eq!(
            db.scalar::<String>("SELECT fast FROM conversation WHERE id='c'", [])
                .unwrap(),
            "{}"
        );
        assert!(
            !db.exists("SELECT fastRequested,fastApplied FROM task", [])
                .unwrap()
        );
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let db = open_path(&path).unwrap();
                    assert_eq!(
                        db.one("SELECT body,state,agent,model,time,exchange FROM event", [])
                            .unwrap()["body"],
                        "existing"
                    );
                    assert!(db.exists("SELECT profile FROM conversation", []).unwrap());
                    assert!(!db.exists("SELECT origin,crew FROM task", []).unwrap());
                });
            }
        });
        assert_eq!(
            write(&db, || {
                event(&db, "c", "", "user", "rollback")?;
                Err::<(), _>(Problem("stale"))
            }),
            Err(Problem("stale"))
        );
        assert_eq!(event(&db, "c", "", "user", "new").unwrap(), 2);
        // Existing chats and settings stay as they are, and nothing is turned on.
        let project = db.one("SELECT * FROM project", []).unwrap();
        assert_eq!(project["settings"], r#"{"main":null}"#);
        assert_eq!(project["archiveDays"], 0);
        assert!(project["archiveSince"].is_null());
        let chats = || {
            db.many(
                "SELECT archived,revision,restored FROM conversation ORDER BY id",
                [],
            )
            .unwrap()
        };
        assert_eq!(
            chats(),
            [
                json!({"archived":0,"revision":3,"restored":null}),
                json!({"archived":1,"revision":4,"restored":null})
            ]
        );
        // An older runner has the same statements, but does not know the column.
        let toggle = || {
            db.execute("UPDATE conversation SET archived=1-archived", [])
                .unwrap()
        };
        let before = now() - 1.;
        assert_eq!(toggle(), 2);
        assert!(chats()[0]["restored"].is_null());
        let restored = chats()[1].f("restored");
        assert!(restored >= before && restored <= now() + 1.);
        toggle();
        assert_eq!(chats()[1].f("restored"), restored);
        assert!(chats()[0].f("restored") >= before);
        db.execute("DELETE FROM conversation WHERE id='c'", [])
            .unwrap();
        assert!(!db.exists("SELECT 1 FROM event", []).unwrap());
    }
}
