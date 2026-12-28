//! The server identity and the manager generation protect separate boundaries.
//! Never attach to, replace or close a session solely because its name matches.
use super::*;
use crate::{observer, process};
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Child, Command};
use std::thread;

fn command(mux: &[String]) -> Result<Command> {
    let (exe, args) = mux.split_first().ok_or(Problem("mux"))?;
    let mut cmd = Command::new(exe);
    cmd.args(args);
    Ok(cmd)
}

fn numeric(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}
fn session_id(id: &str) -> bool {
    id.strip_prefix('$').is_some_and(numeric)
}

fn inventory(mux: &[String]) -> Result<BTreeMap<String, String>> {
    let out = process::run(
        command(mux)?.args([
            "list-sessions",
            "-F",
            "#{session_id}|#{session_name}|#{session_created}",
        ]),
        None,
        5,
        1024 * 1024,
    )?;
    let mut records = BTreeMap::new();
    if out.code != Some(0) {
        let error = String::from_utf8_lossy(&out.stderr);
        require(
            out.code == Some(1)
                && [
                    "no server running",
                    "no sessions",
                    "No such file or directory",
                    "no current target",
                ]
                .iter()
                .any(|s| error.contains(s)),
            "mux",
        )?;
        return Ok(records);
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut fields = line.split('|');
        if let (Some(sid), Some(name), Some(time), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
            && session_id(sid)
            && numeric(time)
        {
            records.insert(name.to_owned(), format!("{sid}:{time}"));
        }
    }
    Ok(records)
}
pub(super) fn active(db: &Db) -> Result<BTreeSet<String>> {
    Ok(db
        .many(
            "SELECT c.project FROM conversation c JOIN run r ON c.id=r.conversation
        WHERE r.status IN ('running','waiting','stopping') UNION
        SELECT c.project FROM conversation c JOIN aside a ON c.id=a.conversation
        WHERE a.status IN ('queued','running')",
            [],
        )?
        .iter()
        .map(|r| r.s("project").to_owned())
        .collect())
}
pub(super) fn ensure(db: &Db, key: &str, mux: &[String]) -> Result<()> {
    require(valid_id(key), "owner")?;
    let name = format!("dgl-vibe-{key}");
    write(db, || {
        let project = db.one("SELECT * FROM project WHERE id=?", [key])?;
        let old: Vec<String> = serde_json::from_str(project.s("mux"))?;
        if let Some(current) = inventory(&old)?.get(&name) {
            return require(
                !project.s("generation").is_empty()
                    && current == project.s("server")
                    && now() - project.f("heartbeat") < 90.,
                "owner",
            );
        }
        if old != mux {
            require(!inventory(mux)?.contains_key(&name), "owner")?;
        }
        let generation = uid();
        let launch = observer::manager_command(key, &generation)?;
        let out = process::run(
            command(mux)?.args([
                "new-session",
                "-d",
                "-s",
                &name,
                "-c",
                path_text(&ROOT)?,
                &launch,
            ]),
            None,
            8,
            65536,
        )?;
        require(out.code == Some(0), "mux")?;
        let server = inventory(mux)?.remove(&name).ok_or(Problem("mux"))?;
        db.execute(
            "UPDATE project SET generation=?,server=?,heartbeat=?,mux=? WHERE id=?",
            params![generation, server, now(), serde_json::to_string(mux)?, key],
        )?;
        Ok(())
    })
}

pub fn manage(key: &str, generation: &str, python: &str) -> Result<()> {
    let db = store::open()?;
    // new-session may launch us before the creating transaction commits.
    let project = write(&db, || {
        db.one(
            "SELECT * FROM project WHERE id=? AND generation=?",
            [key, generation],
        )
    })?;
    let mux: Vec<String> = serde_json::from_str(project.s("mux"))?;
    let server = inventory(&mux)?.remove(&format!("dgl-vibe-{key}"));
    require(server.as_deref() == Some(project.s("server")), "owner")?;
    let executable = std::env::current_exe()?;
    let mut idle = Instant::now();
    let mut children: Vec<(String, Child)> = Vec::new();
    loop {
        for i in (0..children.len()).rev() {
            if children[i].1.try_wait()?.is_some() {
                let (task, _finished) = children.swap_remove(i);
                jobs::interrupted(&db, &task)?;
            }
        }
        let (busy, claim) = jobs::schedule(&db, key, generation)?;
        if busy || !children.is_empty() {
            idle = Instant::now();
        }
        if let Some(claim) = claim {
            let mut cmd = Command::new(&executable);
            cmd.env("DGL_VIBE_PYTHON", python)
                .args(["worker", &claim.task, &claim.token]);
            match process::quiet(&mut cmd).spawn() {
                Ok(child) => children.push((claim.task, child)),
                Err(_) => jobs::interrupted(&db, &claim.task)?,
            }
            continue;
        }
        if idle.elapsed() >= Duration::from_secs(15 * 60)
            && write(&db, || {
                if active(&db)?.contains(key) {
                    return Ok(false);
                }
                // Only exit our own pane. Never kill a session.
                db.execute(
                    "UPDATE project SET generation='',server='' WHERE id=? AND generation=?",
                    [key, generation],
                )?;
                Ok(true)
            })?
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(if busy { 300 } else { 1000 }));
    }
}

