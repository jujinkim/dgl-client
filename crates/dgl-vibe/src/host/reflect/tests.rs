use super::*;
use crate::git::fixture::{Repo, auto, bring, edit, row};

/// A sealed change of `name` that nothing applies by itself, as with the default settings.
fn offered(repo: &Repo, task: &str, name: &str) -> Result<Value> {
    let work = repo.copy(task, json!({"id":task,"access":"write","paths":["."]}))?;
    repo.f.db.execute(
        "UPDATE run SET settings=json_set(settings,'$.autoApply',json('false'))",
        [],
    )?;
    edit(Path::new(work.s("path")), name, "task\n")?;
    let work = repo.seal(&work)?;
    assert_eq!((work.s("status"), work.f("pending")), ("review", 0.));
    Ok(work)
}
/// One complete look, as after the interval has passed.
fn look(watch: &mut Watch, db: &Db) {
    watch.looked = None;
    watch.tick(db, None);
    finish(watch, db);
}
/// The thread is over, but nobody has taken its answers yet.
fn wait(watch: &Watch) {
    let start = Instant::now();
    while !watch.running.as_ref().unwrap().0.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
    }
}
fn finish(watch: &mut Watch, db: &Db) {
    let start = Instant::now();
    while watch.running.is_some() {
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
        watch.tick(db, None);
    }
}
fn status(repo: &Repo, task: &str) -> Result<String> {
    Ok(row(&repo.f.db, task)?.s("status").to_owned())
}
fn reviews(db: &Db) -> Result<i64> {
    Ok(snapshot::summaries(db)?
        .iter()
        .map(|s| s.i("reviews"))
        .sum())
}

#[test]
fn copies_of_earlier_requests_are_settled_without_any_action_of_the_user() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    offered(&repo, "old", "a.txt")?;
    offered(&repo, "open", "b.txt")?;
    db.execute("UPDATE run SET status='done'", [])?;
    db.execute(
        "INSERT INTO run_timing(run,ended) VALUES('r',?)",
        [now() - 9. * 86400.],
    )?;
    db.execute(
        "UPDATE project SET archiveDays=1,archiveSince=?",
        [now() - 9. * 86400.],
    )?;
    repo.write("a.txt", "task\n")?;
    repo.git(&["commit", "-qam", "by the user"])?;
    let owned = repo.owned()?;
    let archived = || repo.f.count("SELECT archived FROM conversation");
    let run = repo.f.run()?;

    let mut watch = Watch::default();
    look(&mut watch, db);
    assert_eq!(status(&repo, "old")?, "applied");
    assert_eq!(status(&repo, "open")?, "review");
    assert_eq!(reviews(db)?, 1);
    archive::Keeper::default().tick(db);
    assert_eq!(archived()?, 0); // Something is still to be reviewed.
    // The other one is found by a runner that was connected all along.
    repo.write("b.txt", "task\n")?;
    look(&mut watch, db);
    assert_eq!(status(&repo, "open")?, "applied");
    assert_eq!(reviews(db)?, 0);
    archive::Keeper::default().tick(db);
    assert_eq!(archived()?, 1);
    assert_eq!(repo.f.run()?, run);
    assert_eq!(repo.owned()?, owned);
    assert_eq!(repo.f.count("SELECT count(*) FROM event")?, 0);
    Ok(())
}

#[test]
fn git_runs_again_only_after_one_of_the_files_moved() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = offered(&repo, "one", "a.txt")?;
    let mut watch = Watch::default();
    look(&mut watch, db);
    let known = |watch: &Watch| watch.last.seen[work.s("id")].until;
    let until = known(&watch);
    // Neither unrelated work nor a commit of it is a reason.
    repo.write("b.txt", "mine\n")?;
    repo.git(&["commit", "-qam", "mine"])?;
    look(&mut watch, db);
    assert_eq!(known(&watch), until);
    repo.write("a.txt", "mine\n")?;
    look(&mut watch, db);
    assert!(known(&watch) > until);
    // Ticks between two looks do nothing at all.
    repo.write("a.txt", "task\n")?;
    watch.tick(db, None);
    assert!(watch.running.is_none());
    assert_eq!(status(&repo, "one")?, "review");
    look(&mut watch, db);
    assert_eq!(status(&repo, "one")?, "applied");
    look(&mut watch, db);
    assert!(watch.last.seen.is_empty() && watch.found.is_empty());
    Ok(())
}

#[test]
fn a_copy_that_cannot_be_verified_is_tried_less_and_less_often() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = offered(&repo, "one", "a.txt")?;
    let copy = Path::new(work.s("path"));
    repo.write("a.txt", "task\n")?;
    edit(copy, "a.txt", "tampered\n")?;
    let mut watch = Watch::default();
    for pause in [5, 10, 20, 40, 80, 160, 320, 600, 600] {
        look(&mut watch, db);
        let seen = watch.last.seen.get_mut(work.s("id")).unwrap();
        assert!(seen.evidence.is_none());
        assert_eq!(seen.pause, Duration::from_secs(pause));
        seen.until = Instant::now();
    }
    assert_eq!(row(db, "one")?, work);
    edit(copy, "a.txt", "task\n")?;
    look(&mut watch, db);
    assert_eq!(status(&repo, "one")?, "applied");
    Ok(())
}

