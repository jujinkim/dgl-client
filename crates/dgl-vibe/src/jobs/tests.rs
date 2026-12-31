use super::*;
use crate::test_support::*;

fn start(mode: i64, yolo: bool, propose: bool) -> Result<Fixture> {
    let f = Fixture::new()?;
    let c = f.chat("c", mode)?;
    write(&f.db, || {
        submit(
            &f.db,
            &f.project()?,
            &c,
            &json!("goal"),
            Submission {
                yolo,
                propose,
                ..Default::default()
            },
        )
    })?;
    Ok(f)
}

fn task(name: &str, deps: &[&str]) -> Value {
    json!({"id":name,"role":"reader","goal":"check","done":"verified","target":".","paths":["file"],"access":"read","depends":deps})
}
fn plan(parallel: i64, n: usize) -> Value {
    json!({"parallel":parallel,"tasks":(0..n).map(|i|task(&format!("t{i}"),&[])).collect::<Vec<_>>()})
}

fn take(db: &Db) -> Result<Value> {
    let owned = schedule(db, "p", "manager")?.1.ok_or(Problem("claim"))?;
    db.one("SELECT t.*,r.goal,r.conversation,r.settings,c.project,p.path FROM task t
        JOIN run r ON r.id=t.run JOIN conversation c ON c.id=r.conversation JOIN project p ON p.id=c.project
        WHERE t.id=? AND token=?",[owned.task,owned.token])
}
fn finish(db: &Db, job: &Value, text: &str) -> Result<()> {
    write(db, || {
        db.execute(
            "UPDATE task SET status='done',result=? WHERE id=?",
            [text, job.s("id")],
        )?;
        if job["kind"] != "work" {
            plan::finish_main(db, job, text, &[])?;
        }
        Ok(())
    })
}
fn lead(db: &Db, answer: &Value) -> Result<()> {
    finish(db, &take(db)?, &answer.to_string())
}
fn decision(ticket: &Value, answer: bool) -> Value {
    json!({"approval":ticket["id"],"revision":ticket["revision"],"answer":answer})
}

#[test]
fn expiry_cannot_approve_a_question_or_replay_a_plan() -> Result<()> {
    for yolo in [false, true] {
        for proposal in [false, true] {
            let f = start(1, yolo, proposal)?;
            let db = &f.db;
            if proposal {
                finish(db, &take(db)?, "Plan")?;
            } else {
                lead(db, &plan(if yolo { 4 } else { 1 }, 1))?;
            }
            let ticket = f.pending()?;
            assert!(ticket.f("deadline") > now());
            let other = store::open_path(&f.db_path)?;
            assert!(schedule(&other, "p", "manager")?.1.is_none());
            assert_eq!(ticket["deadline"], f.pending()?["deadline"]);
            db.execute("UPDATE approval SET deadline=1", [])?;
            let stale = decision(&ticket, !yolo);
            if proposal {
                assert_eq!(
                    write(db, || add_note(
                        db,
                        ticket.s("run"),
                        "c",
                        &json!("too late")
                    )),
                    Err(Problem("stale"))
                );
            }
            assert_eq!(write(db, || decide(db, &stale)), Err(Problem("stale")));
            let claim = schedule(&other, "p", "manager")?.1;
            assert_eq!(claim.is_some(), yolo);
            assert_eq!(f.status()?, if yolo { "running" } else { "stopped" });
            assert_eq!(write(db, || decide(db, &stale)), Err(Problem("stale")));
            assert!(schedule(db, "p", "manager")?.1.is_none());
            assert_eq!(
                f.count("SELECT count(*) FROM event WHERE state='timeout'")?,
                1
            );
        }
        let f = start(0, yolo, false)?;
        let db = &f.db;
        let main = take(db)?;
        for kind in ["permission", "question"] {
            let ticket = store::approval(db, main.s("run"), main.s("id"), kind, &json!("ask"))?;
            db.execute("UPDATE approval SET deadline=1 WHERE id=?", [&ticket])?;
            assert!(schedule(db, "p", "manager")?.1.is_none());
            assert_eq!(
                db.one("SELECT answer FROM approval WHERE id=?", [ticket])?
                    .decode("answer")?,
                yolo && kind == "permission"
            );
        }
    }
    Ok(())
}

#[test]
fn a_yolo_cap_warns_or_blocks_beyond_its_count_and_off_leaves_the_usual_limit() -> Result<()> {
    // The request has handed out `spent` tasks before it wants to add another two.
    let over = |yolo: bool, cap: Value, spent: usize| -> Result<(Fixture, Value)> {
        let f = Fixture::new()?;
        let c = f.chat("c", 1)?;
        let text = cap.to_string();
        f.db.execute("UPDATE project SET yoloCap=?", [&text])?;
        write(&f.db, || {
            submit(
                &f.db,
                &f.project()?,
                &c,
                &json!("goal"),
                Submission {
                    yolo,
                    ..Default::default()
                },
            )
        })?;
        // Later changes leave a started request alone.
        f.db.execute("UPDATE project SET yoloCap=''", [])?;
        f.db.execute(
            "UPDATE run SET settings=json_set(settings,'$.previousTasks',?)",
            [spent as i64],
        )?;
        lead(&f.db, &plan(1, 2))?;
        let ticket = f.pending()?;
        assert_eq!(ticket["kind"], "limit");
        Ok((f, ticket))
    };
    let expire = |f: &Fixture| -> Result<Value> {
        f.db.execute("UPDATE approval SET deadline=1", [])?;
        schedule(&f.db, "p", "manager")?;
        f.db.one("SELECT kind,body FROM event WHERE state='timeout'", [])
    };
    for (mode, spent, shown, action) in [
        ("warn", 18, false, "approve"),
        ("warn", 19, true, "approve"),
        ("block", 18, false, "approve"),
        ("block", 19, true, "decline"),
        ("off", 400, false, "approve"),
    ] {
        let cap = json!({"mode":mode,"tasks":20});
        let (f, ticket) = over(true, cap.clone(), spent)?;
        let body = ticket.decode("body")?;
        assert_eq!(body["cap"], if shown { cap } else { Value::Null }, "{mode}");
        assert_eq!(wait::decision(&f.db, &f.run()?)?["action"], action);
        let receipt = expire(&f)?;
        let go = action == "approve";
        assert_eq!(f.status()?, if go { "running" } else { "stopped" });
        assert_eq!(receipt["kind"], if go { "approved" } else { "declined" });
        assert_eq!(receipt["body"], if shown { "20" } else { "" });
    }
    // The user can still let a blocked request go on.
    let (f, ticket) = over(true, json!({"mode":"block","tasks":20}), 100)?;
    write(&f.db, || decide(&f.db, &decision(&ticket, true)))?;
    assert_eq!(f.status()?, "running");
    // Without YOLO nothing goes on by itself, so the cap has nothing to say.
    let (f, ticket) = over(false, json!({"mode":"warn","tasks":20}), 100)?;
    assert!(ticket.decode("body")?.get("cap").is_none());
    assert_eq!(expire(&f)?["body"], "");
    assert_eq!(f.status()?, "stopped");
    Ok(())
}

#[test]
fn role_guidance_is_frozen_and_scoped_to_the_assigned_work_or_discussion() -> Result<()> {
    for discuss in [false, true] {
        let f = Fixture::new()?;
        let db = &f.db;
        let mut config = settings();
        let guidance = "Check \"input\" handling first.";
        config["roles"]["reader"]["prompt"] = json!(guidance);
        db.execute("UPDATE project SET settings=?", [config.to_string()])?;
        let chat = f.chat("c", 2)?;
        write(db, || {
            submit(
                db,
                &f.project()?,
                &chat,
                &json!("goal"),
                Submission {
                    yolo: true,
                    ..Default::default()
                },
            )
        })?;
        db.execute("UPDATE project SET settings=?", [settings().to_string()])?;
        let input = |job: &Value| -> Result<Value> {
            let text = prompt::instruction(db, job, false, &Default::default())?;
            Ok(serde_json::from_str(text.lines().last().unwrap()).unwrap())
        };
        let main = take(db)?;
        assert_eq!(input(&main)?["roles"]["reader"]["prompt"], guidance);
        let answer = if discuss {
            json!({"discuss":{"topic":"q","roles":["reader","builder"],"turns":1}})
        } else {
            let mut second = task("b", &[]);
            second["role"] = json!("builder");
            json!({"tasks":[task("a",&[]),second]})
        };
        finish(db, &main, &answer.to_string())?;
        for _ in 0..2 {
            let job = take(db)?;
            let data = input(&job)?;
            assert!(job.decode("profile")?.get("prompt").is_none());
            if job.decode("spec")?["role"] == "reader" {
                assert_eq!(data["rolePrompt"], guidance);
            } else {
                assert!(data.get("rolePrompt").is_none());
            }
            finish(db, &job, "completed")?;
        }
    }
    Ok(())
}

#[test]
fn limits_apply_even_with_yolo_and_count_previous_rounds() -> Result<()> {
    for (parallel, n, limit) in [(3, 16, false), (3, 17, true), (4, 1, true)] {
        let f = start(1, true, false)?;
        lead(&f.db, &plan(parallel, n))?;
        assert_eq!(f.status()?, if limit { "waiting" } else { "running" });
        if limit {
            assert_eq!(f.pending()?["kind"], "limit");
            assert!(schedule(&f.db, "p", "manager")?.1.is_none());
            let q = decision(&f.pending()?, true);
            write(&f.db, || decide(&f.db, &q))?;
            assert_eq!(f.status()?, "running");
        }
    }
    let f = start(1, true, false)?;
    lead(&f.db, &plan(1, 16))?;
    f.db.execute("UPDATE task SET status='done'", [])?;
    assert!(schedule(&f.db, "p", "manager")?.1.is_none());
    lead(&f.db, &plan(1, 1))?;
    assert_eq!(f.pending()?.decode("body")?["total"], 17);
    Ok(())
}

#[test]
fn rejected_plan_never_claims_work_and_approval_can_only_be_consumed_once() -> Result<()> {
    let f = start(1, false, false)?;
    lead(&f.db, &plan(2, 2))?;
    assert_eq!(f.pending()?["kind"], "plan");
    let no = decision(&f.pending()?, false);
    write(&f.db, || decide(&f.db, &no))?;
    assert_eq!(f.status()?, "stopped");
    assert!(schedule(&f.db, "p", "manager")?.1.is_none());
    assert_eq!(decide(&f.db, &no), Err(Problem("stale")));
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE kind='work' AND status='stopped'")?,
        2
    );
    Ok(())
}

