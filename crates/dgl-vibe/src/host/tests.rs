use super::*;
use crate::test_support::*;
use mutation::mutation;

fn change(db: &Db, q: Value) -> Result<Value> {
    let mut cmd = json!({"id":uid(),"project":"p"});
    cmd.merge(q);
    mutation(db, &cmd, &["dummy".to_owned()])
}
fn snapshot(db: &Db, cid: &str) -> Result<Value> {
    snapshot::snapshot(db, &json!({"project":"p","conversation":cid}))
}

#[test]
fn fast_is_opt_in_per_chat_and_provider_and_never_changes_the_prompt() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    assert_eq!(snapshot(db, "")?["fast"], json!({}));
    let mut first = json!({"op":"send","projectRevision":0,"text":"/fast",
        "initial":{"orchestrate":0,"fast":{"Codex":true,"Claude":false}}});
    assert_eq!(change(db, first.clone()), Err(Problem("invalid")));
    f.fast_models()?;
    let draft = snapshot(db, "")?;
    assert_eq!(draft["fast"]["Codex"]["models"], json!(["fixture"]));
    assert_eq!(draft["fast"]["Codex"]["enabled"], false);
    assert_eq!(draft["fast"]["Claude"]["cooldown"], false);
    for bad in [
        json!({}),
        json!(true),
        json!({"Codex":1}),
        json!({"Grok":true}),
        json!({"unknown":false}),
    ] {
        first["initial"]["fast"] = bad;
        assert!(change(db, first.clone()).is_err());
    }
    assert_eq!(f.count("SELECT count(*) FROM conversation")?, 0);
    first["initial"]["fast"] = json!({"Codex":true,"Claude":false});
    let result = change(db, first)?;
    let cid = result.s("conversation");
    let state = snapshot(db, cid)?;
    assert!(state["fast"]["Codex"].flag("enabled"));
    assert!(!state["fast"]["Claude"].flag("enabled"));
    assert!(state["fast"]["Codex"]["applied"].is_null());
    assert_eq!(state["events"][0]["body"], "/fast");
    assert_eq!(f.run()?["goal"], "/fast");
    assert_eq!(f.project()?.decode("settings")?, settings());
    assert_eq!(snapshot(db, "")?["fast"], draft["fast"]);
    let select = |agent, rev| {
        change(
            db,
            json!({"op":"profile","conversation":cid,
        "conversationRevision":rev,"profile":profile(agent)}),
        )
    };
    select("Claude", 1)?;
    assert_eq!(snapshot(db, cid)?["fast"], state["fast"]);
    let toggle = json!({"id":uid(),"op":"fast","conversation":cid,"agent":"Claude","enabled":true,
        "projectRevision":1,"conversationRevision":2,"run":state["run"],"session":""});
    let receipt = change(db, toggle.clone())?;
    assert_eq!(change(db, toggle)?, receipt);
    select("Codex", 3)?;
    let again = snapshot(&store::open_path(&f.db_path)?, cid)?;
    assert!(again["fast"]["Codex"].flag("enabled"));
    assert!(again["fast"]["Claude"].flag("enabled"));
    assert!(again["fast"]["Claude"].flag("pending"));
    assert_eq!(again["events"], state["events"]);
    assert_eq!(again["tasks"], state["tasks"]);
    assert_eq!(again["seq"], state["seq"]);
    Ok(())
}

#[test]
fn fast_binds_the_running_worker_and_session_and_waits_for_the_next_turn() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.fast_models()?;
    f.chat("c", 0)?;
    change(
        db,
        json!({"op":"send","conversation":"c","conversationRevision":0,"text":"go"}),
    )?;
    db.execute("UPDATE task SET status='running',token='secret-token',provider='secret-id',fastRequested=0,fastApplied=0", [])?;
    let state = snapshot(db, "c")?;
    let fast = &state["fast"]["Codex"];
    assert!(!fast.s("session").is_empty());
    assert!(!state.to_string().contains("secret-"));
    let mut q = json!({"op":"fast","agent":"Codex","enabled":true,"projectRevision":0,
        "conversation":"c","conversationRevision":1,"run":state["run"],"session":fast["session"]});
    for bad in [
        json!({"run":""}),
        json!({"session":"secret-id"}),
        json!({"agent":"Claude"}),
        json!({"enabled":1}),
        json!({"text":"not a note"}),
        json!({"conversationRevision":0}),
        json!({"projectRevision":1}),
        json!({"initial":{"fast":{"Codex":true}}}),
    ] {
        let mut request = q.clone();
        request.merge(bad);
        assert!(change(db, request).is_err());
    }
    db.execute("UPDATE task SET provider='other'", [])?;
    assert_eq!(change(db, q.clone()), Err(Problem("stale")));
    q["session"] = snapshot(db, "c")?["fast"]["Codex"]["session"].clone();
    change(db, q.clone())?;
    let during = snapshot(db, "c")?;
    assert_eq!(during["fast"]["Codex"]["applied"], false);
    assert!(during["fast"]["Codex"].flag("pending"));
    assert_eq!(during["events"], state["events"]);
    assert!(store::notes(db, "c")?.is_empty());
    db.execute("UPDATE task SET status='done'", [])?;
    db.execute("UPDATE run SET status='done'", [])?;
    q["conversationRevision"] = json!(2);
    assert_eq!(change(db, q.clone()), Err(Problem("stale")));
    change(
        db,
        json!({"op":"send","conversation":"c","conversationRevision":2,"text":"next"}),
    )?;
    assert!(f.run()?.decode("settings")?["fast"].flag("Codex"));
    let next = snapshot(db, "c")?;
    assert!(!next["fast"]["Codex"].flag("pending"));
    assert!(next["fast"]["Codex"]["applied"].is_null());
    assert_eq!(next["events"].list().len(), 2);
    Ok(())
}

