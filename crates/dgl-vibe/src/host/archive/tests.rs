use super::*;
use crate::{host::mutation::mutation, test_support::*};
use std::sync::Barrier;

const DAY: f64 = 86400.;

fn change(db: &Db, q: Value) -> Result<Value> {
    let mut cmd = json!({"id":uid(),"project":"p"});
    cmd.merge(q);
    mutation(db, &cmd, &["dummy".to_owned()])
}
fn enable(f: &Fixture, days: i64, since: f64) -> Result<()> {
    f.db.execute(
        "UPDATE project SET archiveDays=?,archiveSince=?",
        params![days, since],
    )?;
    Ok(())
}
fn chat(f: &Fixture, id: &str) -> Result<Value> {
    f.db.one("SELECT * FROM conversation WHERE id=?", [id])
}
fn period_change(days: i64, revision: i64) -> Value {
    let mut next = settings();
    next["autoArchiveDays"] = json!(days);
    json!({"op":"settings","settings":next,"projectRevision":revision})
}
/// A chat that was answered at 1000 s, long after the project turned this on.
fn answered(days: i64) -> Result<Fixture> {
    let f = Fixture::new()?;
    f.chat("c", 0)?;
    f.finished("c", "r", "done", Some(1000.))?;
    enable(&f, days, 1.)?;
    Ok(f)
}

#[test]
fn a_chat_is_archived_once_exactly_after_its_1_7_or_15_days() -> Result<()> {
    for days in [1, 7, 15] {
        let f = answered(days)?;
        let due = 1000. + days as f64 * DAY;
        assert_eq!(sweep(&f.db, due - 0.001)?, 0, "{days}");
        assert_eq!(chat(&f, "c")?.i("archived"), 0);
        assert_eq!(sweep(&f.db, due)?, 1, "{days}");
        let done = chat(&f, "c")?;
        assert_eq!((done.i("archived"), done.i("revision")), (1, 1));
        // After a restart, the same look finds nothing more to do.
        let db = store::open_path(&f.db_path)?;
        assert_eq!(sweep(&db, due + 100. * DAY)?, 0);
        assert_eq!(chat(&f, "c")?, done);
        assert_eq!(f.count("SELECT count(*) FROM event")?, 0);
        assert_eq!(f.project()?.i("revision"), 0);
    }
    let f = answered(0)?;
    assert_eq!(sweep(&f.db, 1000. * DAY)?, 0);
    Ok(())
}

#[test]
fn shortening_seven_days_to_three_archives_overdue_chats_on_the_next_look() -> Result<()> {
    let f = answered(7)?;
    let db = &f.db;
    // On day ten the project has been enabled for four days. One chat was
    // answered two days ago and another was brought back just yesterday.
    enable(&f, 7, 6. * DAY)?;
    f.chat("recent", 0)?;
    f.finished("recent", "new", "done", Some(8. * DAY))?;
    f.chat("back", 0)?;
    f.finished("back", "old", "done", Some(7. * DAY))?;
    db.execute(
        "UPDATE conversation SET restored=? WHERE id='back'",
        [9. * DAY],
    )?;
    assert_eq!(sweep(db, 10. * DAY)?, 0);

    let other = store::open_path(&f.db_path)?;
    change(&other, period_change(3, 0))?;
    assert_eq!(change(db, period_change(0, 0)), Err(Problem("stale")));
    assert_eq!(f.project()?.f("archiveSince"), 6. * DAY);
    assert_eq!(chat(&f, "c")?.i("archived"), 0);
    assert_eq!(sweep(db, 10. * DAY)?, 1);
    assert_eq!(chat(&f, "c")?.i("archived"), 1);
    for (id, due) in [("recent", 11. * DAY), ("back", 12. * DAY)] {
        assert_eq!(sweep(db, due - 0.001)?, 0);
        assert_eq!(sweep(db, due)?, 1);
        assert_eq!(chat(&f, id)?.i("archived"), 1);
    }
    Ok(())
}

#[test]
fn extending_three_days_to_seven_moves_the_deadline_from_the_same_answer() -> Result<()> {
    let f = answered(3)?;
    let db = &f.db;
    change(db, period_change(7, 0))?;
    assert_eq!(sweep(db, 1000. + 3. * DAY)?, 0);
    assert_eq!(sweep(db, 1000. + 7. * DAY - 0.001)?, 0);
    assert_eq!(sweep(db, 1000. + 7. * DAY)?, 1);
    Ok(())
}