#[test]
fn a_look_blocks_neither_writers_nor_requests_and_gives_way_to_them() -> Result<()> {
    let repo = Repo::new()?;
    let (db, other) = (&repo.f.db, repo.connect()?);
    let work = offered(&repo, "one", "a.txt")?;
    repo.write("a.txt", "task\n")?;
    repo.git(&["config", "filter.slow.clean", "sleep 0.6; cat"])?;
    repo.write(".git/info/attributes", "a.txt filter=slow\n")?;
    let mut watch = Watch::default();
    let start = Instant::now();
    watch.tick(db, None);
    store::write(&other, || {
        Ok(other.execute("UPDATE project SET name='x'", [])?)
    })?;
    watch.tick(db, None);
    assert!(start.elapsed() < Duration::from_millis(500));
    assert!(watch.running.is_some());
    // The answer arrives while somebody else writes. It is kept, not awaited.
    wait(&watch);
    other.execute_batch("BEGIN IMMEDIATE")?;
    let start = Instant::now();
    watch.tick(db, None);
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(watch.found.len(), 1);
    other.execute_batch("COMMIT")?;
    assert_eq!(row(db, "one")?, work);
    watch.tick(db, None);
    assert_eq!(status(&repo, "one")?, "applied");
    assert_eq!(
        repo.f.count("PRAGMA busy_timeout")?,
        store::PATIENCE.as_millis() as i64
    );
    Ok(())
}

/// Git needs longer for this file than for any other.
fn slow(repo: &Repo, name: &str, seconds: &str) -> Result<()> {
    let command = format!("sleep {seconds}; cat");
    repo.git(&["config", "filter.slow.clean", &command])?;
    repo.write(".git/info/attributes", &format!("{name} filter=slow\n"))
}

#[test]
fn an_answer_counts_while_the_next_copy_is_still_looked_at() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    offered(&repo, "slow", "a.txt")?;
    offered(&repo, "quick", "b.txt")?; // The newest one comes first.
    repo.write("a.txt", "task\n")?;
    repo.write("b.txt", "task\n")?;
    slow(&repo, "a.txt", "2")?;
    let mut watch = Watch::default();
    watch.tick(db, None);
    let start = Instant::now();
    while status(&repo, "quick")? == "review" {
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
        watch.tick(db, None);
    }
    assert!(watch.running.is_some());
    assert_eq!(status(&repo, "slow")?, "review");
    assert_eq!(reviews(db)?, 1);
    finish(&mut watch, db);
    assert_eq!(status(&repo, "slow")?, "applied");
    Ok(())
}

#[test]
fn a_connection_that_ends_during_a_look_keeps_what_was_found() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    offered(&repo, "older", "a.txt")?;
    offered(&repo, "newer", "b.txt")?;
    repo.write("a.txt", "task\n")?;
    repo.write("b.txt", "task\n")?;
    slow(&repo, "b.txt", "0.3")?;
    let owned = repo.owned()?;
    // Two devices connect at the same time, and both of them are gone at once.
    let other = repo.connect()?;
    let mut watches = [Watch::default(), Watch::default()];
    for watch in &mut watches {
        watch.tick(db, None);
    }
    thread::sleep(Duration::from_millis(100));
    let [first, second] = &mut watches;
    thread::scope(|s| {
        s.spawn(move || second.close(&other));
        first.close(db);
    });
    assert!(first.running.is_none() && first.found.is_empty());
    assert_eq!(status(&repo, "newer")?, "applied");
    // The rest is found by the next one.
    let mut watch = Watch::default();
    look(&mut watch, db);
    assert_eq!(status(&repo, "older")?, "applied");
    assert_eq!(repo.owned()?, owned);
    Ok(())
}

#[test]
fn a_busy_store_is_awaited_once_for_all_answers() -> Result<()> {
    let repo = Repo::new()?;
    let (db, other) = (&repo.f.db, repo.connect()?);
    let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
    for name in names {
        offered(&repo, name, name)?;
        repo.write(name, "task\n")?;
    }
    let mut watch = Watch::default();
    watch.tick(db, None);
    wait(&watch);
    other.execute_batch("BEGIN IMMEDIATE")?;
    let start = Instant::now();
    watch.tick(db, None);
    // Eight times the patience would be two seconds.
    assert!(start.elapsed() < Duration::from_millis(1500));
    assert_eq!(watch.found.len(), names.len());
    other.execute_batch("COMMIT")?;
    watch.tick(db, None);
    assert!(watch.found.is_empty());
    assert_eq!(reviews(db)?, 0);
    Ok(())
}

