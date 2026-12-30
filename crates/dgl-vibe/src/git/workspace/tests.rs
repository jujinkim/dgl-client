use super::*;
use crate::git::fixture::*;
use crate::store;
use std::sync::mpsc;

fn spec(access: &str) -> Value {
    json!({"id":"a","access":access,"paths":["."],"depends":[]})
}
fn reason(repo: &Repo) -> &'static str {
    snapshot(&repo.path).err().map_or("", |e| e.0)
}
/// Uncommitted work of every kind next to files that only the user may see.
fn occupy(repo: &Repo) -> Result<()> {
    repo.write("a.txt", "staged\n")?;
    repo.git(&["add", "a.txt"])?;
    repo.write("a.txt", "staged\nand edited\n")?;
    repo.write("staged.txt", "new\n")?;
    repo.git(&["add", "staged.txt"])?;
    repo.write("notes/새 문서.md", "untracked\n")?;
    repo.git(&["rm", "-q", "gone.txt"])?;
    repo.write("ignored/cache", "private\n")?;
    repo.write("ignored/.env", "TOKEN=1\n")?;
    repo.write("debug.log", "log\n")
}

#[test]
fn a_snapshot_has_all_uncommitted_work_and_changes_nothing_of_the_user() -> Result<()> {
    let repo = Repo::new()?;
    occupy(&repo)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        symlink("a.txt", repo.path.join("link"))?;
        fs::set_permissions(repo.path.join("b.txt"), fs::Permissions::from_mode(0o755))?;
    }
    let owned = repo.owned()?;
    let before = status(&repo.path)?;
    let work = repo.copy("one", spec("write"))?;
    let again = snapshot(&repo.path)?;
    assert_eq!(repo.owned()?, owned);
    assert_eq!(status(&repo.path)?, before);

    // The same state gives the same starting point. It is on no branch.
    assert_eq!(again.base, work.s("base"));
    assert_eq!(again.head, repo.git(&["rev-parse", "HEAD"])?);
    let parent = format!("{}^", again.base);
    assert_eq!(repo.git(&["rev-parse", &parent])?, again.head);
    assert_eq!(repo.git(&["for-each-ref", "--contains", &again.base])?, "");
    assert_eq!(repo.git(&["log", "--format=%s"])?, "base");

    let copy = Path::new(work.s("path"));
    let read = |name: &str| fs::read_to_string(copy.join(name)).ok();
    assert_eq!(read("a.txt").as_deref(), Some("staged\nand edited\n"));
    assert_eq!(read("staged.txt").as_deref(), Some("new\n"));
    assert_eq!(read("notes/새 문서.md").as_deref(), Some("untracked\n"));
    for name in ["gone.txt", "ignored/cache", "ignored/.env", "debug.log"] {
        assert_eq!(read(name), None, "{name}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::read_link(copy.join("link"))?, Path::new("a.txt"));
        assert!(copy.join("b.txt").metadata()?.permissions().mode() & 0o100 != 0);
    }
    // The task sees only its own changes, and undoing them restores the user's work.
    assert!(status(copy)?.is_empty());
    edit(copy, "a.txt", "wrong\n")?;
    git(copy, &["checkout", "--", "a.txt"])?;
    assert_eq!(read("a.txt").as_deref(), Some("staged\nand edited\n"));
    Ok(())
}

#[test]
fn a_clean_folder_starts_from_its_own_commit() -> Result<()> {
    let repo = Repo::new()?;
    repo.write("ignored/x", "x")?;
    let objects = repo.git(&["count-objects"])?;
    let from = snapshot(&repo.path)?;
    assert_eq!(from.base, from.head);
    // Staging and reverting leaves a difference only between index and commit.
    repo.write("a.txt", "other\n")?;
    repo.git(&["add", "a.txt"])?;
    repo.write("a.txt", "a.txt\n")?;
    let from = snapshot(&repo.path)?;
    assert_eq!(from.base, from.head);
    assert_ne!(repo.git(&["count-objects"])?, objects); // Only the user's staged file.
    Ok(())
}

#[test]
fn folders_that_cannot_be_copied_faithfully_name_their_reason() -> Result<()> {
    let plain = crate::test_support::Fixture::new()?;
    assert_eq!(snapshot(&plain.path).err(), Some(Problem("folder")));
    git(&plain.path, &["init", "-q"])?;
    assert_eq!(snapshot(&plain.path).err(), Some(Problem("folder")));

    let repo = Repo::new()?;
    assert_eq!(
        snapshot(&repo.path.join("src")).err(),
        Some(Problem("folder"))
    );
    for flag in ["assume-unchanged", "skip-worktree"] {
        repo.git(&["update-index", &format!("--{flag}"), "b.txt"])?;
        repo.write("b.txt", "hidden edit\n")?;
        assert_eq!(reason(&repo), "hidden");
        repo.git(&["update-index", &format!("--no-{flag}"), "b.txt"])?;
        repo.write("b.txt", "b.txt\n")?;
    }
    for name in [
        ".env",
        "conf/.env.local",
        "id_ed25519",
        "tls/server.KEY",
        "credentials.json",
    ] {
        repo.write(name, "secret\n")?;
        let objects = repo.git(&["count-objects"])?;
        assert_eq!(reason(&repo), "sensitive", "{name}");
        assert_eq!(repo.git(&["count-objects"])?, objects);
        fs::remove_file(repo.path.join(name))?;
    }
    repo.write(".env.example", "TOKEN=\n")?;
    assert_eq!(reason(&repo), "");

    let big = fs::File::create(repo.path.join("dump.bin"))?;
    big.set_len(MAX_BYTES + 1)?;
    assert_eq!(reason(&repo), "large");
    fs::remove_file(repo.path.join("dump.bin"))?;

    let inner = repo.path.join("vendor");
    fs::create_dir(&inner)?;
    git(&inner, &["init", "-q"])?;
    edit(&inner, "x", "x")?;
    assert_eq!(reason(&repo), "modules");
    let head = repo.git(&["rev-parse", "HEAD"])?;
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{head},vendor"),
    ])?;
    assert_eq!(reason(&repo), "modules");
    Ok(())
}

