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
    db.execute("UPDATE workspace SET status='applied'", [])?;
    let c = take(db)?;
    let prompt = prompt::instruction(db, &c, false)?;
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
    assert!(prompt::instruction(db, &next, false)?.contains("also check the import"));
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
        assert!(prompt::instruction(db, &next, false)?.contains("revised plan"));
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
    let text = prompt::instruction(db, &reply, false)?;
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