#[test]
fn fast_cannot_be_injected_into_a_message_or_enabled_on_an_unavailable_agent() -> Result<()> {
    let f = Fixture::new()?;
    f.chat("c", 0)?;
    let mut q = json!({"op":"fast","conversation":"c","conversationRevision":0,"projectRevision":0,
        "agent":"Codex","enabled":true,"run":"","session":""});
    assert_eq!(change(&f.db, q.clone()), Err(Problem("model")));
    f.fast_models()?;
    for bad in [
        json!({"fast":true}),
        json!({"enabled":true}),
        json!({"initial":{"fast":{"Codex":true}}}),
    ] {
        let mut send = json!({"op":"send","conversation":"c","conversationRevision":0,"text":"no"});
        send.merge(bad);
        assert!(change(&f.db, send).is_err());
    }
    f.db.execute("UPDATE conversation SET archived=1", [])?;
    assert_eq!(change(&f.db, q.clone()), Err(Problem("stale")));
    f.db.execute("UPDATE conversation SET archived=0", [])?;
    change(&f.db, q.clone())?;
    f.db.execute("DELETE FROM agent_profile", [])?;
    assert_eq!(snapshot(&f.db, "c")?["fast"]["Codex"]["models"], json!([]));
    q["conversationRevision"] = json!(1);
    q["enabled"] = json!(false);
    change(&f.db, q)?;
    assert_eq!(snapshot(&f.db, "c")?["fast"]["Codex"]["enabled"], false);
    assert_eq!(f.count("SELECT count(*) FROM event")?, 0);
    Ok(())
}

#[test]
fn fast_duplicate_id_conflict_stale_revision_and_cooldown_view() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.fast_models()?;
    f.chat("c", 0)?;
    let id = uid();
    let toggle = json!({"id":id,"op":"fast","conversation":"c","agent":"Codex","enabled":true,
        "projectRevision":0,"conversationRevision":0,"run":"","session":""});
    let receipt = change(db, toggle.clone())?;
    // Exact duplicate request ID returns the cached receipt once.
    assert_eq!(change(db, toggle.clone())?, receipt);
    // Reusing the same request ID with a different choice is rejected.
    let mut conflict = toggle.clone();
    conflict["enabled"] = json!(false);
    assert_eq!(change(db, conflict), Err(Problem("stale")));
    // A new request ID carrying the old revision cannot double-toggle.
    let mut stale = toggle;
    stale["id"] = json!(uid());
    stale["enabled"] = json!(false);
    assert_eq!(change(db, stale), Err(Problem("stale")));
    assert_eq!(snapshot(db, "c")?["fast"]["Codex"]["enabled"], true);
    // A deferred choice alone is not evidence of cooldown.
    change(
        db,
        json!({"op":"send","conversation":"c","conversationRevision":1,"text":"go"}),
    )?;
    db.execute(
        "UPDATE task SET status='running',token='tok',provider='sess',fastRequested=1,fastApplied=0",
        [],
    )?;
    let cool = snapshot(db, "c")?;
    assert_eq!(cool["fast"]["Codex"]["enabled"], true);
    assert_eq!(cool["fast"]["Codex"]["applied"], false);
    assert_eq!(cool["fast"]["Codex"]["pending"], true);
    assert_eq!(cool["fast"]["Codex"]["cooldown"], false);
    Ok(())
}