#[test]
fn an_unfinished_merge_is_neither_copied_nor_written_to() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "b.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.git(&["checkout", "-qb", "other"])?;
    repo.write("a.txt", "theirs\n")?;
    repo.git(&["commit", "-qam", "theirs"])?;
    repo.git(&["checkout", "-q", "main"])?;
    repo.write("a.txt", "ours\n")?;
    repo.git(&["commit", "-qam", "ours"])?;
    assert_eq!(repo.git(&["merge", "other"]), Err(Problem("git")));
    assert_eq!(reason(&repo), "unmerged");
    let merged = repo.read("a.txt");
    // Even with the commit the task started from.
    let head = repo.git(&["rev-parse", "HEAD"])?;
    let mut same = work.clone();
    same["head"] = json!(head);
    for work in [work, same] {
        assert_eq!(bring(&repo.f.db, &work), Err(Problem("conflict")));
    }
    assert_eq!(repo.read("a.txt"), merged);
    assert_eq!(repo.read("b.txt").as_deref(), Some("b.txt\n"));
    Ok(())
}

#[test]
fn only_the_tasks_own_changes_arrive_next_to_uncommitted_work() -> Result<()> {
    let repo = Repo::new()?;
    occupy(&repo)?;
    let owned = repo.owned()?;
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    edit(copy, "notes/새 문서.md", "untracked\nextended\n")?;
    edit(copy, "src/new.rs", "fn main() {}\n")?;
    fs::write(copy.join("raw.bin"), [0, 159, 146, 150, 10, 13])?;
    fs::remove_file(copy.join("src/deep/한글 file.txt"))?;
    // The user goes on in other files, staged or not.
    repo.write("b.txt", "typed meanwhile\n")?;
    repo.write("later.txt", "later\n")?;
    let work = repo.seal(&work)?;
    assert_eq!(work["status"], "review");
    assert!(work.f("pending") > 0.);
    bring(&repo.f.db, &work)?;

    assert_eq!(repo.owned()?, owned);
    for (name, text) in [
        ("a.txt", "staged\nand edited\n"),
        ("b.txt", "typed meanwhile\n"),
        ("later.txt", "later\n"),
        ("staged.txt", "new\n"),
        ("notes/새 문서.md", "untracked\nextended\n"),
        ("src/new.rs", "fn main() {}\n"),
        ("ignored/.env", "TOKEN=1\n"),
        ("debug.log", "log\n"),
    ] {
        assert_eq!(repo.read(name).as_deref(), Some(text), "{name}");
    }
    assert_eq!(
        fs::read(repo.path.join("raw.bin"))?,
        [0, 159, 146, 150, 10, 13]
    );
    assert!(!repo.path.join("src/deep/한글 file.txt").exists());
    let row = row(&repo.f.db, "one")?;
    assert_eq!(row["status"], "applied");
    assert_eq!(row.f("pending"), 0.);
    // A second press or an old card cannot apply it twice.
    let mut card = row.clone();
    card["owner"] = json!("");
    assert_eq!(bring(&repo.f.db, &card), Err(Problem("stale")));
    Ok(())
}

#[test]
fn a_file_that_changed_since_the_snapshot_is_never_overwritten() -> Result<()> {
    type Edit = fn(&Repo) -> Result<()>;
    let edits: [(&str, Edit); 9] = [
        ("edited", |r| r.write("a.txt", "mine\n")),
        ("edited far away", |r| {
            r.write("b.txt", &format!("{}mine\n", "same\n".repeat(50)))
        }),
        ("deleted", |r| Ok(fs::remove_file(r.path.join("a.txt"))?)),
        ("created", |r| r.write("new.txt", "mine\n")),
        ("ignored in the way", |r| {
            r.write(".git/info/exclude", "new.txt\n")?;
            r.write("new.txt", "mine\n")
        }),
        ("folder in the way", |r| r.write("new.txt/x", "mine\n")),
        ("staged only", |r| {
            r.write("a.txt", "mine\n")?;
            r.git(&["add", "a.txt"]).map(|_| ())
        }),
        ("committed", |r| {
            r.git(&["commit", "-qam", "mine", "--allow-empty"])
                .map(|_| ())
        }),
        ("another branch", |r| {
            r.git(&["checkout", "-qb", "other"])?;
            r.git(&["commit", "-qm", "x", "--allow-empty"]).map(|_| ())
        }),
    ];
    std::thread::scope(|s| {
        for uncommitted in [false, true] {
            for (name, touch) in edits {
                s.spawn(move || {
                    let run = || -> Result<()> {
                        let repo = Repo::new()?;
                        repo.write("b.txt", &"same\n".repeat(50))?;
                        if !uncommitted {
                            repo.git(&["commit", "-qam", "long"])?;
                        }
                        let work = repo.copy("one", spec("write"))?;
                        assert_eq!(work["base"] != work["head"], uncommitted);
                        let copy = Path::new(work.s("path"));
                        edit(copy, "a.txt", "task\n")?;
                        edit(copy, "b.txt", &format!("task\n{}", "same\n".repeat(50)))?;
                        edit(copy, "new.txt", "task\n")?;
                        let work = repo.seal(&work)?;
                        touch(&repo)?;
                        let owned = repo.owned()?;
                        let before = changed_files(&repo.path)?;
                        let text = ["a.txt", "b.txt", "new.txt"].map(|n| repo.read(n));
                        assert!(auto(&repo.f.db, &work).is_err(), "{name}");
                        assert_eq!(repo.owned()?, owned, "{name}");
                        assert_eq!(changed_files(&repo.path)?, before, "{name}");
                        assert_eq!(["a.txt", "b.txt", "new.txt"].map(|n| repo.read(n)), text);
                        // The result is still there for a decision, and nothing waits for it.
                        let left = row(&repo.f.db, "one")?;
                        assert_eq!(left["status"], "review");
                        assert_eq!(left.f("pending"), 0.);
                        check_tree(&left)
                    };
                    run().unwrap_or_else(|e| panic!("{name} {uncommitted}: {e:?}"));
                });
            }
        }
    });
    Ok(())
}

