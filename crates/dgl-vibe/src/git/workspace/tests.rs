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
            std::thread::sleep(Duration::from_millis(900));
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
