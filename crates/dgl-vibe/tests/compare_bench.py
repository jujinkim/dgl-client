"""Paired before/after benchmark & 1-vs-3 parallel scaling measurement for DGL Vibe.

Runs interleaved samples of `--before` and `<after>` under identical conditions
(sequential `--jobs 1` to avoid cross-sample CPU contention), reports median,
min, max and sample stdev across repeats, separates mandatory plan/review time
from delegated work execution time, and breaks down waits by cause.

All measurements use offline mock CLIs (controlled delay) and temporary repos;
they measure orchestration/runner overhead and concurrency, NOT real model latency.

Usage:
    python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe \
        --before /tmp/dgl-orch/before --repeat 5
    python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe \
        --before /tmp/dgl-orch/before --git --repeat 3
    python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe \
        --original "$ORIGINAL" --git --repeat 3
    python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe \
        --scaling --repeat 5 --delay 250

`--original` takes the runner from before any optimization. It keeps no metrics, so
those fields are null for it. Compare the fields listed in COMMON: they come from the
event times, the mock CLI log and the resulting files, in the same way for both.
"""
import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import platform
import sqlite3
from statistics import median, stdev
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
import benchmark as bench  # noqa: E402
import verify_scenarios as vs  # noqa: E402


# Measured without help from the runner.
COMMON = ("wall", "observedMs", "calls", "callPeak", "callMs", "workCalls", "workCallPeak", "workCallElapsedMs",
          "workCallOverlapMs", "starts", "resumes", "bytes", "workspaces", "applied", "conflicts", "sequential",
          "stopped")
# Only from the metrics of the runner.
METRICS = ("planMs", "reviewMs", "mainMs", "workElapsedMs", "workSumMs", "workOverlapMs", "workPeak", "execPeak",
           "execOverlapMs", "promptPeak", "probeMs", "startMs", "waits", "inits")
WRITES = dict(different="AB", same="A", graph="ABCDE", dirty="AB", followup="AB")
WRITES.update({"after-apply": "AB", "read-review": "A"})


def stats(values):
    if not values or None in values:
        return None
    return dict(
        median=round(median(values), 1),
        min=round(min(values), 1),
        max=round(max(values), 1),
        stdev=round(stdev(values), 1) if len(values) > 1 else 0.0,
    )


def middle(values, digits=1):
    if None in values:
        return None
    return round(median(values), digits) if digits else int(median(values))


def requests(calls, ends):
    """How far delegated requests overlap, from the log of the mock CLIs."""
    spans = []
    for c in calls:
        data = json.loads(c["data"])
        if "phase" not in data and ("task" in data or "topic" in data):
            spans.append((c["time"], ends[c["pid"]]))
    points = sorted({at for span in spans for at in span})
    active = [(b - a, sum(s <= a and b <= e for s, e in spans)) for a, b in zip(points, points[1:])]
    return dict(
        workCalls=len(spans),
        workCallPeak=max((n for _, n in active), default=0),
        workCallElapsedMs=(points[-1] - points[0]) / 1e6 if points else 0.0,
        workCallOverlapMs=sum(ns for ns, n in active if n > 1) / 1e6,
    )


def check_files(project, case, real):
    files = {p.name: p.read_text() for p in project.glob("*.txt")}
    if case == "dirty":
        assert files.pop("user.txt", None) == "user", "uncommitted work of the user changed"
    names = WRITES.get(case, "")
    assert set(files) == {f"{n}.txt" for n in names}, (case, files)
    if real:  # The mock Git does not transfer contents.
        for name in names:
            allowed = "AB" if case == "same" else name
            assert files[f"{name}.txt"] in list(allowed), (case, files)


