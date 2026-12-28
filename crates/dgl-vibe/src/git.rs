//! Host Git review. Diffs use a temporary index and object store. Never stage
//! into the user's index, commit, reset, switch branches or discard a tree.
use crate::{common::*, process, store::busy};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Component;
use std::process::Command;

pub fn inside(root: &Path, relative: &str) -> Result<PathBuf> {
    require(!relative.is_empty() && !relative.contains('\0'), "path")?;
    let root = dunce::canonicalize(root)?;
    let mut path = root.clone();
    for part in Path::new(relative).components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) if !name.eq_ignore_ascii_case(".git") => path.push(name),
            _ => return Err(Problem("path")),
        }
        match path.symlink_metadata() {
            Ok(_) => path = dunce::canonicalize(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(Problem("path")),
        }
        require(path.starts_with(&root), "path")?;
    }
    Ok(path)
}

struct Index {
    dir: tempfile::TempDir,
    alternate: PathBuf,
}
fn execute(
    path: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    index: Option<&Index>,
) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_LITERAL_PATHSPECS", "1");
    if let Some(idx) = index {
        cmd.env("GIT_INDEX_FILE", idx.dir.path().join("index"))
            .env("GIT_OBJECT_DIRECTORY", idx.dir.path().join("objects"))
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &idx.alternate);
    }
    let output = process::run(
        cmd.args(["-c", "core.fsmonitor=false", "-C"])
            .arg(path)
            .args(args),
        input,
        40,
        64 * 1024 * 1024,
    )
    .map_err(|_| Problem("git"))?;
    require(output.code == Some(0), "git")?;
    Ok(output.stdout)
}
fn git(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
    execute(path, args, None, None)
}
pub fn text(path: &Path, args: &[&str]) -> Result<String> {
    let data = git(path, args)?;
    Ok(std::str::from_utf8(&data)
        .map_err(|_| Problem("git"))?
        .trim_end_matches('\n')
        .to_owned())
}
pub fn repo(path: &Path) -> bool {
    text(path, &["rev-parse", "--show-toplevel"]).is_ok_and(|dir| {
        dunce::canonicalize(dir).is_ok_and(|p| dunce::canonicalize(path).is_ok_and(|cwd| p == cwd))
    })
}
pub fn head(path: &Path) -> String {
    text(path, &["rev-parse", "--verify", "HEAD"]).unwrap_or_default()
}
pub fn status(path: &Path) -> Result<Vec<u8>> {
    git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=none",
        ],
    )
}
fn records(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|b| *b == 0).filter(|r| !r.is_empty())
}
pub fn names(raw: &[u8]) -> impl Iterator<Item = String> + '_ {
    records(raw)
        .filter_map(|r| r.get(3..))
        .map(|s| String::from_utf8_lossy(s).into_owned())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<std::time::SystemTime>,
    length: u64,
    id: (u32, u64),
}
pub type Files = BTreeMap<String, Option<Stamp>>;

pub fn changed_files(path: &Path) -> Result<Files> {
    const LIMIT: usize = 50_000;
    let mut files = Files::new();
    let mut track = |name: String| {
        let stamp = path.join(&name).symlink_metadata().ok().map(|m| {
            #[cfg(unix)]
            let id = {
                use std::os::unix::fs::MetadataExt;
                (m.mode(), m.ino())
            };
            #[cfg(windows)]
            let id = {
                use std::os::windows::fs::MetadataExt;
                (m.file_attributes(), m.creation_time())
            };
            Stamp {
                modified: m.modified().ok(),
                length: m.len(),
                id,
            }
        });
        files.insert(name, stamp);
        files.len() < LIMIT
    };
    if repo(path) {
        for item in names(&status(path)?) {
            if !track(item) {
                break;
            }
        }
    } else {
        let mut folders = vec![path.to_owned()];
        'walk: while let Some(dir) = folders.pop() {
            let Ok(entries) = dir.read_dir() else {
                continue;
            };
            for entry in entries.flatten() {
                let item = entry.path();
                let Ok(info) = item.symlink_metadata() else {
                    continue;
                };
                if info.is_dir() {
                    if !linked(&info) && entry.file_name() != ".git" {
                        folders.push(item)
                    }
                } else {
                    let name = path_text(item.strip_prefix(path).map_err(|_| Problem("path"))?)?;
                    if !track(name.replace(std::path::MAIN_SEPARATOR, "/")) {
                        break 'walk;
                    }
                }
            }
        }
    }
    Ok(files)
}