#[test]
fn reassignment_invalidates_an_old_approval_and_cannot_change_a_started_task() -> Result<()> {
    let f = start(1, false, false)?;
    let db = &f.db;
    lead(db, &plan(2, 1))?;
    let ticket = f.pending()?;
    let task: String = db.scalar("SELECT id FROM task WHERE status='proposed'", [])?;
    let change =
        json!({"profile":profile("Claude"),"task":task,"approval":ticket["id"],"revision":0});
    write(db, || assign(db, &change, "p"))?;
    assert_eq!(f.pending()?["revision"], 1);
    assert_eq!(
        write(db, || decide(db, &decision(&ticket, true))),
        Err(Problem("stale"))
    );
    write(db, || decide(db, &decision(&f.pending()?, true)))?;
    assert_eq!(take(db)?.decode("profile")?, profile("Claude"));
    assert_eq!(
        write(db, || assign(db, &change, "p")),
        Err(Problem("stale"))
    );
    Ok(())
}

#[test]
fn two_independent_managers_cannot_claim_the_same_task() -> Result<()> {
    let f = start(0, false, false)?;
    let owners = std::thread::scope(|scope| {
        let handles = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    Ok(schedule(&store::open_path(&f.db_path)?, "p", "manager")?
                        .1
                        .is_some())
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    assert_eq!(owners.iter().filter(|&&v| v).count(), 1);
    assert_eq!(schedule(&f.db, "p", "old").err(), Some(Problem("stale")));
    Ok(())
}

#[test]
fn a_replacement_manager_expires_orphans_without_replaying_the_task() -> Result<()> {
    let f = start(0, false, false)?;
    let db = &f.db;
    let job = take(db)?;
    let key = store::approval(db, job.s("run"), job.s("id"), "permission", &json!("files"))?;
    db.execute("UPDATE project SET generation='new'", [])?;
    assert!(schedule(db, "p", "new")?.1.is_none());
    db.execute("UPDATE task SET heartbeat=0", [])?;
    assert_eq!(
        decide(db, &json!({"approval":key,"revision":0,"answer":true})),
        Err(Problem("stale"))
    );
    assert!(schedule(db, "p", "new")?.1.is_none());
    assert_eq!(f.status()?, "failed");
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE error='interrupted' AND status='failed'")?,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM approval WHERE answer IS NULL")?,
        0
    );
    Ok(())
}

