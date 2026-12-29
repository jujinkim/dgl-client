//! What changed in a folder since a task looked at it. Tasks report on the state
//! they saw. Nothing here is saved in the repository or says who changed a file.
use super::{workspace::entries, *};

const LIMIT: usize = 2000;

fn seal(stamp: &Option<Stamp>) -> String {
    stamp
        .as_ref()
        .map_or_else(|| "-".into(), |s| digest(format!("{s:?}"))[..16].to_owned())
}
/// The state of a folder in a form that can be kept with a task. Null if it holds
/// too many changes to be worth keeping.
pub fn basis(files: &Files, head: &str) -> Value {
    if files.len() > LIMIT {
        return Value::Null;
    }
    let files: BTreeMap<_, _> = files.iter().map(|(n, s)| (n, seal(s))).collect();
    json!({"head":head,"files":files})
}

pub(super) fn same(a: &Path, b: &Path) -> bool {
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Err(a), Err(b)) => a.kind() == b.kind(),
        (Ok(x), Ok(y)) if x.is_symlink() && y.is_symlink() => {
            matches!((fs::read_link(a), fs::read_link(b)), (Ok(x), Ok(y)) if x == y)
        }
        (Ok(x), Ok(y)) if x.is_file() && y.is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if (x.mode() ^ y.mode()) & 0o100 != 0 {
                    return false;
                }
            }
            x.len() == y.len() && matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// Compares any number of tasks with one reading of each folder.
#[derive(Default)]
pub struct Moved {
    now: BTreeMap<PathBuf, (String, Files)>,
    commits: BTreeMap<(String, String), Vec<String>>,
}
impl Moved {
    /// For a task that ran in the folder itself, by what `basis` kept of it.
    pub fn since(&mut self, path: &Path, basis: &Value) -> Result<Vec<String>> {
        let before = basis["files"].as_object().ok_or(Problem("stale"))?;
        if !self.now.contains_key(path) {
            let state = (head(path), changed_files(path)?);
            self.now.insert(path.to_owned(), state);
        }
        let (head, files) = &self.now[path];
        let mut names: BTreeSet<_> = before
            .iter()
            .filter(|(name, old)| files.get(*name).map(seal).as_deref() != old.as_str())
            .map(|(name, _)| name.clone())
            .collect();
        names.extend(files.keys().filter(|n| !before.contains_key(*n)).cloned());
        let old = basis.s("head");
        if old != head {
            if old.is_empty() {
                names.extend(committed(path, old)?);
            } else {
                let args = ["diff", "--name-only", "--no-renames", "-z", old, head, "--"];
                let raw = git(path, &args)?;
                names.extend(records(&raw).map(|s| String::from_utf8_lossy(s).into_owned()));
            }
        }
        Ok(names.into_iter().collect())
    }
    /// For a task that ran in a copy. What the folder has like the copy is either
    /// unchanged or came from this task, unless its own edits were `discarded`.
    pub fn since_copy(&mut self, work: &Value, discarded: bool) -> Result<Vec<String>> {
        let (source, copy) = (Path::new(work.s("source")), Path::new(work.s("path")));
        let key = (work.s("source").to_owned(), work.s("base").to_owned());
        if !self.commits.contains_key(&key) {
            let index = Index::open(source, &key.1)?;
            index.run(source, &["add", "-A", "--", "."], None)?;
            let names = entries(&index, source, &key.1)?.into_keys().collect();
            self.commits.insert(key.clone(), names);
        }
        require(discarded || copy.is_dir(), "stale")?;
        Ok(self.commits[&key]
            .iter()
            .filter(|n| discarded || !same(&source.join(n), &copy.join(n)))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::fixture::{Repo, edit};

    #[test]
    fn a_folder_names_every_later_change_however_it_was_made() -> Result<()> {
        let repo = Repo::new()?;
        let path = &repo.path;
        repo.write("a.txt", "one\n")?;
        repo.write("draft", "x")?;
        let seen = basis(&changed_files(path)?, &head(path));
        let since = |seen: &Value| Moved::default().since(path, seen);
        assert!(since(&seen)?.is_empty());
        // The same length again, a new file, a lost one and a committed one.
        repo.write("a.txt", "two\n")?;
        repo.write("new", "")?;
        fs::remove_file(path.join("draft"))?;
        repo.write("b.txt", "later\n")?;
        repo.git(&["commit", "-qm", "user", "b.txt"])?;
        assert_eq!(since(&seen)?, ["a.txt", "b.txt", "draft", "new"]);
        repo.git(&["checkout", "-q", "--orphan", "other"])?;
        repo.git(&["commit", "-qm", "unrelated"])?;
        assert!(since(&seen)?.contains(&"b.txt".to_owned()));
        // An unknown state is never an unchanged one.
        assert!(since(&Value::Null).is_err());
        assert!(since(&json!({"head":"0".repeat(40),"files":{}})).is_err());
        let many = (0..=LIMIT).map(|i| (i.to_string(), None)).collect();
        assert!(basis(&many, "").is_null());
        // Folders without Git work alike.
        let plain = crate::test_support::Fixture::new()?;
        let seen = basis(&changed_files(&plain.path)?, "");
        edit(&plain.path, "x", "")?;
        assert_eq!(Moved::default().since(&plain.path, &seen)?, ["x"]);
        Ok(())
    }

    #[test]
    fn a_copy_is_only_outdated_by_what_did_not_come_from_it() -> Result<()> {
        let repo = Repo::new()?;
        repo.write("mine", "uncommitted\n")?;
        let spec = |id: &str| json!({"id":id,"access":"write","paths":["."],"depends":[]});
        let (a, b) = (repo.copy("a", spec("a"))?, repo.copy("b", spec("b"))?);
        let owned = repo.owned()?;
        edit(Path::new(a.s("path")), "a.txt", "from A\n")?;
        fs::remove_file(Path::new(a.s("path")).join("gone.txt"))?;
        edit(Path::new(b.s("path")), "b.txt", "from B\n")?;
        let (a, b) = (repo.seal(&a)?, repo.seal(&b)?);
        let since = |work: &Value| Moved::default().since_copy(work, false);
        assert!(since(&a)?.is_empty() && since(&b)?.is_empty());
        super::super::fixture::bring(&repo.f.db, &a)?;
        // A stands as it was checked. B never saw what A did.
        assert!(since(&a)?.is_empty());
        assert_eq!(since(&b)?, ["a.txt", "gone.txt"]);
        super::super::fixture::bring(&repo.f.db, &b)?;
        assert_eq!(since(&a)?, ["b.txt"]);
        // The user goes on with a file of A.
        repo.write("a.txt", "from me\n")?;
        assert_eq!(since(&a)?, ["a.txt", "b.txt"]);
        let discarded = Moved::default().since_copy(&a, true)?;
        assert_eq!(discarded, ["a.txt", "b.txt", "gone.txt"]);
        assert_eq!(repo.owned()?, owned);
        fs::remove_dir_all(a.s("path"))?;
        assert!(since(&a).is_err());
        Ok(())
    }
}