#[test]
fn fast_claude_cooldown_is_distinct_from_off_and_a_queued_change() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.fast_models()?;
    let first = change(
        db,
        json!({"op":"send","projectRevision":0,"text":"go",
        "initial":{"orchestrate":0,"profile":profile("Claude"),"fast":{"Claude":true}}}),
    )?;
    let view = || -> Result<Value> { Ok(snapshot(db, first.s("conversation"))?["fast"].take()) };
    db.execute(
        "UPDATE task SET status='running',token='token',provider='session',
        fastRequested=1,fastApplied=0,fastCooldown=1",
        [],
    )?;
    let cool = view()?;
    assert_eq!(cool["Claude"]["enabled"], true);
    assert_eq!(cool["Claude"]["applied"], false);
    assert_eq!(cool["Claude"]["cooldown"], true);
    assert_eq!(cool["Claude"]["pending"], false);
    assert_eq!(cool["Codex"]["cooldown"], false);
    db.execute("UPDATE task SET fastCooldown=0", [])?;
    let off = view()?;
    assert_eq!(off["Claude"]["applied"], false);
    assert_eq!(off["Claude"]["cooldown"], false);
    assert_eq!(off["Claude"]["pending"], true);
    db.execute("UPDATE task SET fastCooldown=1,status='done'", [])?;
    db.execute("UPDATE run SET status='done'", [])?;
    let done = view()?;
    assert!(done["Claude"]["applied"].is_null());
    assert_eq!(done["Claude"]["cooldown"], false);
    assert_eq!(done["Claude"]["pending"], false);
    Ok(())
}

#[test]
fn first_send_is_atomic_including_selected_profile_and_revision() -> Result<()> {
    let f = Fixture::new()?;
    let id = uid();
    let mut q = json!({"id":id,"op":"send","text":"   한글\n title ","projectRevision":0,
        "initial":{"profile":profile("Grok"),"orchestrate":3}});
    assert_eq!(change(&f.db, q.clone()), Err(Problem("unchecked")));
    assert_eq!(f.project()?.i("revision"), 0);
    assert_eq!(f.count("SELECT count(*) FROM conversation")?, 0);
    assert_eq!(f.count("SELECT count(*) FROM request")?, 0);
    q["initial"]["profile"] = profile("Claude");
    let first = change(&f.db, q.clone())?;
    assert_eq!(change(&f.db, q.clone())?, first);
    q["text"] = json!("different");
    assert_eq!(change(&f.db, q), Err(Problem("stale")));
    assert_eq!(f.project()?.decode("settings")?, settings());
    assert_eq!(f.count("SELECT count(*) FROM event")?, 1);
    let state = snapshot(&f.db, first.s("conversation"))?;
    let chat = &state["conversations"][0];
    assert_eq!(chat["name"], "한글 title");
    assert_eq!(chat["orchestrate"], 3);
    assert_eq!(chat["revision"], 1);
    assert_eq!(chat["profile"], profile("Claude"));
    let frozen = f.run()?.decode("settings")?;
    assert!(frozen.flag("native") && !frozen.flag("orchestrate") && !frozen.flag("yolo"));
    Ok(())
}

#[test]
fn malformed_initial_options_and_flags_never_grant_more_access() -> Result<()> {
    let f = Fixture::new()?;
    for fields in [
        json!({"initial":{}}),
        json!({"initial":{"orchestrate":4}}),
        json!({"initial":{"orchestrate":"1"}}),
        json!({"initial":{"profile":{"agent":"Codex","model":"fixture"}}}),
        json!({"initial":{"yolo":true}}),
        json!({"plan":"true"}),
        json!({"yolo":1}),
        json!({"op":"new","yolo":false}),
        json!({"op":"new","plan":true}),
        json!({"op":"new","initial":{"profile":profile("Codex")}}),
    ] {
        let mut q = json!({"op":"send","projectRevision":0,"text":"first"});
        q.merge(fields);
        assert!(change(&f.db, q).is_err());
    }
    assert_eq!(f.count("SELECT count(*) FROM run")?, 0);
    assert_eq!(f.project()?.i("revision"), 0);
    Ok(())
}

#[test]
fn guidance_belongs_only_to_roles_and_edits_keep_unavailable_models() -> Result<()> {
    let f = Fixture::new()?;
    let save = |rev, s: &Value| {
        change(
            &f.db,
            json!({"op":"settings","settings":s,"projectRevision":rev}),
        )
    };
    let mut config = settings();
    config["main"]["prompt"] = json!("unexpected");
    assert_eq!(save(0, &config), Err(Problem("model")));
    config = settings();
    for invalid in [json!(3), json!("a\nb"), json!("입".repeat(257))] {
        config["roles"]["builder"]["prompt"] = invalid;
        assert_eq!(save(0, &config), Err(Problem("invalid")));
    }
    f.db.execute("DELETE FROM agent_profile WHERE agent='Claude'", [])?;
    config["roles"]["builder"]["prompt"] = json!("입".repeat(256));
    save(0, &config)?;
    let builder = config["roles"]
        .as_object_mut()
        .unwrap()
        .remove("builder")
        .unwrap();
    config["roles"]["developer"] = builder;
    save(1, &config)?;
    assert_eq!(f.project()?.decode("settings")?, config);
    config["roles"]["developer"]["model"] = json!("new");
    assert_eq!(save(2, &config), Err(Problem("unchecked")));
    Ok(())
}

