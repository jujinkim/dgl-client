//! Database fixtures only. No real provider, credentials, shell or user files.
use crate::{common::*, store};

pub fn profile(agent: &str) -> Value {
    json!({"agent":agent,"model":"fixture","effort":"high"})
}
pub fn settings() -> Value {
    json!({"main":profile("Codex"),"roles":{"builder":profile("Claude"),"reader":profile("Codex")},
        "orchestrate":true,"discuss":true,"native":false,"isolate":false,
        "autoPlan":false,"autoApply":false,"fallback":[]})
}

pub struct Fixture {
    pub db: Db,
    pub path: PathBuf,
    pub db_path: PathBuf,
    _temp: tempfile::TempDir,
}
impl Fixture {
    pub fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let db_path = temp.path().join("vibe.sqlite");
        let db = store::open_path(&db_path)?;
        let path = dunce::canonicalize(temp.path())?.join("프로젝트 with spaces");
        std::fs::create_dir(&path)?;
        db.execute("INSERT INTO project(id,name,path,settings,mux,generation) VALUES('p','Project',?,?,'[]','manager')",
            params![path_text(&path)?,settings().to_string()])?;
        for agent in ["Codex", "Claude"] {
            let details =
                json!({"agent":agent,"active":true,"login":true,"models":{"fixture":["high"]}});
            db.execute(
                "INSERT INTO agent_profile VALUES('p',?,?)",
                params![agent, details.to_string()],
            )?;
        }
        Ok(Self {
            db,
            path,
            db_path,
            _temp: temp,
        })
    }
    pub fn chat(&self, id: &str, mode: i64) -> Result<Value> {
        self.db.execute(
            "INSERT INTO conversation(id,project,name,orchestrate) VALUES(?,'p','Chat',?)",
            params![id, mode],
        )?;
        self.db.one("SELECT * FROM conversation WHERE id=?", [id])
    }
    pub fn fast_models(&self) -> Result<()> {
        self.db.execute(
            "UPDATE agent_profile SET details=json_set(details,'$.fastModels',json_array('fixture','missing'))",
            [],
        )?;
        Ok(())
    }
    /// The newest run of a chat. Without a time it is one of an older runner.
    pub fn finished(&self, chat: &str, id: &str, status: &str, ended: Option<f64>) -> Result<()> {
        self.db.execute(
            "INSERT INTO run(id,conversation,goal,settings,status) VALUES(?,?,'','{}',?)",
            [id, chat, status],
        )?;
        if ended.is_some() {
            self.db.execute(
                "INSERT INTO run_timing(run,ended) VALUES(?,?)",
                params![id, ended],
            )?;
        }
        Ok(())
    }
    pub fn project(&self) -> Result<Value> {
        self.db.one("SELECT * FROM project WHERE id='p'", [])
    }
    pub fn run(&self) -> Result<Value> {
        self.db
            .one("SELECT * FROM run ORDER BY rowid DESC LIMIT 1", [])
    }
    pub fn status(&self) -> Result<String> {
        self.db
            .scalar("SELECT status FROM run ORDER BY rowid DESC LIMIT 1", [])
    }
    pub fn pending(&self) -> Result<Value> {
        self.db
            .one("SELECT * FROM approval WHERE answer IS NULL", [])
    }
    pub fn count(&self, sql: &str) -> Result<i64> {
        self.db.scalar(sql, [])
    }
}
