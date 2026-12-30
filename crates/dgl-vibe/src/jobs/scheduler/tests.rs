use super::*;
use crate::git::fixture::{self, Repo};
use crate::test_support::{profile, settings};
use std::sync::Barrier;

fn part(name: &str, access: &str, paths: &[&str], deps: &[&str]) -> Value {
    json!({"id":name,"role":"builder","goal":name,"done":"done","target":".","paths":paths,"access":access,"depends":deps})
}
/// Start a run in `repo` whose lead already delegated these tasks.
fn delegate(repo: &Repo, tasks: &[Value]) -> Result<()> {
    let db = &repo.f.db;
    let mut settings = settings();
    settings.merge(json!({"isolate":true,"autoApply":true,"autoPlan":true}));
    db.execute("UPDATE project SET settings=?", [settings.to_string()])?;
    let chat = repo.f.chat("c", 2)?;
    write(db, || {
        submit(
            db,
            &repo.f.project()?,
            &chat,
            &json!("goal"),
            Submission::default(),
        )
    })?;
    let lead = next(db)?;
    let answer = json!({"parallel":3,"tasks":tasks}).to_string();
    let job = db.one(
        "SELECT t.*,r.goal,r.conversation,r.settings,p.path FROM task t JOIN run r ON r.id=t.run,project p WHERE t.id=?",
        [lead.s("id")],
    )?;
    write(db, || {
        db.execute("UPDATE task SET status='done' WHERE id=?", [job.s("id")])?;
        plan::finish_main(db, &job, &answer, &[])
    })
}
fn tick(db: &Db) -> Result<Option<Value>> {
    let Some(claim) = schedule(db, "p", "manager")?.1 else {
        return Ok(None);
    };
    let mut task = db.one("SELECT * FROM task WHERE id=?", [claim.task])?;
    task["name"] = task.decode("spec")?["id"].clone();
    Ok(Some(task))
}
fn next(db: &Db) -> Result<Value> {
    tick(db)?.ok_or(Problem("claim"))
}
fn wait_of(db: &Db, name: &str) -> Result<String> {
    db.scalar(
        "SELECT m.reason FROM task_timing m JOIN task t ON t.id=m.task WHERE json_extract(t.spec,'$.id')=?",
        [name],
    )
}
/// What the worker does around its prompt, in the same order and transactions.
fn work(db: &Db, task: &Value, edit: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let id = task.s("id");
    let isolated = db.exists("SELECT 1 FROM workspace WHERE task=?", [id])?;
    if isolated {
        fixture::open(db, id)?;
    }
    edit(Path::new(task.s("cwd")))?;
    if !isolated {
        return write(db, || finish(db, id));
    }
    report(db, id)?;
    integrate(db, id)
}
fn finish(db: &Db, id: &str) -> Result<()> {
    db.execute("UPDATE task SET status='done' WHERE id=?", [id])?;
    metrics::Trace::default().save(db, id)
}
fn report(db: &Db, id: &str) -> Result<()> {
    write(db, || {
        git::review(db, &fixture::row(db, id)?)?;
        finish(db, id)
    })
}
fn integrate(db: &Db, id: &str) -> Result<()> {
    write(db, || {
        let work = fixture::row(db, id)?;
        if work["status"] == "review"
            && work.f("pending") > 0.
            && git::automatic(db, &work, None).is_err()
        {
            event(db, "c", id, "conflict", "")?;
        }
        Ok(())
    })
}
fn reasons(db: &Db) -> Result<Vec<String>> {
    db.many(
        "SELECT exchange FROM event WHERE kind='sequential' ORDER BY seq",
        [],
    )?
    .iter()
    .map(|e| Ok(e.decode("exchange")?.s("reason").to_owned()))
    .collect()
}

