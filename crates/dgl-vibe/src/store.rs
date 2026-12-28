//! Shared v1 database. A single immediate transaction serializes admission, saves
//! and decisions from any number of independently connected clients.
use crate::common::*;
use rusqlite::{
    OpenFlags, OptionalExtension, Params, Row, Transaction, TransactionBehavior, types::ValueRef,
};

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
    db.busy_timeout(Duration::from_secs(8))?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")?;
    db.set_prepared_statement_cache_capacity(64);
    write(&db, || {
        db.execute_batch(include_str!("schema.sql"))?;
        for (table, name, definition) in [
            ("conversation", "profile", "TEXT"),
            ("event", "time", "REAL"),
            ("event", "agent", "TEXT"),
            ("task", "origin", "TEXT"),
            ("task", "crew", "INTEGER DEFAULT 0"),
            ("event", "exchange", "TEXT"),
            ("event", "model", "TEXT"),
            ("event", "state", "TEXT"),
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
            CREATE INDEX IF NOT EXISTS run_conversation ON run(conversation);
            CREATE INDEX IF NOT EXISTS aside_conversation ON aside(conversation);
            CREATE INDEX IF NOT EXISTS note_queue ON event(conversation) WHERE kind='note' AND state='queued';
            CREATE INDEX IF NOT EXISTS spend_time ON spend(time);
            CREATE INDEX IF NOT EXISTS spend_conversation ON spend(conversation);")?;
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
pub fn approval(db: &Db, run: &str, task: &str, kind: &str, body: &Value) -> Result<String> {
    let id = uid();
    db.execute(
        "INSERT INTO approval(id,run,task,kind,body) VALUES(?,?,?,?,?)",
        params![id, run, task, kind, body.to_string()],
    )?;
    Ok(id)
}
pub fn busy(db: &Db, path: &Path) -> Result<bool> {
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    for row in db.many(
        "SELECT cwd FROM task WHERE writer=1 AND status='running'",
        [],
    )? {
        let cwd = Path::new(row.s("cwd"));
        let cwd = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned());
        if path.starts_with(&cwd) || cwd.starts_with(&path) {
            return Ok(true);
        }
    }
    Ok(false)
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
    fn migrate_v1_in_place_under_concurrent_opens() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("vibe.sqlite");
        {
            let db = Db::open(&path).unwrap();
            db.execute_batch(include_str!("schema.sql")).unwrap();
            db.execute_batch(
                "INSERT INTO project(id) VALUES('p');
                INSERT INTO conversation(id,project) VALUES('c','p');
                INSERT INTO event(conversation,kind,body) VALUES('c','user','existing');",
            )
            .unwrap();
        }
        let db = open_path(&path).unwrap();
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
        db.execute("DELETE FROM conversation WHERE id='c'", [])
            .unwrap();
        assert!(!db.exists("SELECT 1 FROM event", []).unwrap());
    }
}