#[test]
fn the_yolo_cap_is_kept_apart_from_the_settings_and_survives_old_clients() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let shown = || -> Result<Value> {
        let state = snapshot::snapshot(db, &json!({"project":"p"}))?;
        assert!(state["projects"][0].get("yoloCap").is_none());
        Ok(state["projects"][0]["settings"]["yoloCap"].clone())
    };
    let save = |fields: Value| {
        let mut next = settings();
        next.merge(fields);
        let revision = f.project()?.i("revision");
        change(
            db,
            json!({"op":"settings","settings":next,"projectRevision":revision}),
        )
    };
    assert_eq!(shown()?, json!({"mode":"warn","tasks":48}));
    for bad in [
        json!({"mode":"warn","tasks":15}),
        json!({"mode":"warn","tasks":513}),
        json!({"mode":"warn","tasks":"48"}),
        json!({"mode":"stop","tasks":48}),
        json!({"mode":"warn"}),
        json!({"mode":"warn","tasks":48,"more":1}),
        json!("off"),
        Value::Null,
    ] {
        assert_eq!(
            save(json!({"yoloCap":bad})),
            Err(Problem("invalid")),
            "{bad}"
        );
    }
    let cap = json!({"mode":"block","tasks":96});
    save(json!({"yoloCap":cap}))?;
    // A client from before this field sends the settings without it.
    save(json!({"isolate":true}))?;
    assert_eq!(shown()?, cap);
    assert!(!f.project()?.s("settings").contains("yoloCap"));
    Ok(())
}

#[test]
fn turning_it_on_gives_old_chats_a_full_period_and_old_clients_keep_it() -> Result<()> {
    let f = answered(0)?;
    let db = &f.db;
    let mut revision = 0;
    let mut save = |fields: Value| {
        let mut next = settings();
        next.merge(fields);
        let result = change(
            db,
            json!({"op":"settings","settings":next,"projectRevision":revision}),
        );
        if result.is_ok() {
            revision += 1;
        }
        result
    };
    let shown = || -> Result<Value> {
        let state = snapshot::snapshot(db, &json!({"project":"p"}))?;
        assert!(state["projects"][0].get("archiveDays").is_none());
        Ok(state["projects"][0]["settings"]["autoArchiveDays"].clone())
    };
    let since = || -> Result<f64> { Ok(f.project()?.f("archiveSince")) };
    assert_eq!(shown()?, 0);
    for bad in [
        json!(-1),
        json!(16),
        json!(1.0),
        json!("1"),
        json!(true),
        Value::Null,
    ] {
        assert_eq!(
            save(json!({"autoArchiveDays":bad})),
            Err(Problem("invalid")),
            "{bad}"
        );
    }
    assert_eq!(f.project()?.i("revision"), 0);
    let start = now();
    save(json!({"autoArchiveDays":7}))?;
    let on = since()?;
    assert!(on >= start && on <= now());
    assert_eq!(sweep(db, on + 7. * DAY - 1.)?, 0);
    // A client from before this field sends the settings without it.
    save(json!({"isolate":true}))?;
    assert_eq!((shown()?, since()?), (json!(7), on));
    assert_eq!(f.project()?.decode("settings")?["isolate"], true);
    // An older runner on this host refuses unknown fields in what it stored.
    assert!(!f.project()?.s("settings").contains("autoArchiveDays"));
    // Another period counts from the same start. Off and on is a new one.
    save(json!({"autoArchiveDays":15}))?;
    assert_eq!((shown()?, since()?), (json!(15), on));
    save(json!({"autoArchiveDays":0}))?;
    assert!(f.project()?["archiveSince"].is_null());
    assert_eq!(sweep(db, on + 100. * DAY)?, 0);
    db.execute("UPDATE project SET archiveDays=1", [])?;
    assert_eq!(sweep(db, on + 100. * DAY)?, 0); // Never without a known start.
    db.execute("UPDATE project SET archiveDays=0", [])?;
    let restart = now();
    save(json!({"autoArchiveDays":1}))?;
    let again = since()?;
    assert!(again >= on);
    assert!(again >= restart && again <= now());
    assert_eq!(sweep(db, again + DAY - 1.)?, 0);
    let reopened = store::open_path(&f.db_path)?;
    assert_eq!(
        reopened.scalar::<i64>("SELECT archiveDays FROM project", [])?,
        1
    );
    assert_eq!(sweep(&reopened, again + DAY)?, 1);
    Ok(())
}