#[test]
fn followers_of_an_integrated_task_overlap_and_the_last_one_sees_them_all() -> Result<()> {
    let repo = Repo::new()?;
    repo.write("a.txt", "typed by the user\n")?;
    repo.git(&["add", "a.txt"])?;
    repo.write("draft.md", "draft\n")?;
    let owned = repo.owned()?;
    let mut tasks = vec![part("A", "write", &["api.txt"], &[])];
    for name in ["B", "C", "D"] {
        tasks.push(part(
            name,
            "write",
            &[&format!("result-{name}.txt")],
            &["A"],
        ));
    }
    tasks.push(part("E", "write", &["all.txt"], &["B", "C", "D"]));
    delegate(&repo, &tasks)?;
    let db = &repo.f.db;

    let first = next(db)?;
    assert_eq!(first["name"], "A");
    assert!(tick(db)?.is_none());
    work(db, &first, |dir| fixture::edit(dir, "api.txt", "from A\n"))?;
    assert_eq!(repo.read("api.txt").as_deref(), Some("from A\n"));

    // All three are admitted before one of them finishes. The barrier would hang
    // if they could not run at the same time.
    let middle = [next(db)?, next(db)?, next(db)?];
    let names: Vec<_> = middle.iter().map(|t| t.s("name")).collect();
    assert_eq!(names, ["B", "C", "D"]);
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "E")?, "slots");
    let together = Barrier::new(3);
    std::thread::scope(|s| {
        let threads: Vec<_> = middle
            .iter()
            .map(|task| {
                let db = repo.connect().unwrap();
                let together = &together;
                s.spawn(move || {
                    work(&db, task, |dir| {
                        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
                        assert_eq!(read("api.txt"), "from A\n");
                        assert_eq!(read("a.txt"), "typed by the user\n");
                        assert_eq!(read("draft.md"), "draft\n");
                        together.wait();
                        let name = task.s("name");
                        fixture::edit(dir, &format!("result-{name}.txt"), name)?;
                        together.wait();
                        Ok(())
                    })
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap().unwrap();
        }
    });
    let bases = db.many(
        "SELECT DISTINCT w.base,w.head FROM workspace w JOIN task t ON t.id=w.task
         WHERE json_extract(t.spec,'$.id') IN ('B','C','D')",
        [],
    )?;
    assert_eq!(bases.len(), 1);
    assert_ne!(bases[0]["base"], bases[0]["head"]);

    let last = next(db)?;
    assert_eq!(last["name"], "E");
    work(db, &last, |dir| {
        let parts =
            ["B", "C", "D"].map(|n| std::fs::read_to_string(dir.join(format!("result-{n}.txt"))));
        let text: String = parts.into_iter().map(|t| t.unwrap()).collect();
        fixture::edit(dir, "all.txt", &text)
    })?;
    assert_eq!(repo.read("all.txt").as_deref(), Some("BCD"));
    assert_eq!(repo.owned()?, owned);
    assert_eq!(repo.read("a.txt").as_deref(), Some("typed by the user\n"));
    assert_eq!(repo.read("draft.md").as_deref(), Some("draft\n"));
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM workspace WHERE status='applied'")?,
        5
    );
    assert!(reasons(db)?.is_empty());
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM event WHERE kind='conflict'")?,
        0
    );

    // The same result through the public measurements.
    let mut rows = db.many(
        "SELECT id,kind,status,round,spec FROM task ORDER BY rowid",
        [],
    )?;
    for row in &mut rows {
        let spec = row.decode("spec")?;
        row["stage"] = json!(spec["depends"].list().len().min(2));
        row["spec"] = spec;
    }
    let run = metrics::snapshot(db, &repo.f.run()?, &rows)?;
    assert_eq!(run["execution"]["peak"], 3);
    let stage = run["stages"]
        .list()
        .iter()
        .find(|s| s["stage"] == 1)
        .unwrap();
    assert_eq!(stage["peak"], 3);
    assert!(stage.f("overlapMs") > 0.);
    Ok(())
}

#[test]
fn independent_tasks_overlap_beside_uncommitted_work_until_the_limit() -> Result<()> {
    let repo = Repo::new()?;
    repo.write("a.txt", "user\n")?;
    let tasks: Vec<_> = ["A", "B", "C", "D"]
        .iter()
        .map(|n| part(n, "write", &[n], &[]))
        .collect();
    delegate(&repo, &tasks)?;
    let db = &repo.f.db;
    let running = [next(db)?, next(db)?, next(db)?];
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "D")?, "slots");
    assert!(!store::busy(db, &repo.path)?);
    // The first free place is used at once, while the others still run.
    work(db, &running[1], |dir| fixture::edit(dir, "B", "b"))?;
    assert_eq!(next(db)?["name"], "D");
    assert_eq!(repo.read("B").as_deref(), Some("b"));
    Ok(())
}