#[test]
fn an_edit_or_an_apply_during_a_look_wins() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    offered(&repo, "edited", "a.txt")?;
    let applied = offered(&repo, "applied", "b.txt")?;
    repo.write("a.txt", "task\n")?;
    repo.write("b.txt", "task\n")?;
    let mut watch = Watch::default();
    watch.tick(db, None);
    wait(&watch);
    repo.write("a.txt", "mine\n")?;
    bring(db, &applied)?;
    let done = row(db, "applied")?;
    watch.tick(db, None);
    assert!(watch.found.is_empty());
    assert_eq!(status(&repo, "edited")?, "review");
    assert_eq!(row(db, "applied")?, done);
    // It was forgotten, so the next look starts over.
    repo.write("a.txt", "task\n")?;
    look(&mut watch, db);
    assert_eq!(status(&repo, "edited")?, "applied");
    Ok(())
}

#[test]
fn an_automatic_apply_that_the_users_commit_stopped_needs_no_review_either() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let mut works = Vec::new();
    for (task, name) in [("whole", "a.txt"), ("part", "b.txt")] {
        let work = repo.copy(task, json!({"id":task,"access":"write","paths":["."]}))?;
        edit(Path::new(work.s("path")), name, "task\n")?;
        edit(Path::new(work.s("path")), &format!("{task}.new"), "task\n")?;
        let work = repo.seal(&work)?;
        assert!(work.f("pending") > 0.);
        works.push(work);
    }
    for name in ["a.txt", "whole.new", "b.txt"] {
        repo.write(name, "task\n")?;
    }
    repo.git(&["add", "-A"])?;
    repo.git(&["commit", "-qm", "by the user"])?;
    let owned = repo.owned()?;
    let mut watch = Watch::default();
    // As long as their worker may still apply them, nobody else decides.
    look(&mut watch, db);
    assert_eq!(reviews(db)?, 2);
    for work in &works {
        assert_eq!(auto(db, work), Err(Problem("conflict")));
    }
    look(&mut watch, db);
    let state = |task| Ok::<_, Problem>((status(&repo, task)?, row(db, task)?.f("pending")));
    assert_eq!(state("whole")?, ("applied".into(), 0.));
    assert_eq!(state("part")?, ("review".into(), 0.));
    assert_eq!(repo.read("part.new"), None);
    assert_eq!(repo.owned()?, owned);
    assert_eq!(repo.f.status()?, "running");
    Ok(())
}

#[test]
fn only_copies_that_nobody_else_settles_are_looked_at() -> Result<()> {
    let repo = Repo::new()?;
    let db = &repo.f.db;
    let work = offered(&repo, "one", "a.txt")?;
    let count = |project| Ok::<_, Problem>(waiting(db, project)?.len());
    assert_eq!((count(None)?, count(Some("p"))?), (1, 1));
    assert_eq!(count(Some("other"))?, 0);
    db.execute("UPDATE workspace SET pending=?", [now()])?;
    assert_eq!(count(None)?, 0); // Its worker is about to apply it.
    db.execute("UPDATE run SET status='failed'", [])?;
    assert_eq!((count(None)?, count(Some("p"))?), (1, 0));
    db.execute("UPDATE run SET status='running'", [])?;
    db.execute(
        "UPDATE workspace SET pending=?",
        [now() - store::INTEGRATION - 1.],
    )?;
    assert_eq!(count(None)?, 1);
    for path in [path_text(&repo.path)?, work.s("path")] {
        db.execute(
            "INSERT INTO task(id,run,kind,status,writer,cwd) VALUES('w','r','main','running',1,?)",
            [path],
        )?;
        assert_eq!(count(None)?, 0);
        db.execute("DELETE FROM task WHERE id='w'", [])?;
    }
    for state in ["clean", "applied", "working", "creating"] {
        db.execute("UPDATE workspace SET status=?", [state])?;
        assert_eq!(count(None)?, 0, "{state}");
    }
    Ok(())
}

#[test]
fn a_runner_that_ends_during_a_look_leaves_no_files_behind() -> Result<()> {
    let repo = Repo::new()?;
    let work = offered(&repo, "one", "a.txt")?;
    let next = offered(&repo, "two", "b.txt")?;
    repo.write("a.txt", "task\n")?;
    repo.write("b.txt", "task\n")?;
    let stop = AtomicBool::new(true);
    let (sender, found) = mpsc::channel();
    // Even an immediate EOF lets the first check finish, without starting the next.
    let last = Look::default().run(vec![work.clone(), next.clone()], &sender, &stop);
    assert_eq!(found.try_recv().unwrap().0, work);
    assert!(last.seen.is_empty() && found.try_recv().is_err());
    let mut watch = Watch::default();
    watch.tick(&repo.f.db, None);
    let stop = Arc::downgrade(&watch.stop);
    assert!(watch.running.is_some());
    drop(watch);
    assert!(stop.upgrade().is_none()); // The thread is over.
    assert_eq!(row(&repo.f.db, "one")?, work);
    assert_eq!(row(&repo.f.db, "two")?, next);
    Ok(())
}
