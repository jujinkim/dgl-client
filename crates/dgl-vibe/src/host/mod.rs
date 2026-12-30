//! Line-delimited client protocol, shared by local and SSH sessions.
mod archive;
mod discovery;
mod mutation;
mod mux;
mod reflect;
mod snapshot;

use crate::{common::*, editor, git, jobs, store};
pub use mux::manage;
use std::io::{self, BufRead, Read, Write};

fn context(db: &Db, q: &Value) -> Result<(Value, Value)> {
    let project = db.one("SELECT * FROM project WHERE id=?", [q.required("project")?])?;
    let chat = if q.s("conversation").is_empty() {
        Value::Null
    } else {
        db.one(
            "SELECT * FROM conversation WHERE project=? AND id=?",
            [project.s("id"), q.s("conversation")],
        )?
    };
    Ok((project, chat))
}
fn workspace(db: &Db, q: &Value) -> Result<Value> {
    db.one(
        "SELECT w.* FROM workspace w JOIN task t ON w.task=t.id JOIN run r ON t.run=r.id
        WHERE w.id=? AND r.conversation=?",
        [q.required("workspace")?, q.required("conversation")?],
    )
}

fn detail(db: &Db, q: &Value) -> Result<Value> {
    let (project, _) = context(db, q)?;
    let mut path = PathBuf::from(project.s("path"));
    let workspace_id = q.s("workspace");
    let target = q.s("target");
    if q["op"] == "file" {
        require(workspace_id.is_empty() && target.is_empty(), "path")?;
        return editor::browse(&path, q.required("name")?);
    }
    let mut work = None;
    if !workspace_id.is_empty() {
        let item = workspace(db, q)?;
        git::check_tree(&item)?;
        path = PathBuf::from(item.s("path"));
        work = Some(item);
    } else if !target.is_empty() {
        path = git::target(&path, target)?;
    }
    let name = if q["op"] == "diff" {
        let name = q.required("name")?;
        git::inside(&path, name)?;
        Some(name)
    } else {
        None
    };
    let mut info = if let Some(work) = work.as_ref().filter(|w| w["status"] == "review") {
        git::inspection(work, name)?
    } else if let Some(name) = name {
        require(
            git::names(&git::status(&path)?).any(|item| item == name),
            "stale",
        )?;
        if let Some(work) = work {
            require(
                digest(git::patch(&path, work.s("base"), None, false)?) == work.s("digest"),
                "conflict",
            )?;
        }
        let data = git::patch(&path, &git::head(&path), Some(name), false)?;
        git::diff_detail(name, &data)?
    } else {
        git::inspect(&path)?
    };
    info.merge(json!({"workspace":workspace_id,"target":target}));
    Ok(info)
}

fn selected(state: &Value) -> Option<&Value> {
    state["projects"]
        .list()
        .iter()
        .find(|p| p["id"] == state["project"])
}