#[test]
fn of_two_changes_to_one_file_only_the_first_arrives() -> Result<()> {
    let repo = Repo::new()?;
    repo.write("a.txt", "user\n")?;
    let works = [
        repo.copy("one", spec("write"))?,
        repo.copy("two", spec("write"))?,
    ];
    assert_eq!(works[0]["base"], works[1]["base"]);
    for (work, text) in works.iter().zip(["first\n", "second\n"]) {
        edit(Path::new(work.s("path")), "a.txt", text)?;
        edit(
            Path::new(work.s("path")),
            &format!("{}.md", work.s("task")),
            text,
        )?;
    }
    let works = [repo.seal(&works[0])?, repo.seal(&works[1])?];
    bring(&repo.f.db, &works[0])?;
    assert_eq!(bring(&repo.f.db, &works[1]), Err(Problem("conflict")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("first\n"));
    assert_eq!(repo.read("two.md"), None);
    // A third task starts from the combined state and may change the file again.
    let work = repo.copy("three", spec("write"))?;
    let copy = Path::new(work.s("path"));
    assert_eq!(fs::read_to_string(copy.join("a.txt"))?, "first\n");
    edit(copy, "a.txt", "first\nthird\n")?;
    bring(&repo.f.db, &repo.seal(&work)?)?;
    assert_eq!(repo.read("a.txt").as_deref(), Some("first\nthird\n"));
    Ok(())
}

#[test]
fn an_edit_between_the_check_and_the_write_wins() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let mut work = repo.seal(&work)?;
    repo.f.db.execute("UPDATE workspace SET pending=1", [])?;
    work["pending"] = json!(1);
    let (db, other) = (repo.connect()?, repo.connect()?);
    let result = std::thread::scope(|s| {
        let work = &work;
        let apply = s.spawn(move || auto(&other, work));
        // The apply gave up the lock to look at the files. Hold it until that is over.
        while row(&db, "one")?.f("pending") == 1. {
            std::thread::sleep(Duration::from_millis(1));
        }
        write(&db, || {
            // Long enough for the check, also while other tests keep Git busy.
            std::thread::sleep(Duration::from_millis(3000));
            assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
            repo.write("a.txt", "saved just now\n")
        })?;
        apply.join().unwrap()
    });
    assert_eq!(result, Err(Problem("conflict")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("saved just now\n"));
    Ok(())
}

#[test]
fn an_apply_that_stopped_halfway_is_finished_but_not_over_new_edits() -> Result<()> {
    for edited in [false, true] {
        let repo = Repo::new()?;
        repo.write("a.txt", "user\n")?;
        let work = repo.copy("one", spec("write"))?;
        let copy = Path::new(work.s("path"));
        edit(copy, "a.txt", "task\n")?;
        edit(copy, "b.txt", "task\n")?;
        edit(copy, "new.txt", "task\n")?;
        fs::remove_file(copy.join("gone.txt"))?;
        let work = repo.seal(&work)?;
        // Killed after two of four files.
        repo.write("a.txt", "task\n")?;
        fs::remove_file(repo.path.join("gone.txt"))?;
        if edited {
            repo.write("b.txt", "mine\n")?;
        }
        let result = bring(&repo.f.db, &work);
        assert_eq!(
            result,
            if edited {
                Err(Problem("conflict"))
            } else {
                Ok(())
            }
        );
        assert_eq!(
            repo.read("b.txt").as_deref(),
            Some(if edited { "mine\n" } else { "task\n" })
        );
        assert_eq!(repo.read("new.txt").is_some(), !edited);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_write_that_fails_halfway_is_undone() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new()?;
    repo.write("a.txt", "user\n")?;
    repo.write("locked/x", "x\n")?;
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    edit(copy, "a.txt", "task\n")?;
    edit(copy, "added.txt", "task\n")?;
    edit(copy, "locked/new.txt", "task\n")?;
    let work = repo.seal(&work)?;
    let owned = repo.owned()?;
    // Git's check passes. Only the write notices that this folder is closed.
    let locked = repo.path.join("locked");
    let readonly = repo.path.join("a.txt");
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o444))?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555))?;
    let time = readonly.metadata()?.modified()?;
    let result = bring(&repo.f.db, &work);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    assert_eq!(result, Err(Problem("git")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("user\n"));
    assert_eq!(readonly.metadata()?.modified()?, time);
    assert_eq!(readonly.metadata()?.permissions().mode() & 0o777, 0o444);
    assert_eq!(repo.read("added.txt"), None);
    assert_eq!(repo.owned()?, owned);
    // Nothing is lost for the next attempt.
    bring(&repo.f.db, &row(&repo.f.db, "one")?)?;
    assert_eq!(repo.read("locked/new.txt").as_deref(), Some("task\n"));
    Ok(())
}

#[test]
fn dirty_directory_replacement_preserves_unrelated_and_new_files() -> Result<()> {
    let repo = Repo::new()?;
    repo.write("draft", "local")?;
    repo.write("dir/a", "original")?;
    let owned = repo.owned()?;
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    fs::remove_file(copy.join("dir/a"))?;
    fs::remove_dir(copy.join("dir"))?;
    edit(copy, "dir", "replacement")?;
    let work = repo.seal(&work)?;
    repo.write("dir/ignored.log", "editor")?;
    assert_eq!(bring(&repo.f.db, &work), Err(Problem("conflict")));
    assert_eq!(repo.read("dir/ignored.log").as_deref(), Some("editor"));
    fs::remove_file(repo.path.join("dir/ignored.log"))?;
    repo.write("dir/a", "editor")?;
    assert_eq!(bring(&repo.f.db, &work), Err(Problem("conflict")));
    assert_eq!(repo.read("dir/a").as_deref(), Some("editor"));
    repo.write("dir/a", "original")?;
    auto(&repo.f.db, &work)?;
    assert_eq!(repo.read("dir").as_deref(), Some("replacement"));
    assert_eq!(repo.read("draft").as_deref(), Some("local"));
    assert_eq!(repo.owned()?, owned);
    Ok(())
}

#[test]
fn an_apply_waits_for_a_writer_only_in_the_process_that_made_the_tree() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    let mut card = work.clone();
    card["owner"] = json!("the client's host process");
    // The writer sits in a nested folder of the same project.
    db.execute(
        "INSERT INTO task(id,run,kind,status,writer,cwd) VALUES('w','r','main','running',1,?)",
        [path_text(&repo.path.join("src"))?],
    )?;
    assert_eq!(bring(db, &card), Err(Problem("busy")));
    let (tx, rx) = mpsc::channel();
    let other = repo.connect()?;
    std::thread::scope(|s| -> Result<()> {
        let work = &work;
        s.spawn(move || tx.send(auto(&other, work)).unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        assert!(store::integrating(db, &repo.path)?); // The next writer stays behind it.
        assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
        db.execute("UPDATE task SET status='done' WHERE id='w'", [])?;
        assert_eq!(rx.recv_timeout(Duration::from_secs(20)), Ok(Ok(())));
        Ok(())
    })?;
    assert_eq!(repo.read("a.txt").as_deref(), Some("task\n"));
    assert!(!store::integrating(db, &repo.path)?);
    Ok(())
}