#[test]
fn old_client_keeps_new_settings_and_bad_profile_rolls_back_whole_change() -> Result<()> {
    let f = Fixture::new()?;
    let mut revised = settings();
    revised["fallback"] = json!([profile("Claude")]);
    revised["roles"]["reader"]["model"] = json!("unknown");
    let save = |revision: i64, settings: &Value| {
        change(
            &f.db,
            json!({"op":"settings","settings":settings,"projectRevision":revision}),
        )
    };
    assert_eq!(save(0, &revised), Err(Problem("model")));
    assert_eq!(f.project()?.decode("settings")?, settings());
    revised["roles"]["reader"] = profile("Codex");
    save(0, &revised)?;
    let mut old = revised.clone();
    for field in ["discuss", "native", "fallback"] {
        old.as_object_mut().unwrap().remove(field);
    }
    old["isolate"] = json!(true);
    save(1, &old)?;
    revised["isolate"] = json!(true);
    assert_eq!(f.project()?.decode("settings")?, revised);
    assert_eq!(save(1, &old), Err(Problem("stale")));
    f.db.execute("DELETE FROM agent_profile WHERE agent='Claude'", [])?;
    revised["autoPlan"] = json!(true);
    save(2, &revised)?; // Unchanged broken roles can be fixed later.
    revised["fallback"] = json!([profile("Claude"), profile("Claude")]);
    assert_eq!(save(3, &revised), Err(Problem("invalid")));
    Ok(())
}

#[test]
fn two_clients_recover_one_receipt_even_if_one_response_is_lost() -> Result<()> {
    let f = Fixture::new()?;
    let q = json!({"id":uid(),"op":"new","text":"one chat","projectRevision":0});
    let copies = std::thread::scope(|s| {
        let threads = (0..4)
            .map(|_| s.spawn(|| change(&store::open_path(&f.db_path)?, q.clone())))
            .collect::<Vec<_>>();
        threads
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    assert!(copies.iter().all(|r| r == &copies[0]));
    assert_eq!(f.count("SELECT count(*) FROM conversation")?, 1);
    assert_eq!(f.project()?.i("revision"), 1);
    Ok(())
}

#[test]
fn saving_has_a_durable_reservation_and_never_rewrites_after_an_external_edit() -> Result<()> {
    let f = Fixture::new()?;
    let file = f.path.join("f.txt");
    std::fs::write(&file, b"old")?;
    let q = json!({"op":"save","id":uid(),"name":"f.txt","revision":editor::document(&f.path,"f.txt")?["revision"],"text":"mine"});
    let saved = change(&f.db, q.clone())?;
    assert_eq!(
        saved["saved"],
        editor::document(&f.path, "f.txt")?["revision"]
    );
    std::fs::write(&file, b"later")?;
    assert_eq!(change(&f.db, q.clone())?, saved);
    assert_eq!(std::fs::read_to_string(&file)?, "later");
    let mut retry = q;
    retry["id"] = json!(uid());
    assert_eq!(change(&f.db, retry.clone()), Err(Problem("changed")));
    assert_eq!(change(&f.db, retry), Err(Problem("uncertain")));
    assert_eq!(std::fs::read_to_string(file)?, "later");
    Ok(())
}

#[test]
fn concurrent_saves_of_one_revision_can_replace_it_only_once() -> Result<()> {
    let f = Fixture::new()?;
    let file = f.path.join("f.txt");
    std::fs::write(&file, b"old")?;
    let doc = editor::document(&f.path, "f.txt")?;
    let results = std::thread::scope(|s| {
        let jobs = ["first", "second"].map(|text| {
            let path = &f.db_path;
            let q = json!({"op":"save","name":"f.txt","revision":doc["revision"],"text":text});
            s.spawn(move || change(&store::open_path(path)?, q))
        });
        jobs.map(|t| t.join().unwrap())
    });
    let winner = results.iter().position(|r| r.is_ok()).unwrap();
    assert_eq!(results[1 - winner], Err(Problem("changed")));
    assert_eq!(std::fs::read_to_string(file)?, ["first", "second"][winner]);
    Ok(())
}

#[test]
fn a_writer_blocks_saves_inside_its_directory_and_blocks_deletion() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let chat = change(
        db,
        json!({"op":"send","text":"hello","projectRevision":0,"initial":{"orchestrate":false}}),
    )?;
    let claim = jobs::schedule(db, "p", "manager")?.1.unwrap();
    assert!(store::busy(db, &f.path.join("nested"))?);
    std::fs::write(f.path.join("f.txt"), b"old")?;
    let q = json!({"op":"save","name":"f.txt","revision":editor::document(&f.path,"f.txt")?["revision"],"text":"new"});
    assert_eq!(change(db, q.clone()), Err(Problem("busy")));
    let delete = json!({"op":"delete","conversation":chat["conversation"],"conversationRevision":1,"confirmed":true});
    assert_eq!(change(db, delete.clone()), Err(Problem("busy")));
    jobs::interrupted(db, &claim.task)?;
    db.execute(
        "INSERT INTO workspace(id,task,status) VALUES('work',?,'review')",
        [&claim.task],
    )?;
    assert_eq!(change(db, delete.clone()), Err(Problem("conflict")));
    db.execute("UPDATE workspace SET status='clean'", [])?;
    change(db, q)?;
    change(db, delete)?;
    assert_eq!(f.count("SELECT count(*) FROM run")?, 0);
    Ok(())
}

#[test]
fn summaries_keep_latest_changes_separate_from_previous_copies() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.chat("c", 1)?;
    f.chat("empty", 0)?;
    f.finished("c", "older", "stopped", None)?;
    f.finished("c", "latest", "done", None)?;
    db.execute_batch(
        r#"
        INSERT INTO task(id,run,status,files) VALUES
            ('old','older','done','["old.txt"]'),
            ('write','latest','done','["private.txt"]'),
            ('clean','latest','done','[]');
        INSERT INTO workspace(id,task,status) VALUES
            ('prior','old','review'),('copy','write','applied');
        "#,
    )?;
    let summaries = || -> Result<Value> {
        let rows = snapshot::summaries(db)?;
        let empty = rows.iter().find(|r| r["conversation"] == "empty").unwrap();
        assert_eq!(empty["total"], 0);
        assert_eq!(empty["reviews"], 0);
        assert_eq!(empty["originalChanged"], false);
        Ok(rows.into_iter().find(|r| r["conversation"] == "c").unwrap())
    };
    let s = summaries()?;
    assert_eq!(s["status"], "done");
    assert_eq!(s["previousReviews"], 1);
    assert_eq!(s["reviews"], 1);
    assert_eq!(s["applied"], 1);
    assert_eq!(s["originalChanged"], false);
    assert_eq!(s["asks"], json!([]));
    db.execute_batch(
        r#"
        UPDATE run SET status='running' WHERE id='latest';
        INSERT INTO task(id,run,status,files) VALUES
            ('direct','latest','done','["secret.txt"]'),
            ('manual','latest','done','["one.txt"]'),
            ('auto','latest','done','["two.txt"]'),
            ('next','latest','queued','[]');
        INSERT INTO workspace(id,task,status,pending) VALUES
            ('one','manual','review',0),('two','auto','review',1);
        "#,
    )?;
    let s = summaries()?;
    assert_eq!(s["status"], "running");
    assert_eq!(s["total"], 6);
    assert_eq!(s["done"], 5);
    assert_eq!(s["originalChanged"], true);
    assert_eq!(s["reviews"], 3);
    assert_eq!(s["previousReviews"], 1);
    assert_eq!(s["applying"], 1);
    assert_eq!(s["applied"], 1);
    assert!(!s.to_string().contains(".txt"));
    Ok(())
}