#[test]
fn without_a_faithful_copy_disjoint_paths_never_allow_a_second_writer() -> Result<()> {
    let repo = Repo::new()?;
    repo.write(".env", "TOKEN=1\n")?;
    delegate(
        &repo,
        &[
            part("A", "write", &["left"], &[]),
            part("B", "write", &["right"], &[]),
            part("R", "read", &["."], &[]),
        ],
    )?;
    let db = &repo.f.db;
    let first = next(db)?;
    assert_eq!(first["cwd"], json!(repo.path));
    let reader = next(db)?; // Reading is still possible meanwhile.
    assert_eq!(reader["name"], "R");
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "B")?, "writer");
    // It wrote outside of the paths it promised.
    work(db, &first, |dir| fixture::edit(dir, "right/x", "A"))?;
    let second = next(db)?;
    assert_eq!(second["cwd"], json!(repo.path));
    assert_eq!(reasons(db)?, ["sensitive", "sensitive"]);
    assert_eq!(repo.f.count("SELECT count(*) FROM workspace")?, 0);
    Ok(())
}

#[test]
fn a_result_outside_its_paths_is_kept_for_a_decision() -> Result<()> {
    let repo = Repo::new()?;
    delegate(
        &repo,
        &[
            part("A", "write", &["left"], &[]),
            part("B", "write", &["right"], &["A"]),
        ],
    )?;
    let db = &repo.f.db;
    let task = next(db)?;
    fixture::open(db, task.s("id"))?;
    fixture::edit(Path::new(task.s("cwd")), "right/x", "A")?;
    report(db, task.s("id"))?;
    let left = fixture::row(db, task.s("id"))?;
    assert_eq!(left["status"], "review");
    assert_eq!(left.f("pending"), 0.); // Nobody will apply it by itself.
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "B")?, "review");
    assert_eq!(repo.f.status()?, "waiting");
    let run = repo.f.run()?;
    assert!(run.f("reviewDeadline") > now());
    assert_eq!(reviews(db, run.s("id"))?[0]["reason"], "scope");
    assert!(tick(db)?.is_none());
    assert_eq!(repo.f.run()?["reviewDeadline"], run["reviewDeadline"]);
    assert_eq!(repo.read("right/x"), None);
    fixture::bring(db, &left)?; // The user accepts it.
    assert_eq!(repo.f.status()?, "running");
    assert!(repo.f.run()?["reviewDeadline"].is_null());
    assert_eq!(next(db)?["name"], "B");
    Ok(())
}