#[test]
fn stopping_the_run_ends_a_waiting_apply_without_writing() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    db.execute(
        "INSERT INTO task(id,run,kind,status,writer,cwd) VALUES('w','r','main','running',1,?)",
        [path_text(&repo.path)?],
    )?;
    let other = repo.connect()?;
    let result = std::thread::scope(|s| {
        let work = &work;
        let apply = s.spawn(move || auto(&other, work));
        std::thread::sleep(Duration::from_millis(300));
        db.execute("UPDATE run SET status='stopping'", [])?;
        db.execute("UPDATE task SET status='stopped' WHERE id='w'", [])?;
        apply.join().unwrap()
    });
    assert_eq!(result, Err(Problem("stale")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    // The user can still take the result over later.
    db.execute("UPDATE run SET status='stopped'", [])?;
    write(db, || apply(db, &work, work.s("digest")))?;
    assert_eq!(repo.read("a.txt").as_deref(), Some("task\n"));
    Ok(())
}

#[test]
fn a_reader_that_cannot_be_held_to_reading_never_reaches_the_folder() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("read"))?;
    edit(Path::new(work.s("path")), "a.txt", "unasked\n")?;
    let work = repo.seal(&work)?;
    assert_eq!(work["status"], "clean");
    assert_eq!(work.f("pending"), 0.);
    assert_eq!(bring(&repo.f.db, &work), Err(Problem("stale")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    // Its tree is kept like every other.
    assert!(Path::new(work.s("path")).join("a.txt").exists());
    Ok(())
}

#[test]
fn a_worker_that_lost_its_task_cannot_seal_a_result() -> Result<()> {
    for change in [
        "UPDATE task SET token='other'",
        "UPDATE run SET status='stopping'",
    ] {
        let repo = Repo::new()?;
        let work = repo.copy("one", spec("write"))?;
        edit(Path::new(work.s("path")), "a.txt", "task\n")?;
        // Reading a large tree takes a while. Another process must get its turn.
        git(
            &repo.path,
            &["config", "filter.slow.clean", "sleep 0.5; cat"],
        )?;
        repo.write(".git/info/attributes", "a.txt filter=slow\n")?;
        let (db, other) = (repo.connect()?, repo.connect()?);
        let (result, blocked) = std::thread::scope(|s| {
            let work = &work;
            let seal = s.spawn(move || seal(&other, work));
            while db.one("SELECT heartbeat FROM task", [])?.f("heartbeat") < now() + 60. {
                std::thread::sleep(Duration::from_millis(1));
            }
            let start = Instant::now();
            write(&db, || Ok(db.execute(change, [])?))?;
            let blocked = start.elapsed();
            Ok::<_, Problem>((seal.join().unwrap(), blocked))
        })?;
        assert_eq!(result.err(), Some(Problem("stale")), "{change}");
        assert!(blocked < Duration::from_millis(400), "{blocked:?}");
        let left = row(&db, "one")?;
        assert_eq!(left["status"], "working");
        assert_eq!(left["digest"], "");
        assert_eq!(db.one("SELECT status FROM task", [])?["status"], "running");
    }
    Ok(())
}

#[test]
fn a_task_cannot_hide_changes_or_smuggle_in_a_repository() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    edit(copy, "a.txt", "hidden\n")?;
    git(copy, &["update-index", "--assume-unchanged", "a.txt"])?;
    assert!(status(copy)?.is_empty());
    let change = change(&work)?;
    assert!(String::from_utf8_lossy(&change.data).contains("+hidden"));
    assert!(change.names?.contains("a.txt"));
    // It would arrive as an empty folder.
    let inner = copy.join("vendor");
    fs::create_dir(&inner)?;
    git(&inner, &["init", "-q"])?;
    edit(&inner, "x", "x")?;
    git(&inner, &["add", "x"])?;
    let who = ["-c", "user.name=x", "-c", "user.email=x@x"];
    git(&inner, &[&who[..], &["commit", "-qm", "x"]].concat())?;
    let work = repo.seal(&work)?;
    assert_eq!(bring(&repo.f.db, &work), Err(Problem("conflict")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    // A commit or a branch in the copy is not a result that can be reviewed.
    git(
        copy,
        &[&who[..], &["commit", "-qam", "x", "--allow-empty"]].concat(),
    )?;
    assert_eq!(check_tree(&work), Err(Problem("conflict")));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_link_in_the_folder_cannot_redirect_a_write() -> Result<()> {
    let repo = Repo::new()?;
    let outside = tempfile::tempdir()?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "src/new.txt", "task\n")?;
    let work = repo.seal(&work)?;
    fs::rename(repo.path.join("src"), outside.path().join("src"))?;
    std::os::unix::fs::symlink(outside.path().join("src"), repo.path.join("src"))?;
    assert!(bring(&repo.f.db, &work).is_err());
    assert!(!outside.path().join("src/new.txt").exists());
    Ok(())
}

#[test]
fn trees_of_an_older_runner_can_still_be_applied() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    repo.seal(&work)?;
    db.execute("UPDATE workspace SET head='',owner='',pending=0", [])?;
    bring(db, &row(db, "one")?)?;
    assert_eq!(repo.read("a.txt").as_deref(), Some("task\n"));
    Ok(())
}

#[test]
fn sensitive_index_states_never_write_a_snapshot_object() -> Result<()> {
    let repo = Repo::new()?;
    repo.write(".env", "not staged")?;
    repo.git(&["add", "-N", ".env"])?;
    let objects = repo.git(&["count-objects"])?;
    assert_eq!(reason(&repo), "sensitive");
    assert_eq!(repo.git(&["count-objects"])?, objects);
    repo.write(".env", "tracked example")?;
    repo.git(&["commit", "-qam", "example"])?;
    repo.write(".git/info/exclude", ".env\n")?;
    repo.git(&["rm", "--cached", ".env"])?;
    repo.write(".env", "local credential")?;
    let objects = repo.git(&["count-objects"])?;
    let owned = repo.owned()?;
    assert_eq!(reason(&repo), "sensitive");
    assert_eq!(repo.git(&["count-objects"])?, objects);
    assert_eq!(repo.owned()?, owned);
    Ok(())
}

#[test]
fn hidden_changes_in_either_folder_cannot_bypass_automatic_review() -> Result<()> {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let repo = Repo::new()?;
        let db = &repo.f.db;
        let work = repo.copy("scope", json!({"access":"write","paths":["b.txt"]}))?;
        let path = Path::new(work.s("path"));
        edit(path, "a.txt", "outside scope")?;
        git(path, &["update-index", flag, "a.txt"])?;
        assert!(status(path)?.is_empty());
        let work = repo.seal(&work)?;
        assert_eq!(work["status"], "review");
        assert_eq!(work.f("pending"), 0.);
        assert_eq!(auto(db, &work), Err(Problem("stale")));
        assert_eq!(inspection(&work, None)?["files"], json!(["a.txt"]));
        assert!(
            inspection(&work, Some("a.txt"))?
                .s("text")
                .contains("+outside scope")
        );
        assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));

        let work = repo.copy("source", spec("write"))?;
        edit(Path::new(work.s("path")), "b.txt", "changed")?;
        let work = repo.seal(&work)?;
        repo.git(&["update-index", flag, "b.txt"])?;
        repo.write("b.txt", "local")?;
        assert_eq!(auto(db, &work), Err(Problem("conflict")));
        assert_eq!(repo.read("b.txt").as_deref(), Some("local"));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn rollback_restores_links_and_both_file_directory_transitions() -> Result<()> {
    use std::os::unix::fs::symlink;
    let repo = Repo::new()?;
    let source = &repo.path;
    symlink("missing", source.join("link"))?;
    repo.write("dir/inner/note", "old")?;
    repo.write("second/data", "preserved")?;
    let names = [
        "a.txt",
        "a.txt/sub/new",
        "dir",
        "dir/inner/note",
        "link",
        "second",
        "second/data",
    ]
    .map(String::from);
    let ready = Ready::new(source, vec![], stamps(source, &names))?;
    fs::remove_file(source.join("link"))?;
    repo.write("link", "new")?;
    fs::remove_file(source.join("a.txt"))?;
    repo.write("a.txt/sub/new", "new")?;
    fs::remove_file(source.join("dir/inner/note"))?;
    fs::remove_dir(source.join("dir/inner"))?;
    fs::remove_dir(source.join("dir"))?;
    repo.write("dir", "new")?;
    fs::remove_file(source.join("second/data"))?;
    fs::remove_dir(source.join("second"))?;
    symlink("missing", source.join("second"))?;
    let tmp = tempfile::tempdir()?;
    let proposal = tmp.path();
    for name in ["link", "dir", "a.txt/sub/new"] {
        edit(proposal, name, "new")?;
    }
    symlink("missing", proposal.join("second"))?;
    ready.restore(source, proposal)?;
    assert_eq!(repo.read("second/data").as_deref(), Some("preserved"));
    assert_eq!(fs::read_link(source.join("link"))?, Path::new("missing"));
    assert_eq!(repo.read("dir/inner/note").as_deref(), Some("old"));
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    Ok(())
}