#[test]
fn reports_and_workspace_review_both_gate_dependent_tasks() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    let graph = json!({"tasks":[task("a",&[]),task("b",&[]),task("c",&["a","b"])]});
    lead(db, &graph)?;
    let a = take(db)?;
    let b = take(db)?;
    finish(db, &b, "second")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    finish(db, &a, "first")?;
    db.execute(
        "INSERT INTO workspace(id,task,status) VALUES('copy',?,'review')",
        [a.s("id")],
    )?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(
        f.count("SELECT count(*) FROM task_timing WHERE reason='review'")?,
        1
    );
    db.execute("UPDATE workspace SET status='applied'", [])?;
    let c = take(db)?;
    let waits = db
        .one("SELECT waits FROM task_timing WHERE task=?", [c.s("id")])?
        .decode("waits")?;
    assert!(waits["depends"].is_number() && waits["review"].is_number());
    let prompt = prompt::instruction(db, &c, false, &Default::default())?;
    assert!(prompt.contains("first") && prompt.contains("second"));
    finish(db, &c, "third")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    let review = take(db)?;
    assert_eq!(review["kind"], "review");
    finish(db, &review, &graph.to_string())?;
    assert_eq!(take(db)?.decode("spec")?["id"], "a"); // No finished names from round one.
    assert_eq!(take(db)?.decode("spec")?["id"], "b");
    assert!(schedule(db, "p", "manager")?.1.is_none());
    Ok(())
}

#[test]
fn parallel_writers_are_serialized_even_across_conversations() -> Result<()> {
    let f = start(0, false, false)?;
    let db = &f.db;
    submit(
        db,
        &f.project()?,
        &f.chat("second", 0)?,
        &json!("other"),
        Submission::default(),
    )?;
    let owner = take(db)?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(
        f.count("SELECT count(*) FROM task_timing WHERE reason='writer'")?,
        1
    );
    finish(db, &owner, "answer")?;
    assert_eq!(take(db)?["conversation"], "second");
    Ok(())
}

#[test]
fn a_new_message_invalidates_plans_made_before_it_arrived() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    let old = take(db)?;
    add_note(db, old.s("run"), "c", &json!("also check the import"))?;
    finish(db, &old, &plan(1, 1).to_string())?;
    assert_eq!(f.count("SELECT count(*) FROM task WHERE kind='work'")?, 0);
    let next = take(db)?;
    assert_eq!(next["kind"], "plan");
    assert!(
        prompt::instruction(db, &next, false, &Default::default())?
            .contains("also check the import")
    );
    Ok(())
}

#[test]
fn legacy_questions_keep_text_and_late_feedback_reopens_only_the_proposal() -> Result<()> {
    let f = start(0, true, true)?;
    let db = &f.db;
    let job = take(db)?;
    let id = store::approval(
        db,
        job.s("run"),
        job.s("id"),
        "question",
        &json!({"question":"old"}),
    )?;
    let mut q = json!({"approval":id,"revision":0,"answer":{"selected":[0]}});
    assert_eq!(decide(db, &q), Err(Problem("invalid")));
    q["answer"] = "typed".into();
    write(db, || decide(db, &q))?;
    assert_eq!(
        db.one("SELECT answer FROM approval WHERE id=?", [id])?
            .decode("answer")?,
        "typed"
    );
    add_note(db, job.s("run"), "c", &json!("adjust scope"))?;
    finish(db, &job, "superseded")?;
    assert_eq!(
        f.count("SELECT count(*) FROM approval WHERE answer IS NULL")?,
        0
    );
    let next = take(db)?;
    assert_eq!(next["kind"], "propose");
    assert!(prompt::instruction(db, &next, false, &Default::default())?.contains("adjust scope"));
    Ok(())
}

