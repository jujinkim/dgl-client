"""Unix runner benchmark. Each sample starts an isolated host with a mock-only PATH."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import shutil
import sqlite3
from statistics import median
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
KEY = "1" * 32
GEN = "2" * 32
CASES = {  # prompts, workspaces, applied, sequential events
    "direct": (2, 0, 0, 0), "independent": (5, 0, 0, 0),
    "different": (4, 2, 2, 0), "same": (4, 2, 1, 0),
    "graph": (7, 1, 1, 4), "dirty": (4, 0, 0, 2),
    "after-apply": (4, 1, 1, 1), "read-review": (4, 1, 1, 0),
    "followup": (5, 1, 1, 1), "discussion": (6, 0, 0, 0),
    "failure": (1, 0, 0, 0), "fallback": (3, 0, 0, 0),
    # Unknown to older runners.
    "answer": (1, 0, 0, 0), "blocked": (4, 2, 0, 0), "agreement": (4, 0, 0, 0),
}
NEW = ("answer", "blocked", "agreement")
# The mock Git cannot record uncommitted work, so there these cases stay sequential.
REAL = dict(CASES, graph=(7, 5, 5, 0), dirty=(4, 2, 2, 0), followup=(5, 2, 2, 0))
REAL["after-apply"] = (4, 2, 2, 0)


def expected(case, real, original=False):
    """The original runner only isolates first tasks in a clean folder, whatever Git it uses."""
    return (REAL if real and not original else CASES)[case]


def repository(path):
    """The real program without the lookup that macOS puts before it."""
    git = str(Path(subprocess.check_output(["git", "--exec-path"], text=True).strip()) / "git")

    def run(*args):
        subprocess.run([git, "-C", path, *args], check=True, stdout=subprocess.DEVNULL)

    run("init", "-q")
    (path / "base").write_text("base")
    run("add", "base")
    run("-c", "user.name=fixture", "-c", "user.email=fixture@localhost", "-c", "commit.gpgsign=false",
        "commit", "-qm", "base")
    return git


def install(home, case, real=False, delay=60):
    tools = home / "bin"
    tools.mkdir()
    project = home / "fixture"
    project.mkdir()
    git = repository(project) if real else None
    if case == "dirty":
        (project / "user.txt").write_text("user")
    observer = home / ".local/share/dgl-agent/v1/observer.py"
    observer.parent.mkdir(parents=True)
    shutil.copy(HERE.parents[1] / "dgl-core/agent/observer.py", observer)
    shutil.copy(HERE / "mock/provider.py", home)
    if not real:
        shutil.copy(HERE / "mock/git.sh", tools / "git")
        (tools / "git").chmod(0o700)

    def script(name, body):
        path = tools / name
        path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        path.chmod(0o700)
        return str(path)

    for agent in ["Codex", "Claude", "Grok"]:
        script(agent.lower(), f'exec "$PYTHON" -I -S -u "$HOME/provider.py" {agent} "$@"')
    if real:
        script("git", f'exec "{git}" "$@"')
    mux = script("mux", f"""[ "$1" = list-sessions ]
echo '$1|dgl-vibe-{KEY}|1'""")
    bridge = script("bridge", """ /bin/cat >/dev/null