#[test]
fn rollback_preserves_concurrent_edits() -> Result<()> {
    let repo = Repo::new()?;
    let tmp = tempfile::tempdir()?;
    let names = ["a.txt".to_owned(), "b.txt".to_owned()];
    let ready = Ready::new(&repo.path, vec![], stamps(&repo.path, &names))?;
    for name in &names {
        edit(tmp.path(), name, "proposed")?;
        repo.write(name, "proposed")?;
    }
    repo.write("a.txt", "user saved meanwhile")?;
    assert_eq!(
        ready.restore(&repo.path, tmp.path()),
        Err(Problem("conflict"))
    );
    assert_eq!(repo.read("a.txt").as_deref(), Some("user saved meanwhile"));
    assert_eq!(repo.read("b.txt").as_deref(), Some("b.txt\n"));
    Ok(())
}

#[test]
fn recovery_rechecks_stop_ownership_and_manual_application() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "worker")?;
    let work = repo.seal(&work)?;
    let recover = |generation| write(db, || automatic(db, &work, Some(generation)));
    assert_eq!(recover("previous-manager"), Err(Problem("stale")));
    db.execute("UPDATE workspace SET owner='another-worker'", [])?;
    assert_eq!(recover("manager"), Err(Problem("stale")));
    db.execute("UPDATE workspace SET owner=?", [work.s("owner")])?;
    db.execute("UPDATE run SET status='stopping'", [])?;
    assert_eq!(recover("manager"), Err(Problem("stale")));
    assert_eq!(auto(db, &work), Err(Problem("stale")));
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    assert_eq!(row(db, "one")?["pending"], work["pending"]);
    db.execute("UPDATE run SET status='stopped'", [])?;
    bring(db, &work)?;
    auto(db, &work)?; // The other apply already satisfied the request.
    assert_eq!(repo.read("a.txt").as_deref(), Some("worker"));
    Ok(())
}