#[test]
fn a_restored_chat_stays_for_another_full_period() -> Result<()> {
    let f = answered(1)?;
    let db = &f.db;
    let toggle = |revision: i64| {
        change(
            db,
            json!({"op":"archive","conversation":"c","conversationRevision":revision}),
        )
    };
    assert_eq!(sweep(db, now())?, 1);
    // A device that still shows the chat as open wants to archive it. It must not
    // bring it back instead.
    assert_eq!(toggle(0), Err(Problem("stale")));
    let start = now();
    toggle(1)?;
    let back = chat(&f, "c")?;
    assert_eq!((back.i("archived"), back.i("revision")), (0, 2));
    let restored = back.f("restored");
    assert!((restored - start).abs() < 5.);
    assert_eq!(sweep(db, restored + DAY - 1.)?, 0);
    assert_eq!(sweep(db, restored + DAY)?, 1);
    assert_eq!(chat(&f, "c")?.i("revision"), 3);
    Ok(())
}

#[test]
fn anything_unfinished_or_untimed_keeps_a_chat() -> Result<()> {
    let f = answered(1)?;
    let db = &f.db;
    db.execute_batch(
        "INSERT INTO task(id,run,kind,status) VALUES('t','r','main','done');
        INSERT INTO approval(id,run,task,kind,answer) VALUES('a','r','t','question','true');
        INSERT INTO workspace(id,task,status) VALUES('w','t','clean');
        INSERT INTO aside(id,conversation,status) VALUES('q','c','done');",
    )?;
    let much_later = 100. * DAY;
    for (set, reset) in [
        (
            "UPDATE run SET status='running'",
            "UPDATE run SET status='done'",
        ),
        (
            "UPDATE run SET status='waiting'",
            "UPDATE run SET status='done'",
        ),
        (
            "UPDATE run SET status='stopping'",
            "UPDATE run SET status='done'",
        ),
        (
            "UPDATE run SET status='failed'",
            "UPDATE run SET status='done'",
        ),
        (
            "UPDATE run SET status='stopped'",
            "UPDATE run SET status='done'",
        ),
        // A later request without an answer, although the one before has one.
        (
            "INSERT INTO run(id,conversation,status) VALUES('n','c','failed')",
            "DELETE FROM run WHERE id='n'",
        ),
        (
            "UPDATE approval SET answer=NULL",
            "UPDATE approval SET answer='true'",
        ),
        (
            "UPDATE approval SET answer=NULL,kind='permission'",
            "UPDATE approval SET answer='true'",
        ),
        (
            "UPDATE workspace SET status='creating'",
            "UPDATE workspace SET status='clean'",
        ),
        (
            "UPDATE workspace SET status='working'",
            "UPDATE workspace SET status='clean'",
        ),
        (
            "UPDATE workspace SET status='review'",
            "UPDATE workspace SET status='applied'",
        ),
        (
            "UPDATE workspace SET status=NULL",
            "UPDATE workspace SET status='clean'",
        ),
        (
            "UPDATE aside SET status='queued'",
            "UPDATE aside SET status='done'",
        ),
        (
            "UPDATE aside SET status='running'",
            "UPDATE aside SET status='failed'",
        ),
        (
            "UPDATE run_timing SET ended=NULL",
            "UPDATE run_timing SET ended=1000",
        ),
        (
            "UPDATE run_timing SET ended=0",
            "UPDATE run_timing SET ended=1000",
        ),
        (
            "UPDATE run_timing SET ended='soon'",
            "UPDATE run_timing SET ended=1000",
        ),
    ] {
        db.execute(set, [])?;
        assert_eq!(sweep(db, much_later)?, 0, "{set}");
        db.execute(reset, [])?;
    }
    // Neither do an empty chat, one of an older runner, or one of another project.
    f.chat("empty", 0)?;
    f.chat("old", 0)?;
    f.finished("old", "timed", "done", Some(1000.))?;
    f.finished("old", "o", "done", None)?;
    db.execute_batch(
        "INSERT INTO project(id,path,settings) VALUES('off','/off','{}');
        INSERT INTO conversation(id,project) VALUES('elsewhere','off');",
    )?;
    f.finished("elsewhere", "e", "done", Some(1000.))?;
    assert_eq!(sweep(db, much_later)?, 1);
    assert_eq!(chat(&f, "c")?.i("archived"), 1);
    assert_eq!(
        f.count("SELECT count(*) FROM conversation WHERE archived=1")?,
        1
    );
    Ok(())
}