#[test]
fn review_notice_and_progress_target_only_the_current_dependency() -> Result<()> {
    let f = Fixture::new()?;
    f.chat("c", 1)?;
    let db = &f.db;
    db.execute_batch(
        r#"
        INSERT INTO run(id,conversation,status,settings,goal,round,reviewDeadline)
            VALUES('r','c','waiting','{"yolo":true}','goal',2,12345);
        INSERT INTO task(id,run,round,kind,status,profile,spec) VALUES
            ('old','r',1,'work','done','{"agent":"Codex"}','{"id":"tabs","depends":[]}'),
            ('first','r',2,'work','done','{"agent":"Claude"}','{"id":"tabs","depends":[]}'),
            ('next','r',2,'work','queued','{"agent":"Codex"}','{"id":"test","depends":["tabs"]}');
        INSERT INTO workspace(id,task,status,reviewReason,path) VALUES
            ('prior','old','review','manual','other'),
            ('needed','first','review','scope','private');
    "#,
    )?;
    let s = snapshot(db, "c")?;
    assert_eq!(s["workspaces"][0]["id"], "needed");
    assert_eq!(s["tasks"][2]["wait"], "review");
    assert_eq!(s["reviewTask"], "tabs");
    assert_eq!(s["reviewReason"], "scope");
    assert_eq!(s["decision"], json!({"deadline":12345.0,"action":"apply"}));
    assert_eq!(s["approvals"], json!([]));
    assert_eq!(
        s["summaries"][0]["asks"],
        json!([{"id":"needed","agent":"Claude","kind":"review"}])
    );
    db.execute("UPDATE workspace SET status='applied' WHERE id='prior'", [])?;
    assert_eq!(f.status()?, "waiting");
    db.execute(
        "UPDATE workspace SET status='applied' WHERE id='needed'",
        [],
    )?;
    assert_eq!(f.status()?, "running");
    let s = snapshot(db, "c")?;
    assert!(s["decision"].is_null());
    assert_eq!(s["summaries"][0]["asks"], json!([]));
    Ok(())
}

