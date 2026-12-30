//! Isolated copies of a folder. A task starts from a snapshot of everything the
//! folder held at that moment, and only its own changes come back.
//!
//! Slow Git work never holds the database lock. The last step does: with the lock
//! taken no task can be admitted to the folder, every touched file is compared with
//! what was checked before, and only then does Git write.
use super::*;
use crate::store::{busy, unlocked};
use std::sync::LazyLock;

/// Only the process that made a tree may wait for its turn to apply it.
static PROCESS: LazyLock<String> = LazyLock::new(uid);
const PATIENCE: Duration = Duration::from_secs(10 * 60);
const MAX_FILES: usize = 5000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

pub struct Snapshot {
    /// The user's commit. A later commit or branch switch ends automatic applies.
    pub head: String,
    /// What the task starts from: the same commit, or one on no branch that adds
    /// the uncommitted work.
    pub base: String,
}

fn utf8(raw: &[u8]) -> Result<String> {
    // A lossy name could check one file and change another.
    String::from_utf8(raw.to_vec()).map_err(|_| Problem("names"))
}
fn line(raw: &[u8]) -> Result<String> {
    Ok(utf8(raw)?.trim_end().to_owned())
}
fn dirty(raw: &[u8]) -> Result<BTreeSet<String>> {
    records(raw)
        .map(|r| utf8(r.get(3..).unwrap_or_default()))
        .collect()
}
fn stamps<'a>(path: &Path, names: impl IntoIterator<Item = &'a String>) -> Files {
    names
        .into_iter()
        .map(|name| (name.clone(), stamp(&path.join(name))))
        .collect()
}

/// The user's commit below a tree. Older runners always started from it.
fn commit(work: &Value) -> &str {
    Some(work.s("head"))
        .filter(|h| !h.is_empty())
        .unwrap_or(work.s("base"))
}

/// Why a folder cannot be copied, before any object is written.
fn copyable(source: &Path) -> Result<()> {
    let data = dunce::canonicalize(&*ROOT).unwrap_or_else(|_| ROOT.clone());
    require(
        repo(source) && !data.starts_with(source) && !ROOT.starts_with(source),
        "folder",
    )?;
    require(!source.join(".gitmodules").exists(), "modules")?;
    for row in records(&listing(source)?) {
        // "H 100644 object stage\tname". Other flags hide changes from Git.
        let meta = row.split(|b| *b == b'\t').next().unwrap_or_default();
        require(!module(row), "modules")?;
        require(meta.ends_with(b" 0"), "unmerged")?;
        require(meta.starts_with(b"H "), "hidden")?;
    }
    Ok(())
}