#[test]
fn looks_are_limited_and_neither_they_nor_reads_wait_for_a_writer() -> Result<()> {
    let f = answered(0)?;
    let other = store::open_path(&f.db_path)?;
    let mut cache = Cache::default();
    let mut keeper = Keeper::default();
    other.execute_batch("BEGIN IMMEDIATE")?;
    let start = Instant::now();
    keeper.tick(&f.db);
    for op in ["archivedChats", "snapshot"] {
        handle(
            &f.db,
            &mut json!({"op":op,"project":"p"}),
            &[],
            &[],
            &mut cache,
        )?;
    }
    other.execute_batch("COMMIT")?;
    enable(&f, 1, 1.)?;
    // Not due for another look yet, although there is something to do now.
    keeper.tick(&f.db);
    assert_eq!(chat(&f, "c")?.i("archived"), 0);
    // Another writer is busy: give up soon, and leave the store usable.
    other.execute_batch("BEGIN IMMEDIATE")?;
    keeper.looked = None;
    keeper.tick(&f.db);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(chat(&f, "c")?.i("archived"), 0);
    other.execute_batch("COMMIT")?;
    assert_eq!(
        f.count("PRAGMA busy_timeout")?,
        store::PATIENCE.as_millis() as i64
    );
    keeper.looked = Instant::now().checked_sub(INTERVAL);
    keeper.tick(&f.db);
    assert_eq!(chat(&f, "c")?.i("archived"), 1);
    Ok(())
}