#[test]
fn only_a_long_silence_is_pointed_out_and_an_open_question_is_none() -> Result<()> {
    let f = Fixture::new()?;
    f.chat("c", 0)?;
    let db = &f.db;
    db.execute_batch(
        r#"
        INSERT INTO run(id,conversation,status,settings,goal) VALUES('r','c','running','{}','goal');
        INSERT INTO task(id,run,round,kind,status,profile,spec) VALUES
            ('a','r',0,'main','running','{"agent":"Codex"}','{}');
    "#,
    )?;
    let task = |heard: f64| -> Result<Value> {
        db.execute("UPDATE task SET heard=?", [heard])?;
        let task = snapshot(db, "c")?["tasks"][0].take();
        assert!(task.get("heard").is_none() && task.get("replied").is_none());
        Ok(task["quiet"].clone())
    };
    assert!(task(0.)?.is_null());
    assert!(task(now() - 590.)?.is_null());
    let since = now() - 610.;
    assert_eq!(
        task(since)?,
        json!({"since":since,"tool":false,"alive":null})
    );
    let seq = store::event(db, "c", "a", "tool", "cargo build")?;
    db.execute("UPDATE event SET state='running' WHERE seq=?", [seq])?;
    db.execute("UPDATE task SET replied=?", [now()])?;
    assert_eq!(
        task(since)?,
        json!({"since":since,"tool":true,"alive":true})
    );
    db.execute("UPDATE event SET state='done' WHERE seq=?", [seq])?;
    assert_eq!(task(since)?["tool"], false);
    store::approval(db, "r", "a", "permission", &json!({}))?;
    assert!(task(since)?.is_null());
    db.execute("UPDATE approval SET answer='true'", [])?;
    db.execute("UPDATE task SET status='done'", [])?;
    assert!(task(since)?.is_null());
    Ok(())
}

#[test]
fn question_summary_keeps_ids_and_counts_but_no_prompt_or_permission_body() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let chat = change(db, json!({"op":"new","text":"title","projectRevision":0}))?;
    change(
        db,
        json!({"op":"send","conversation":chat["conversation"],"conversationRevision":0,"text":"SECRET GOAL"}),
    )?;
    let run = f.run()?;
    let task: String = db.scalar("SELECT id FROM task", [])?;
    let id = store::approval(
        db,
        run.s("id"),
        &task,
        "permission",
        &json!({"command":"SECRET FILE"}),
    )?;
    let mut cache = Cache::default();
    let state = handle(db, &mut json!({"op":"questions"}), &[], &[], &mut cache)?;
    assert_eq!(
        state["summaries"][0]["asks"][0],
        json!({"id":id,"kind":"permission","agent":"Codex"})
    );
    assert!(!state.to_string().contains("SECRET"));
    assert!(state.get("events").is_none() && state.get("usage").is_none());
    assert_eq!(f.count("SELECT count(*) FROM quota")?, 0);
    Ok(())
}

#[test]
fn home_paging_keeps_archived_sources_and_does_not_return_stream_rows() -> Result<()> {
    let f = Fixture::new()?;
    f.chat("c1", 0)?;
    f.chat("c2", 0)?;
    let db = &f.db;
    db.execute("UPDATE conversation SET archived=1 WHERE id='c2'", [])?;
    let first = store::event(db, "c1", "", "user", "first")?;
    let text = "韓".repeat(241);
    for _ in 0..120 {
        store::event(db, "c2", "", "assistant", &text)?;
    }
    let stream = store::event(db, "c2", "", "stream", "")?;
    let state = snapshot::snapshot(db, &json!({"summary":true}))?;
    assert_eq!(state["summaries"].list().len(), 1);
    assert_eq!(state["events"].list().len(), 120);
    assert!(state.flag("homeOlder"));
    let top = &state["events"][0];
    assert_eq!(top["conversation"], "c2");
    assert_eq!(top["project"], "p");
    assert_eq!(top.s("body").chars().count(), 240);
    assert!(top.flag("truncated") && top.get("profile").is_none());
    let older = snapshot::home_page(db, top.i("seq"))?;
    assert_eq!(older["events"][0]["seq"], first);
    assert!(!older.flag("homeOlder"));
    let body = snapshot::home_bodies(db, &json!([top["seq"], stream, 999]))?;
    assert_eq!(body["events"][0]["body"], text);
    assert_eq!(body["missing"], json!([stream, 999]));
    let seq = store::event(db, "c1", "", "sequential", "/repo")?;
    db.execute(
        "UPDATE event SET exchange=? WHERE seq=?",
        params![json!({"reason":"sensitive"}).to_string(), seq],
    )?;
    let home = snapshot::home_page(db, seq + 1)?;
    let rows = home["events"].list();
    assert_eq!(rows.last().unwrap()["exchange"]["reason"], "sensitive");
    assert!(rows[0].get("exchange").is_none());
    assert_eq!(
        snapshot::home_bodies(db, &json!([true])),
        Err(Problem("invalid"))
    );
    Ok(())
}

