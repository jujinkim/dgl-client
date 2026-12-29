//! A throwaway repository in the test's own temporary folder, driven by real Git.
use super::*;
use crate::{store, test_support::*};

pub struct Repo {
    pub f: Fixture,
    pub path: PathBuf,
}
impl Repo {
    pub fn new() -> Result<Self> {
        let f = Fixture::new()?;
        let path = f.path.clone();
        let repo = Self { f, path };
        repo.git(&["init", "-q", "-b", "main"])?;
        for (key, value) in [
            ("user.name", "fixture"),
            ("user.email", "fixture@localhost"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "none"),
            ("core.autocrlf", "false"),
            ("core.excludesFile", "none"),
        ] {
            repo.git(&["config", key, value])?;
        }
        repo.write(".gitignore", "ignored/\n*.log\n")?;
        for name in ["a.txt", "b.txt", "src/deep/한글 file.txt", "gone.txt"] {
            repo.write(name, &format!("{name}\n"))?;
        }
        repo.git(&["add", "-A"])?;
        repo.git(&["commit", "-qm", "base"])?;
        Ok(repo)
    }
    pub fn git(&self, args: &[&str]) -> Result<String> {
        text(&self.path, args)
    }
    pub fn write(&self, name: &str, text: &str) -> Result<()> {
        edit(&self.path, name, text)
    }
    pub fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path.join(name)).ok()
    }
    pub fn connect(&self) -> Result<Db> {
        store::open_path(&self.f.db_path)
    }
    /// What belongs to the user and must survive everything: the index byte for
    /// byte, every ref and its history, the current branch and all stashes.
    pub fn owned(&self) -> Result<Vec<String>> {
        Ok(vec![
            digest(fs::read(self.path.join(".git/index"))?),
            self.git(&["for-each-ref"])?,
            self.git(&["reflog"])?,
            self.git(&["stash", "list"])?,
            fs::read_to_string(self.path.join(".git/HEAD"))?,
        ])
    }
    /// A running task with an isolated copy, as the scheduler would admit it.
    pub fn copy(&self, task: &str, spec: Value) -> Result<Value> {
        let db = &self.f.db;
        if !db.exists("SELECT 1 FROM run", [])? {
            self.f.chat("c", 2)?;
            db.execute(
                "INSERT INTO run(id,conversation,settings,status,round) VALUES('r','c',?,'running',1)",
                [json!({"autoApply":true,"isolate":true}).to_string()],
            )?;
        }
        let from = snapshot(&self.path)?;
        db.execute(
            "INSERT INTO task(id,run,round,kind,status,spec,profile,token) VALUES(?,'r',1,'work','running',?,'{}','t')",
            params![task, spec.to_string()],
        )?;
        let path = allocate(db, task, &self.path, &from, "manager")?;
        db.execute(
            "UPDATE task SET cwd=?,heartbeat=? WHERE id=?",
            params![path_text(&path)?, now(), task],
        )?;
        open(db, task)
    }
    /// Finish the task and offer its result.
    pub fn seal(&self, work: &Value) -> Result<Value> {
        seal(&self.f.db, work)
    }
}

pub fn edit(root: &Path, name: &str, text: &str) -> Result<()> {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap())?;
    Ok(fs::write(path, text)?)
}
pub fn row(db: &Db, task: &str) -> Result<Value> {
    db.one("SELECT * FROM workspace WHERE task=?", [task])
}
/// The same steps as the worker before its first prompt.
pub fn open(db: &Db, task: &str) -> Result<Value> {
    let admin = create(&row(db, task)?)?;
    db.execute(
        "UPDATE workspace SET admin=?,status='working' WHERE task=?",
        [&admin, task],
    )?;
    row(db, task)
}
/// The same transaction as the worker after its last answer.
pub fn seal(db: &Db, work: &Value) -> Result<Value> {
    let task = work.s("task");
    write(db, || {
        review(db, work)?;
        db.execute("UPDATE task SET status='done' WHERE id=?", [task])?;
        Ok(())
    })?;
    row(db, task)
}
pub fn bring(db: &Db, work: &Value) -> Result<()> {
    write(db, || Ok(apply(db, work, work.s("digest"))))?
}
pub fn auto(db: &Db, work: &Value) -> Result<()> {
    write(db, || Ok(automatic(db, work, None)))?
}