#[test]
fn plan_mode_always_waits_and_revision_reopens_only_the_proposal() -> Result<()> {
    for level in 0..=3 {
        let f = start(level, true, true)?;
        let db = &f.db;
        let p = take(db)?;
        assert_eq!(p["kind"], "propose");
        finish(db, &p, "initial plan")?;
        let first = f.pending()?;
        assert_eq!(first["kind"], "proposal");
        assert!(schedule(db, "p", "manager")?.1.is_none());
        add_note(db, p.s("run"), "c", &json!("revise it"))?;
        assert_eq!(decide(db, &decision(&first, true)), Err(Problem("stale")));
        let revised = take(db)?;
        assert_eq!(revised["kind"], "propose");
        mark_notes(db, "c", "sent", &["queued"])?;
        finish(db, &revised, "revised plan")?;
        write(db, || decide(db, &decision(&f.pending()?, true)))?;
        let next = take(db)?;
        assert_eq!(
            next["kind"],
            if matches!(level, 1 | 2) {
                "plan"
            } else {
                "main"
            }
        );
        assert_eq!(next.decode("settings")?["proposal"], "approved");
        assert!(
            prompt::instruction(db, &next, false, &Default::default())?.contains("revised plan")
        );
    }
    Ok(())
}

#[test]
fn discussion_requires_two_distinct_roles_and_one_barrier_per_turn() -> Result<()> {
    let f = start(2, true, false)?;
    let db = &f.db;
    let decision = json!({"discuss":{"topic":"choice","roles":["reader","builder"],"turns":2}});
    lead(db, &decision)?;
    let one = take(db)?;
    let two = take(db)?;
    assert_eq!(one.decode("spec")?["turn"], 1);
    finish(db, &two, "opinion two")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    finish(db, &one, "opinion one")?;
    let reply = take(db)?;
    assert_eq!(reply.decode("spec")?["turn"], 2);
    let text = prompt::instruction(db, &reply, false, &Default::default())?;
    assert!(text.contains("opinion one") && text.contains("opinion two"));
    let bad = start(2, true, false)?;
    assert_eq!(
        lead(
            &bad.db,
            &json!({"discuss":{"topic":"q","roles":["reader","reader"]}})
        ),
        Err(Problem("plan"))
    );
    Ok(())
}

#[test]
fn escaped_paths_unknown_roles_and_broken_dependency_graphs_leave_no_work() -> Result<()> {
    for (field, value) in [
        ("role", json!("unapproved")),
        ("access", json!("admin")),
        ("permissions", json!(true)),
        ("paths", json!(["../outside"])),
        ("paths", json!([".git/config"])),
        ("paths", json!([])),
        ("depends", json!(["t0"])),
        ("depends", json!(["absent"])),
        ("target", json!("../other")),
        ("goal", json!("a".repeat(8193))),
        ("done", json!("b".repeat(4097))),
    ] {
        let f = start(1, true, false)?;
        let mut input = plan(1, 1);
        input["tasks"][0][field] = value;
        assert!(lead(&f.db, &input).is_err(), "{field}");
        assert_eq!(f.count("SELECT count(*) FROM task WHERE kind='work'")?, 0);
    }
    assert!(stages([&task("a", &["b"]), &task("b", &["a"])]).is_err());
    assert!(stages([&task("a", &[]), &task("a", &[])]).is_err());
    Ok(())
}

#[test]
fn a_side_question_has_its_own_lifetime_but_only_one_active_answer_per_chat() -> Result<()> {
    let f = start(0, false, false)?;
    let db = &f.db;
    let job = take(db)?;
    let chat = db.one("SELECT * FROM conversation", [])?;
    for i in 0..4 {
        ask_aside(db, &f.project()?, &chat, &json!(format!("question {i}")))?;
    }
    assert_eq!(
        ask_aside(db, &f.project()?, &chat, &json!("too many")),
        Err(Problem("busy"))
    );
    let first = schedule(db, "p", "manager")?.1.unwrap();
    assert!(schedule(db, "p", "manager")?.1.is_none());
    finish(db, &job, "done")?;
    assert_eq!(f.status()?, "done");
    let (busy, claim) = schedule(db, "p", "manager")?;
    assert!(busy && claim.is_none());
    aside::finish(db, &first.task, "answer", false)?;
    assert_ne!(schedule(db, "p", "manager")?.1.unwrap().task, first.task);
    db.execute("UPDATE aside SET heartbeat=0 WHERE status='running'", [])?;
    assert!(schedule(db, "p", "manager")?.1.is_some());
    assert_eq!(
        f.count("SELECT count(*) FROM aside WHERE status='failed'")?,
        1
    );
    assert_eq!(f.count("SELECT count(*) FROM run")?, 1);
    assert_eq!(f.status()?, "done");
    Ok(())
}

#[test]
fn maintenance_blocks_new_jobs_while_broken_roles_are_reported_and_left_out() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let chat = f.chat("c", 2)?;
    let start = || {
        write(db, || {
            submit(
                db,
                &f.project()?,
                &chat,
                &json!("goal"),
                Submission::default(),
            )
        })
    };
    db.execute("INSERT INTO maintenance VALUES('Claude','token',0)", [])?;
    assert_eq!(start(), Err(Problem("busy")));
    db.execute("DELETE FROM maintenance", [])?;
    db.execute(
        "UPDATE agent_profile SET details=? WHERE agent='Claude'",
        [json!({"active":false,"error":"login"}).to_string()],
    )?;
    start()?;
    let run = f.run()?.decode("settings")?;
    assert!(!run.flag("discuss") && run.flag("orchestrate"));
    assert!(run["roles"].get("builder").is_none());
    assert!(
        f.project()?.decode("settings")?["roles"]
            .get("builder")
            .is_some()
    );
    assert_eq!(
        f.count("SELECT count(*) FROM event WHERE kind='fallback'")?,
        1
    );
    Ok(())
}