#[test]
fn expired_review_uses_the_frozen_choice_and_only_the_needed_copy() -> Result<()> {
    for (yolo, conflict) in [(false, false), (true, false), (true, true)] {
        let repo = Repo::new()?;
        delegate(
            &repo,
            &[
                part("tabs", "write", &["tabs"], &[]),
                part("extra", "write", &["extra"], &[]),
                part("verify", "read", &["."], &["tabs"]),
            ],
        )?;
        let db = &repo.f.db;
        db.execute(
            "UPDATE run SET settings=json_set(settings,'$.yolo',json(?))",
            [yolo.to_string()],
        )?;
        let (a, b) = (next(db)?, next(db)?);
        work(db, &a, |dir| {
            fixture::edit(dir, "accessibility.rs", "change")
        })?;
        assert!(tick(db)?.is_none());
        assert_eq!(repo.f.status()?, "running"); // Still an independent worker.
        work(db, &b, |dir| {
            fixture::edit(dir, "unrelated", "keep in copy")
        })?;
        assert!(tick(db)?.is_none());
        assert_eq!(repo.f.status()?, "waiting");
        let run = repo.f.run()?;
        assert_eq!(
            decision(db, &run)?["action"],
            if yolo { "apply" } else { "stop" }
        );
        assert_eq!(reviews(db, run.s("id"))?.len(), 1);
        assert!(tick(&repo.connect()?)?.is_none());
        assert_eq!(repo.f.run()?["reviewDeadline"], run["reviewDeadline"]);
        if conflict {
            repo.write("accessibility.rs", "local")?;
        }
        db.execute("UPDATE run SET reviewDeadline=1", [])?;
        assert!(schedule(db, "p", "wrong-generation").is_err());
        assert_eq!(repo.f.status()?, "waiting");
        assert!(tick(db)?.is_none());
        let follower = tick(&repo.connect()?)?;
        if yolo && !conflict {
            assert_eq!(follower.unwrap()["name"], "verify");
            assert_eq!(repo.read("accessibility.rs").as_deref(), Some("change"));
            assert_eq!(fixture::row(db, a.s("id"))?["status"], "applied");
        } else {
            assert!(follower.is_none());
            assert_eq!(repo.f.status()?, "stopped");
            assert_eq!(
                repo.read("accessibility.rs").as_deref(),
                conflict.then_some("local")
            );
            assert_eq!(fixture::row(db, a.s("id"))?["status"], "review");
            assert_eq!(
                repo.f
                    .count("SELECT count(*) FROM event WHERE kind='failed'")?,
                1
            );
        }
        assert!(tick(db)?.is_none());
        assert_eq!(repo.read("unrelated"), None);
        assert_eq!(fixture::row(db, b.s("id"))?["status"], "review");
        assert_eq!(
            repo.f
                .count("SELECT count(*) FROM event WHERE kind='approved' AND state='timeout'")?,
            i64::from(yolo)
        );
    }
    Ok(())
}

#[test]
fn an_expired_review_cannot_override_a_stop_or_a_changed_copy() -> Result<()> {
    for cancel in [true, false] {
        let repo = Repo::new()?;
        delegate(
            &repo,
            &[
                part("edit", "write", &["a"], &[]),
                part("verify", "read", &["."], &["edit"]),
            ],
        )?;
        let db = &repo.f.db;
        db.execute("UPDATE run SET settings=json_set(settings,'$.yolo',json('true'),'$.autoApply',json('false'))", [])?;
        let task = next(db)?;
        work(db, &task, |dir| fixture::edit(dir, "a", "original patch"))?;
        assert!(tick(db)?.is_none());
        let run = repo.f.run()?;
        assert_eq!(reviews(db, run.s("id"))?[0]["reason"], "manual");
        db.execute("UPDATE run SET reviewDeadline=1", [])?;
        assert!(tick(db)?.is_none());
        assert!(pending_apply(db, run.s("id"))?);
        if cancel {
            write(db, || stop(db, run.s("id"), false))?;
        } else {
            fixture::edit(Path::new(task.s("cwd")), "a", "changed after seal")?;
        }
        for _ in 0..2 {
            assert!(tick(db)?.is_none());
            assert_eq!(repo.f.status()?, "stopped");
            assert!(!pending_apply(db, run.s("id"))?);
            assert_eq!(repo.read("a"), None);
            assert_eq!(fixture::row(db, task.s("id"))?["status"], "review");
        }
    }
    Ok(())
}

#[test]
fn a_follower_starts_once_the_user_committed_what_it_waits_for() -> Result<()> {
    let repo = Repo::new()?;
    delegate(
        &repo,
        &[
            part("A", "write", &["left"], &[]),
            part("B", "write", &["right"], &["A"]),
        ],
    )?;
    let db = &repo.f.db;
    db.execute(
        "UPDATE run SET settings=json_set(settings,'$.autoApply',json('false'))",
        [],
    )?;
    let task = next(db)?;
    let id = task.s("id");
    fixture::open(db, id)?;
    for name in ["left/one", "left/two"] {
        fixture::edit(Path::new(task.s("cwd")), name, "A")?;
    }
    report(db, id)?;
    let left = fixture::row(db, id)?;
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "B")?, "review");
    // Half of it does not let B start.
    repo.write("left/one", "A")?;
    assert!(!git::reflected(&left)?.0);
    repo.write("left/two", "A")?;
    repo.git(&["add", "-A"])?;
    repo.git(&["commit", "-qm", "by the user"])?;
    let (same, files) = git::reflected(&left)?;
    assert!(same && write(db, || git::resolve(db, &left, &files))?);
    assert_eq!(repo.f.status()?, "running");
    let follower = next(db)?;
    assert_eq!(follower["name"], "B");
    // Its copy starts from the commit that has the changes of A.
    let copy = fixture::open(db, follower.s("id"))?;
    assert_eq!(copy["base"], json!(repo.git(&["rev-parse", "HEAD"])?));
    assert!(Path::new(copy.s("path")).join("left/two").exists());
    Ok(())
}

