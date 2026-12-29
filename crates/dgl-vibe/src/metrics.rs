//! Run-local observations. No extra log events, prompts, session IDs or per-delta writes.
//! Times shared across processes are Unix seconds. Local durations use Instant.
use crate::{common::*, providers::quota::Tokens};
use std::collections::BTreeMap;

pub fn submitted(db: &Db, run: &str, seq: i64) -> Result<()> {
    db.execute(
        "INSERT INTO run_timing(run,userSeq) VALUES(?,?)",
        params![run, seq],
    )?;
    Ok(())
}

pub fn ended(db: &Db, run: &str) -> Result<()> {
    db.execute(
        "UPDATE run_timing SET ended=? WHERE run=? AND ended IS NULL
        AND EXISTS(SELECT 1 FROM run WHERE id=? AND status IN ('done','failed','stopped'))",
        params![now(), run, run],
    )?;
    Ok(())
}

pub fn created(db: &Db, id: &str, status: &str, spec: &Value) -> Result<()> {
    let reason = if status == "proposed" {
        "approval"
    } else if !spec["depends"].list().is_empty() {
        "depends"
    } else {
        "queue"
    };
    db.execute(
        "INSERT INTO task_timing(task,created,reason,since) VALUES(?1,?2,?3,?2)",
        params![id, now(), reason],
    )?;
    Ok(())
}

// Only transitions dirty a page. "since" is the time we observed this reason,
// not the exact instant a different process released the resource.
pub fn waiting(db: &Db, task: &Value, reason: &str) -> Result<()> {
    if task.s("reason") != reason {
        transition(db, task.s("id"), reason, None)?;
    }
    Ok(())
}