#[test]
fn exhausted_main_needs_a_valid_fallback_and_never_changes_the_user_setting() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let chat = f.chat("c", 0)?;
    db.execute(
        "UPDATE agent_profile SET details=? WHERE agent='Codex'",
        [json!({"active":false,"error":"login"}).to_string()],
    )?;
    let start = || {
        write(db, || {
            submit(
                db,
                &f.project()?,
                &chat,
                &json!("goal"),
                Submission::default(),
            )
        })
    };
    assert_eq!(start(), Err(Problem("login")));
    let mut settings = settings();
    settings["fallback"] = json!([profile("Grok"), profile("Claude")]);
    db.execute("UPDATE project SET settings=?", [settings.to_string()])?;
    start()?;
    assert_eq!(f.run()?.decode("settings")?["main"], profile("Codex"));
    assert_eq!(f.project()?.decode("settings")?, settings);
    Ok(())
}

#[test]
fn concurrent_reassignment_and_approval_share_a_single_revision() -> Result<()> {
    let f = start(1, false, false)?;
    lead(&f.db, &plan(1, 1))?;
    let ticket = f.pending()?;
    let task: String =
        f.db.scalar("SELECT id FROM task WHERE status='proposed'", [])?;
    let change =
        json!({"profile":profile("Claude"),"task":task,"approval":ticket["id"],"revision":0});
    let db = store::open_path(&f.db_path)?;
    let second = store::open_path(&f.db_path)?;
    let barrier = std::sync::Barrier::new(2);
    let start = &barrier;
    let reply = decision(&ticket, true);
    let (changed, approved) = std::thread::scope(|scope| {
        let h = scope.spawn(move || {
            start.wait();
            write(&db, || assign(&db, &change, "p"))
        });
        start.wait();
        let approved = write(&second, || decide(&second, &reply));
        (h.join().unwrap(), approved)
    });
    let expected = match (changed, approved) {
        (Ok(()), Err(Problem("stale"))) => {
            assert!(schedule(&f.db, "p", "manager")?.1.is_none());
            assert_eq!(f.pending()?["revision"], 1);
            write(&f.db, || decide(&f.db, &decision(&f.pending()?, true)))?;
            "Claude"
        }
        (Err(Problem("stale")), Ok(())) => "Codex",
        other => panic!("Expected exactly one winner: {other:?}"),
    };
    assert_eq!(take(&f.db)?.decode("profile")?, profile(expected));
    assert!(schedule(&f.db, "p", "manager")?.1.is_none());
    Ok(())
}

#[test]
fn a_duplicate_plan_field_cannot_bypass_approval_or_replace_the_task_list() -> Result<()> {
    let f = start(1, false, false)?;
    let job = take(&f.db)?;
    let answer = r#"{"direct":false,"direct":true}"#;
    assert_eq!(finish(&f.db, &job, answer), Err(Problem("plan")));
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE kind <> 'plan'")?,
        0
    );
    Ok(())
}

#[test]
fn approved_tasks_accumulate_approval_and_capacity_wait_separately() -> Result<()> {
    let f = start(2, false, false)?;
    let db = &f.db;
    lead(db, &plan(1, 2))?;
    decide(db, &decision(&f.pending()?, true))?;
    let first = take(db)?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    finish(db, &first, "first")?;
    let next = take(db)?;
    let waits = db
        .one("SELECT waits FROM task_timing WHERE task=?", [next.s("id")])?
        .decode("waits")?;
    assert!(waits["approval"].is_number() && waits["slots"].is_number());
    Ok(())
}

fn reports(prompt: &str) -> Value {
    let data: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
    data["reports"].clone()
}

#[test]
fn planning_can_answer_at_once_but_never_replaces_an_approved_plan() -> Result<()> {
    let answer = json!({"complete":"It is in main.rs."});
    let f = start(2, false, false)?;
    lead(&f.db, &answer)?;
    assert_eq!(f.status()?, "done");
    assert_eq!(f.count("SELECT count(*) FROM task")?, 1);
    let said =
        f.db.one("SELECT body FROM event WHERE kind='assistant'", [])?;
    assert_eq!(said["body"], "It is in main.rs.");

    let f = start(2, true, true)?;
    let db = &f.db;
    finish(db, &take(db)?, "the plan")?;
    write(db, || decide(db, &decision(&f.pending()?, true)))?;
    let plan = take(db)?;
    let prompt = prompt::instruction(db, &plan, false, &Default::default())?;
    assert!(prompt.contains(r#"{"complete"} is not accepted now"#));
    assert_eq!(finish(db, &plan, &answer.to_string()), Err(Problem("plan")));
    Ok(())
}

#[test]
fn a_failed_role_keeps_independent_work_and_approvals_alive() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    // Put a grandchild before its parent. A join needs all its inputs, not just the good one.
    lead(
        db,
        &json!({"parallel":2,"tasks":[
            task("join",&["child","b"]), task("child",&["a"]), task("a",&[]),
            task("b",&[]), task("c",&[]), task("after",&["b","c"])
        ]}),
    )?;
    let a = take(db)?;
    let b = take(db)?;
    let run = a.s("run");
    let first = store::approval(db, run, a.s("id"), "permission", &json!("a"))?;
    let second = store::approval(db, run, b.s("id"), "question", &json!("b"))?;
    add_note(db, run, "c", &json!("keep this note"))?;
    write(db, || fail(db, a.s("id"), "codex_session"))?;
    assert_eq!(f.status()?, "running");
    assert_eq!(f.pending()?["id"], second);
    assert_eq!(
        db.one("SELECT answer FROM approval WHERE id=?", [first])?["answer"],
        "false"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM event WHERE state='queued' AND kind='note'")?,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM run_timing WHERE ended IS NOT NULL")?,
        0
    );
    let c = take(db)?;
    assert_eq!(c.decode("spec")?["id"], "c");
    assert_eq!(
        f.count(
            "SELECT count(*) FROM task WHERE status='stopped' AND skipped='dependency_failed'"
        )?,
        2
    );
    assert_eq!(
        f.count("SELECT count(*) FROM task_timing WHERE finished IS NOT NULL")?,
        3
    );
    interrupted(db, a.s("id"))?; // The manager reaps the already failed worker.
    assert_eq!(
        f.count("SELECT count(*) FROM event WHERE kind='failed'")?,
        1
    );
    write(db, || decide(db, &decision(&f.pending()?, false)))?;
    finish(db, &b, "completed\nb")?;
    finish(db, &c, "completed\nc")?;
    let after = take(db)?;
    assert_eq!(after.decode("spec")?["id"], "after");
    finish(db, &after, "completed\nverified")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(f.status()?, "failed");
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE kind='work' AND status='done'")?,
        3
    );
    assert_eq!(f.count("SELECT count(*) FROM task WHERE kind='review'")?, 0);
    assert_eq!(
        f.count("SELECT count(*) FROM event WHERE state='unsent' AND kind='note'")?,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM run_timing WHERE ended IS NOT NULL")?,
        1
    );
    Ok(())
}