#[test]
fn a_conflict_holds_back_only_what_depends_on_it() -> Result<()> {
    let repo = Repo::new()?;
    delegate(
        &repo,
        &[
            part("A", "write", &["same"], &[]),
            part("B", "write", &["same"], &[]),
            part("C", "write", &["c"], &["A"]),
            part("D", "write", &["d"], &["B"]),
        ],
    )?;
    let db = &repo.f.db;
    let (a, b) = (next(db)?, next(db)?);
    work(db, &a, |dir| fixture::edit(dir, "same", "A"))?;
    work(db, &b, |dir| fixture::edit(dir, "same", "B"))?;
    assert_eq!(repo.read("same").as_deref(), Some("A"));
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM event WHERE kind='conflict'")?,
        1
    );
    let c = next(db)?;
    assert_eq!(c["name"], "C");
    assert!(tick(db)?.is_none());
    assert_eq!(wait_of(db, "D")?, "review");
    let kept = std::fs::read_to_string(Path::new(b.s("cwd")).join("same"))?;
    assert_eq!(kept, "B");
    Ok(())
}

#[test]
fn unreliable_readers_get_one_stable_copy_each_and_cannot_change_the_folder() -> Result<()> {
    for isolate in [true, false] {
        let repo = Repo::new()?;
        repo.write("a.txt", "under review\n")?;
        delegate(
            &repo,
            &[
                part("A", "read", &["."], &[]),
                part("B", "read", &["."], &[]),
                part("C", "write", &["c"], &["A", "B"]),
            ],
        )?;
        let db = &repo.f.db;
        db.execute(
            "UPDATE task SET profile=? WHERE kind='work'",
            [profile("Agy").to_string()],
        )?;
        if !isolate {
            db.execute(
                "UPDATE run SET settings=json_set(settings,'$.isolate',json('false'))",
                [],
            )?;
        }
        let first = next(db)?;
        if !isolate {
            // No copy, so it keeps the folder to itself.
            assert_eq!(first["cwd"], json!(repo.path));
            assert!(tick(db)?.is_none());
            assert_eq!(wait_of(db, "B")?, "writer");
            continue;
        }
        let second = next(db)?;
        repo.write("a.txt", "edited during the review\n")?;
        for task in [first, second] {
            work(db, &task, |dir| {
                let text = std::fs::read_to_string(dir.join("a.txt"))?;
                assert_eq!(text, "under review\n");
                fixture::edit(dir, "a.txt", "changed by a reader\n")
            })?;
        }
        assert_eq!(
            repo.read("a.txt").as_deref(),
            Some("edited during the review\n")
        );
        assert_eq!(next(db)?["name"], "C"); // Nothing to decide, nothing to wait for.
    }
    Ok(())
}

#[test]
fn the_lead_and_the_next_writer_wait_for_changes_on_their_way() -> Result<()> {
    let repo = Repo::new()?;
    delegate(&repo, &[part("A", "write", &["a"], &[])])?;
    let db = &repo.f.db;
    let task = next(db)?;
    let id = task.s("id");
    fixture::open(db, id)?;
    fixture::edit(Path::new(task.s("cwd")), "a", "A")?;
    report(db, id)?;
    // The worker has not started its apply yet.
    let chat = repo.f.chat("other", 0)?;
    submit(
        db,
        &repo.f.project()?,
        &chat,
        &json!("other"),
        Submission::default(),
    )?;
    assert!(tick(db)?.is_none());
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM task WHERE kind='review'")?,
        0
    );
    integrate(db, id)?;
    let waits = db.one(
        "SELECT m.waits,m.reason FROM task_timing m JOIN task t ON t.id=m.task WHERE t.kind='main'",
        [],
    )?;
    assert_eq!(waits["reason"], "writer");
    assert_eq!(next(db)?["kind"], "main");
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM task WHERE kind='review'")?,
        1
    );
    assert_eq!(repo.read("a").as_deref(), Some("A"));
    Ok(())
}