#[test]
fn utf8_pages_are_bounded_by_bytes_but_include_one_complete_reply() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.chat("c", 0)?;
    db.execute(
        "INSERT INTO run(id,conversation,settings,status) VALUES('r','c','{}','done')",
        [],
    )?;
    let text = "🚀".repeat(131072);
    let seq = store::event(db, "c", "", "assistant", &text)?;
    store::event(db, "c", "", "assistant", "next")?;
    let body = snapshot::home_bodies(db, &json!([seq, seq + 1]))?;
    assert_eq!(body["events"].list().len(), 1);
    assert_eq!(body["events"][0]["body"], text);
    let state = snapshot(db, "c")?;
    assert!(state.flag("older"));
    assert_eq!(state["events"].list().len(), 1);
    let older = snapshot::snapshot(
        db,
        &json!({"project":"p","conversation":"c","before":seq+1}),
    )?;
    assert_eq!(older["events"][0]["body"], text);
    assert!(!older.flag("older"));
    Ok(())
}

#[test]
fn only_selected_large_reports_and_running_main_are_returned_in_full() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.chat("c", 0)?;
    db.execute(
        "INSERT INTO run(id,conversation,settings,status) VALUES('r','c','{}','running')",
        [],
    )?;
    let block = format!("```rust\n{}\n```", "x".repeat(9000));
    for (task, kind, status) in [
        ("old", "main", "done"),
        ("live", "main", "running"),
        ("review", "review", "done"),
    ] {
        db.execute("INSERT INTO task(id,kind,status,run,profile,spec,result) VALUES(?,?,?,'r','{}','{}',?)",
            params![task,kind,status,block])?;
    }
    let state = snapshot::snapshot(
        db,
        &json!({"project":"p","conversation":"c","task":"review"}),
    )?;
    assert_eq!(state["tasks"][0]["result"], "");
    assert_eq!(state["tasks"][1]["result"], block);
    assert_eq!(state["tasks"][2]["result"], block);
    Ok(())
}