/// Everything of the user and of the copy that a mere look must leave alone.
fn untouched_state(repo: &Repo, work: &Value) -> Result<(Vec<String>, Files)> {
    let copy = Path::new(work.s("path"));
    let index = Path::new(work.s("admin")).join("index");
    let mut owned = repo.owned()?;
    owned.push(repo.git(&["count-objects", "-v"])?);
    owned.push(repo.git(&["worktree", "list", "--porcelain"])?);
    owned.push(digest(fs::read(index)?));
    owned.push(digest(status(&repo.path)?));
    owned.push(digest(status(copy)?));
    Ok((owned, changed_files(&repo.path)?))
}
/// A sealed copy with an edited, a new, a removed, a moved and a binary file.
fn varied(repo: &Repo) -> Result<Value> {
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    edit(copy, "a.txt", "task\n")?;
    edit(copy, "새 폴더/new file.txt", "task\n")?;
    fs::remove_file(copy.join("gone.txt"))?;
    fs::rename(copy.join("src/deep/한글 file.txt"), copy.join("moved.txt"))?;
    fs::write(copy.join("raw.bin"), [0, 159, 146, 150, 10, 13])?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        symlink("a.txt", copy.join("link"))?;
        fs::set_permissions(copy.join("b.txt"), fs::Permissions::from_mode(0o755))?;
    }
    repo.seal(&work)
}
/// Do by hand what `varied` did, as an editor or another tool would.
fn by_hand(repo: &Repo) -> Result<()> {
    repo.write("a.txt", "task\n")?;
    repo.write("새 폴더/new file.txt", "task\n")?;
    fs::remove_file(repo.path.join("gone.txt"))?;
    fs::rename(
        repo.path.join("src/deep/한글 file.txt"),
        repo.path.join("moved.txt"),
    )?;
    fs::write(repo.path.join("raw.bin"), [0, 159, 146, 150, 10, 13])?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        symlink("a.txt", repo.path.join("link"))?;
        fs::set_permissions(repo.path.join("b.txt"), fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
fn settle(db: &Db, work: &Value) -> Result<bool> {
    let (same, files) = reflected(work)?;
    Ok(same && write(db, || resolve(db, work, &files))?)
}

#[test]
fn a_result_that_is_already_in_the_folder_is_recognized_however_it_got_there() -> Result<()> {
    type Bring = fn(&Repo) -> Result<()>;
    let ways: [(&str, Bring); 6] = [
        ("saved", |_| Ok(())),
        ("staged", |r| r.git(&["add", "-A"]).map(|_| ())),
        ("committed", |r| {
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "mine"]).map(|_| ())
        }),
        ("committed twice beside other work", |r| {
            r.git(&["commit", "-qam", "part"])?;
            r.write("other/later.txt", "later\n")?;
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "rest"])?;
            r.write("other/draft.txt", "draft\n")?;
            r.write(".gitignore", "ignored/\n*.log\n*.tmp\n")
        }),
        ("on another branch", |r| {
            r.git(&["checkout", "-qb", "other"])?;
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "mine"]).map(|_| ())
        }),
        ("merged", |r| {
            r.git(&["checkout", "-qb", "topic"])?;
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "mine"])?;
            r.git(&["checkout", "-q", "main"])?;
            r.write("elsewhere.txt", "x\n")?;
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "elsewhere"])?;
            r.git(&["merge", "-q", "--no-edit", "topic"]).map(|_| ())
        }),
    ];
    std::thread::scope(|s| {
        for (name, way) in ways {
            for older in [false, true] {
                s.spawn(move || {
                    let run = || -> Result<()> {
                        let repo = Repo::new()?;
                        let db = &repo.f.db;
                        // The task began beside uncommitted work, which has no commit.
                        repo.write("mine.txt", "uncommitted\n")?;
                        let mut work = varied(&repo)?;
                        if older {
                            // A tree of an older runner, whose request is long over.
                            db.execute("UPDATE workspace SET head='',owner='',pending=0", [])?;
                            db.execute("UPDATE run SET status='failed'", [])?;
                            work = row(db, "one")?;
                        }
                        assert!(!settle(db, &work)?);
                        by_hand(&repo)?;
                        way(&repo)?;
                        let states = || {
                            db.many(
                                "SELECT r.status AS run,t.* FROM task t JOIN run r ON r.id=t.run",
                                [],
                            )
                        };
                        let (before, state) = (untouched_state(&repo, &work)?, states()?);
                        assert!(settle(db, &work)?);
                        assert_eq!(untouched_state(&repo, &work)?, before);
                        assert_eq!(states()?, state);
                        let mut done = work.clone();
                        done.merge(json!({"status":"applied","pending":0.0}));
                        assert_eq!(row(db, "one")?, done);
                        assert_eq!(store::epoch(db, &repo.path)?, work.s("id"));
                        // Neither a second look nor an old card repeats it.
                        assert!(!settle(db, &work)?);
                        assert!(!settle(db, &done)?);
                        assert_eq!(bring(db, &work), Err(Problem("stale")));
                        assert_eq!(row(db, "one")?, done);
                        check_tree(&work)
                    };
                    run().unwrap_or_else(|e| panic!("{name} {older}: {e:?}"));
                });
            }
        }
    });
    Ok(())
}

#[test]
fn anything_short_of_the_whole_result_stays_for_a_decision() -> Result<()> {
    type Touch = fn(&Repo, &Path) -> Result<()>;
    let cases: [(&str, Touch); 18] = [
        ("one file missing", |r, _| {
            Ok(fs::remove_file(r.path.join("새 폴더/new file.txt"))?)
        }),
        ("a removed file is still there", |r, _| {
            r.write("gone.txt", "gone.txt\n")
        }),
        ("the old name is still there", |r, _| {
            r.write("src/deep/한글 file.txt", "src/deep/한글 file.txt\n")
        }),
        ("edited further", |r, _| r.write("a.txt", "task\nmine\n")),
        ("other bytes", |r, _| {
            Ok(fs::write(
                r.path.join("raw.bin"),
                [0, 159, 146, 150, 10, 10],
            )?)
        }),
        ("committed, then edited", |r, _| {
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "mine"])?;
            r.write("a.txt", "next\n")
        }),
        ("only staged", |r, _| {
            r.git(&["add", "-A"])?;
            r.write("a.txt", "a.txt\n")
        }),
        ("only in history", |r, _| {
            r.git(&["add", "-A"])?;
            r.git(&["commit", "-qm", "mine"])?;
            r.git(&["revert", "--no-edit", "HEAD"]).map(|_| ())
        }),
        ("a folder in the way", |r, _| {
            fs::remove_file(r.path.join("moved.txt"))?;
            r.write("moved.txt/x", "mine\n")
        }),
        ("hidden by a flag", |r, _| {
            r.git(&["update-index", "--assume-unchanged", "a.txt"])
                .map(|_| ())
        }),
        ("left out by a sparse checkout", |r, _| {
            r.git(&["update-index", "--skip-worktree", "gone.txt"])
                .map(|_| ())
        }),
        ("a check that fails", |r, _| {
            r.git(&["config", "filter.broken.clean", "exit 1"])?;
            r.git(&["config", "filter.broken.required", "true"])?;
            r.write(".git/info/attributes", "a.txt filter=broken\n")
        }),
        ("the copy was edited", |_, c| edit(c, "a.txt", "tampered\n")),
        ("the copy has another file", |_, c| edit(c, "extra", "x")),
        ("the copy has a commit", |_, c| {
            let who = ["-c", "user.name=x", "-c", "user.email=x@x"];
            git(
                c,
                &[&who[..], &["commit", "-qm", "x", "--allow-empty"]].concat(),
            )
            .map(|_| ())
        }),
        ("the copy is on a branch", |_, c| {
            git(c, &["checkout", "-qb", "taken"]).map(|_| ())
        }),
        ("the copy is gone", |_, c| Ok(fs::remove_dir_all(c)?)),
        ("the folder is no repository", |r, _| {
            Ok(fs::rename(r.path.join(".git"), r.path.join("git"))?)
        }),
    ];
    std::thread::scope(|s| {
        for (name, touch) in cases {
            s.spawn(move || {
                let run = || -> Result<()> {
                    let repo = Repo::new()?;
                    let work = varied(&repo)?;
                    by_hand(&repo)?;
                    touch(&repo, Path::new(work.s("path")))?;
                    let before = changed_files(&repo.path)?;
                    assert!(!settle(&repo.f.db, &work).unwrap_or(false));
                    assert_eq!(changed_files(&repo.path)?, before);
                    assert_eq!(row(&repo.f.db, "one")?, work);
                    Ok(())
                };
                run().unwrap_or_else(|e| panic!("{name}: {e:?}"));
            });
        }
    });
    Ok(())
}