#[test]
fn several_runners_archive_once_and_a_simultaneous_request_wins_or_is_outdated() -> Result<()> {
    let f = answered(1)?;
    let gate = Barrier::new(4);
    let counts = std::thread::scope(|s| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    let db = store::open_path(&f.db_path)?;
                    gate.wait();
                    sweep(&db, 100. * DAY)
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    assert_eq!(counts.iter().sum::<usize>(), 1);
    assert_eq!(chat(&f, "c")?.i("revision"), 1);

    let client = store::open_path(&f.db_path)?;
    for i in 0..20 {
        let id = format!("race{i}");
        f.chat(&id, 0)?;
        f.finished(&id, &format!("run{i}"), "done", Some(1000.))?;
        let gate = Barrier::new(2);
        let (sent, archived) = std::thread::scope(|s| {
            let look = s.spawn(|| {
                let db = store::open_path(&f.db_path)?;
                gate.wait();
                sweep(&db, 100. * DAY)
            });
            gate.wait();
            let sent = change(
                &client,
                json!({"op":"send","conversation":id,"conversationRevision":0,"text":"more"}),
            );
            (sent, look.join().unwrap())
        });
        let row = chat(&f, &id)?;
        assert_eq!(row.i("revision"), 1);
        match sent {
            Ok(_) => assert_eq!((archived?, row.i("archived")), (0, 0)),
            Err(e) => assert_eq!((e.0, archived?, row.i("archived")), ("stale", 1, 1)),
        }
    }
    Ok(())
}

#[test]
fn listing_archived_chats_of_another_project_changes_nothing() -> Result<()> {
    let f = answered(0)?;
    f.chat("open", 0)?;
    f.db.execute("DELETE FROM agent_profile", [])?;
    f.db.execute_batch(
        "INSERT INTO project(id,name,path,settings) VALUES('q','Other','/other','{}');
        INSERT INTO conversation(id,project,name) VALUES('busy','q','Busy');
        UPDATE conversation SET archived=1,revision=5 WHERE id='c';",
    )?;
    // A snapshot would look for the manager of this work.
    f.finished("busy", "b", "running", None)?;
    let full = snapshot::snapshot(&f.db, &json!({"project":"p"}))?;
    let mut client = Client {
        db: store::open_path(&f.db_path)?,
        mux: vec!["/nonexistent/mux".into()],
        session_mux: vec![],
        cache: Cache {
            project: "/other".into(),
            ..Default::default()
        },
        monitor: discovery::Monitor::default(),
    };
    let version = || f.count("PRAGMA data_version");
    let before = version()?;
    let mut ask = |q: Value| -> Value {
        serde_json::from_str(&client.reply(q.to_string().as_bytes())).unwrap()
    };
    let id = uid();
    let reply = ask(json!({"op":"archivedChats","project":"p","id":id}));
    let list = full["conversations"].list();
    assert_eq!(list.len(), 2);
    assert_eq!(
        reply,
        json!({"installed":true,"project":"p","requestId":id,"conversations":[list[1]]})
    );
    assert_eq!(
        list[1],
        json!({"id":"c","name":"Chat","archived":1,"revision":5,"orchestrate":0,"profile":null,
            "status":"done","lastCompletedAt":1000.0})
    );
    let none = ask(json!({"op":"archivedChats","project":"q","id":id}));
    assert_eq!(
        (&none["project"], &none["conversations"]),
        (&json!("q"), &json!([]))
    );
    for (q, error) in [
        (json!({"project":"missing"}), "stale"),
        (json!({}), "invalid"),
        (json!({"project":"p","conversation":"c"}), "invalid"),
        (json!({"project":"p","latest":true}), "invalid"),
    ] {
        let mut cmd = json!({"op":"archivedChats","id":id});
        cmd.merge(q);
        let reply = ask(cmd);
        assert_eq!(
            (&reply["error"], &reply["requestId"]),
            (&json!(error), &json!(id))
        );
    }
    assert_eq!(version()?, before);
    assert_eq!(client.db.total_changes(), 0);
    assert_eq!(client.cache.project, "/other");
    assert_eq!(f.count("SELECT count(*) FROM request")?, 0);
    Ok(())
}

#[test]
fn the_last_answer_keeps_its_time_through_later_work_and_failures() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.chat("c", 0)?;
    let shown = || -> Result<Value> {
        let state = snapshot::snapshot(db, &json!({"project":"p","conversation":"c"}))?;
        let chat = &state["conversations"][0];
        assert!(chat.as_object().unwrap().contains_key("lastCompletedAt"));
        Ok(chat["lastCompletedAt"].clone())
    };
    assert_eq!(shown()?, Value::Null);
    f.finished("c", "failed first", "failed", Some(500.))?;
    assert_eq!(shown()?, Value::Null);
    f.finished("c", "answered", "done", Some(1000.25))?;
    assert_eq!(shown()?, 1000.25);
    for (i, status) in ["failed", "stopped", "running", "waiting", "stopping"]
        .iter()
        .enumerate()
    {
        f.finished("c", status, status, Some(2000. + i as f64))?;
        store::event(db, "c", "", "stream", "partial")?;
        assert_eq!(shown()?, 1000.25, "{status}");
        db.execute("UPDATE run SET status='stopped' WHERE id=?", [status])?;
    }
    db.execute("UPDATE conversation SET archived=1", [])?;
    assert_eq!(shown()?, 1000.25);
    assert_eq!(
        snapshot::chats(db, "p", true)?[0]["lastCompletedAt"],
        1000.25
    );
    f.finished("c", "next", "done", Some(3000.))?;
    assert_eq!(shown()?, 3000.);
    // A clock correction does not change which request succeeded last.
    f.finished("c", "later", "done", Some(2500.5))?;
    store::event(db, "c", "", "reply", "side answer")?;
    assert_eq!(shown()?, 2500.5);
    // An older runner answered last. The time before would be wrong for it.
    f.finished("c", "untimed", "done", None)?;
    assert_eq!(shown()?, Value::Null);
    assert!(snapshot::chats(db, "p", true)?[0]["lastCompletedAt"].is_null());
    f.finished("c", "invalid", "done", Some(0.))?;
    assert_eq!(shown()?, Value::Null);
    Ok(())
}