#[test]
fn folders_page_only_direct_children_and_leave_registration_untouched() -> Result<()> {
    let f = Fixture::new()?;
    for n in 0..100 {
        std::fs::create_dir(f.path.join(format!("sub{n:03}")))?;
    }
    std::fs::create_dir(f.path.join(".hidden"))?;
    std::fs::create_dir(f.path.join("sub000/leaf"))?;
    std::fs::write(f.path.join("not a directory"), [])?;
    let mut q = json!({"op":"folders","path":f.path});
    let first = mux::folders(&q)?;
    assert_eq!(first["entries"].list().len(), 100);
    assert!(first.flag("more"));
    assert_eq!(first["entries"][0]["name"], "sub000");
    q["page"] = json!(1);
    let second = mux::folders(&q)?;
    assert!(!second.flag("more"));
    assert_eq!(second["entries"].list().len(), 1);
    assert_eq!(second["entries"][0]["name"], ".hidden");
    for page in [json!(-1), json!(false), json!(u64::MAX)] {
        q["page"] = page;
        assert_eq!(mux::folders(&q), Err(Problem("invalid")));
    }
    assert_eq!(f.count("SELECT count(*) FROM project")?, 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn existing_manager_requires_matching_server_generation_and_heartbeat() -> Result<()> {
    let f = Fixture::new()?;
    let key = uid();
    let fixture = f.path.join("mux");
    let log = f.path.join("calls");
    std::fs::write(
        &fixture,
        format!(
            r#"echo "$2" >> "$1"
test "$2" = list-sessions || exit 1
printf '$17|dgl-vibe-{key}|42\r\n'
"#
        ),
    )?;
    let mux = vec![
        "/bin/sh".to_string(),
        path_text(&fixture)?.to_owned(),
        path_text(&log)?.to_owned(),
    ];
    f.db.execute("DELETE FROM agent_profile", [])?;
    f.db.execute(
        "UPDATE project SET id=?,mux=?,server='$16:42',heartbeat=?",
        params![key, serde_json::to_string(&mux)?, now()],
    )?;
    assert_eq!(mux::ensure(&f.db, &key, &mux), Err(Problem("owner")));
    f.db.execute("UPDATE project SET server='$17:42',generation=''", [])?;
    assert_eq!(mux::ensure(&f.db, &key, &mux), Err(Problem("owner")));
    f.db.execute("UPDATE project SET generation='current',heartbeat=0", [])?;
    assert_eq!(mux::ensure(&f.db, &key, &mux), Err(Problem("owner")));
    f.db.execute("UPDATE project SET heartbeat=?", [now()])?;
    mux::ensure(&f.db, &key, &mux)?;
    // Each refusal was confirmed under the lock. The live manager needs none.
    assert_eq!(std::fs::read_to_string(&log)?, "list-sessions\n".repeat(7));
    let other = store::open_path(&f.db_path)?;
    write(&other, || mux::ensure(&f.db, &key, &mux))?;
    assert_eq!(std::fs::read_to_string(log)?, "list-sessions\n".repeat(8));
    Ok(())
}

#[cfg(unix)]
#[test]
fn session_folder_rechecks_identity_and_uses_the_user_socket() -> Result<()> {
    let f = Fixture::new()?;
    let name = "work | dev";
    let lookup = json!({"session":"$3","name":name});
    let session_mux = vec!["/bin/sh".to_owned(), "-c".to_owned(),
        r#"test "$2 $3 $4 $5 $6 $7" = "-S user -u display-message -p -t" && test "$8" = '$3:' || exit 1
printf '$3\twork | dev\t123:45:%%6\t%s\n' "$1""#.to_owned(),
        "mux".to_owned(), path_text(&f.path)?.to_owned(), "-S".to_owned(), "user".to_owned()];
    let page = mux::session_folder(&session_mux, &lookup)?;
    assert_eq!(page["path"], json!(f.path));
    assert_eq!(
        page["tmux"],
        json!({"session":"$3","name":name,"token":"123:45:%6","root":""})
    );
    for bad in [
        json!({"session":"$3","name":"renamed"}),
        json!({"session":"-a","name":name}),
    ] {
        assert_eq!(
            mux::session_folder(&session_mux, &bad),
            Err(Problem("stale"))
        );
    }
    Ok(())
}

#[test]
fn metrics_are_opt_in_and_old_runs_stay_unmeasured() -> Result<()> {
    let f = Fixture::new()?;
    f.chat("c", 0)?;
    // Reopen the previous schema with existing events, tasks and receipts.
    f.db.execute_batch(
        "DROP TABLE task_timing; DROP TABLE run_timing;
        INSERT INTO run(id,conversation,settings,status) VALUES('r','c','{}','done');
        INSERT INTO task(id,run,kind,status,spec,profile) VALUES('t','r','main','done','{}','{}');
        INSERT INTO event(conversation,kind,body) VALUES('c','user','old');
        INSERT INTO request VALUES('id','hash','{}');",
    )?;
    let db = store::open_path(&f.db_path)?;
    let old = snapshot(&db, "c")?;
    assert!(old.get("metrics").is_none());
    let mut opt = snapshot::snapshot(
        &db,
        &json!({"project":"p","conversation":"c","metrics":true}),
    )?;
    assert_eq!(
        opt.as_object_mut().unwrap().remove("metrics"),
        Some(Value::Null)
    );
    assert_eq!(old, opt);
    assert_eq!(old["events"][0]["body"], "old");
    assert_eq!(old["tasks"][0]["id"], "t");
    assert_eq!(
        db.scalar::<String>("SELECT fingerprint FROM request", [])?,
        "hash"
    );
    Ok(())
}

#[test]
fn archiving_by_hand_keeps_the_chat_readable_and_refuses_an_old_revision_or_active_work()
-> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    f.chat("c", 0)?;
    f.finished("c", "r", "done", Some(1000.))?;
    f.chat("other", 0)?;
    let seq = store::event(db, "c", "", "assistant", "answer")?;
    let toggle = |revision: i64| {
        change(
            db,
            json!({"op":"archive","conversation":"c","conversationRevision":revision}),
        )
    };
    let summaries = || -> Result<Vec<String>> {
        Ok(snapshot::summaries(db)?
            .iter()
            .map(|s| s.s("conversation").to_owned())
            .collect())
    };
    assert_eq!(summaries()?.len(), 2);
    db.execute("UPDATE run SET status='waiting'", [])?;
    assert_eq!(toggle(0), Err(Problem("busy")));
    db.execute("UPDATE run SET status='done'", [])?;
    toggle(0)?;
    // The same tap on a second device must not bring it back.
    assert_eq!(toggle(0), Err(Problem("stale")));
    assert_eq!(summaries()?, ["other"]);
    let state = snapshot(db, "c")?;
    assert_eq!(state["events"][0]["seq"], seq);
    let chats = state["conversations"].list();
    assert_eq!(chats.len(), 2);
    let chat = &chats[1]; // Archived chats follow the others.
    for (field, value) in [
        ("id", json!("c")),
        ("name", json!("Chat")),
        ("archived", json!(1)),
        ("revision", json!(1)),
        ("orchestrate", json!(0)),
        ("profile", Value::Null),
        ("status", json!("done")),
    ] {
        assert_eq!(chat[field], value, "{field}");
    }
    let latest = snapshot::snapshot(db, &json!({"project":"p","latest":true}))?;
    assert_eq!(latest["conversation"], "other");
    let send = json!({"op":"send","conversation":"c","conversationRevision":1,"text":"more"});
    assert_eq!(change(db, send), Err(Problem("stale")));
    toggle(1)?;
    assert_eq!(summaries()?.len(), 2);
    assert_eq!(snapshot(db, "c")?["conversations"][0]["revision"], 2);
    // Neither way is an entry in the log.
    assert_eq!(f.count("SELECT count(*) FROM event")?, 1);
    Ok(())
}