#[derive(Default)]
struct Cache {
    project: String,
    at: Option<Instant>,
    info: Value,
}
impl Cache {
    fn info(&mut self, path: &str, op: &str) -> Value {
        if self.project != path
            || self
                .at
                .is_none_or(|at| at.elapsed() > Duration::from_secs(5))
            || matches!(op, "module" | "apply" | "git" | "save")
        {
            let dir = Path::new(path);
            let repo = git::repo(dir);
            let mut info = json!({"repo":repo});
            if repo
                && let Ok(status) = git::status(dir)
                && let Ok(branch) = git::text(dir, &["branch", "--show-current"])
            {
                info.merge(json!({"count":git::names(&status).count(),"branch":branch}));
            }
            self.project = path.to_owned();
            self.at = Some(Instant::now());
            self.info = info;
        }
        self.info.clone()
    }
}
fn handle(
    db: &Db,
    q: &mut Value,
    mux: &[String],
    session_mux: &[String],
    cache: &mut Cache,
) -> Result<Value> {
    let op = q.required("op")?.to_owned();
    let op = op.as_str();
    let mut extra = json!({});
    match op {
        "folders" => return mux::folders(q),
        "sessionFolder" => {
            require(q.only(&["op", "id", "session", "name"]), "invalid")?;
            let mut folder = mux::session_folder(session_mux, q)?;
            folder.merge(json!({"installed":true,"page":0,"entries":[]}));
            return Ok(folder);
        }
        "importSession" => {
            require(
                q.exact(&["op", "id", "tmux", "cwd", "path", "confirmed"]) && q.flag("confirmed"),
                "invalid",
            )?;
            let live = mux::session_folder(session_mux, &q["tmux"])?;
            require(
                q["tmux"] == live["tmux"]
                    && q["cwd"] == live["path"]
                    && !q.s("path").is_empty()
                    && (q["path"] == live["path"] || q["path"] == live["tmux"]["root"]),
                "stale",
            )?;
        }
        "references" => {
            require(q.only(&["op", "id", "project"]), "invalid")?;
            let (p, _) = context(db, q)?;
            let mut out = editor::references(Path::new(p.s("path")))?;
            out.merge(json!({"installed":true,"project":p["id"]}));
            return Ok(out);
        }
        "archivedChats" => {
            require(q.only(&["op", "id", "project"]), "invalid")?;
            return store::read(db, || {
                let (p, _) = context(db, q)?;
                let mut out = json!({"installed":true,"project":p["id"]});
                out["conversations"] = Value::Array(snapshot::chats(db, p.s("id"), true)?);
                Ok(out)
            });
        }
        "homeOlder" => return snapshot::home_page(db, q.i("before")),
        "homeBody" => return snapshot::home_bodies(db, &q["seqs"]),
        "questions" => {
            return store::read(db, || {
                let mut out = json!({"installed":true});
                out["projects"] = Value::Array(db.many("SELECT id,name FROM project", [])?);
                out["summaries"] = Value::Array(snapshot::summaries(db)?);
                Ok(out)
            });
        }
        _ => (),
    }
    match op {
        "file" | "diff" | "git" => extra["detail"] = detail(db, q)?,
        "snapshot" | "usage" => (),
        _ => {
            match mutation::mutation(db, q, mux) {
                Ok(result) => q.merge(result),
                Err(Problem("changed")) if op == "save" => extra["error"] = json!("changed"),
                Err(e) => return Err(e),
            }
            if matches!(op, "apply" | "module" | "save") {
                let (p, _) = context(db, q)?;
                let root = Path::new(p.s("path"));
                if op == "save" {
                    let name = q.required("name")?;
                    let latest = editor::document(root, name)?;
                    if q["saved"] != latest["revision"] {
                        extra["error"] = json!("changed");
                    }
                    let mut detail = editor::browse(root, editor::parent(name))?;
                    detail["document"] = latest;
                    extra["detail"] = detail;
                } else {
                    extra["detail"] = git::inspect(root)?;
                }
            }
        }
    }
    let mut recover = mux::active(db)?;
    if matches!(op, "register" | "importSession") {
        recover.insert(q.s("project").to_owned());
    }
    for key in recover {
        if mux::ensure(db, &key, mux).is_err() && q["project"] == key {
            extra["error"] = json!("owner");
        }
    }
    let mut state = store::read(db, || snapshot::snapshot(db, q))?;
    state.merge(extra);
    if !q.flag("summary")
        && let Some(project) = selected(&state)
    {
        state["git"] = cache.info(project.s("path"), op);
    }
    Ok(state)
}

struct Client {
    db: Db,
    mux: Vec<String>,
    session_mux: Vec<String>,
    cache: Cache,
    monitor: discovery::Monitor,
}
impl Client {
    fn reply(&mut self, line: &[u8]) -> String {
        let mut receipt = json!({});
        let result = (|| {
            require(line.len() <= 1024 * 1024, "large")?;
            let mut q = crate::providers::parse(line).map_err(|_| Problem("invalid"))?;
            if q.get("id").is_some() {
                require(valid_id(q.s("id")), "invalid")?;
                receipt["requestId"] = q["id"].clone();
            }
            let discover = q.as_object_mut().unwrap().remove("discover") == Some(Value::Bool(true))
                && q.get("id").is_some();
            self.monitor.collect(&self.db, &q)?;
            let mut state = handle(
                &self.db,
                &mut q,
                &self.mux,
                &self.session_mux,
                &mut self.cache,
            )?;
            self.monitor
                .start(&self.db, &mut state, &q, &self.mux[0], discover)?;
            state.merge(receipt.clone());
            let out = state.to_string();
            require(out.len() < 4 * 1024 * 1024 - 32, "large")?;
            Ok(out)
        })();
        result.unwrap_or_else(|e: Problem| {
            receipt.merge(json!({"installed":true,"error":e.0}));
            receipt.to_string()
        })
    }
}

pub fn serve(mux: Vec<String>, session_mux: Vec<String>) -> Result<()> {
    require(!mux.is_empty(), "mux")?;
    let db = store::open()?;
    db.execute(
        "DELETE FROM spend WHERE time<? AND conversation NOT IN (SELECT id FROM conversation)",
        [now() - snapshot::WEEK],
    )?;
    let mut keeper = archive::Keeper::default();
    keeper.tick(&db);
    let mut watch = reflect::Watch::default();
    watch.tick(&db, None);
    let mut client = Client {
        db,
        mux,
        session_mux,
        cache: Cache::default(),
        monitor: discovery::Monitor::default(),
    };
    let result = converse(&mut client, &mut watch, &mut keeper);
    // Also after a broken pipe. The client may be back before the next look ends.
    watch.close(&client.db);
    result
}
fn converse(
    client: &mut Client,
    watch: &mut reflect::Watch,
    keeper: &mut archive::Keeper,
) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    writeln!(output, "\x1e{{\"installed\":true}}")?;
    output.flush()?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if input
            .by_ref()
            .take(1024 * 1024 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() > 1024 * 1024 && !line.ends_with(b"\n") {
            input.skip_until(b'\n')?;
        }
        writeln!(output, "\x1e{}", client.reply(&line))?;
        output.flush()?;
        // After the reply, so that no request waits for it.
        watch.tick(&client.db, None);
        keeper.tick(&client.db);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