def run_benchmark_case(binary, case, real=False, delay=60, goal=0, original=False):
    """Run one benchmark.py case and extract full stage, wait, and count breakdown."""
    text = "fixture" + " word" * (goal // 5)
    with tempfile.TemporaryDirectory() as temp:
        home = Path(temp).resolve()
        env, mux = bench.install(home, case, real=real, delay=delay)
        with subprocess.Popen([str(binary.resolve()), "serve", mux, mux], cwd=home, env=env, text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as host:
            assert json.loads(host.stdout.readline().strip())["installed"]
            with closing(sqlite3.connect(home / ".local/share/dgl-vibe/v1/vibe.sqlite")) as db:
                bench.setup(db, home, mux, case)
                start = time.monotonic()
                state = bench.request(host, op="send", id="3" * 32, projectRevision=0, text=text)
                with subprocess.Popen([str(binary.resolve()), "manage", bench.KEY, bench.GEN,
                                       env["DGL_VIBE_PYTHON"]], cwd=home, env=env) as manager:
                    try:
                        while True:
                            status, = db.execute("select status from run").fetchone()
                            if status in ("done", "failed"):
                                break
                            if time.monotonic() - start > 30 or manager.poll() is not None:
                                raise RuntimeError((case, status, db.execute(
                                    "select kind,status,error from task").fetchall()))
                            time.sleep(0.005)
                        observed = (time.monotonic() - start) * 1000.0
                        state = bench.request(host, op="snapshot", conversation=state["conversation"],
                                              metrics=True)
                    finally:
                        manager.terminate()
                        manager.wait()

        events = state["events"]
        kinds = [e["kind"] for e in events]
        expected_status = "failed" if case == "failure" else "done"
        assert status == expected_status, (case, status, events)
        wall = (events[-1]["time"] - events[0]["time"]) * 1000.0
        trace = [json.loads(line) for line in (home / "trace").read_text().splitlines()]
        calls = [t for t in trace if t["kind"] == "call"]
        starts = sum(t["kind"] == "start" for t in trace)
        resumes = sum(t["kind"] == "resume" for t in trace)
        total_bytes = sum(c["size"] for c in calls)
        ends = {t["pid"]: t["time"] for t in trace if t["kind"] == "end"}
        intervals = [(c["time"], ends[c["pid"]]) for c in calls]
        call_peak = max(sum(a <= at < b for a, b in intervals) for at, _ in intervals)
        work = state["workspaces"]
        applied = sum(w["status"] == "applied" for w in work)
        conflicts = kinds.count("conflict")
        sequential = kinds.count("sequential")
        stopped = sum(t["status"] == "stopped" for t in state["tasks"])

        actual = (len(calls), len(work), applied, sequential)
        assert actual == bench.expected(case, real, original), (case, actual)
        assert conflicts == int(case == "same"), (case, conflicts)
        assert stopped == (2 if case in ("blocked", "agreement") else 0)
        # Both runners got the same request.
        assert json.loads(calls[0]["data"])["goal"] == text
        check_files(home / "fixture", case, real)
        common = dict(
            wall=wall,
            observedMs=observed,
            calls=len(calls),
            callPeak=call_peak,
            callMs=sum(b - a for a, b in intervals) / 1e6,
            **requests(calls, ends),
            starts=starts,
            resumes=resumes,
            bytes=total_bytes,
            workspaces=len(work),
            applied=applied,
            conflicts=conflicts,
            sequential=sequential,
            stopped=stopped,
        )
        assert set(common) == set(COMMON)
        if original:
            assert "metrics" not in state, "not the original runner"
            return dict(common, **dict.fromkeys(METRICS))
        m = state["metrics"]
        assert m["complete"] and m["version"] == 1
        assert m["calls"] == len(calls) and m["resumes"] == resumes
        measured = [s for t in m["tasks"].values() for s in t["spans"] or []]
        assert sum(s.get("bytes", 0) for s in measured) == total_bytes
        assert sum(s["kind"] in ("spawn", "probe") for s in measured) == starts
        stages = m.get("stages") or []
        plan_ms = sum(s["sumMs"] for s in stages if s["kind"] == "plan")
        review_ms = sum(s["sumMs"] for s in stages if s["kind"] == "review")
        main_ms = sum(s["sumMs"] for s in stages if s["kind"] == "main")
        work_stages = [s for s in stages if s["kind"] == "work"]
        if work_stages:
            w_at = min(s["at"] for s in work_stages)
            w_until = max(s["until"] for s in work_stages)
            work_elapsed = max(0.0, (w_until - w_at) * 1000.0)
            work_sum = sum(s["sumMs"] for s in work_stages)
            work_overlap = sum(s["overlapMs"] for s in work_stages)
            work_peak = max(s["peak"] for s in work_stages)
        else:
            work_elapsed = work_sum = work_overlap = 0.0
            work_peak = 0

        waits = {}
        init_spans = 0
        for td in (m.get("tasks") or {}).values():
            for k, v in (td.get("waits") or {}).items():
                waits[k] = waits.get(k, 0.0) + float(v)
            for sp in (td.get("spans") or []):
                if sp["kind"] == "start":
                    init_spans += 1

        phases = m.get("phases") or {}
        details = dict(
            planMs=plan_ms,
            reviewMs=review_ms,
            mainMs=main_ms,
            workElapsedMs=work_elapsed,
            workSumMs=work_sum,
            workOverlapMs=work_overlap,
            workPeak=work_peak,
            execPeak=(m.get("execution") or {}).get("peak", 0),
            execOverlapMs=(m.get("execution") or {}).get("overlapMs", 0.0),
            promptPeak=(phases.get("prompt") or {}).get("peak", 0),
            probeMs=(phases.get("probe") or {}).get("sumMs", 0.0),
            startMs=(phases.get("start") or {}).get("sumMs", 0.0),
            waits=waits,
            inits=init_spans,
        )
        assert set(details) == set(METRICS)
        return dict(common, **details)


def summarize(samples):
    def of(key):
        return [s[key] for s in samples]

    result = {k: stats(of(k)) for k in ("wall", "observedMs", "workElapsedMs", "workCallElapsedMs")}
    for k in ("planMs", "reviewMs", "mainMs", "workSumMs", "workOverlapMs", "probeMs", "startMs", "callMs",
              "workCallOverlapMs"):
        result[k] = middle(of(k))
    for k in ("workPeak", "execPeak", "promptPeak", "starts", "inits", "resumes", "calls", "callPeak", "workCalls",
              "workCallPeak", "stopped", "bytes", "workspaces", "applied", "conflicts", "sequential"):
        result[k] = middle(of(k), 0)
    waits = of("waits")
    keys = sorted({k for w in waits for k in w}) if None not in waits else []
    result["waits"] = {k: middle([w.get(k, 0.0) for w in waits]) for k in keys} if None not in waits else None
    return result


def conditions(args):
    """What a later reader needs to tell runners and fixtures apart."""
    def digest(path):
        return hashlib.sha256(Path(path).read_bytes()).hexdigest()

    fixtures = [HERE / "benchmark.py", HERE / "compare_bench.py", *sorted((HERE / "mock").iterdir())]
    return dict(mode="conditions", original=digest(args.original), after=digest(args.after),
                fixtures={p.name: digest(p) for p in fixtures if p.is_file()},
                git=subprocess.check_output(["git", "--version"], text=True).strip(),
                python=platform.python_version(), system=platform.platform(),
                common=COMMON, unavailable=METRICS)


def run_scaling(binary, repeat, delay):
    """Compare 1 isolated write dev vs 3 equal-duration parallel write devs (real Git)."""
    def one_sample(n_devs):
        names = [f"W{i}" for i in range(1, n_devs + 1)]
        roles = ["a", "b", "a"][:n_devs]
        sc = dict(
            plan=dict(parallel=3, tasks=[
                vs.task_spec(name, role=role, paths=[f"{name}.txt"])
                for name, role in zip(names, roles)
            ]),
            delays={name: delay for name in names},
            tasks={name: dict(write_files={f"{name}.txt": f"{name}\n"}) for name in names},
        )
        if n_devs == 3:
            sc["barriers"] = {name: dict(group="scale3", members=names) for name in names}
        with tempfile.TemporaryDirectory() as temp:
            with vs.Env(binary, Path(temp).resolve(), delay=60, scenario=sc) as env:
                cid = env.send(f"scale {n_devs}")
                assert env.wait_status(cid) == "done"
                st = env.snapshot(cid, metrics=True)
                m = st["metrics"]
                ws = vs.work_stage(m, stage=0)
                assert ws["peak"] == n_devs
                if n_devs == 3:
                    assert len(env.trace("barrier_ok")) == 3 and ws["overlapMs"] > 0
                for name in names:
                    assert (env.repo / f"{name}.txt").read_text() == f"{name}\n"
                return dict(
                    wall=m["elapsedMs"],
                    workElapsedMs=ws["elapsedMs"],
                    workSumMs=ws["sumMs"],
                    workOverlapMs=ws["overlapMs"],
                    workPeak=ws["peak"],
                    planMs=sum(s["sumMs"] for s in m["stages"] if s["kind"] == "plan"),
                    reviewMs=sum(s["sumMs"] for s in m["stages"] if s["kind"] == "review"),
                )

    s1, s3 = [], []
    for i in range(repeat):
        if i % 2 == 0:
            s1.append(one_sample(1))
            s3.append(one_sample(3))
        else:
            s3.append(one_sample(3))
            s1.append(one_sample(1))
    out = dict(
        workDelayMs=delay,
        repeats=repeat,
        single={
            "wall": stats([x["wall"] for x in s1]),
            "workElapsedMs": stats([x["workElapsedMs"] for x in s1]),
            "workSumMs": stats([x["workSumMs"] for x in s1]),
            "planMs": round(median(x["planMs"] for x in s1), 1),
            "reviewMs": round(median(x["reviewMs"] for x in s1), 1),
        },
        parallel3={
            "wall": stats([x["wall"] for x in s3]),
            "workElapsedMs": stats([x["workElapsedMs"] for x in s3]),
            "workSumMs": stats([x["workSumMs"] for x in s3]),
            "workOverlapMs": stats([x["workOverlapMs"] for x in s3]),
            "workPeak": int(median(x["workPeak"] for x in s3)),
            "planMs": round(median(x["planMs"] for x in s3), 1),
            "reviewMs": round(median(x["reviewMs"] for x in s3), 1),
        },
    )
    e1 = out["single"]["workElapsedMs"]["median"]
    e3 = out["parallel3"]["workElapsedMs"]["median"]
    sum3 = out["parallel3"]["workSumMs"]["median"]
    out["ratio_3dev_to_1dev"] = round(e3 / e1, 2) if e1 else None
    out["ratio_3dev_to_sum3"] = round(e3 / sum3, 2) if sum3 else None
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("after", type=Path)
    earlier = parser.add_mutually_exclusive_group()
    earlier.add_argument("--before", type=Path, help="an intermediate runner with metrics")
    earlier.add_argument("--original", type=Path, help="the runner before any optimization, without metrics")
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--delay", type=int, default=60)
    parser.add_argument("--goal", type=int, default=0)
    parser.add_argument("--git", action="store_true")
    parser.add_argument("--cases", nargs="+", choices=list(bench.CASES))
    parser.add_argument("--scaling", action="store_true")
    args = parser.parse_args()

    if args.scaling:
        if args.original:
            parser.error("--scaling needs metrics, which the original runner does not have")
        res = run_scaling(args.after.resolve(), args.repeat, args.delay)
        print(json.dumps(dict(mode="scaling", **res), ensure_ascii=False), flush=True)
        return

    earlier = args.original or args.before

    def sample(after, case):
        return run_benchmark_case(args.after if after else earlier, case, args.git, args.delay, args.goal,
                                  original=not after and args.original is not None)

    if args.original:
        print(json.dumps(conditions(args), ensure_ascii=False), flush=True)
        # The system checks a new program on its first start. Do not count that.
        for after in (False, True):
            sample(after, "direct")

    for case in args.cases or list(bench.CASES):
        both = earlier is not None and case not in bench.NEW
        samples = {False: [], True: []}
        for i in range(args.repeat):
            for after in ((False, True) if i % 2 == 0 else (True, False)):
                if after or both:
                    samples[after].append(sample(after, case))
        row = dict(
            case=case,
            git="real" if args.git else "mock",
            delay=args.delay,
            repeat=args.repeat,
            before=summarize(samples[False]) if both else None,
            after=summarize(samples[True]),
        )
        if args.original and not both:
            row["unsupported"] = "original"
        print(json.dumps(row, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