#[test]
fn the_manager_finishes_what_a_dead_worker_left_behind() -> Result<()> {
    for edited in [false, true] {
        let repo = Repo::new()?;
        delegate(
            &repo,
            &[
                part("A", "write", &["."], &[]),
                part("B", "write", &["b"], &["A"]),
            ],
        )?;
        let db = &repo.f.db;
        let task = next(db)?;
        fixture::open(db, task.s("id"))?;
        for name in ["a.txt", "b.txt", "new.txt"] {
            fixture::edit(Path::new(task.s("cwd")), name, "A")?;
        }
        report(db, task.s("id"))?;
        // It died while Git had written one of three files.
        repo.write("a.txt", "A")?;
        if edited {
            repo.write("b.txt", "mine")?;
        }
        assert!(tick(db)?.is_none());
        interrupted(db, task.s("id"))?;
        assert_eq!(schedule(db, "p", "old").err(), Some(Problem("stale")));
        assert_eq!(repo.read("new.txt"), None);
        let follower = tick(db)?;
        if edited {
            assert!(follower.is_none());
            assert_eq!(wait_of(db, "B")?, "review");
            assert_eq!(repo.read("b.txt").as_deref(), Some("mine"));
            assert_eq!(
                repo.f
                    .count("SELECT count(*) FROM event WHERE kind='conflict'")?,
                1
            );
            assert!(tick(db)?.is_none()); // Tried and reported only once.
            assert_eq!(
                repo.f
                    .count("SELECT count(*) FROM event WHERE kind='conflict'")?,
                1
            );
        } else {
            assert_eq!(follower.unwrap()["name"], "B");
            assert_eq!(repo.read("new.txt").as_deref(), Some("A"));
        }
    }
    Ok(())
}

#[test]
fn recovery_retries_busy_source_and_copy_without_reporting_a_conflict() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    delegate(&repo, &[part("A", "write", &["a.txt"], &[])])?;
    let task = next(db)?;
    let id = task.s("id");
    fixture::open(db, id)?;
    fixture::edit(Path::new(task.s("cwd")), "a.txt", "A")?;
    report(db, id)?;
    interrupted(db, id)?;
    let pending = fixture::row(db, id)?["pending"].clone();
    for path in [path_text(&repo.path)?, task.s("cwd")] {
        db.execute(
            "INSERT INTO task(id,run,kind,status,writer,cwd,heartbeat) VALUES('other',?,'main','running',1,?,?)",
            params![task.s("run"), path, now()],
        )?;
        recover(db, "p", "manager")?;
        assert_eq!(fixture::row(db, id)?["pending"], pending);
        assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
        db.execute("DELETE FROM task WHERE id='other'", [])?;
    }
    // Place a writer between the first busy check and the recheck after prepare.
    db.execute_batch(
        "CREATE TEMP TRIGGER concurrent_writer AFTER UPDATE OF pending ON workspace
         WHEN NEW.pending > OLD.pending BEGIN
         INSERT INTO task(id,run,kind,status,writer,cwd)
            SELECT 'other',run,'main','running',1,NEW.source FROM task WHERE id=NEW.task;
         END;",
    )?;
    recover(db, "p", "manager")?;
    assert_eq!(fixture::row(db, id)?["pending"], pending);
    assert_eq!(repo.read("a.txt").as_deref(), Some("a.txt\n"));
    assert_eq!(
        repo.f
            .count("SELECT count(*) FROM event WHERE kind='conflict'")?,
        0
    );
    db.execute_batch("DROP TRIGGER concurrent_writer; DELETE FROM task WHERE id='other'")?;
    recover(db, "p", "manager")?;
    assert_eq!(fixture::row(db, id)?["status"], "applied");
    assert_eq!(repo.read("a.txt").as_deref(), Some("A"));
    Ok(())
}