#[cfg(unix)]
#[test]
fn modes_and_links_belong_to_the_result() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let repo = Repo::new()?;
    let work = varied(&repo)?;
    by_hand(&repo)?;
    let db = &repo.f.db;
    let b = repo.path.join("b.txt");
    fs::set_permissions(&b, fs::Permissions::from_mode(0o644))?;
    assert!(!settle(db, &work)?);
    fs::set_permissions(&b, fs::Permissions::from_mode(0o755))?;
    // A file with the text of the link, then a link to somewhere else.
    let link = repo.path.join("link");
    fs::remove_file(&link)?;
    fs::write(&link, "a.txt")?;
    assert!(!settle(db, &work)?);
    fs::remove_file(&link)?;
    symlink("b.txt", &link)?;
    assert!(!settle(db, &work)?);
    fs::remove_file(&link)?;
    symlink("a.txt", &link)?;
    // The same files behind a linked folder are not files of this one.
    let (inner, outside) = (repo.path.join("새 폴더"), tempfile::tempdir()?);
    fs::rename(&inner, outside.path().join("moved"))?;
    symlink(outside.path().join("moved"), &inner)?;
    assert_eq!(settle(db, &work), Err(Problem("conflict")));
    fs::remove_file(&inner)?;
    fs::rename(outside.path().join("moved"), &inner)?;
    assert!(settle(db, &work)?);
    Ok(())
}

#[test]
fn a_merge_with_conflicts_is_no_decision_until_it_is_resolved() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "b.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.git(&["checkout", "-qb", "other"])?;
    repo.write("a.txt", "theirs\n")?;
    repo.write("b.txt", "task\n")?;
    repo.git(&["commit", "-qam", "theirs"])?;
    repo.git(&["checkout", "-q", "main"])?;
    repo.write("a.txt", "ours\n")?;
    repo.git(&["commit", "-qam", "ours"])?;
    assert_eq!(repo.git(&["merge", "other"]), Err(Problem("git")));
    // The merge already wrote the result of the task, and may still be aborted.
    assert_eq!(repo.read("b.txt").as_deref(), Some("task\n"));
    let (same, seen) = reflected(&work)?;
    assert!(!same && seen.holds(&work));
    repo.write("a.txt", "both\n")?;
    repo.git(&["commit", "-qam", "merged"])?;
    // Only the index tells that another look is worth it.
    assert!(!seen.holds(&work));
    assert!(settle(db, &work)?);
    Ok(())
}

#[test]
fn a_folder_that_is_a_linked_worktree_is_looked_at_with_its_own_index() -> Result<()> {
    let mut repo = Repo::new()?;
    let main = repo.path.clone();
    repo.path = main.with_file_name("linked");
    let linked = path_text(&repo.path)?.to_owned();
    git(&main, &["worktree", "add", "-qb", "linked", &linked])?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "b.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.write("a.txt", "ours\n")?;
    repo.git(&["commit", "-qam", "ours"])?;
    edit(&main, "a.txt", "theirs\n")?;
    git(&main, &["commit", "-qam", "theirs"])?;
    assert_eq!(repo.git(&["merge", "main"]), Err(Problem("git")));
    repo.write("b.txt", "task\n")?;
    let (same, seen) = reflected(&work)?;
    assert!(!same && seen.holds(&work));
    repo.write("a.txt", "both\n")?;
    repo.git(&["commit", "-qam", "merged"])?;
    // Otherwise the answer would count until the next complete look.
    assert!(!seen.holds(&work));
    assert!(settle(&repo.f.db, &work)?);
    Ok(())
}

#[test]
fn what_moves_between_the_look_and_the_lock_is_not_settled() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.write("a.txt", "task\n")?;
    let resolved = |seen: &Evidence| write(db, || resolve(db, &work, seen));
    let (same, files) = reflected(&work)?;
    assert!(same);
    repo.write("a.txt", "mine\n")?;
    assert!(!resolved(&files)?);
    repo.write("a.txt", "task\n")?;
    // The copy is no longer what was verified: other text, another commit, no copy.
    let copy = Path::new(work.s("path"));
    let who = ["-c", "user.name=x", "-c", "user.email=x@x"];
    let (_, files) = reflected(&work)?;
    edit(copy, "a.txt", "tampered\n")?;
    assert!(!resolved(&files)?);
    edit(copy, "a.txt", "task\n")?;
    let (_, files) = reflected(&work)?;
    git(
        copy,
        &[&who[..], &["commit", "-qm", "x", "--allow-empty"]].concat(),
    )?;
    assert!(!resolved(&files)?);
    git(copy, &["update-ref", "--no-deref", "HEAD", work.s("base")])?;
    let (_, files) = reflected(&work)?;
    let aside = copy.with_extension("aside");
    fs::rename(copy, &aside)?;
    assert!(!resolved(&files)?);
    fs::rename(&aside, copy)?;
    let (_, files) = reflected(&work)?;
    // A writer in the folder or in the copy.
    for path in [path_text(&repo.path.join("src"))?, work.s("path")] {
        db.execute(
            "INSERT INTO task(id,run,kind,status,writer,cwd) VALUES('w','r','main','running',1,?)",
            [path],
        )?;
        assert!(!resolved(&files)?);
        db.execute("DELETE FROM task WHERE id='w'", [])?;
    }
    // An automatic apply that is still alive renews its row.
    db.execute("UPDATE workspace SET pending=pending+1", [])?;
    assert!(!resolved(&files)?);
    db.execute("UPDATE workspace SET pending=?", [work.f("pending")])?;
    assert_eq!(row(db, "one")?, work);
    assert!(resolved(&files)?);
    // The apply finds its work done. It neither writes nor reports a conflict.
    auto(db, &work)?;
    assert_eq!(repo.read("a.txt").as_deref(), Some("task\n"));
    Ok(())
}