pub(super) fn folder(value: &Value) -> Result<PathBuf> {
    let text = label(value, 4096)?;
    let path = Path::new(text);
    let path = path
        .strip_prefix("~")
        .map_or_else(|_| path.to_owned(), |p| HOME.join(p));
    require(path.is_absolute() && path.is_dir(), "path")?;
    Ok(dunce::canonicalize(path)?)
}

fn printable(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c == ' ' || (!c.is_control() && !c.is_whitespace()))
}

pub(super) fn session_folder(mux: &[String], target: &Value) -> Result<Value> {
    let sid = target.s("session");
    let name = target.s("name");
    require(
        session_id(sid) && printable(name) && !name.strip_prefix("dgl-vibe-").is_some_and(valid_id),
        "stale",
    )?;
    let mut cmd = command(mux)?;
    #[cfg(unix)]
    cmd.arg("-u");
    let target = if cfg!(windows) {
        sid.to_owned()
    } else {
        format!("{sid}:")
    };
    let fmt = "#{session_id}\t#{session_name}\t#{pane_pid}:#{session_created}:#{pane_id}\t#{pane_current_path}";
    let out = process::run(
        cmd.args(["display-message", "-p", "-t", &target, fmt]),
        None,
        5,
        65536,
    )
    .map_err(|_| Problem("stale"))?;
    require(out.code == Some(0), "stale")?;
    let data = std::str::from_utf8(&out.stdout).map_err(|_| Problem("stale"))?;
    let line = data.strip_suffix('\n').unwrap_or(data);
    #[cfg(windows)]
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut fields = line.splitn(4, '\t');
    require(
        fields.next() == Some(sid) && fields.next() == Some(name),
        "stale",
    )?;
    let token = fields.next().ok_or(Problem("stale"))?;
    let mut parts = token.split(':');
    require(
        parts.next().is_some_and(numeric)
            && parts.next().is_some_and(numeric)
            && parts
                .next()
                .and_then(|p| p.strip_prefix('%'))
                .is_some_and(numeric)
            && parts.next().is_none(),
        "stale",
    )?;
    let path = fields.next().ok_or(Problem("stale"))?;
    require(
        Path::new(path).is_absolute() && printable(path) && path.trim_end() == path,
        "path",
    )?;
    let cwd = folder(&json!(path))?;
    let root = git::text(&cwd, &["rev-parse", "--show-toplevel"])
        .and_then(|p| folder(&json!(p)))
        .ok()
        .filter(|top| cwd.starts_with(top))
        .unwrap_or_default();
    Ok(json!({"path":cwd,"tmux":{"session":sid,"name":name,"token":token,"root":root}}))
}

pub(super) fn folders(q: &Value) -> Result<Value> {
    require(q.only(&["op", "id", "path", "page"]), "invalid")?;
    let page = q
        .get("page")
        .map_or(Some(0), Value::as_u64)
        .filter(|v| *v <= u32::MAX as u64)
        .ok_or(Problem("invalid"))?;
    let dir = if q.get("path").is_none() || q["path"] == "" {
        folder(&json!("~"))?
    } else {
        folder(&q["path"])?
    };
    let mut names = Vec::new();
    for entry in dir.read_dir()?.flatten() {
        if let Ok(name) = entry.file_name().into_string()
            && printable(&name)
            && name.trim_end() == name
            && path_text(&entry.path())?.chars().count() <= 4096
            && entry.path().is_dir()
        {
            names.push(name);
        }
    }
    names.sort_by_cached_key(|name| (name.starts_with('.'), name.to_lowercase(), name.clone()));
    let start = (page as usize).saturating_mul(100);
    let more = names.len() > start.saturating_add(100);
    let entries = names
        .into_iter()
        .skip(start)
        .take(100)
        .map(|name| json!({"name":name,"path":dir.join(&name)}))
        .collect::<Vec<_>>();
    Ok(
        json!({"installed":true,"path":dir,"parent":dir.parent().unwrap_or(Path::new("")),"page":page,"more":more,"entries":entries}),
    )
}