#[test]
fn a_task_that_ended_before_its_copy_existed_leaves_nothing_to_resolve() -> Result<()> {
    let repo = Repo::new()?;
    delegate(&repo, &[part("A", "write", &["a"], &[])])?;
    let db = &repo.f.db;
    let task = next(db)?;
    // A large checkout sends no heartbeat for a while. That is not a dead worker.
    db.execute(
        "UPDATE task SET heartbeat=? WHERE status='running'",
        [now() - WORKER_TIMEOUT - 60.],
    )?;
    assert!(tick(db)?.is_none());
    assert_eq!(repo.f.status()?, "running");
    db.execute(
        "UPDATE task SET heartbeat=? WHERE status='running'",
        [now() - WORKER_TIMEOUT - git::CREATING - 1.],
    )?;
    assert!(tick(db)?.is_none());
    assert_eq!(repo.f.status()?, "failed");
    assert_eq!(fixture::row(db, task.s("id"))?["status"], "clean");
    Ok(())
}

#[test]
fn replacement_manager_settles_only_abandoned_copies_without_edits() -> Result<()> {
    for (kind, left) in [
        ("empty", "clean"),
        ("partial", "clean"),
        ("no-index", "clean"),
        ("partial-edit", "creating"),
        ("created", "clean"),
        ("working", "clean"),
        ("unverified", "creating"),
        ("edited", "working"),
        ("ignored", "working"),
    ] {
        let repo = Repo::new()?;
        delegate(&repo, &[part("A", "write", &["."], &[])])?;
        let db = &repo.f.db;
        let task = next(db)?;
        let id = task.s("id");
        let dir = Path::new(task.s("cwd"));
        match kind {
            "empty" => std::fs::create_dir_all(dir)?,
            "unverified" => fixture::edit(dir, "new", "editor")?,
            "created" | "partial" | "no-index" | "partial-edit" => {
                // Checkout has not yet reported its admin path to the worker.
                let admin = git::create(&fixture::row(db, id)?)?;
                if kind != "created" {
                    std::fs::remove_file(dir.join("a.txt"))?;
                }
                if matches!(kind, "no-index" | "partial-edit") {
                    std::fs::remove_file(Path::new(&admin).join("index"))?;
                }
                if kind == "partial-edit" {
                    fixture::edit(dir, "new", "editor")?;
                }
            }
            _ => {
                fixture::open(db, id)?;
                if kind != "working" {
                    fixture::edit(
                        dir,
                        if kind == "ignored" {
                            "ignored/new"
                        } else {
                            "new"
                        },
                        "editor",
                    )?;
                }
            }
        }
        db.execute("UPDATE project SET generation='replacement'", [])?;
        let step = || schedule(db, "p", "replacement");
        assert!(step()?.1.is_none());
        assert_eq!(repo.f.status()?, "running");
        db.execute("UPDATE task SET heartbeat=0 WHERE id=?", [id])?;
        assert_eq!(tick(db).err(), Some(Problem("stale")));
        assert!(step()?.1.is_none());
        assert_eq!(repo.f.status()?, "failed");
        assert_eq!(fixture::row(db, id)?["status"], left, "{kind}");
        assert!(dir.exists());
        if left != "clean" {
            let name = if kind == "ignored" {
                "ignored/new"
            } else {
                "new"
            };
            assert_eq!(std::fs::read_to_string(dir.join(name))?, "editor");
        }
    }
    Ok(())
}