printf '[{"routes":[["start","fixture"]]},"%s"]' "$PATH" """)
    return dict(HOME=str(home), PATH=str(tools), PYTHON=sys.executable, TMPDIR=str(home),
                CASE=case, DELAY=str(delay), DGL_VIBE_PYTHON=bridge), json.dumps([mux])


def setup(db, home, mux, case):
    profiles = [dict(agent=a, model="fixture", effort="") for a in ("Codex", "Claude", "Grok")]
    settings = dict(main=profiles[0], roles=dict(a=profiles[1], b=profiles[0], c=profiles[2]), orchestrate=True,
                    discuss=True, autoApply=True, autoPlan=True, isolate=True, native=False,
                    fallback=[profiles[1]] if case in ("fallback", "failure") else [])
    db.execute("insert into project(id,name,path,settings,mux,generation,heartbeat,server)"
               " values(?,?,?,?,?,?,?,?)", (KEY, "mock", str(home / "fixture"),
                                            json.dumps(settings), mux, GEN, time.time(), "$1:1"))
    for p in profiles:
        details = dict(active=True, login=True, models=dict(fixture=[]))
        db.execute("insert into agent_profile values(?,?,?)", (KEY, p["agent"], json.dumps(details)))
        db.execute("insert into quota(agent,tried) values(?,?)", (p["agent"], time.time()))
    db.commit()


def request(host, **fields):
    host.stdin.write(json.dumps(dict(project=KEY, **fields)) + "\n")
    host.stdin.flush()
    state = json.loads(host.stdout.readline().strip())
    assert "error" not in state, state
    return state


def costs(host, cid, db):
    # Alternate both orders after completion. Include serialization and the pipe.
    latencies = {True: [], False: []}
    for i in range(12):
        for enabled in (i % 2 == 0, i % 2 != 0):
            begin = time.monotonic_ns()
            state = request(host, op="snapshot", conversation=cid, metrics=enabled)
            latencies[enabled].append((time.monotonic_ns() - begin) / 1e6)
            assert ("metrics" in state) == enabled
    size, = db.execute("select sum(length(spans)+length(waits)) from task_timing").fetchone()
    return dict(plainMs=median(latencies[False]), metricsMs=median(latencies[True]), jsonBytes=size)


def measure(binary, home, case, baseline, cost, real, delay, goal, sync_graph=False):
    env, mux = install(home, case, real, delay)
    if sync_graph:
        env["SYNC_GRAPH"] = "1"
    with subprocess.Popen([binary, "serve", mux, mux], cwd=home, env=env, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as host:
        assert json.loads(host.stdout.readline().strip())["installed"]
        with closing(sqlite3.connect(home / ".local/share/dgl-vibe/v1/vibe.sqlite")) as db:
            setup(db, home, mux, case)
            start = time.monotonic()
            state = request(host, op="send", id="3" * 32, projectRevision=0, text="fixture" + " word" * (goal // 5))
            with subprocess.Popen([binary, "manage", KEY, GEN, env["DGL_VIBE_PYTHON"]],
                                  cwd=home, env=env) as manager:
                try:
                    while True:
                        status, = db.execute("select status from run").fetchone()
                        if status in ("done", "failed"):
                            break
                        if time.monotonic() - start > 20 or manager.poll() is not None:
                            raise RuntimeError((case, status, db.execute(
                                "select kind,status,error from task").fetchall()))
                        time.sleep(0.005)
                    elapsed = (time.monotonic() - start) * 1000
                    state = request(host, op="snapshot", conversation=state["conversation"],
                                    metrics=not baseline)
                    overhead = costs(host, state["conversation"], db) if cost else {}
                finally:
                    manager.terminate()
    events = state["events"]
    kinds = [e["kind"] for e in events]
    assert status == ("failed" if case == "failure" else "done"), (case, events)
    assert kinds[-1] == ("failed" if case == "failure" else "assistant")
    assert kinds.count("fallback") == 2 * int(case == "fallback"), (case, events)
    wall = (events[-1]["time"] - events[0]["time"]) * 1000
    trace = [json.loads(line) for line in (home / "trace").read_text().splitlines()]
    calls = [t for t in trace if t["kind"] == "call"]
    ends = {t["pid"]: t["time"] for t in trace if t["kind"] == "end"}
    spans = [(c["time"], ends[c["pid"]]) for c in calls]
    peak = max(sum(a <= at < b for a, b in spans) for at, _ in spans)
    if sync_graph:
        assert peak == 3, trace
    work = state["workspaces"]
    actual = (len(calls), len(work), sum(w["status"] == "applied" for w in work),
              kinds.count("sequential"))
    assert actual == expected(case, real, baseline), (case, actual, events, trace)
    starts = sum(t["kind"] == "start" for t in trace)
    resumes = sum(t["kind"] == "resume" for t in trace)
    metrics = state.get("metrics")
    if not baseline:
        assert metrics["version"] == 1 and metrics["complete"] and not metrics["running"]
        assert metrics["calls"] == len(calls) and metrics["resumes"] == resumes, metrics
        assert metrics["userSeq"] == events[0]["seq"]
        assert len(metrics["fallbacks"]) == kinds.count("fallback")
        details = metrics["tasks"]
        assert set(details) == {t["id"] for t in state["tasks"]}
        phases = metrics["phases"]
        # 0 if the CLI was ready before anybody waited for it.
        assert phases["probe"]["peak"] <= 1
        assert phases["prompt"]["sumMs"] >= sum(b-a for a, b in spans)/1e6 - 1
        assert sum(t["isolateMs"] is not None for t in details.values()) == actual[1]
        changed = sum(w["status"] != "clean" for w in work)
        assert sum(t["applyMs"] is not None for t in details.values()) == changed
        observed = [s for t in details.values() for s in t["spans"] or []]
        assert sum(s["kind"] in ("spawn", "probe") for s in observed) == starts
        assert sum(s.get("bytes", 0) for s in observed) == sum(c["size"] for c in calls)
        reported = [row for t in details.values() for row in t["spend"] or []]
        assert len(reported) == len(calls) - int(case in ("failure", "fallback"))
        count = len(reported)
        tokens = dict(input=10*count, cached=2*count, output=3*count, reports=count)
        assert metrics["tokens"] == (tokens if count else None)
        assert all((r["input"], r["cached"], r["output"]) == (10, 2, 3) for r in reported)
        for t in details.values():
            assert abs(sum(t["waits"].values()) - t["waitMs"]) < 0.01
        overhead.update(probeMs=phases["probe"]["sumMs"], startMs=phases["start"]["sumMs"],
                        taskPeak=metrics["execution"]["peak"],
                        taskMs=metrics["execution"]["sumMs"],
                        overlapMs=metrics["execution"]["overlapMs"])
        if "gitReview" in phases:
            overhead.update(reviewMs=phases["gitReview"]["sumMs"], applyMs=phases.get("apply", {}).get("sumMs", 0))
        if case in ("graph", "dirty") and real:
            assert metrics["execution"]["peak"] == (3 if case == "graph" else 2)
        elif case in ("graph", "dirty"):
            assert metrics["execution"]["peak"] == 1
            assert any("writer" in t["waits"] for t in details.values())
        if case == "same":
            assert kinds.count("conflict") == 1
            assert sum(w["status"] == "review" for w in work) == 1
        if case == "discussion":
            assert [s["turn"] for s in metrics["stages"]] == [0, 1, 2, 0]
    prompts = [json.loads(c["data"]) for c in calls if c.get("data")]
    reviews = [p for p in prompts if p.get("phase") == "review"]
    if real and not baseline:
        later = {r["id"]: r.get("later") for p in reviews for r in p["reports"] if "id" in r}
        # Parallel work was never checked together. The last task of the graph saw it all.
        moved = dict(graph=dict(A=["B.txt", "C.txt", "D.txt", "E.txt"], B=["C.txt", "D.txt", "E.txt"], E=None),
                     different=dict(A=["B.txt"], B=["A.txt"])).get(case, {})
        assert {k: later[k] for k in moved} == moved, later
    if case == "blocked":
        kept = {r["id"]: (r.get("outcome"), r.get("skipped")) for r in reviews[0]["reports"]}
        assert kept == dict(A=("blocked", None), B=(None, True), C=(None, True), D=("", None)), kept
    if case in ("blocked", "agreement"):
        skipped = [t.get("skipped") for t in state["tasks"] if t["status"] == "stopped"]
        assert skipped == [case, case], skipped
    return dict(wall=wall, observed=elapsed, starts=starts, calls=len(calls), peak=peak,
                callMs=sum(b-a for a, b in spans)/1e6, resumes=resumes,
                bytes=sum(c["size"] for c in calls), metrics=metrics, **overhead)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--case", choices=CASES)
    parser.add_argument("--raw", action="store_true")
    parser.add_argument("--git", action="store_true", help="a real repository instead of the mock")
    parser.add_argument("--sync-graph", action="store_true", help="require B, C and D to overlap in the Git regression test")
    parser.add_argument("--delay", type=int, default=60, help="ms until a mock agent answers")
    parser.add_argument("--goal", type=int, default=0, help="further characters in the request")
    parser.add_argument("--jobs", type=int, default=1, help="cases at once, only to check behavior")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--baseline", action="store_true", help="unmodified runner without metrics")
    mode.add_argument("--cost", action="store_true", help="time paired snapshots after completion")
    args = parser.parse_args()
    if args.sync_graph and (args.case != "graph" or not args.git or args.baseline):
        parser.error("--sync-graph requires --case graph --git with the current runner")
    if args.repeat < 1 or args.jobs < 1:
        parser.error("--repeat and --jobs must be positive")
    if args.baseline and args.case in NEW:
        parser.error(f"older runners do not support {args.case}")

    def sample(name):
        with tempfile.TemporaryDirectory() as temp:
            return measure(args.binary.resolve(), Path(temp).resolve(), name, args.baseline,
                           args.cost, args.git, args.delay, args.goal, args.sync_graph)

    names = [args.case] if args.case else [c for c in CASES if not (args.baseline and c in NEW)]
    with ThreadPoolExecutor(args.jobs) as pool:
        pending = [(name, [pool.submit(sample, name) for _ in range(args.repeat)]) for name in names]
        for name, jobs in pending:
            samples = [job.result() for job in jobs]
            if args.raw:
                for item in samples:
                    print(json.dumps(dict(case=name, **item)), flush=True)
            print(name, {k: round(median(s[k] for s in samples), 2)
                         for k in samples[0] if k != "metrics"}, flush=True)