#[test]
fn a_failed_role_cannot_cancel_an_independent_pending_apply() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    lead(db, &plan(2, 2))?;
    let a = take(db)?;
    let b = take(db)?;
    finish(db, &b, "completed")?;
    db.execute(
        "INSERT INTO workspace(id,task,status,pending) VALUES('copy',?,'review',?)",
        params![b.s("id"), now()],
    )?;
    interrupted(db, a.s("id"))?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(f.status()?, "running");
    assert_eq!(
        f.count("SELECT count(*) FROM workspace WHERE pending>0")?,
        1
    );
    db.execute("UPDATE workspace SET pending=0,status='applied'", [])?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(f.status()?, "failed");
    Ok(())
}

#[test]
fn a_user_stop_after_role_failures_still_cancels_the_whole_request() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    lead(db, &plan(3, 4))?;
    let a = take(db)?;
    let b = take(db)?;
    let c = take(db)?;
    let run = c.s("run");
    store::approval(db, run, c.s("id"), "permission", &json!("files"))?;
    interrupted(db, a.s("id"))?;
    interrupted(db, b.s("id"))?;
    assert_eq!(f.status()?, "running");
    assert_eq!(f.pending()?["task"], c["id"]);
    write(db, || stop(db, run, false))?;
    assert_eq!(f.status()?, "stopping");
    assert_eq!(
        f.count("SELECT count(*) FROM approval WHERE answer IS NULL")?,
        0
    );
    assert!(schedule(db, "p", "manager")?.1.is_none());
    interrupted(db, c.s("id"))?;
    assert_eq!(f.status()?, "stopped");
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE status='failed'")?,
        2
    );
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE status='stopped'")?,
        2
    );
    assert_eq!(
        f.count("SELECT count(*) FROM event WHERE kind='failed'")?,
        2
    );
    Ok(())
}

#[test]
fn a_failed_role_in_a_vote_is_not_agreement() -> Result<()> {
    let f = start(2, true, false)?;
    let db = &f.db;
    lead(
        db,
        &json!({"discuss":{"roles":["reader","builder"],"topic":"style","options":["A","B"]}}),
    )?;
    let first = take(db)?;
    interrupted(db, first.s("id"))?;
    finish(db, &take(db)?, "A")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    assert_eq!(f.status()?, "failed");
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE skipped='dependency_failed'")?,
        2
    );
    Ok(())
}

#[test]
fn a_blocked_task_stops_only_what_builds_on_it_and_the_lead_is_asked_once() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    // Listed before what they depend on.
    let graph = json!({"tasks":[task("d",&["c"]),task("c",&["a"]),task("a",&[]),task("b",&[]),task("e",&["b"])]});
    lead(db, &graph)?;
    let (a, b) = (take(db)?, take(db)?);
    finish(db, &a, "**blocked**\n\nThe interface is missing.")?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    let left = "SELECT count(*) FROM task WHERE status='stopped'";
    assert_eq!(f.count(left)?, 2);
    assert_eq!(
        f.count("SELECT count(*) FROM task WHERE skipped='blocked'")?,
        2
    );
    assert_eq!(
        f.count("SELECT count(*) FROM task_timing WHERE finished IS NOT NULL AND started IS NULL")?,
        2
    );
    finish(db, &b, "completed")?;
    finish(db, &take(db)?, "Blocked users can sign in again.")?;
    assert_eq!(f.count("SELECT count(*) FROM task WHERE kind='review'")?, 0);
    assert!(schedule(db, "p", "manager")?.1.is_none());
    let review = take(db)?;
    assert_eq!(review["kind"], "review");
    let reports = reports(&prompt::instruction(
        db,
        &review,
        false,
        &Default::default(),
    )?);
    let view: Vec<_> = reports
        .list()
        .iter()
        .map(|r| (r.s("id"), r.flag("skipped"), r.s("outcome")))
        .collect();
    assert_eq!(
        view,
        [
            ("d", true, ""),
            ("c", true, ""),
            ("a", false, "blocked"),
            ("b", false, "completed"),
            ("e", false, "")
        ]
    );
    // What never ran does not use up the limit of the request.
    finish(db, &review, &plan(1, 13).to_string())?;
    assert_eq!(f.status()?, "running");
    Ok(())
}