#[test]
fn only_an_unchanged_copy_of_an_ended_process_is_settled() -> Result<()> {
    // Nothing done, unfinished work, and work that the tree's own index hides.
    for (kind, left) in [("none", "clean"), ("new", "working"), ("hidden", "working")] {
        let repo = Repo::new()?;
        repo.write("mine", "uncommitted")?;
        delegate(&repo, &[part("A", "write", &["."], &[])])?;
        let db = &repo.f.db;
        let task = next(db)?;
        let (id, dir) = (task.s("id"), Path::new(task.s("cwd")));
        fixture::open(db, id)?;
        match kind {
            "new" => fixture::edit(dir, "new.txt", "half")?,
            "hidden" => {
                let hide = ["-C", task.s("cwd"), "update-index", "--assume-unchanged"];
                repo.git(&[&hide[..], &["a.txt"]].concat())?;
                fixture::edit(dir, "a.txt", "half")?;
            }
            _ => (),
        }
        // Silent for too long, as after the computer slept. It may still write.
        db.execute("UPDATE task SET heartbeat=0 WHERE id=?", [id])?;
        assert!(tick(db)?.is_none());
        assert_eq!(repo.f.status()?, "failed");
        assert_eq!(fixture::row(db, id)?["status"], "working");
        interrupted(db, id)?;
        assert_eq!(fixture::row(db, id)?["status"], left, "{kind}");
        assert_eq!(repo.read("mine").as_deref(), Some("uncommitted"));
        assert!(dir.exists());
    }
    Ok(())
}

#[test]
fn a_stopped_run_brings_nothing_in_and_a_new_run_starts_from_what_had_arrived() -> Result<()> {
    let repo = Repo::new()?;
    delegate(
        &repo,
        &[
            part("A", "write", &["a"], &[]),
            part("B", "write", &["b"], &["A"]),
        ],
    )?;
    let db = &repo.f.db;
    work(db, &next(db)?, |dir| fixture::edit(dir, "a", "A"))?;
    let task = next(db)?;
    fixture::open(db, task.s("id"))?;
    fixture::edit(Path::new(task.s("cwd")), "b", "half")?;
    let run = repo.f.run()?;
    write(db, || stop(db, run.s("id"), false))?;
    interrupted(db, task.s("id"))?;
    assert!(tick(db)?.is_none());
    assert_eq!(repo.f.status()?, "stopped");
    assert_eq!(repo.read("b"), None);
    assert!(Path::new(task.s("cwd")).join("b").exists());
    // The unfinished tree does not stand in the way of another attempt.
    let mut settings = run.decode("settings")?;
    settings["orchestrate"] = json!(true);
    db.execute(
        "INSERT INTO run(id,conversation,goal,settings,status,round) VALUES('again','c','goal',?,'running',1)",
        [settings.to_string()],
    )?;
    let spec = part("B", "write", &["b"], &[]);
    let lead = json!({"agent":"Codex"});
    add(db, "again", 0, "plan", &json!({}), &lead, "done")?;
    add(db, "again", 1, "work", &spec, &profile("Claude"), "queued")?;
    let task = next(db)?;
    work(db, &task, |dir| {
        assert_eq!(std::fs::read_to_string(dir.join("a"))?, "A");
        fixture::edit(dir, "b", "B")
    })?;
    assert_eq!(repo.read("b").as_deref(), Some("B"));
    Ok(())
}

#[test]
fn a_slow_folder_neither_locks_the_store_nor_hides_an_apply_from_the_next_task() -> Result<()> {
    let repo = Repo::new()?;
    delegate(&repo, &[part("A", "write", &["a"], &[])])?;
    repo.git(&["config", "filter.slow.clean", "sleep 0.5; cat"])?;
    repo.write(".git/info/attributes", "slow.txt filter=slow\n")?;
    repo.write("slow.txt", "slow\n")?;
    let db = repo.connect()?;
    let manager = repo.connect()?;
    let source = path_text(&repo.path)?;
    let task = std::thread::scope(|s| {
        let claim = s.spawn(move || next(&manager));
        std::thread::sleep(Duration::from_millis(250));
        assert!(!claim.is_finished());
        // Git reads the folder now. Another worker brings in its result meanwhile.
        let start = Instant::now();
        write(&db, || {
            repo.write("arrived.txt", "late\n")?;
            db.execute("INSERT INTO applied VALUES(?,'','x')", [source])?;
            Ok(())
        })?;
        let blocked = start.elapsed();
        assert!(blocked < Duration::from_millis(200), "{blocked:?}");
        claim.join().unwrap()
    })?;
    let work = fixture::open(&db, task.s("id"))?;
    let copy = Path::new(work.s("path"));
    assert_eq!(std::fs::read_to_string(copy.join("arrived.txt"))?, "late\n");
    assert_eq!(std::fs::read_to_string(copy.join("slow.txt"))?, "slow\n");
    Ok(())
}
