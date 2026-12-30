//! Host Git review. Diffs use a temporary index and object store. Never stage
//! into the user's index, move a branch, reset, switch branches or discard a tree.
mod moved;
mod workspace;
pub use moved::{Moved, basis};
pub use workspace::{
    CREATING, Evidence, Snapshot, allocate, apply, automatic, check_tree, create, inspection,
    reflected, resolve, review, snapshot, untouched,
};

use crate::{common::*, process};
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

/// A private copy of an index. Neither its content nor its lock reaches the user's own.
struct Index {
    dir: tempfile::TempDir,
    // Where the existing objects are, when new ones must not join them.
    alternate: Option<PathBuf>,
    /// The folder's own index refers to another repository.
    modules: bool,
}
impl Index {
    fn file(&self) -> PathBuf {
        self.dir.path().join("index")
    }
    /// The state of `base`, with new objects kept out of the repository.
    fn open(path: &Path, base: &str) -> Result<Self> {
        private_dir(&ROOT)?;
        let dir = tempfile::tempdir_in(&*ROOT)?;
        fs::create_dir(dir.path().join("objects"))?;
        let places = text(
            path,
            &["rev-parse", "--git-path", "objects", "--git-path", "index"],
        )?;
        let mut places = places.lines().map(|line| path.join(line));
        let objects = places.next().ok_or(Problem("git"))?;
        let listed = listing(path)?;
        let index = Self {
            dir,
            alternate: Some(dunce::canonicalize(objects)?),
            modules: path.join(".gitmodules").exists() || records(&listed).any(module),
        };
        // A flagged entry would hide a change, so only an ordinary index is reused.
        let reused = match places.next() {
            Some(real) if !base.is_empty() => {
                records(&listed).all(|r| r.starts_with(b"H ")) && index.reuse(&real)?
            }
            _ => false,
        };
        let args: &[&str] = if reused {
            &["read-tree", "--reset", base]
        } else {
            &["read-tree", if base.is_empty() { "--empty" } else { base }]
        };
        index.run(path, args, None)?;
        Ok(index)
    }
    /// Take over the stat data, or Git would read every unchanged file again. False
    /// if there is no index, or if it was replaced meanwhile.
    fn reuse(&self, real: &Path) -> Result<bool> {
        let Some(before) = stamp(real) else {
            return Ok(false);
        };
        if !real.is_file() {
            return Ok(false);
        }
        let copy = self.file();
        fs::copy(real, &copy)?;
        // Git reads files again that are as recent as their index.
        let time = before.modified.ok_or(Problem("git"))?;
        fs::File::options()
            .write(true)
            .open(&copy)?
            .set_modified(time)?;
        let same = stamp(real).as_ref() == Some(&before);
        if !same {
            fs::remove_file(&copy)?;
        }
        Ok(same)
    }
    fn run(&self, path: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        execute(path, args, input, Some(self), 40)
    }
    /// Stage exactly these names. Plumbing takes them literally and starts no hook.
    fn update<'a>(&self, path: &Path, names: impl IntoIterator<Item = &'a String>) -> Result<()> {
        let mut input = Vec::new();
        let mut directories = Vec::new();
        for name in names {
            // A directory has no blob at this exact name. Remove a possible
            // old file there, leaving its children to their own literal entries.
            let list = if path
                .join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && !linked(&m))
            {
                &mut directories
            } else {
                &mut input
            };
            list.extend(name.as_bytes());
            list.push(0);
        }
        if !directories.is_empty() {
            let args = ["update-index", "--force-remove", "-z", "--stdin"];
            self.run(path, &args, Some(&directories))?;
        }
        let args = [
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ];
        self.run(path, &args, Some(&input)).map(|_| ())
    }
    fn diff(&self, path: &Path, base: &str, names: &[&str], stats: bool) -> Result<Vec<u8>> {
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
        args.push("--");
        args.extend(names);
        let data = self.run(path, &args, None)?;
        require(stats || data.len() <= 16 * 1024 * 1024, "large")?;
        Ok(data)
    }
}
fn execute(
    path: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    index: Option<&Index>,
    seconds: u64,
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
    // Older versions ignore these. A split index would write a second file next to
    // the user's index. Large trees are checked out on every core.
    let config = [("core.splitIndex", "false"), ("checkout.workers", "0")];
    cmd.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (key, value)) in config.into_iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key)
            .env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    if let Some(idx) = index {
        cmd.env("GIT_INDEX_FILE", idx.file());
        if let Some(objects) = &idx.alternate {
            cmd.env("GIT_OBJECT_DIRECTORY", idx.dir.path().join("objects"))
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects);
        }
    }
    let output = process::run(
        cmd.args(["-c", "core.fsmonitor=false", "-C"])
            .arg(path)
            .args(args),
        input,
        seconds,
        64 * 1024 * 1024,
    )
    .map_err(|_| Problem("git"))?;
    require(output.code == Some(0), "git")?;
    Ok(output.stdout)
}
fn git(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
    execute(path, args, None, None, 40)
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
/// Every tracked file with its flag, mode, object and stage.
fn listing(path: &Path) -> Result<Vec<u8>> {
    git(path, &["ls-files", "-s", "-v", "-z"])
}
/// Whether a row of the listing is a repository of its own.
fn module(row: &[u8]) -> bool {
    row.get(2..).is_some_and(|r| r.starts_with(b"160000 "))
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

fn stamp(path: &Path) -> Option<Stamp> {
    path.symlink_metadata().ok().map(|m| {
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
    })
}

pub fn changed_files(path: &Path) -> Result<Files> {
    const LIMIT: usize = 50_000;
    let mut files = Files::new();
    let mut track = |name: String| {
        let stamp = stamp(&path.join(&name));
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
/// The files that changed since `before`, and the state they are in now.
pub fn changes(path: &Path, before: &Files, base: &str) -> Result<(Vec<String>, Files)> {
    let after = changed_files(path)?;
    let mut names: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect();
    names.extend(committed(path, base).unwrap_or_default());
    Ok((names.into_iter().collect(), after))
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
    let paths = names(&raw)
        .zip(records(&raw))
        .take(500)
        .map(|(name, row)| (name, String::from_utf8_lossy(&row[..2]).trim().to_owned()))
        .collect::<Vec<_>>();
    let stats = if paths.is_empty() {
        Vec::new()
    } else {
        patch(path, &base, None, true)?
    };
    inspected(path, &base, paths, &stats)
}

fn inspected(
    path: &Path,
    base: &str,
    paths: Vec<(String, String)>,
    counts: &[u8],
) -> Result<Value> {
    let mut stats = BTreeMap::new();
    for row in records(counts) {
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
    let files: Vec<_> = paths.iter().map(|(name, _)| name).collect();
    let changes: Vec<_> = paths
        .iter()
        .map(|(name, code)| {
            let status = if matches!(code.as_str(), "??" | "A") {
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

pub fn diff_detail(name: &str, data: &[u8]) -> Result<Value> {
    require(data.len() <= 262144, "large")?;
    Ok(json!({"file":name,"text":String::from_utf8_lossy(data),"digest":digest(data)}))
}

/// Build the folder's current state in a private index and compare it with `base`.
pub fn patch(path: &Path, base: &str, name: Option<&str>, stats: bool) -> Result<Vec<u8>> {
    let index = Index::open(path, base)?;
    let target = name.unwrap_or(".");
    index.run(path, &["add", "-A", "--", target], None)?;
    index.diff(path, base, &[target], stats)
}

#[cfg(test)]
pub mod fixture;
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
        assert_eq!(changes(&root, &before, "")?.0, ["다음 file"]);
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