#[test]
fn only_a_clear_first_line_is_an_outcome() {
    for (text, expected) in [
        ("completed", "completed"),
        ("**Blocked**: tests fail", "blocked"),
        ("## partial\nmore", "partial"),
        ("\nblocked — needs a decision", "blocked"),
        ("completed.\nblocked", "completed"),
        ("Blocked users can sign in", ""),
        ("Blocked, suspended, and active are account states.", ""),
        ("Blocked-user filtering is working.", ""),
        ("Blocked (legacy) is a label.", ""),
        ("Blocked.example is a host.", ""),
        ("완료\nblocked", ""),
        ("", ""),
    ] {
        assert_eq!(prompt::outcome(text), expected, "{text}");
    }
}

#[test]
fn prose_about_blocked_accounts_does_not_skip_verification() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    let graph = json!({"tasks":[task("a",&[]),task("b",&["a"]),task("verify",&["b"])]});
    lead(db, &graph)?;
    finish(db, &take(db)?, "Blocked-user filtering is working.")?;
    finish(
        db,
        &take(db)?,
        &format!("Blocked{}accounts work.", " ".repeat(510)),
    )?;
    assert_eq!(take(db)?.decode("spec")?["id"], "verify");
    Ok(())
}

#[test]
fn a_second_turn_is_only_left_out_when_everybody_names_the_same_option() -> Result<()> {
    assert!(!prompt::agreed(&json!(["C", "C#"]), &["C", "C#"]));
    let choice =
        json!({"discuss":{"topic":"q","roles":["reader","builder"],"options":["Tabs","Panes"]}});
    for (said, replies) in [
        (["Tabs\nbecause", "**Tabs**\nas well"], 0),
        (["Tabs\nbecause", "Panes\nbecause"], 2),
        (["I would take Tabs", "Tabs"], 2),
        (["Both", "Both"], 2),
    ] {
        let f = start(2, true, false)?;
        let db = &f.db;
        lead(db, &choice)?;
        let first = [take(db)?, take(db)?];
        let prompt = prompt::instruction(db, &first[0], false, &Default::default())?;
        assert!(prompt.contains(r#""options":["Tabs","Panes"]"#));
        for (job, text) in first.iter().zip(said) {
            assert_eq!(
                f.count("SELECT count(*) FROM task WHERE status='stopped'")?,
                0
            );
            finish(db, job, text)?;
        }
        if replies == 0 {
            assert!(schedule(db, "p", "manager")?.1.is_none());
        } else {
            for _ in 0..replies {
                let job = take(db)?;
                assert_eq!(job.decode("spec")?["turn"], 2);
                finish(db, &job, "Tabs")?;
            }
            assert!(schedule(db, "p", "manager")?.1.is_none());
        }
        let review = take(db)?;
        assert_eq!(review["kind"], "review");
        let prompt = prompt::instruction(db, &review, false, &Default::default())?;
        assert_eq!(reports(&prompt).list().len(), 2 + replies);
        assert_eq!(
            f.count("SELECT count(*) FROM task WHERE skipped='agreement'")?,
            if replies == 0 { 2 } else { 0 }
        );
    }
    for options in [
        json!(["one"]),
        json!(["a", "a"]),
        json!(["a", "b\nc"]),
        json!("a"),
    ] {
        let f = start(2, true, false)?;
        let mut bad = choice.clone();
        bad["discuss"]["options"] = options;
        assert_eq!(lead(&f.db, &bad), Err(Problem("plan")));
    }
    Ok(())
}

#[test]
fn a_known_session_keeps_the_entire_goal_when_rules_are_shortened() -> Result<()> {
    let f = start(2, true, false)?;
    let db = &f.db;
    let goal = format!(
        "Begin here. {} 두 차례 토론하고 통합 검사 필수. {} The end.",
        "x".repeat(7500),
        "끝".repeat(1500)
    );
    db.execute("UPDATE run SET goal=?", [&goal])?;
    let first = take(db)?;
    db.execute("UPDATE task SET provider='session'", [])?;
    let text = |job: &Value, session: &str| -> Result<String> {
        let mut ticks = 0;
        let facts = prompt::Facts::gather(db, job, session, &mut || {
            ticks += 1;
            Ok(())
        })?;
        prompt::instruction(db, job, false, &facts)
    };
    // The lead itself has not finished yet, so its session does not know the goal.
    assert!(text(&first, "session")?.contains("The end."));
    finish(db, &first, &plan(1, 1).to_string())?;
    let job = take(db)?;
    let long = format!("completed\n{}", "y".repeat(REPORT));
    db.execute(
        "UPDATE task SET files='[\"new.txt\"]' WHERE id=?",
        [job.s("id")],
    )?;
    store::Event {
        state: Some("failed"),
        ..Default::default()
    }
    .emit(db, "c", job.s("id"), "tool", "cargo test")?;
    finish(db, &job, &long)?;
    assert!(schedule(db, "p", "manager")?.1.is_none());
    let review = take(db)?;
    add_note(db, review.s("run"), "c", &json!("also this"))?;
    let (known, new) = (text(&review, "session")?, text(&review, "other")?);
    assert!(known.starts_with(rules::AGAIN) && new.starts_with(rules::PLAN));
    for prompt in [&known, &new] {
        // Whatever the session cannot know yet is always complete.
        assert!(prompt.contains(&goal) && prompt.contains("also this"));
        let report = &reports(prompt)[0];
        assert_eq!(report["outcome"], "completed");
        assert_eq!(report["report"], json!(prefix(&long, REPORT)));
        assert_eq!(report["cut"], true);
        assert_eq!(report["files"], json!(["new.txt"]));
        assert_eq!(report["tools"], json!({"done":0,"failed":1}));
        assert!(prompt.contains(r#""roles":{"builder""#));
    }
    assert!(reports(&known)[0].get("goal").is_none());
    assert_eq!(reports(&new)[0]["goal"], "check");
    assert!(known.len() < new.len());
    // Another agent took over in between: its decision is unknown to the first session.
    db.execute(
        "UPDATE task SET profile=? WHERE kind='plan'",
        [profile("Claude").to_string()],
    )?;
    assert_eq!(text(&review, "session")?, new);
    db.execute(
        "UPDATE task SET provider='other',profile=? WHERE kind='plan'",
        [profile("Codex").to_string()],
    )?;
    assert_eq!(text(&review, "session")?, new);
    Ok(())
}

#[test]
fn direct_work_keeps_requirements_outside_the_ends_of_a_long_goal() -> Result<()> {
    let f = start(2, true, false)?;
    let db = &f.db;
    let goal = format!(
        "{} Run the integration tests. {}",
        "가".repeat(6000),
        "나".repeat(900)
    );
    db.execute("UPDATE run SET goal=?", [&goal])?;
    let plan = take(db)?;
    db.execute("UPDATE task SET provider='session'", [])?;
    finish(db, &plan, r#"{"direct":true}"#)?;
    let main = take(db)?;
    let facts = prompt::Facts::gather(db, &main, "session", &mut || Ok(()))?;
    assert!(facts.known);
    assert!(prompt::instruction(db, &main, false, &facts)?.contains(&goal));
    Ok(())
}

#[test]
fn late_note_handoff_keeps_the_active_request_beyond_the_history_budget() -> Result<()> {
    let f = Fixture::new()?;
    let db = &f.db;
    let chat = f.chat("c", 0)?;
    event(db, "c", "", "user", &"old ".repeat(2000))?;
    let goal = format!("{} Verify the final files.", "가".repeat(25000));
    submit(
        db,
        &f.project()?,
        &chat,
        &json!(goal),
        Submission::default(),
    )?;
    let first = take(db)?;
    let prior = format!("{} No publishing.", "b".repeat(5000));
    add_note(db, first.s("run"), "c", &json!(prior))?;
    mark_notes(db, "c", "sent", &["queued"])?;
    add_note(db, first.s("run"), "c", &json!("and run tests"))?;
    finish(db, &first, "initial answer")?;
    let late = take(db)?;
    assert!(prompt::missed(db, &late, "Codex", false)?.is_empty());
    let turns = prompt::missed(db, &late, "Claude", true)?;
    assert_eq!(turns[0].s("text").chars().count(), REPORT);
    assert!(turns[1]["text"] == goal);
    assert!(turns[2]["text"] == prior);
    assert_eq!(turns.len(), 3);
    for _ in 0..50 {
        add_note(db, late.s("run"), "c", &json!("keep the scope"))?;
    }
    mark_notes(db, "c", "sent", &["queued"])?;
    add_note(db, late.s("run"), "c", &json!("final note"))?;
    finish(db, &late, "follow-up")?;
    let turns = prompt::missed(db, &take(db)?, "Claude", true)?;
    assert!(turns[0]["text"] == goal && turns[1]["text"] == prior);
    assert_eq!(
        turns
            .iter()
            .filter(|t| t["text"] == "keep the scope")
            .count(),
        50
    );
    Ok(())
}

#[test]
fn a_report_names_what_changed_after_its_task_looked() -> Result<()> {
    let f = start(1, true, false)?;
    let db = &f.db;
    lead(db, &plan(3, 3))?;
    let state = |f: &Fixture| -> Result<String> {
        Ok(git::basis(&git::changed_files(&f.path)?, "").to_string())
    };
    let jobs = [take(db)?, take(db)?, take(db)?];
    let early = state(&f)?;
    std::fs::write(f.path.join("api.rs"), "new")?;
    let late = state(&f)?;
    // An older runner left nothing to compare with.
    for (job, basis) in jobs.iter().zip([early, late, String::new()]) {
        db.execute("UPDATE task SET basis=? WHERE id=?", [&basis, job.s("id")])?;
        finish(db, job, "completed\nAll tests pass.")?;
    }
    assert!(schedule(db, "p", "manager")?.1.is_none());
    let review = take(db)?;
    let facts = prompt::Facts::gather(db, &review, "", &mut || Ok(()))?;
    let reports = reports(&prompt::instruction(db, &review, false, &facts)?);
    let later: Vec<_> = reports.list().iter().map(|r| r["later"].clone()).collect();
    assert_eq!(later, [json!(["api.rs"]), Value::Null, json!("unknown")]);
    Ok(())
}

#[test]
fn requested_permissions_are_independent_of_sharing_and_invalid_decisions_never_grant_work()
-> Result<()> {
    for agent in providers::AGENTS {
        let profile = profile(agent);
        for kind in ["plan", "review", "propose", "work"] {
            let spec = json!({"access":"read"});
            assert!(requests_read(kind, &spec));
            assert_eq!(
                readonly(kind, &spec, &profile),
                matches!(agent, "Codex" | "Claude")
            );
        }
    }
    assert!(!requests_read("main", &json!({})));
    assert!(!requests_read("work", &json!({"access":"write"})));
    for extra in [json!({"complete":"done"}), json!({"direct":true})] {
        let f = start(2, false, false)?;
        let mut mixed = plan(1, 1);
        mixed.merge(extra);
        assert_eq!(lead(&f.db, &mixed), Err(Problem("plan")));
        assert_eq!(
            f.count("SELECT count(*) FROM task WHERE kind IN ('work','main')")?,
            0
        );
    }
    Ok(())
}