fn committed(path: &Path, base: &str) -> Result<Vec<String>> {
    let current = head(path);
    if current == base || current.is_empty() || !repo(path) {
        return Ok(Vec::new());
    }
    let raw = if base.is_empty() {
        git(path, &["ls-tree", "-r", "-z", "--name-only", &current])?
    } else if text(path, &["merge-base", base, &current])? == base {
        git(
            path,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                base,
                &current,
                "--",
            ],
        )?
    } else {
        return Ok(Vec::new());
    };
    Ok(records(&raw)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect())
}
pub fn changes(path: &Path, before: &Files, base: &str) -> Result<Vec<String>> {
    let after = changed_files(path)?;
    let mut names: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect();
    names.extend(committed(path, base).unwrap_or_default());
    Ok(names.into_iter().collect())
}
pub fn in_scope(files: &[String], paths: &Value) -> bool {
    files.iter().all(|file| {
        paths
            .list()
            .iter()
            .filter_map(Value::as_str)
            .any(|scope| scope == "." || Path::new(file).starts_with(scope))
    })
}

pub fn modules(root: &Path) -> Result<Vec<Value>> {
    fn collect(root: &Path, path: &Path, depth: u8, result: &mut Vec<Value>) -> Result<()> {
        require(depth < 24, "git")?;
        if !path.join(".gitmodules").exists() {
            return Ok(());
        }
        let raw = git(path, &["ls-files", "-s", "-z"])?;
        let mut seen = HashSet::new();
        for entry in records(&raw).filter(|r| r.starts_with(b"160000 ")) {
            let row = std::str::from_utf8(entry).map_err(|_| Problem("git"))?;
            let (meta, name) = row.split_once('\t').ok_or(Problem("git"))?;
            if !seen.insert(name) {
                continue;
            }
            let child = inside(path, name)?;
            require(child == path.join(name) && child != path, "path")?;
            let mut fields = meta.split_whitespace().skip(1);
            let commit = fields.next().ok_or(Problem("git"))?;
            let stage = fields.next().ok_or(Problem("git"))?;
            let initialized = child.join(".git").exists() && repo(&child);
            let current = if initialized {
                head(&child)
            } else {
                String::new()
            };
            let dirty = initialized && !status(&child)?.is_empty();
            let relative = child.strip_prefix(root).map_err(|_| Problem("path"))?;
            result.push(json!({"path":path_text(relative)?.replace(std::path::MAIN_SEPARATOR,"/"),
                "commit":commit,"current":current,"initialized":initialized,"dirty":dirty,"conflict":stage!="0",
                "mismatch":!current.is_empty() && current!=commit,"parent":path,"name":name}));
            if initialized {
                collect(root, &child, depth + 1, result)?;
            }
        }
        Ok(())
    }
    let mut result = Vec::new();
    collect(root, root, 0, &mut result)?;
    Ok(result)
}
pub fn target(path: &Path, name: &str) -> Result<PathBuf> {
    if name == "." {
        return Ok(path.to_owned());
    }
    require(
        modules(path)?
            .iter()
            .any(|m| m["path"] == name && m.flag("initialized") && !m.flag("conflict")),
        "path",
    )?;
    inside(path, name)
}
pub fn submodule(path: &Path, target: &str, commit: &str, current: &str) -> Result<()> {
    let item = modules(path)?
        .into_iter()
        .find(|m| m["path"] == target)
        .ok_or(Problem("conflict"))?;
    require(
        item["commit"] == commit
            && item["current"] == current
            && !item.flag("dirty")
            && !item.flag("conflict"),
        "conflict",
    )?;
    let dir = Path::new(item.s("parent"));
    let name = item.s("name");
    let child = dir.join(name);
    if !item.flag("initialized") {
        require(
            !child.exists() || (child.is_dir() && child.read_dir()?.next().is_none()),
            "conflict",
        )?;
    }
    require(
        git(dir, &["ls-files", "-s", "-z", "--", name])?
            == format!("160000 {commit} 0\t{name}\0").as_bytes(),
        "conflict",
    )?;
    if item.flag("initialized") {
        require(
            head(&child) == current && status(&child)?.is_empty(),
            "conflict",
        )?;
    }
    git(
        dir,
        &["submodule", "update", "--init", "--checkout", "--", name],
    )?;
    require(head(&child) == commit, "conflict")
}
pub fn inspect(path: &Path) -> Result<Value> {
    if !repo(path) {
        return Ok(json!({"git":false,"files":[],"modules":[]}));
    }
    let raw = status(path)?;
    let base = head(path);
    let files: Vec<_> = names(&raw).take(500).collect();
    let mut stats = BTreeMap::new();
    if !files.is_empty() {
        for row in records(&patch(path, &base, None, true)?) {
            let mut columns = row.splitn(3, |b| *b == b'\t');
            let mut count = || {
                columns
                    .next()
                    .and_then(|v| std::str::from_utf8(v).ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            let pair = (count(), count());
            let file = columns.next().ok_or(Problem("git"))?;
            stats.insert(String::from_utf8_lossy(file).into_owned(), pair);
        }
    }
    let changes: Vec<_> = files
        .iter()
        .zip(records(&raw))
        .map(|(name, row)| {
            let code = std::str::from_utf8(&row[..2]).unwrap_or("").trim();
            let status = if matches!(code, "??" | "A") {
                "A"
            } else if code.contains('D') {
                "D"
            } else {
                "M"
            };
            let (added, removed) = stats.get(name).copied().unwrap_or_default();
            json!({"name":name,"status":status,"added":added,"removed":removed})
        })
        .collect();
    Ok(json!({"git":true,"base":base,"files":files,"changes":changes,"modules":modules(path)?}))
}

fn has_modules(path: &Path) -> Result<bool> {
    Ok(path.join(".gitmodules").exists()
        || records(&git(path, &["ls-files", "-s", "-z"])?).any(|s| s.starts_with(b"160000 ")))
}
pub fn isolatable(path: &Path) -> Result<bool> {
    Ok(repo(path) && !head(path).is_empty() && !has_modules(path)? && status(path)?.is_empty())
}
pub fn allocate(db: &Db, task: &str, source: &Path) -> Result<PathBuf> {
    let id = uid();
    let dir = ROOT.join("trees");
    let path = dir.join(&id);
    require(
        path.symlink_metadata().is_err() && !dir.symlink_metadata().is_ok_and(|m| linked(&m)),
        "conflict",
    )?;
    db.execute(
        "INSERT INTO workspace(id,task,source,path,base,status) VALUES(?,?,?,?,?,'creating')",
        params![
            id,
            task,
            path_text(source)?,
            path_text(&path)?,
            head(source)
        ],
    )?;
    Ok(path)
}
pub fn create(work: &Value) -> Result<String> {
    let source = Path::new(work.s("source"));
    let path = Path::new(work.s("path"));
    require(
        valid_id(work.s("id"))
            && path == ROOT.join("trees").join(work.s("id"))
            && isolatable(source)?
            && head(source) == work.s("base")
            && path.symlink_metadata().is_err(),
        "conflict",
    )?;
    private_dir(&ROOT.join("trees"))?;
    git(
        source,
        &[
            "worktree",
            "add",
            "--detach",
            work.s("path"),
            work.s("base"),
        ],
    )?;
    text(path, &["rev-parse", "--absolute-git-dir"])
}
pub fn check_tree(work: &Value) -> Result<()> {
    let path = Path::new(work.s("path"));
    let marker = path.join(".git");
    require(
        valid_id(work.s("id"))
            && path == ROOT.join("trees").join(work.s("id"))
            && dunce::canonicalize(path)? == path
            && marker.is_file()
            && !linked(&marker.symlink_metadata()?)
            && text(path, &["rev-parse", "--absolute-git-dir"])? == work.s("admin"),
        "conflict",
    )?;
    // Also verify Git's reverse pointer. A moved tree may have been copied back.
    let source = Path::new(work.s("source"));
    let admin = Path::new(work.s("admin"));
    let pointer = fs::read_to_string(admin.join("gitdir"))?;
    let common = |p: &Path| -> Result<PathBuf> {
        Ok(dunce::canonicalize(
            p.join(text(p, &["rev-parse", "--git-common-dir"])?),
        )?)
    };
    require(
        dunce::canonicalize(admin.join(pointer.trim_end_matches('\n')))? == marker
            && dunce::canonicalize(source)? == source
            && repo(source)
            && common(source)? == common(path)?
            && head(path) == work.s("base")
            && text(path, &["branch", "--show-current"])?.is_empty()
            && git(path, &["ls-files", "-u"])?.is_empty(),
        "conflict",
    )
}

pub fn patch(path: &Path, base: &str, name: Option<&str>, stats: bool) -> Result<Vec<u8>> {
    private_dir(&ROOT)?;
    let dir = tempfile::tempdir_in(&*ROOT)?;
    fs::create_dir(dir.path().join("objects"))?;
    let alternate =
        dunce::canonicalize(path.join(text(path, &["rev-parse", "--git-path", "objects"])?))?;
    let index = Index { dir, alternate };
    let run = |args: &[&str]| execute(path, args, None, Some(&index));
    run(&["read-tree", if base.is_empty() { "--empty" } else { base }])?;
    let target = name.unwrap_or(".");
    run(&["add", "-A", "--", target])?;
    let mut args = vec![
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
    ];
    if stats {
        args.extend(["--numstat", "-z"]);
    } else {
        args.push("--binary");
    }
    if !base.is_empty() {
        args.push(base);
    }
    args.extend(["--", target]);
    let data = run(&args)?;
    require(stats || data.len() <= 16 * 1024 * 1024, "large")?;
    Ok(data)
}
pub fn review(db: &Db, work: &Value) -> Result<()> {
    check_tree(work)?;
    let data = patch(Path::new(work.s("path")), work.s("base"), None, false)?;
    db.execute(
        "UPDATE workspace SET digest=?,status=? WHERE id=?",
        params![
            digest(&data),
            if data.is_empty() { "clean" } else { "review" },
            work.s("id")
        ],
    )?;
    Ok(())
}
fn baseline(db: &Db, source: &Path, base: &str) -> Result<()> {
    require(
        head(source) == base && git(source, &["diff", "--cached", "--name-only"])?.is_empty(),
        "conflict",
    )?;
    if !status(source)?.is_empty() {
        let approved = db
            .opt(
                "SELECT digest FROM applied WHERE source=? AND base=?",
                [path_text(source)?, base],
            )?
            .ok_or(Problem("conflict"))?;
        require(
            digest(patch(source, base, None, false)?) == approved.s("digest"),
            "conflict",
        )?;
    }
    Ok(())
}
pub fn apply(db: &Db, work: &Value, expected: &str) -> Result<()> {
    require(
        work["status"] == "review" && work["digest"] == expected,
        "stale",
    )?;
    let source = Path::new(work.s("source"));
    let path = Path::new(work.s("path"));
    let base = work.s("base");
    require(!busy(db, source)? && !busy(db, path)?, "busy")?;
    check_tree(work)?;
    let data = patch(path, base, None, false)?;
    require(!data.is_empty() && digest(&data) == expected, "conflict")?;
    baseline(db, source, base)?;
    let existing: HashSet<_> = names(&status(source)?).collect();
    require(
        !names(&status(path)?).any(|f| existing.contains(&f)),
        "conflict",
    )?;
    execute(
        source,
        &["apply", "--check", "--binary", "-"],
        Some(&data),
        None,
    )?;
    check_tree(work)?;
    require(
        !has_modules(source)?
            && !has_modules(path)?
            && digest(patch(path, base, None, false)?) == expected,
        "conflict",
    )?;
    baseline(db, source, base)?;
    execute(source, &["apply", "--binary", "-"], Some(&data), None)?;
    db.execute(
        "UPDATE workspace SET status='applied' WHERE id=?",
        [work.s("id")],
    )?;
    db.execute(
        "INSERT OR REPLACE INTO applied VALUES(?,?,?)",
        params![
            work.s("source"),
            base,
            digest(patch(source, base, None, false)?)
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_includes_untracked_changes_without_writing_the_real_index_or_objects() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        git(&root, &["init", "-q"])?;
        let file = "first [1].txt";
        fs::write(root.join(file), "sample\n")?;
        let before = changed_files(&root)?;
        fs::write(root.join("다음 file"), "one\ntwo\n")?;
        assert_eq!(changes(&root, &before, "")?, ["다음 file"]);
        let original = status(&root)?;
        let objects = text(&root, &["count-objects", "-v"])?;
        let report = inspect(&root)?;
        assert!(report.flag("git"));
        assert_eq!(report["files"].list().len(), 2);
        let new = report["changes"]
            .list()
            .iter()
            .find(|c| c["name"] == "다음 file")
            .unwrap();
        assert_eq!(
            new,
            &json!({"name":"다음 file","status":"A","added":2,"removed":0})
        );
        let diff = patch(&root, "", Some(file), false)?;
        let diff = String::from_utf8_lossy(&diff);
        assert!(diff.contains("+sample") && !diff.contains("+two"));
        assert_eq!(status(&root)?, original);
        assert!(!root.join(".git/index").exists());
        assert_eq!(text(&root, &["count-objects", "-v"])?, objects);
        Ok(())
    }

    #[test]
    fn scope_is_component_based_and_cannot_escape_through_an_intermediate_link() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?.join("project");
        fs::create_dir(&root)?;
        assert!(in_scope(
            &["src/a".into(), "doc".into()],
            &json!(["src", "doc"])
        ));
        assert!(!in_scope(&["src2/b".into()], &json!(["src"])));
        assert_eq!(inside(&root, "new/file")?, root.join("new/file"));
        for name in [
            "",
            "..",
            "../x",
            ".GiT/config",
            "/tmp",
            "a/../file",
            "nested/.git/info",
        ] {
            assert_eq!(inside(&root, name), Err(Problem("path")));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), root.join("alias"))?;
            assert_eq!(inside(&root, "alias/new"), Err(Problem("path")));
        }
        Ok(())
    }
}