/// Do not turn local credentials into persistent Git objects.
fn sensitive(name: &str) -> bool {
    let name = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let example = [".example", ".sample", ".template", ".dist", ".pub"]
        .iter()
        .any(|end| name.ends_with(end));
    let file = [
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        ".git-credentials",
        "credentials",
        "credentials.json",
    ];
    let start = [".env", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
    let end = [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx"];
    !example
        && (file.contains(&name.as_str())
            || start.iter().any(|s| name.starts_with(s))
            || end.iter().any(|s| name.ends_with(s)))
}

/// Record the folder as it is now. Its index, branches and files stay as they are.
/// An error is the reason why a task has to work in the folder itself.
pub fn snapshot(source: &Path) -> Result<Snapshot> {
    // Stay well inside the lease of the manager that calls this.
    let start = Instant::now();
    let quick = || require(start.elapsed() < Duration::from_secs(20), "slow");
    copyable(source)?;
    for _ in 0..3 {
        quick()?;
        let head = super::head(source);
        // An unborn branch has nothing to start from.
        require(!head.is_empty(), "folder")?;
        let raw = status(source)?;
        quick()?;
        if raw.is_empty() {
            if super::head(source) != head {
                continue;
            }
            return Ok(Snapshot {
                base: head.clone(),
                head,
            });
        }
        let names = dirty(&raw)?;
        // Git reports a repository inside this one as a folder.
        require(!names.iter().any(|n| n.ends_with('/')), "modules")?;
        require(
            // Includes intent-to-add and an ignored file removed from the index.
            !names.iter().any(|n| {
                sensitive(n)
                    && !matches!(
                        source.join(n).symlink_metadata(),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound
                    )
            }),
            "sensitive",
        )?;
        let before = stamps(source, &names);
        let size: u64 = before.values().flatten().map(|s| s.length).sum();
        require(names.len() <= MAX_FILES && size <= MAX_BYTES, "large")?;

        private_dir(&ROOT)?;
        let index = Index {
            dir: tempfile::tempdir_in(&*ROOT)?,
            alternate: None,
            modules: false,
        };
        let real = source.join(text(source, &["rev-parse", "--git-path", "index"])?);
        if !index.reuse(&real)? {
            continue;
        }
        index.update(source, &names)?;
        quick()?;
        let tree = line(&index.run(source, &["write-tree"], None)?)?;
        // The user or a watcher may have saved a file in between.
        if status(source)? != raw || stamps(source, &names) != before || super::head(source) != head
        {
            continue;
        }
        // "commit id\ntree time"
        let info = text(source, &["rev-list", "-1", "--format=%T %ct", &head])?;
        let (committed, time) = info
            .lines()
            .nth(1)
            .and_then(|line| line.split_once(' '))
            .ok_or(Problem("git"))?;
        if tree == committed {
            return Ok(Snapshot {
                base: head.clone(),
                head,
            });
        }
        // The same state always gives the same commit. No ref points to it.
        let who = format!("DGL Vibe <dgl-vibe@localhost> {time} +0000");
        let object = format!(
            "tree {tree}\nparent {head}\nauthor {who}\ncommitter {who}\n\n\
             DGL Vibe snapshot\n\nUncommitted work at the start of a task. On no branch.\n"
        );
        let args = ["hash-object", "-t", "commit", "-w", "--stdin"];
        let base = line(&execute(source, &args, Some(object.as_bytes()), None, 40)?)?;
        return Ok(Snapshot { head, base });
    }
    Err(Problem("changing"))
}

pub fn allocate(
    db: &Db,
    task: &str,
    source: &Path,
    from: &Snapshot,
    generation: &str,
) -> Result<PathBuf> {
    let id = uid();
    let dir = ROOT.join("trees");
    let path = dir.join(&id);
    require(
        path.symlink_metadata().is_err() && !dir.symlink_metadata().is_ok_and(|m| linked(&m)),
        "conflict",
    )?;
    // Until review seals a result, the owner is the manager watching the child.
    db.execute(
        "INSERT INTO workspace(id,task,source,path,base,head,owner,status) VALUES(?,?,?,?,?,?,?,'creating')",
        params![
            id,
            task,
            path_text(source)?,
            path_text(&path)?,
            from.base,
            from.head,
            generation
        ],
    )?;
    Ok(path)
}
/// The snapshot is immutable, so the folder may have moved on since the admission.
pub fn create(work: &Value) -> Result<String> {
    let source = Path::new(work.s("source"));
    let path = Path::new(work.s("path"));
    require(
        valid_id(work.s("id"))
            && path == ROOT.join("trees").join(work.s("id"))
            && repo(source)
            && path.symlink_metadata().is_err(),
        "conflict",
    )?;
    private_dir(&ROOT.join("trees"))?;
    let args = [
        "worktree",
        "add",
        "--detach",
        work.s("path"),
        work.s("base"),
    ];
    execute(source, &args, None, None, CREATING as u64)?;
    text(path, &["rev-parse", "--absolute-git-dir"])
}
/// A large checkout may take this long. Its worker cannot report in meanwhile.
pub const CREATING: f64 = 300.;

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

/// What a task did to its copy. `names` may include a file without a difference.
struct Change {
    index: Index,
    data: Vec<u8>,
    names: Result<BTreeSet<String>>,
    files: Vec<String>,
}
/// Verify the tree and read it, both without writing to it or its repository.
fn change(work: &Value) -> Result<Change> {
    let (path, base) = (Path::new(work.s("path")), work.s("base"));
    std::thread::scope(|s| {
        let checked = s.spawn(|| check_tree(work));
        let change = (|| {
            let index = Index::open(path, base)?;
            index.run(path, &["add", "-A", "--", "."], None)?;
            let args = [
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
                base,
            ];
            let mut raw = index.run(path, &args, None)?;
            // Keep the published list separate from the conservative union
            // used for scope checks. Index-only changes are not applied.
            let files = records(&raw)
                .take(500)
                .map(utf8)
                .collect::<Result<_>>()
                .unwrap_or_default();
            for row in records(&status(path)?) {
                raw.extend(row.get(3..).unwrap_or_default());
                raw.push(0);
            }
            Ok(Change {
                data: index.diff(path, base, &["."], false)?,
                names: records(&raw).map(utf8).collect(),
                files,
                index,
            })
        })();
        checked.join().map_err(|_| Problem("git"))??;
        change
    })
}

/// Whether the copy still holds exactly the patch that was sealed.
///
/// Git abbreviates the object names in a patch by the size of the repository, and the
/// settings of the user decide about its context and prefixes. An old copy would look
/// tampered with after a `git gc`. So the patch is also written as Git does without any
/// settings, with each length that a repository of up to 16 million objects gets. The
/// changed lines, binary data, names and modes are part of every one of them.
fn intact(change: &Change, work: &Value) -> Result<bool> {
    let sealed = work.s("digest");
    if digest(&change.data) == sealed {
        return Ok(true);
    }
    for length in 7..=12 {
        let abbrev = format!("--abbrev={length}");
        let args = [
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--binary",
            "--no-color",
            "--unified=3",
            "--inter-hunk-context=0",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &abbrev,
            work.s("base"),
            "--",
            ".",
        ];
        let data = change.index.run(Path::new(work.s("path")), &args, None)?;
        if digest(data) == sealed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Can an interrupted task's record be settled without losing track of edits?
/// Never delete the checkout. Before "working" no prompt could have been sent.
pub fn untouched(work: &Value) -> Result<bool> {
    let path = Path::new(work.s("path"));
    let creating = work["status"] == "creating";
    let mut checked = work.clone();
    if creating {
        require(
            valid_id(work.s("id")) && path == ROOT.join("trees").join(work.s("id")),
            "conflict",
        )?;
        if matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(true);
        }
        require(dunce::canonicalize(path)? == path, "conflict")?;
        if path.read_dir()?.next().is_none() {
            return Ok(true);
        }
        let marker = path.join(".git").symlink_metadata()?;
        require(marker.is_file() && !linked(&marker), "conflict")?;
        checked["admin"] = json!(text(path, &["rev-parse", "--absolute-git-dir"])?);
    }
    let change = change(&checked)?;
    if !git(
        path,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "-z",
        ],
    )?
    .is_empty()
    {
        return Ok(false);
    }
    if change.names?.is_empty() && change.data.is_empty() {
        return Ok(true);
    }
    // Checkout may have stopped before publishing the index or after writing
    // only a subset of the base. Keep any new, modified or staged content.
    if !creating {
        return Ok(false);
    }
    let index = Path::new(checked.s("admin")).join("index");
    if !matches!(index.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        && !git(
            path,
            &["diff", "--cached", "--name-only", work.s("base"), "--"],
        )?
        .is_empty()
    {
        return Ok(false);
    }
    Ok(entries(&change.index, path, work.s("base"))?
        .values()
        .all(|e| e.starts_with(b"000000 ")))
}

pub(super) type Entries = BTreeMap<String, Vec<u8>>;
/// The mode and object of every staged file that differs from `base`.
pub(super) fn entries(index: &Index, path: &Path, base: &str) -> Result<Entries> {
    let args = [
        "diff",
        "--cached",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        "-z",
        base,
    ];
    let raw = index.run(path, &args, None)?;
    let mut rows = records(&raw);
    let mut found = Entries::new();
    while let (Some(meta), Some(name)) = (rows.next(), rows.next()) {
        // ":old-mode new-mode old-object new-object status"
        let fields: Vec<_> = meta.split(|b| *b == b' ').collect();
        require(meta.starts_with(b":") && fields.len() == 5, "git")?;
        found.insert(utf8(name)?, [fields[1], fields[3]].join(&b' '));
    }
    Ok(found)
}

fn owner(db: &Db, work: &Value) -> Result<Value> {
    db.one(
        "SELECT t.token,t.status,r.status AS run,t.spec,r.settings FROM task t
        JOIN run r ON r.id=t.run WHERE t.id=?",
        [work.s("task")],
    )
}

/// Seal the result while its task still runs. Called inside the worker's last
/// transaction, which goes on only if the worker still owns the task afterwards.
pub fn review(db: &Db, work: &Value) -> Result<Vec<String>> {
    let before = owner(db, work)?;
    // Reading a large tree sends no heartbeat.
    db.execute(
        "UPDATE task SET heartbeat=? WHERE id=?",
        params![now() + CREATING, work.s("task")],
    )?;
    let change = unlocked(db, || change(work))?;
    require(owner(db, work)? == before, "stale")?;
    let spec = before.decode("spec")?;
    // Some CLIs cannot be held to reading. Their edits stay in their own copy, and
    // nobody has to wait for a decision about them.
    let offered = !change.data.is_empty() && spec["access"] != "read";
    // Record the decision made from the sealed diff, never infer authority
    // from a worker's report or from an answer to a free-form question.
    let reason = if !offered {
        ""
    } else if !before.decode("settings")?.flag("autoApply") {
        "manual"
    } else {
        match change.names {
            Ok(names) if !names.is_empty() && names.len() < 50_000 => {
                if in_scope(&names.into_iter().collect::<Vec<_>>(), &spec["paths"]) {
                    ""
                } else {
                    "scope"
                }
            }
            _ => "unverified",
        }
    };
    db.execute(
        "UPDATE workspace SET digest=?,status=?,owner=?,pending=?,reviewReason=? WHERE id=?",
        params![
            digest(&change.data),
            if offered { "review" } else { "clean" },
            *PROCESS,
            if offered && reason.is_empty() {
                now()
            } else {
                0.
            },
            reason,
            work.s("id")
        ],
    )?;
    Ok(if offered { change.files } else { Vec::new() })
}

/// Show exactly the sealed diff, even when the private tree's own index
/// reports a path as unchanged. Reuse the same temporary index for details.
pub fn inspection(work: &Value, name: Option<&str>) -> Result<Value> {
    let path = Path::new(work.s("path"));
    let base = work.s("base");
    let change = change(work)?;
    require(digest(&change.data) == work.s("digest"), "conflict")?;
    change.names?;
    if let Some(name) = name {
        require(change.files.iter().any(|file| file == name), "stale")?;
        let data = change.index.diff(path, base, &[name], false)?;
        require(!data.is_empty(), "stale")?;
        return diff_detail(name, &data);
    }
    let raw = change.index.run(
        path,
        &[
            "diff",
            "--cached",
            "--name-status",
            "--no-renames",
            "-z",
            base,
        ],
        None,
    )?;
    let mut rows = records(&raw);
    let mut changes = Vec::new();
    while changes.len() < 500
        && let Some(code) = rows.next()
    {
        let name = rows.next().ok_or(Problem("git"))?;
        changes.push((utf8(name)?, utf8(code)?));
    }
    let stats = change.index.diff(path, base, &["."], true)?;
    inspected(path, base, changes, &stats)
}

/// A patch that fits, and every file it touches as it was when that was checked.
struct Ready {
    data: Vec<u8>,
    before: Files,
    // Numbered files and links, never paths supplied by the task.
    copies: tempfile::TempDir,
    directories: BTreeSet<String>,
}

// Do not follow a replaced parent during backup, the last check or recovery.
fn parents_safe(source: &Path, name: &str) -> bool {
    Path::new(name)
        .ancestors()
        .skip(1)
        .all(|p| match source.join(p).symlink_metadata() {
            Ok(m) => !linked(&m),
            Err(e) => missing(&e),
        })
}
/// Whether these files are still exactly as they were when they were read.
fn unmoved(source: &Path, before: &Files) -> bool {
    before.keys().all(|n| parents_safe(source, n)) && stamps(source, before.keys()) == *before
}
fn missing(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn copy_entry(file: &Path, copy: &Path, modified: Option<std::time::SystemTime>) -> Result<()> {
    let meta = file.symlink_metadata()?;
    #[cfg(unix)]
    if meta.is_symlink() {
        return Ok(std::os::unix::fs::symlink(fs::read_link(file)?, copy)?);
    }
    // A special file or Windows reparse point cannot be restored reliably.
    require(!linked(&meta) && meta.is_file(), "conflict")?;
    let mut input = fs::File::open(file)?;
    let mut output = fs::File::create_new(copy)?;
    std::io::copy(&mut input, &mut output)?;
    // Set the time on our own handle before restoring a read-only mode.
    if let Some(time) = modified {
        output.set_modified(time)?;
    }
    output.set_permissions(meta.permissions())?;
    Ok(())
}

impl Ready {
    fn new(source: &Path, data: Vec<u8>, mut before: Files) -> Result<Self> {
        let copies = tempfile::tempdir_in(&*ROOT)?;
        let mut directories = BTreeSet::new();
        // Include missing intermediate directories so a failed file -> folder
        // replacement can remove them before restoring the old file.
        for name in before.keys().cloned().collect::<Vec<_>>() {
            require(parents_safe(source, &name), "conflict")?;
            for (i, _) in name.match_indices('/').rev() {
                let parent = &name[..i];
                if before.contains_key(parent) || stamp(&source.join(parent)).is_some() {
                    break;
                }
                before.insert(parent.to_owned(), None);
            }
        }
        for (i, (name, old)) in before.iter().enumerate() {
            let file = source.join(name);
            match file.symlink_metadata() {
                Ok(m) if m.is_dir() && !linked(&m) => {
                    directories.insert(name.clone());
                }
                Ok(_) => copy_entry(&file, &copies.path().join(i.to_string()), None)?,
                Err(e) if missing(&e) && old.is_none() => (),
                Err(_) => return Err(Problem("conflict")),
            }
        }
        Ok(Self {
            data,
            before,
            copies,
            directories,
        })
    }
    fn restore(&self, source: &Path, proposal: &Path) -> Result<()> {
        // Remove children before their parents, restore in the opposite order.
        // Never recursively remove a directory, even if Git created it.
        let mut restore = Vec::new();
        let mut whole = true;
        for (i, (name, old)) in self.before.iter().enumerate().rev() {
            let file = source.join(name);
            if !parents_safe(source, name) {
                // Git may have replaced a directory with a link. Never
                // inspect its children through the link. Restore them only
                // after replacing the directory itself.
                if let Some(old) = old {
                    restore.push((i, name, old, self.directories.contains(name)));
                }
                continue;
            }
            if stamp(&file) == *old {
                continue;
            }
            let directory = self.directories.contains(name);
            let removed = match file.symlink_metadata() {
                Ok(m) if m.is_dir() && !linked(&m) && directory => continue,
                Ok(m) if m.is_dir() && !linked(&m) => fs::remove_dir(&file).is_ok(),
                // A concurrent editor may have saved after our final check.
                // Only undo bytes we can still attribute to the patch.
                Ok(_) => {
                    parents_safe(proposal, name)
                        && moved::same(&file, &proposal.join(name))
                        && fs::remove_file(&file).is_ok()
                }
                Err(e) => missing(&e),
            };
            whole &= removed;
            if removed && let Some(old) = old {
                restore.push((i, name, old, directory));
            }
        }
        for (i, name, old, directory) in restore.into_iter().rev() {
            let file = source.join(name);
            let recover = || -> Result<()> {
                require(parents_safe(source, name), "conflict")?;
                if directory {
                    return Ok(fs::create_dir_all(&file)?);
                }
                fs::create_dir_all(file.parent().ok_or(Problem("path"))?)?;
                let copy = self.copies.path().join(i.to_string());
                copy_entry(&copy, &file, old.modified)
            };
            whole &= recover().is_ok();
        }
        require(whole, "conflict")
    }
    fn write(self, source: &Path, proposal: &Path) -> Result<()> {
        if self.data.is_empty() {
            return Ok(());
        }
        let result = write_patch(source, &self.data, false);
        if result.is_err() && self.restore(source, proposal).is_err() {
            let _ = self.copies.keep();
            return Err(Problem("conflict"));
        }
        result
    }
}
/// Something the task does not know about lies where one of its files belongs.
fn occupied(source: &Path, name: &str, names: &BTreeSet<String>) -> bool {
    let path = source.join(name);
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !linked(&m))
    {
        return false;
    }
    let Ok(inside) = path.read_dir() else {
        return true;
    };
    let mut inside = inside.peekable();
    // Git doesn't record empty directories. Refuse to replace one.
    inside.peek().is_none()
        || inside.any(|entry| {
            let Ok(entry) = entry else { return true };
            let Ok(child) = entry.file_name().into_string() else {
                return true;
            };
            let name = format!("{name}/{child}");
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                occupied(source, &name, names)
            } else {
                !names.contains(&name)
            }
        })
}
fn prepare(work: &Value, expected: &str) -> Result<Ready> {
    let source = Path::new(work.s("source"));
    let path = Path::new(work.s("path"));
    let (base, commit) = (work.s("base"), commit(work));
    let Change {
        index,
        mut data,
        names,
        ..
    } = change(work)?;
    let names = names?;
    require(
        names.iter().all(|name| parents_safe(source, name)),
        "conflict",
    )?;
    require(!data.is_empty() && digest(&data) == expected, "conflict")?;
    // From here on every later write to one of these files is noticed.
    let before = stamps(source, &names);
    let raw = status(source)?;
    let merging = |r: &[u8]| r[..2].contains(&b'U') || matches!(&r[..2], b"AA" | b"DD");
    require(
        head(source) == commit
            && !index.modules
            && !source.join(".gitmodules").exists()
            && records(&listing(source)?).all(|r| r.starts_with(b"H ") && !module(r))
            && !records(&raw).any(merging)
            && !names
                .iter()
                .any(|n| n.ends_with('/') || occupied(source, n, &names)),
        "conflict",
    )?;
    let current = dirty(&raw)?;
    // Without uncommitted work on either side both are the user's commit.
    if base != commit || names.iter().any(|n| current.contains(n)) {
        let now = Index::open(source, base)?;
        now.update(source, &names)?;
        let there = entries(&now, source, base)?;
        let wanted = entries(&index, path, base)?;
        // Never merge into a file that changed since the snapshot. One that already
        // has its new content was written by an attempt that did not finish.
        require(
            there.iter().all(|(name, e)| wanted.get(name) == Some(e)),
            "conflict",
        )?;
        if !there.is_empty() {
            let rest: Vec<_> = wanted
                .keys()
                .filter(|n| !there.contains_key(*n))
                .map(String::as_str)
                .collect();
            let length: usize = rest.iter().map(|n| n.len() + 1).sum();
            require(length < 24 * 1024, "large")?;
            data = if rest.is_empty() {
                Vec::new()
            } else {
                index.diff(path, base, &rest, false)?
            };
        }
    }
    if !data.is_empty() {
        write_patch(source, &data, true)?;
    }
    Ready::new(source, data, before)
}
fn write_patch(source: &Path, data: &[u8], check: bool) -> Result<()> {
    let mut args = vec!["apply"];
    if check {
        args.push("--check");
    }
    args.extend(["--binary", "--whitespace=nowarn", "-"]);
    execute(source, &args, Some(data), None, 40).map(|_| ())
}
enum Apply<'a> {
    Confirmed,
    Worker,
    Recover(&'a str),
}

fn integrate(db: &Db, work: &Value, expected: &str, how: Apply<'_>) -> Result<()> {
    let source = Path::new(work.s("source"));
    let own = matches!(how, Apply::Worker);
    let auto = !matches!(how, Apply::Confirmed);
    let mut pending = work.f("pending");
    let run = owner(db, work)?["run"].clone();
    let start = Instant::now();
    let mut ready: Option<Result<Ready>> = None;
    let mut attempts = 0;
    // Every pass starts with the lock and trusts nothing it saw before.
    loop {
        let row = db.one(
            "SELECT status,digest,pending,owner FROM workspace WHERE id=?",
            [work.s("id")],
        )?;
        // The user pressed apply first, or the changes were found in the folder while
        // this attempt was looking at it. An apply that starts afterwards is outdated.
        if (auto || attempts > 0) && row["status"] == "applied" && row["digest"] == expected {
            return Ok(());
        }
        require(
            row["status"] == "review"
                && row["digest"] == expected
                && owner(db, work)?["run"] == run,
            "stale",
        )?;
        if auto {
            // Recheck after every unlocked wait, including a failed prepare.
            // A stopped run, newer heartbeat or replaced manager wins.
            require(
                run == "running" && pending > 0. && pending == row.f("pending"),
                "stale",
            )?;
            if let Apply::Recover(generation) = how {
                require(row["owner"] == work["owner"], "stale")?;
                require(db.exists(
                    "SELECT 1 FROM task t JOIN run r ON r.id=t.run JOIN conversation c ON c.id=r.conversation
                     JOIN project p ON p.id=c.project WHERE t.id=? AND p.generation=?",
                    [work.s("task"), generation],
                )?, "stale")?;
            } else {
                require(row.s("owner") == *PROCESS, "stale")?;
            }
        }
        let occupied = busy(db, source)? || busy(db, Path::new(work.s("path")))?;
        if occupied && matches!(how, Apply::Recover(_)) {
            // A writer may have arrived during prepare. Release only our own
            // renewal so the next manager tick can retry immediately.
            if pending != work.f("pending") {
                db.execute("UPDATE workspace SET pending=1 WHERE id=?", [work.s("id")])?;
            }
            return Err(Problem("busy"));
        }
        if auto && now() - pending > 5. {
            pending = now();
            db.execute(
                "UPDATE workspace SET pending=? WHERE id=?",
                params![pending, work.s("id")],
            )?;
        }
        if occupied {
            // The next writer waits for this, so it is only the current one.
            require(own && start.elapsed() < PATIENCE, "busy")?;
            ready = None;
            unlocked(db, || {
                std::thread::sleep(Duration::from_millis(250));
                Ok(())
            })?;
            continue;
        }
        if let Some(Err(e)) = ready {
            return Err(e);
        }
        if let Some(Ok(ready)) = ready.take()
            && head(source) == commit(work)
            && unmoved(source, &ready.before)
        {
            ready.write(source, Path::new(work.s("path")))?;
            break;
        }
        require(attempts < 3, "conflict")?;
        attempts += 1;
        ready = Some(unlocked(db, || Ok(prepare(work, expected)))?);
    }
    arrived(db, work)
}
/// The folder has everything of this copy. Whatever was read from it before is outdated.
fn arrived(db: &Db, work: &Value) -> Result<()> {
    db.execute(
        "UPDATE workspace SET status='applied',pending=0 WHERE id=?",
        [work.s("id")],
    )?;
    // Older runners compare this with a digest and refuse, which is safe.
    db.execute(
        "INSERT OR REPLACE INTO applied VALUES(?,?,?)",
        [work.s("source"), work.s("base"), work.s("id")],
    )?;
    Ok(())
}
/// Bring a sealed result into its folder. Files of the user that changed since the
/// snapshot are never touched. After an error the tree stays for a decision.
pub fn apply(db: &Db, work: &Value, expected: &str) -> Result<()> {
    integrate(db, work, expected, Apply::Confirmed)
}

/// Only a sealed pending result is eligible, even during crash recovery.
/// A manual attempt must never cancel another process's pending integration.
pub fn automatic(db: &Db, work: &Value, generation: Option<&str>) -> Result<()> {
    let how = generation.map_or(Apply::Worker, Apply::Recover);
    let result = integrate(db, work, work.s("digest"), how);
    if let Err(e) = result
        && e.0 != "stale"
        && !(generation.is_some() && e.0 == "busy")
        && !db.is_autocommit()
    {
        db.execute(
            "UPDATE workspace SET pending=0,reviewReason='conflict' WHERE id=? AND status='review' AND digest=?",
            [work.s("id"), work.s("digest")],
        )?;
    }
    result
}

/// The state of the files on both sides that an answer of `reflected` depends on.
#[derive(Debug)]
pub struct Evidence {
    source: Files,
    copy: Files,
}
impl Evidence {
    /// Costs one look at each file, and no Git.
    pub fn holds(&self, work: &Value) -> bool {
        unmoved(Path::new(work.s("source")), &self.source)
            && unmoved(Path::new(work.s("path")), &self.copy)
    }
}
/// A file of Git's own, whose place differs in a linked worktree. The absolute name
/// stays as it is when it is joined to a folder.
fn internal(admin: &Path, name: &str) -> Result<String> {
    Ok(path_text(&dunce::canonicalize(admin)?.join(name))?.to_owned())
}

/// Whether the folder already holds everything that a sealed copy changed, no matter
/// who brought it there, on which commit, or whether it is committed at all. The files
/// on disk decide, with their modes. Only reads, and never under the database lock.
///
/// A different answer needs a change of the evidence. An error means that nothing could
/// be established.
pub fn reflected(work: &Value) -> Result<(bool, Evidence)> {
    let source = Path::new(work.s("source"));
    let (path, base) = (Path::new(work.s("path")), work.s("base"));
    let change = change(work)?;
    require(
        !change.data.is_empty() && intact(&change, work)?,
        "conflict",
    )?;
    let wanted = entries(&change.index, path, base)?;
    require(
        !wanted.is_empty()
            && !wanted.values().any(|e| e.starts_with(b"160000 "))
            && wanted.keys().all(|name| parents_safe(source, name)),
        "conflict",
    )?;
    // Edits, a commit or a branch in the copy end what was just verified. Its marker
    // tells that it is still there, even if the task did nothing but remove files.
    let mut copy = stamps(path, wanted.keys());
    let marker = stamp(&path.join(".git")).ok_or(Problem("changing"))?;
    copy.insert(".git".to_owned(), Some(marker));
    let head = internal(Path::new(work.s("admin")), "HEAD")?;
    let state = stamp(Path::new(&head)).ok_or(Problem("changing"))?;
    copy.insert(head, Some(state));
    let mut before = stamps(source, wanted.keys());
    // An index operation can hide a path or start a merge without touching its
    // contents. Take the stamp before reading the flags, including in a linked tree.
    let marker = stamp(&source.join(".git")).ok_or(Problem("changing"))?;
    let index = text(source, &["rev-parse", "--git-path", "index"])?;
    let state = stamp(&source.join(&index));
    // During a merge the folder is not in a state that anybody has decided on. A flag
    // that hides a file, as in a sparse checkout, says nothing about its removal.
    let settled = records(&listing(source)?).all(|row| {
        let mut parts = row.splitn(2, |b| *b == b'\t');
        let meta = parts.next().unwrap_or_default();
        let name = parts.next().and_then(|n| std::str::from_utf8(n).ok());
        meta.ends_with(b" 0")
            && (meta.starts_with(b"H ") || !name.is_some_and(|n| wanted.contains_key(n)))
    });
    let same = if settled {
        let now = Index::open(source, base)?;
        now.update(source, wanted.keys())?;
        entries(&now, source, base)? == wanted
    } else {
        false
    };
    if same || !settled {
        before.insert(index, state);
    }
    if same {
        before.insert(".git".to_owned(), Some(marker));
    }
    let evidence = Evidence {
        source: before,
        copy,
    };
    require(evidence.holds(work), "changing")?;
    Ok((same, evidence))
}

/// Settle the review of a copy that `reflected` found in its folder. Called inside a
/// short transaction. False if anything moved since, and then nothing is written.
/// The state of the task and its run is not touched.
pub fn resolve(db: &Db, work: &Value, evidence: &Evidence) -> Result<bool> {
    let source = Path::new(work.s("source"));
    let row = db.opt("SELECT * FROM workspace WHERE id=?", [work.s("id")])?;
    if work["status"] != "review"
        || row.as_ref() != Some(work)
        || busy(db, source)?
        || busy(db, Path::new(work.s("path")))?
        || !evidence.holds(work)
    {
        return Ok(false);
    }
    arrived(db, work)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