fn transition(db: &Db, id: &str, reason: &str, admit: Option<f64>) -> Result<()> {
    db.execute("UPDATE task_timing SET
        waits=json_set(waits,'$.'||reason,coalesce(json_extract(waits,'$.'||reason),0)+max(0,?1-since)*1000),
        since=?1,reason=?2,started=CASE WHEN ?3 IS NOT NULL THEN ?1 ELSE started END,admitMs=?3
        WHERE task=?4 AND started IS NULL AND finished IS NULL",params![now(),reason,admit,id])?;
    Ok(())
}

pub fn approved(db: &Db, run: &str) -> Result<()> {
    for row in db.many(
        "SELECT id FROM task WHERE run=? AND status='proposed'",
        [run],
    )? {
        transition(db, row.s("id"), "queue", None)?;
    }
    Ok(())
}

pub fn admitted(db: &Db, id: &str, start: Instant) -> Result<()> {
    transition(db, id, "", Some(start.elapsed().as_secs_f64() * 1000.))
}

pub fn stopped(db: &Db, run: &str) -> Result<()> {
    db.execute(
        "UPDATE task_timing SET finished=? WHERE finished IS NULL AND task IN
        (SELECT id FROM task WHERE run=? AND status IN ('stopped','failed'))",
        params![now(), run],
    )?;
    ended(db, run)
}

#[derive(Default)]
pub struct Trace(Vec<Value>);

impl Trace {
    pub fn measure<T>(
        &mut self,
        kind: &str,
        mut fields: Value,
        op: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        // This worker runs phases serially. Clock resolution and NTP slews
        // must not make consecutive phases appear to overlap.
        let previous_end = self.0.last().map_or(0., |s| s.f("at") + s.f("ms") / 1000.);
        let at = now().max(previous_end);
        let start = Instant::now();
        let result = op();
        let ms = start.elapsed().as_secs_f64() * 1000.;
        fields
            .merge(json!({"kind":kind,"at":at,"ms":ms,"error":result.as_ref().err().map(|e|e.0)}));
        self.0.push(fields);
        result
    }

    pub fn sent(&mut self, turns: usize, steers: usize, waits: BTreeMap<String, f64>) {
        if let Some(span) = self.0.last_mut() {
            span.merge(json!({"calls":turns,"steers":steers,"waits":waits}));
        }
    }

    // Called inside the worker's existing ownership-checked completion/failure
    // transaction, then once more if an automatic apply was attempted.
    pub fn save(&self, db: &Db, id: &str) -> Result<()> {
        db.execute(
            "UPDATE task_timing SET finished=coalesce(finished,?),spans=? WHERE task=?",
            params![now(), serde_json::to_string(&self.0)?, id],
        )?;
        Ok(())
    }
}

fn ms(start: f64, end: f64) -> f64 {
    ((end - start) * 1000.).max(0.)
}

// Sweep half-open intervals. With three simultaneous jobs, one second is one
// second of overlap but three seconds of accumulated work.
#[derive(Default)]
struct Timeline(Vec<(f64, i32)>);
impl Timeline {
    fn add(&mut self, start: f64, end: f64) {
        if end > start {
            self.0.extend([(start, 1), (end, -1)]);
        }
    }
    fn summary(mut self) -> Value {
        self.0
            .sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let first = self.0.first().map_or(0., |p| p.0);
        let (mut last, mut active, mut peak) = (first, 0, 0);
        let (mut sum, mut busy, mut overlap) = (0., 0., 0.);
        for (time, delta) in self.0 {
            let duration = ms(last, time);
            sum += duration * f64::from(active);
            if active > 0 {
                busy += duration;
            }
            if active > 1 {
                overlap += duration;
            }
            active += delta;
            peak = peak.max(active);
            last = time;
        }
        json!({"at":first,"until":last,"elapsedMs":ms(first,last),"busyMs":busy,"overlapMs":overlap,"sumMs":sum,"peak":peak})
    }
}

fn wait(t: &Value, end: f64) -> Result<Value> {
    let mut waits = t.decode("waits")?;
    if !t.s("reason").is_empty() {
        let reason = t.s("reason");
        waits[reason] = json!(waits.f(reason) + ms(t.f("since"), end));
    }
    Ok(waits)
}

fn total(spans: &[Value], phase: &str) -> Option<f64> {
    spans
        .iter()
        .filter(|s| s["kind"] == phase)
        .map(|s| s.f("ms"))
        .reduce(|a, b| a + b)
}

fn fallbacks(db: &Db, seq: i64) -> Result<Vec<Value>> {
    let mut rows = db.many(
        "SELECT seq,time,task,body FROM event WHERE kind='fallback' AND seq>?1
        AND conversation=(SELECT conversation FROM event WHERE seq=?1)
        AND seq<coalesce((SELECT min(seq) FROM event WHERE kind='user' AND seq>?1
            AND conversation=(SELECT conversation FROM event WHERE seq=?1)),9223372036854775807)
        ORDER BY seq",
        [seq],
    )?;
    for row in &mut rows {
        let data = row.decode("body").unwrap_or_default();
        row.as_object_mut().unwrap().remove("body");
        row.merge(json!({"from":data["from"],"to":data["to"]["agent"],"role":data["role"],"reason":data["reason"]}));
    }
    Ok(rows)
}

/// Opt-in, called under the existing snapshot read transaction for the selected run.
/// Never infer historical durations from heartbeats or a missing token report.
pub fn snapshot(db: &Db, run: &Value, tasks: &[Value]) -> Result<Value> {
    let id = run.s("id");
    let Some(meta) = db.opt(
        "SELECT m.userSeq,e.time,m.ended FROM run_timing m
        JOIN event e ON m.userSeq=e.seq WHERE m.run=?",
        [id],
    )?
    else {
        return Ok(Value::Null);
    };
    let sampled = now();
    let live = matches!(run.s("status"), "running" | "waiting" | "stopping");
    let end = meta["ended"].as_f64().or(live.then_some(sampled));
    let timings = db.many(
        "SELECT m.* FROM task_timing m JOIN task t ON t.id=m.task WHERE t.run=?",
        [id],
    )?;
    let by_id: BTreeMap<_, _> = timings.iter().map(|r| (r.s("task"), r)).collect();
    let mut spend = BTreeMap::new();
    let rows = db.many(
        "SELECT s.task,s.agent,s.model,s.input,s.cached,s.output FROM task t
        JOIN spend s ON s.task=t.id WHERE t.run=? ORDER BY s.time",
        [id],
    )?;
    let tokens = (!rows.is_empty()).then(|| {
        let n = Tokens::sum(rows.iter().map(|s| Tokens {
            input: s.i("input"),
            cached: s.i("cached"),
            output: s.i("output"),
        }));
        json!({"input":n.input,"cached":n.cached,"output":n.output,"reports":rows.len()})
    });
    for row in rows {
        spend
            .entry(row.s("task").to_owned())
            .or_insert_with(Vec::new)
            .push(row);
    }
    let mut execution = Timeline::default();
    let mut phases = BTreeMap::<String, Timeline>::new();
    let mut stages = BTreeMap::<(i64, String, i64, i64), Timeline>::new();
    let mut details = json!({});
    let mut complete = end.is_some();
    let (mut calls, mut steers, mut resumes, mut active) = (0, 0, 0, 0);
    for task in tasks {
        let key = task.s("id");
        let running = task["status"] == "running";
        if running {
            active += 1;
        }
        let Some(t) = by_id.get(key) else {
            complete = false;
            continue;
        };
        let start = t["started"].as_f64();
        let finish = t["finished"].as_f64();
        let until = finish.or(running.then_some(sampled));
        // A mixed-version manager may have finished a task without updating
        // its timing row. Never let that wait grow forever or count it as zero.
        if (start.is_none() && matches!(task.s("status"), "done" | "running" | "failed"))
            || (finish.is_none() && matches!(task.s("status"), "done" | "failed" | "stopped"))
        {
            complete = false;
            continue;
        }
        let wait_end = start.or(finish).unwrap_or(sampled);
        let spans = t.decode("spans")?;
        if let (Some(a), Some(b)) = (start, until) {
            execution.add(a, b);
            stages
                .entry((
                    task.i("round"),
                    task.s("kind").to_owned(),
                    task["spec"].i("turn"),
                    task.i("stage"),
                ))
                .or_default()
                .add(a, b);
        }
        if (start.is_some() && spans.is_null()) || (finish.is_none() && !live) {
            complete = false;
        }
        for span in spans.list() {
            let a = span.f("at");
            phases
                .entry(span.s("kind").to_owned())
                .or_default()
                .add(a, a + span.f("ms") / 1000.);
            calls += span.i("calls");
            steers += span.i("steers");
            if span.flag("resume") && span["error"].is_null() {
                resumes += 1;
            }
        }
        details[key] = json!({
            "created":t["created"],"started":t["started"],"finished":t["finished"],
            "waitMs":ms(t.f("created"),wait_end),"waits":wait(t, wait_end)?,
            "admitMs":t["admitMs"],"executionMs":start.zip(until).map(|(a,b)|ms(a,b)),
            "isolateMs":total(spans.list(),"isolate"),"applyMs":total(spans.list(),"apply"),
            "spend":spend.remove(key),"spans":spans
        });
    }
    let phases: BTreeMap<_, _> = phases.into_iter().map(|(k, t)| (k, t.summary())).collect();
    let mut stages: Vec<_> = stages
        .into_iter()
        .map(|((round, kind, turn, stage), t)| {
            let mut value = t.summary();
            value.merge(json!({"round":round,"kind":kind,"turn":turn,"stage":stage}));
            value
        })
        .collect();
    stages.sort_by(|a, b| a.f("at").total_cmp(&b.f("at")));
    Ok(
        json!({"version":1,"run":id,"sampled":sampled,"userSeq":meta["userSeq"],
        "started":meta["time"],"ended":meta["ended"],"elapsedMs":end.map(|e|ms(meta.f("time"),e)),
        "complete":complete && !live,"running":active,"execution":execution.summary(),
        "phases":phases,"stages":stages,"tasks":details,"calls":complete.then_some(calls),
        "observedCalls":calls,"tokens":tokens,"steers":steers,"resumes":resumes,"fallbacks":fallbacks(db, meta.i("userSeq"))?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jobs, store, test_support::Fixture};

    #[test]
    fn half_open_intervals_do_not_double_count_gaps_touching_or_triple_overlap() {
        let mut line = Timeline::default();
        for (a, b) in [
            (6., 7.),
            (1., 4.),
            (2., 4.),
            (3., 5.),
            (7., 8.),
            (8., 8.),
            (9., 8.),
        ] {
            line.add(a, b);
        }
        assert_eq!(
            line.summary(),
            json!({"at":1.,"until":8.,"elapsedMs":7000.,
            "sumMs":9000.,"busyMs":6000.,"overlapMs":2000.,"peak":3})
        );
        assert_eq!(ms(10., 8.), 0.);
        let mut line = Timeline::default();
        line.add(1., 2.);
        line.add(2., 3.);
        assert_eq!(line.summary()["peak"], 1);
    }

    #[test]
    fn a_clock_step_cannot_overlap_serial_probes_or_hide_errors() {
        let future = now() + 3600.;
        let mut trace = Trace(vec![json!({"kind":"probe","at":future,"ms":1000.})]);
        let err = trace.measure("probe", json!({}), || Err::<(), _>(Problem("missing")));
        assert_eq!(err, Err(Problem("missing")));
        assert_eq!(trace.0[1]["at"], future + 1.);
        assert_eq!(trace.0[1]["error"], "missing");
    }

    #[test]
    fn serial_phases_still_only_touch_after_they_were_saved() -> Result<()> {
        // Times of this size have no spare digits. One lost bit is an overlap.
        for i in 0..2000 {
            let first = json!({"at":1798525137.219803 + f64::from(i) * 0.7310317,"ms":f64::from(i) * 0.1937 + 0.3});
            let end = |s: &Value| s.f("at") + s.f("ms") / 1000.;
            let second = json!({"at":end(&first),"ms":50.});
            let saved: Value = serde_json::from_str(&json!([first, second]).to_string())?;
            let mut line = Timeline::default();
            for span in saved.list() {
                line.add(span.f("at"), end(span));
            }
            assert_eq!(line.summary()["peak"], 1, "{saved}");
        }
        Ok(())
    }

    fn run() -> Result<Fixture> {
        let f = Fixture::new()?;
        jobs::submit(
            &f.db,
            &f.project()?,
            &f.chat("c", 0)?,
            &json!("private"),
            Default::default(),
        )?;
        Ok(f)
    }

    #[test]
    fn no_repeated_wait_writes_and_no_fabricated_counts_after_interruption() -> Result<()> {
        let f = run()?;
        let db = &f.db;
        let task = db.one("SELECT task AS id,reason FROM task_timing", [])?;
        waiting(db, &task, "writer")?;
        let blocked = db.one("SELECT task AS id,reason FROM task_timing", [])?;
        let count = db.total_changes();
        waiting(db, &blocked, "writer")?;
        assert_eq!(count, db.total_changes());
        let tasks = vec![json!({"id":task["id"],"status":"running","kind":"main"})];
        let claim = jobs::schedule(db, "p", "manager")?.1.unwrap();
        let before = snapshot(db, &f.run()?, &tasks)?;
        assert_eq!(before["running"], 1);
        assert!(before["calls"].is_null());
        let waits = &before["tasks"][&claim.task]["waits"];
        assert!(waits["queue"].is_number() && waits["writer"].is_number());
        jobs::interrupted(db, &claim.task)?;
        let after = snapshot(
            db,
            &f.run()?,
            &[db.one("SELECT id,status,kind FROM task", [])?],
        )?;
        assert!(!after.flag("complete") && after["calls"].is_null());
        assert!(after["tasks"][&claim.task]["spend"].is_null());
        assert!(after["tokens"].is_null());
        assert_eq!(after["running"], 0);
        assert!(after["elapsedMs"].is_number());
        Ok(())
    }

    #[test]
    fn deterministic_elapsed_wait_phase_and_fallback_boundaries() -> Result<()> {
        let f = run()?;
        let db = &f.db;
        let id: String = db.scalar("SELECT id FROM task", [])?;
        db.execute_batch("UPDATE event SET time=10;
            UPDATE run SET status='done';
            UPDATE run_timing SET ended=20;
            UPDATE task SET status='done';
            UPDATE task_timing SET created=11,started=13,finished=18,reason='',
                waits='{\"writer\":2000}',spans='[{\"kind\":\"prompt\",\"at\":14,\"ms\":2000,\"calls\":1},
                {\"kind\":\"apply\",\"at\":18,\"ms\":500}]';")?;
        for kind in ["fallback", "user", "fallback"] {
            store::event(
                db,
                "c",
                &id,
                kind,
                r#"{"from":"Codex","to":{"agent":"Claude"},"reason":"login"}"#,
            )?;
        }
        db.execute(
            "INSERT INTO spend VALUES(?, 'Codex', 'a','c',14,20,5,2)",
            [&id],
        )?;
        db.execute(
            "INSERT INTO spend VALUES(?, 'Claude','b','c',15,3,1,1)",
            [&id],
        )?;
        let task = db.one("SELECT id,status,kind FROM task", [])?;
        let result = snapshot(db, &f.run()?, &[task])?;
        let info = &result["tasks"][&id];
        assert_eq!(result.f("elapsedMs"), 10000.);
        assert_eq!(info.f("waitMs"), 2000.);
        assert_eq!(info.f("executionMs"), 5000.);
        assert!(info["isolateMs"].is_null());
        assert_eq!(info.f("applyMs"), 500.);
        assert_eq!(result["phases"]["prompt"].f("busyMs"), 2000.);
        assert_eq!(result["calls"], 1);
        assert_eq!(
            result["tokens"],
            json!({"input":23,"cached":6,"output":3,"reports":2})
        );
        assert_eq!(result["fallbacks"].list().len(), 1);
        assert_eq!(result["fallbacks"][0]["to"], "Claude");
        assert!(!result.to_string().contains("private"));
        db.execute("DELETE FROM conversation", [])?;
        for table in ["task_timing", "run_timing"] {
            assert_eq!(f.count(&format!("SELECT count(*) FROM {table}"))?, 0);
        }
        Ok(())
    }

    #[test]
    fn measure_task_recording_in_one_transaction() -> Result<()> {
        let f = run()?;
        let db = &f.db;
        let run = f.run()?;
        const N: usize = 256;
        write(db, || {
            let ids: Vec<_> = (0..N).map(|_| uid()).collect();
            for id in &ids {
                db.execute("INSERT INTO task(id,run) VALUES(?,?)", [id, run.s("id")])?;
            }
            let start = Instant::now();
            for id in &ids {
                created(db, id, "queued", &Value::Null)?;
                admitted(db, id, Instant::now())?;
                let mut trace = Trace::default();
                for phase in [
                    "routes", "baseline", "spawn", "start", "context", "prompt", "close",
                ] {
                    trace.measure(phase, json!({"agent":"Codex"}), || Ok(()))?;
                    if phase == "prompt" {
                        trace.sent(1, 0, Default::default());
                    }
                }
                trace.save(db, id)?;
            }
            println!(
                "timing only, 7 phases, {N} tasks: {:.2} us/task",
                start.elapsed().as_secs_f64() * 1e6 / N as f64
            );
            assert_eq!(
                f.count("SELECT count(*) FROM task_timing WHERE json_array_length(spans)=7")?,
                N as i64
            );
            Ok(())
        })
    }
}