#[test]
fn a_copy_that_only_removes_files_has_to_be_there_until_the_lock() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    let copy = Path::new(work.s("path"));
    fs::remove_file(copy.join("gone.txt"))?;
    let work = repo.seal(&work)?;
    fs::remove_file(repo.path.join("gone.txt"))?;
    let (same, files) = reflected(&work)?;
    assert!(same && files.holds(&work));
    let aside = copy.with_extension("aside");
    fs::rename(copy, &aside)?;
    assert!(!write(&repo.f.db, || resolve(&repo.f.db, &work, &files))?);
    fs::rename(&aside, copy)?;
    // Missing paths alone cannot prove a deletion if the original folder disappeared.
    let (_, files) = reflected(&work)?;
    let moved = repo.path.with_extension("moved");
    fs::rename(&repo.path, &moved)?;
    assert!(!write(&repo.f.db, || resolve(&repo.f.db, &work, &files))?);
    fs::rename(&moved, &repo.path)?;
    assert!(settle(&repo.f.db, &work)?);
    Ok(())
}

#[test]
fn hiding_a_path_after_the_comparison_keeps_the_review_open() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.write("a.txt", "task\n")?;
    let (same, files) = reflected(&work)?;
    assert!(same);
    repo.git(&["update-index", "--skip-worktree", "a.txt"])?;
    assert!(!write(&repo.f.db, || resolve(&repo.f.db, &work, &files))?);
    assert!(!settle(&repo.f.db, &work)?);
    assert_eq!(row(&repo.f.db, "one")?, work);
    repo.git(&["update-index", "--no-skip-worktree", "a.txt"])?;
    assert!(settle(&repo.f.db, &work)?);
    Ok(())
}

/// More objects in one pack than Git tells apart with its shortest names.
fn grow(repo: &Repo) -> Result<()> {
    let mut blobs = String::new();
    for i in 0..17_000 {
        let text = i.to_string();
        blobs.push_str(&format!("blob\ndata {}\n{text}\n", text.len()));
    }
    let args = ["fast-import", "--quiet"];
    execute(&repo.path, &args, Some(blobs.as_bytes()), None, 40).map(|_| ())
}

#[test]
fn a_repository_that_grew_or_has_other_settings_does_not_make_a_copy_look_tampered_with()
-> Result<()> {
    for (key, value) in [("", ""), ("core.abbrev", "20"), ("diff.noprefix", "true")] {
        let repo = Repo::new()?;
        let db = &repo.f.db;
        let work = varied(&repo)?;
        if key.is_empty() {
            grow(&repo)?;
        } else {
            repo.git(&["config", key, value])?;
        }
        // Otherwise this would show nothing.
        assert_ne!(digest(&change(&work)?.data), work.s("digest"), "{key}");
        assert!(!settle(db, &work)?, "{key}");
        by_hand(&repo)?;
        // Real changes of the copy are still noticed, whether of text, bytes or modes.
        let copy = Path::new(work.s("path"));
        edit(copy, "a.txt", "tampered\n")?;
        assert_eq!(settle(db, &work), Err(Problem("conflict")), "{key}");
        edit(copy, "a.txt", "task\n")?;
        fs::write(copy.join("raw.bin"), [0, 159, 146, 150, 10, 10])?;
        assert_eq!(settle(db, &work), Err(Problem("conflict")), "{key}");
        fs::write(copy.join("raw.bin"), [0, 159, 146, 150, 10, 13])?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |bits| fs::set_permissions(copy.join("b.txt"), fs::Permissions::from_mode(bits));
            mode(0o644)?;
            assert_eq!(settle(db, &work), Err(Problem("conflict")), "{key}");
            mode(0o755)?;
        }
        let before = untouched_state(&repo, &work)?;
        assert!(settle(db, &work)?, "{key}");
        assert_eq!(untouched_state(&repo, &work)?, before, "{key}");
    }
    // Sealed in a repository that was large already, and looked at with other settings.
    let repo = Repo::new()?;
    grow(&repo)?;
    let lines =
        |middle: &str| format!("{}{middle}\n{}", "above\n".repeat(20), "below\n".repeat(20));
    repo.write("long.txt", &lines("old"))?;
    repo.git(&["add", "-A"])?;
    repo.git(&["commit", "-qm", "long"])?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "long.txt", &lines("new"))?;
    let work = repo.seal(&work)?;
    repo.git(&["config", "diff.context", "9"])?;
    assert_ne!(digest(&change(&work)?.data), work.s("digest"));
    repo.write("long.txt", &lines("new"))?;
    assert!(settle(&repo.f.db, &work)?);
    Ok(())
}

#[test]
fn looks_and_applies_at_the_same_time_settle_a_copy_once() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.write("a.txt", "task\n")?;
    db.execute_batch(
        "CREATE TABLE log(x); CREATE TRIGGER once AFTER UPDATE OF status ON workspace
         BEGIN INSERT INTO log VALUES(NEW.status); END;",
    )?;
    let owned = repo.owned()?;
    std::thread::scope(|s| {
        let work = &work;
        for i in 0..6 {
            let db = repo.connect().unwrap();
            s.spawn(move || {
                match i % 3 {
                    0 => drop(settle(&db, work).unwrap()),
                    1 => auto(&db, work).unwrap(),
                    // Outdated only if it starts after another one ended.
                    _ => assert!(matches!(bring(&db, work), Ok(()) | Err(Problem("stale")))),
                }
            });
        }
    });
    assert_eq!(repo.f.count("SELECT count(*) FROM log")?, 1);
    assert_eq!(row(db, "one")?["status"], "applied");
    assert_eq!(repo.read("a.txt").as_deref(), Some("task\n"));
    assert_eq!(repo.owned()?, owned);
    Ok(())
}

#[test]
fn an_apply_in_progress_accepts_that_its_changes_were_found() -> Result<()> {
    let repo = Repo::new()?;
    let work = repo.copy("one", spec("write"))?;
    edit(Path::new(work.s("path")), "a.txt", "task\n")?;
    let work = repo.seal(&work)?;
    repo.write("a.txt", "task\n")?;
    // The pressed apply looks at the copy for a while, and a look ends first.
    git(
        &repo.path,
        &["config", "filter.slow.clean", "sleep 0.5; cat"],
    )?;
    let (_, files) = reflected(&work)?;
    repo.write(".git/info/attributes", "a.txt filter=slow\n")?;
    let (db, other) = (repo.connect()?, repo.connect()?);
    let result = std::thread::scope(|s| {
        let work = &work;
        let apply = s.spawn(move || bring(&other, work));
        std::thread::sleep(Duration::from_millis(250));
        assert!(write(&db, || resolve(&db, work, &files))?);
        Ok::<_, Problem>(apply.join().unwrap())
    })?;
    assert_eq!(result, Ok(()));
    assert_eq!(row(&db, "one")?["status"], "applied");
    Ok(())
}
