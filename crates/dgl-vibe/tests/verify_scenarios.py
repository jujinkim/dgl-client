"""Independent 20-scenario end-to-end verification suite for DGL Vibe.

Runs the real `dgl-vibe` binary (`serve` + `manage` + `worker`) against isolated
temporary Git repositories and deterministic offline mock CLIs (Codex, Claude,
Grok/ACP) with file-based synchronization barriers and controllable delays.
No real accounts, paid models, network calls, or host workspace edits take part.

Usage:
    python3 -I crates/dgl-vibe/tests/verify_scenarios.py target/debug/dgl-vibe
    python3 -I crates/dgl-vibe/tests/verify_scenarios.py target/debug/dgl-vibe --jobs 4
    python3 -I crates/dgl-vibe/tests/verify_scenarios.py target/debug/dgl-vibe --only s02_parallel_3_devs
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
import benchmark as bench  # noqa: E402

# Standalone scenario-aware mock CLI for Codex, Claude, and Grok (ACP).
MOCK_CLI = r'''"""Deterministic offline mock CLI driven by $HOME/scenario.json."""
import json
import os
from pathlib import Path
import sys
import time


def send(**message):
    print(json.dumps(message), flush=True)


def cfg():
    path = home / "scenario.json"
    return json.loads(path.read_text()) if path.exists() else {}


def log(kind, **fields):
    with (home / "trace").open("a") as out:
        out.write(json.dumps(dict(kind=kind, agent=agent, pid=os.getpid(),
                                  cwd=os.getcwd(), time=time.time_ns(), **fields)) + "\n")


def wait_barrier(group, member, expected, timeout=15.0):
    bdir = home / "barriers" / group
    bdir.mkdir(parents=True, exist_ok=True)
    (bdir / member).write_text(str(os.getpid()))
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        present = {p.name for p in bdir.iterdir()}
        if set(expected).issubset(present):
            log("barrier_ok", group=group, member=member, count=len(present))
            return
        time.sleep(0.005)
    present = sorted(p.name for p in bdir.iterdir())
    log("barrier_timeout", group=group, member=member, present=present, expected=expected)
    raise RuntimeError(f"barrier timeout {group}/{member}: got {present}, want {expected}")


def wait_gate(name, timeout=15.0):
    (home / f"ready_{name}").write_text(str(os.getpid()))
    go = home / f"go_{name}"
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if go.exists():
            return
        time.sleep(0.01)
    raise RuntimeError(f"gate timeout: {name}")


def call_index(phase, task_id=""):
    rows = [json.loads(r) for r in (home / "trace").read_text().splitlines()] if (home / "trace").exists() else []
    return sum(r["kind"] == "call" and r.get("phase") == phase and r.get("task_id", "") == task_id for r in rows)


def reply(prompt):
    c = cfg()
    data = json.loads(prompt.splitlines()[-1]) if prompt.endswith("}") else {}
    phase = data.get("phase", "")
    task = data.get("task", {})
    tid = task.get("id", "")
    if not tid and "topic" in data and "role" in data:
        tid = f'{data["role"]} {2 if data.get("statements") else 1}'
    idx = call_index(phase, tid)
    log("call", size=len(prompt.encode()), phase=phase, task_id=tid, idx=idx,
        args=sys.argv[2:], prompt_head=prompt[:120], data=json.dumps(data))

    # Optional barrier synchronization for deterministic concurrency proof.
    barriers = c.get("barriers", {})
    if tid and tid in barriers:
        b = barriers[tid]
        wait_barrier(b["group"], tid, b["members"])

    # Crash after the barrier so another worker can be known to be live.
    if c.get("die_task") == tid and tid:
        (Path.cwd() / "effect").open("a").write(tid)
        os._exit(1)

    # Optional gate wait for mid-flight stop/kill/user-edit tests.
    gates = c.get("gates", {})
    if tid and tid in gates:
        g = gates[tid]
        for fname, content in g.get("before_write", {}).items():
            p = Path(fname)
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content)
        wait_gate(g["name"])

    delay_ms = int(c.get("delays", {}).get(tid, os.environ.get("DELAY", 60)))
    if delay_ms > 0:
        time.sleep(delay_ms / 1000.0)

    if phase == "plan":
        plans = c.get("plans", [])
        if idx < len(plans):
            result = json.dumps(plans[idx])
        else:
            result = json.dumps(c.get("plan", dict(direct=True)))
    elif phase == "review":
        reviews = c.get("reviews", [])
        if idx < len(reviews):
            result = json.dumps(reviews[idx])
        else:
            result = json.dumps(dict(complete="ok"))
    elif tid:
        actions = c.get("tasks", {}).get(tid, {})
        if isinstance(actions, list):
            action = actions[min(idx, len(actions) - 1)]
        else:
            action = actions
        # Direct filesystem visibility assertions inside the worker's cwd!
        for fname, expected in action.get("expect_files", {}).items():
            p = Path(fname)
            if expected is None:
                if p.exists():
                    raise AssertionError(f"{tid}: unexpected file {fname} exists in {os.getcwd()}")
            else:
                if not p.exists():
                    raise AssertionError(f"{tid}: missing expected file {fname} in {os.getcwd()}")
                actual = p.read_text()
                if actual != expected:
                    raise AssertionError(f"{tid}: {fname} mismatch: {actual!r} != {expected!r}")
        for fname, content in action.get("write_files", {}).items():
            p = Path(fname)
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content)
        result = action.get("reply", "completed\nok")
        if "read_into" in action:
            joined = "+".join(Path(f).read_text().strip() for f in action["read_into"]["sources"])
            Path(action["read_into"]["dest"]).write_text(joined)
            result = f"completed\nmerged={joined}"
    else:
        result = c.get("main_reply", "ok")

    log("end", phase=phase, task_id=tid)
    return result


def codex(m):
    c = cfg()
    method = m["method"]
    if method == "initialized":
        return
    if method == "initialize" and c.get("fail_init") == "Codex":
        log("fail_init")
        sys.exit(1)
    if method == "thread/resume":
        log("resume", threadId=m["params"].get("threadId"))
        if c.get("refuse_resume") == "Codex":
            log("refused_resume")
            send(id=m["id"], error=dict(code=-32000, message="thread not found"))
            return
    if "sandbox" in m.get("params", {}):
        log("thread", method=method, sandbox=m["params"]["sandbox"],
            approvalPolicy=m["params"].get("approvalPolicy"))
    if method == "turn/start":
        send(id=m["id"], result=dict(turn=dict(id="t")))
        scope = dict(threadId="s", turnId="t")
        answer = reply(m["params"]["input"][0]["text"])
        err = c.get("codex_error")
        if err:
            turn = dict(status="failed", id="t", error=dict(codexErrorInfo=err))
        else:
            counts = dict(inputTokens=10, cachedInputTokens=2, outputTokens=3)
            send(method="thread/tokenUsage/updated",
                 params=dict(**scope, tokenUsage=dict(total=counts, last=counts)))
            send(method="item/completed", params=dict(**scope, item=dict(
                type="agentMessage", phase="final_answer", text=answer)))
            turn = dict(status="completed", id="t")
        send(method="turn/completed", params=dict(**scope, turn=turn))
        return
    hook = dict(enabled=True, trustStatus="trusted", handlerType="command",
                eventName="start", command="fixture")
    sandbox_in = m.get("params", {}).get("sandbox", "read-only")
    sandbox_out = "readOnly" if sandbox_in == "read-only" else (
        "dangerFullAccess" if sandbox_in == "danger-full-access" else "workspaceWrite")
    thread = dict(thread=dict(id="s"), sandbox=dict(type=sandbox_out),
                  approvalsReviewer=m.get("params", {}).get("approvalsReviewer", "auto_review"),
                  approvalPolicy=m.get("params", {}).get("approvalPolicy", "on-request"))
    send(id=m["id"], result={
        "initialize": {}, "account/read": dict(account=dict(type="mock", email=c.get("account", "me"))),
        "account/rateLimits/read": {}, "hooks/list": dict(data=[dict(hooks=[hook])]),
        "model/list": dict(data=[dict(model="fixture")]),
        "thread/start": thread, "thread/resume": thread,
    }[method])


def claude(m):
    if m["type"] == "control_request":
        req = m.get("request", {})
        if req.get("subtype") == "initialize":
            mode = "manual"
            if "--permission-mode" in sys.argv:
                mode = sys.argv[sys.argv.index("--permission-mode") + 1]
            send(type="control_response", response=dict(
                request_id=m["request_id"], subtype="success",
                response=dict(current_permission_mode=mode, models=[dict(value="fixture")])))
        else:
            send(type="control_response", response=dict(
                request_id=m["request_id"], subtype="success", response={}))
    else:
        answer = reply(m["message"]["content"])
        send(type="result", subtype="success", session_id="s",
             result=answer,
             usage=dict(input_tokens=8, cache_read_input_tokens=2, output_tokens=3))


def grok(m):
    method = m["method"]
    if method == "initialize":
        send(jsonrpc="2.0", id=m["id"], result=dict(
            protocolVersion=1, agentCapabilities=dict(loadSession=True)))
    elif method in ("session/new", "session/load"):
        log("acp_mode", meta=m["params"].get("_meta"), args=sys.argv[2:])
        if method == "session/load":
            log("resume")
        send(jsonrpc="2.0", id=m["id"], result=dict(
            sessionId="s", models=dict(availableModels=[dict(modelId="fixture")])))
    elif method == "session/set_model":
        send(jsonrpc="2.0", id=m["id"], result={})
    elif method == "session/prompt":
        text = m["params"]["prompt"][0]["text"]
        answer = reply(text)
        send(jsonrpc="2.0", method="session/update", params=dict(
            sessionId="s", update=dict(
                sessionUpdate="agent_message_chunk",
                content=dict(type="text", text=answer))))
        send(jsonrpc="2.0", id=m["id"], result=dict(
            stopReason="end_turn",
            usage=dict(inputTokens=10, cachedReadTokens=2, outputTokens=3)))
    else:
        send(jsonrpc="2.0", id=m["id"], result={})


agent = sys.argv[1]
home = Path.home()
c = cfg()
if sys.argv[2:3] == ["auth"]:
    log("auth")
    login = c.get("claude_login", True)
    send(loggedIn=login, email=c.get("account", "me"))
    sys.exit()
if c.get("refuse_resume") == agent and "--resume" in sys.argv:
    log("refused_resume")
    sys.exit(1)
log("start", args=sys.argv[2:])
if "--resume" in sys.argv:
    log("resume")
proof = home / ".local/share/dgl-vibe/v1/probes" / os.environ["DGL_VIBE_CHALLENGE"]
proof.write_text(agent + ":active")
for line in sys.stdin:
    {"Codex": codex, "Claude": claude, "Grok": grok}[agent](json.loads(line))
'''


def task_spec(name, role="a", access="write", paths=None, deps=()):
    return dict(
        id=name,
        goal=f"task {name}",
        done="verified",
        depends=list(deps),
        paths=list(paths) if paths is not None else [f"{name}.txt"],
        access=access,
        role=role,
    )


def git_bin():
    return str(Path(subprocess.check_output(["git", "--exec-path"], text=True).strip()) / "git")


def run_git(repo, *args):
    return subprocess.check_output([git_bin(), "-C", str(repo), *args], text=True)


class Env:
    """Isolated real-Git fixture + host + manager."""

    def __init__(self, binary, home, delay=60, settings_overrides=None, scenario=None, init_git=True):
        self.binary = str(binary)
        self.home = Path(home)
        self.delay = delay
        self.tools = self.home / "bin"
        self.tools.mkdir(parents=True, exist_ok=True)
        self.repo = self.home / "fixture"
        self.repo.mkdir(parents=True, exist_ok=True)
        self.git = git_bin()
        if init_git:
            self._init_repo()
        observer = self.home / ".local/share/dgl-agent/v1/observer.py"
        observer.parent.mkdir(parents=True)
        shutil.copy(HERE.parents[1] / "dgl-core/agent/observer.py", observer)
        (self.home / "provider.py").write_text(MOCK_CLI)
        (self.home / ".codex").mkdir()
        (self.home / ".codex/auth.json").write_text("{}")

        def script(name, body):
            path = self.tools / name
            path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
            path.chmod(0o700)
            return str(path)

        for agent in ["Codex", "Claude", "Grok"]:
            script(agent.lower(), f'exec "$PYTHON" -I -S -u "$HOME/provider.py" {agent} "$@"')
        script("git", f'exec "{self.git}" "$@"')
        mux = script("mux", f'[ "$1" = list-sessions ]\necho \'$1|dgl-vibe-{bench.KEY}|1\'')
        bridge = script("bridge", '/bin/cat >/dev/null\nprintf \'[{"routes":[["start","fixture"]]},"%s"]\' "$PATH"')
        self.mux = json.dumps([mux])
        self.env = dict(
            HOME=str(self.home),
            PATH=str(self.tools),
            PYTHON=sys.executable,
            TMPDIR=str(self.home),
            DELAY=str(delay),
            DGL_VIBE_PYTHON=bridge,
        )
        self.set_scenario(scenario or {})
        self.settings_overrides = settings_overrides or {}
        self.server = None
        self.manager = None
        self.db = None
        self.sent = 0

    def _init_repo(self):
        self.git_cmd("init", "-q")
        (self.repo / "base").write_text("base\n")
        self.git_cmd("add", "base")
        self.git_cmd("-c", "user.name=fixture", "-c", "user.email=fixture@localhost",
                     "-c", "commit.gpgsign=false", "commit", "-qm", "base")

    def git_cmd(self, *args):
        return subprocess.check_output([self.git, "-C", str(self.repo), *args], text=True)

    def set_scenario(self, data):
        (self.home / "scenario.json").write_text(json.dumps(data))

    def start(self, seed_db=True):
        self.server = subprocess.Popen(
            [self.binary, "serve", self.mux, self.mux],
            cwd=self.home, env=self.env, text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        )
        assert json.loads(self.server.stdout.readline().strip())["installed"]
        self.db = sqlite3.connect(self.home / ".local/share/dgl-vibe/v1/vibe.sqlite")
        if seed_db:
            bench.setup(self.db, self.home, self.mux, "direct")
            if self.settings_overrides:
                stored = json.loads(self.db.execute("select settings from project").fetchone()[0])
                stored.update(self.settings_overrides)
                self.db.execute("update project set settings=?", (json.dumps(stored),))
                self.db.commit()
        self.manager = subprocess.Popen(
            [self.binary, "manage", bench.KEY, bench.GEN, self.env["DGL_VIBE_PYTHON"]],
            cwd=self.home, env=self.env,
        )
        return self

    def __enter__(self):
        return self if self.server is not None else self.start()

    def __exit__(self, *_):
        if self.manager is not None:
            self.manager.terminate()
            try:
                self.manager.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.manager.kill()
                self.manager.wait()
        if self.server is not None:
            try:
                self.server.stdin.close()
            except Exception:
                pass
            try:
                self.server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.server.kill()
                self.server.wait()
            self.server.stdout.close()
        if self.db is not None:
            self.db.close()

    def req(self, **fields):
        self.sent += 1
        fields.setdefault("id", f"{self.sent:032x}")
        return bench.request(self.server, **fields)

    def send(self, text="goal", conversation="", **extra):
        if conversation:
            rev, = self.db.execute("select revision from conversation where id=?", (conversation,)).fetchone()
            extra["conversationRevision"] = rev
            extra["conversation"] = conversation
        else:
            rev, = self.db.execute("select revision from project").fetchone()
            extra["projectRevision"] = rev
        state = self.req(op="send", text=text, **extra)
        return state["conversation"]

    def snapshot(self, cid, metrics=True):
        self.server.stdin.write(json.dumps(dict(
            project=bench.KEY, op="snapshot", conversation=cid, metrics=metrics)) + "\n")
        self.server.stdin.flush()
        state = json.loads(self.server.stdout.readline().strip())
        assert "error" not in state, state
        return state

    def wait_status(self, cid, targets=("done", "failed", "stopped"), timeout=25.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            row = self.db.execute(
                "select status from run where conversation=? order by rowid desc limit 1", (cid,)
            ).fetchone()
            if row and row[0] in targets:
                return row[0]
            if self.manager.poll() is not None:
                raise RuntimeError(f"manager exited early: {self.manager.returncode}")
            time.sleep(0.01)
        tasks = self.db.execute("select kind,status,error from task").fetchall()
        raise TimeoutError(f"timed out waiting for {targets}; tasks={tasks}")

    def wait_file(self, name, timeout=15.0):
        p = self.home / name
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if p.exists():
                return p
            time.sleep(0.01)
        raise TimeoutError(f"timed out waiting for {name}")

    def trace(self, kind=None):
        p = self.home / "trace"
        rows = [json.loads(line) for line in p.read_text().splitlines()] if p.exists() else []
        return [r for r in rows if kind in (None, r["kind"])]


def work_stage(metrics, stage=0):
    matches = [s for s in metrics["stages"] if s["kind"] == "work" and s["stage"] == stage]
    return matches[0] if matches else None


def all_spans(metrics, kind=None):
    out = [s for t in metrics["tasks"].values() for s in (t["spans"] or [])]
    return [s for s in out if kind in (None, s["kind"])]


# ---------------------------------------------------------------------------
# 20 Scenarios
# ---------------------------------------------------------------------------

def s01_direct_and_answer(binary, home, delay):
    """1. 단일 작업 직접 수행 (direct 2-call + answer 1-call + approved proposal boundary)."""
    # 1a. direct: read-only plan -> workspace-write main in separate process, 1 resume
    with Env(binary, home / "direct", delay=delay, scenario=dict(plan=dict(direct=True))) as env:
        cid = env.send("fix typo")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        threads = env.trace("thread")
        assert [t["sandbox"] for t in threads] == ["read-only", "workspace-write"], threads
        assert threads[0]["pid"] != threads[1]["pid"]
        assert st["metrics"]["calls"] == 2 and st["metrics"]["resumes"] == 1
        assert st["metrics"]["complete"] is True and st["metrics"]["version"] == 1
        direct_wall = st["metrics"]["elapsedMs"]

    # 1b. answer: read-only immediate complete in plan (1 call, 0 resumes)
    with Env(binary, home / "answer", delay=delay, scenario=dict(plan=dict(complete="immediate answer"))) as env:
        cid = env.send("where is main?")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert st["metrics"]["calls"] == 1 and st["metrics"]["resumes"] == 0
        assert st["events"][-1]["kind"] == "assistant" and st["events"][-1]["body"] == "immediate answer"
        answer_wall = st["metrics"]["elapsedMs"]

    # 1c. approved proposal refuses {"complete": ...}
    with Env(binary, home / "proposal", delay=delay,
             scenario=dict(main_reply="proposed plan", plan=dict(complete="shortcut"))) as env:
        cid = env.send("do work", plan=True)
        assert env.wait_status(cid, targets=("waiting",)) == "waiting"
        st = env.snapshot(cid, metrics=True)
        ticket = st["approvals"][0]
        assert ticket["kind"] == "proposal"
        env.req(op="decide", conversation=cid, approval=ticket["id"], revision=ticket["revision"], answer=True)
        assert env.wait_status(cid, targets=("failed", "done")) == "failed"
        failed_tasks = [t for t in env.snapshot(cid)["tasks"] if t["error"] == "plan"]
        assert len(failed_tasks) == 1

    return dict(directMs=round(direct_wall, 1), answerMs=round(answer_wall, 1))


def s02_parallel_3_devs(binary, home, delay):
    """2. 독립 개발자 3명 병렬 구현 (real Git + 3-way barrier + wall vs sum check)."""
    work_delay = max(delay, 250)
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("W1", role="a", paths=["w1.txt"]),
            task_spec("W2", role="b", paths=["w2.txt"]),
            task_spec("W3", role="a", paths=["w3.txt"]),
        ]),
        barriers={k: dict(group="devs3", members=["W1", "W2", "W3"]) for k in ("W1", "W2", "W3")},
        delays=dict(W1=work_delay, W2=work_delay, W3=work_delay),
        tasks={
            "W1": dict(write_files={"w1.txt": "dev1\n"}, expect_files={"base": "base\n"}),
            "W2": dict(write_files={"w2.txt": "dev2\n"}, expect_files={"base": "base\n"}),
            "W3": dict(write_files={"w3.txt": "dev3\n"}, expect_files={"base": "base\n"}),
        },
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        head_before = env.git_cmd("rev-parse", "HEAD").strip()
        cid = env.send("implement 3 modules")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        ws = work_stage(m, stage=0)
        assert ws["peak"] == 3 and ws["overlapMs"] > 0, ws
        assert len(env.trace("barrier_ok")) == 3
        # 3 equal-duration parallel tasks must finish closer to 1x than 3x sum.
        assert ws["elapsedMs"] < ws["sumMs"] * 0.70, ws
        assert len(st["workspaces"]) == 3 and all(w["status"] == "applied" for w in st["workspaces"])
        assert [e for e in st["events"] if e["kind"] in ("conflict", "sequential")] == []
        for f, expected in [("w1.txt", "dev1\n"), ("w2.txt", "dev2\n"), ("w3.txt", "dev3\n"), ("base", "base\n")]:
            assert (env.repo / f).read_text() == expected
        assert env.git_cmd("rev-parse", "HEAD").strip() == head_before
        assert env.git_cmd("diff", "--cached") == ""
        return dict(wallMs=round(m["elapsedMs"], 1), workElapsedMs=round(ws["elapsedMs"], 1),
                    workSumMs=round(ws["sumMs"], 1), peak=ws["peak"], overlapMs=round(ws["overlapMs"], 1))


def s03_same_file_write(binary, home, delay):
    """3. 동일 파일 쓰기 (barrier-synced race -> safe conflict, no partial apply or overwrite)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["shared.txt", "a_only.txt"]),
            task_spec("B", role="b", paths=["shared.txt", "b_only.txt"]),
        ]),
        barriers={k: dict(group="same", members=["A", "B"]) for k in ("A", "B")},
        delays=dict(A=delay, B=delay + 80),
        tasks=dict(
            A=dict(write_files={"shared.txt": "from-A\n", "a_only.txt": "A\n"}),
            B=dict(write_files={"shared.txt": "from-B\n", "b_only.txt": "B\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("edit shared.txt")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert [e["kind"] for e in st["events"]].count("conflict") == 1
        applied = [w for w in st["workspaces"] if w["status"] == "applied"]
        review = [w for w in st["workspaces"] if w["status"] == "review"]
        assert len(applied) == 1 and len(review) == 1
        # Atomic all-or-nothing: winner's both files arrived, loser's neither file arrived.
        winner_text = (env.repo / "shared.txt").read_text()
        if winner_text == "from-A\n":
            assert (env.repo / "a_only.txt").read_text() == "A\n"
            assert not (env.repo / "b_only.txt").exists()
            loser_path = Path(review[0]["path"])
            assert (loser_path / "shared.txt").read_text() == "from-B\n"
            assert (loser_path / "b_only.txt").read_text() == "B\n"
        else:
            assert winner_text == "from-B\n"
            assert (env.repo / "b_only.txt").read_text() == "B\n"
            assert not (env.repo / "a_only.txt").exists()
            loser_path = Path(review[0]["path"])
            assert (loser_path / "shared.txt").read_text() == "from-A\n"
        # Lead review is informed of the unresolved workspace.
        rev_calls = [json.loads(c["data"]) for c in env.trace("call") if c["phase"] == "review"]
        assert any(r.get("workspace") == "review" for r in rev_calls[0]["reports"])
        return dict(wallMs=round(st["metrics"]["elapsedMs"], 1), conflicts=1, peak=st["metrics"]["execution"]["peak"])


def s04_different_files_write(binary, home, delay):
    """4. 서로 다른 파일 쓰기 (barrier-synced parallel apply + cross-file `later` reporting)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["alpha.txt"]),
            task_spec("B", role="b", paths=["beta.txt"]),
        ]),
        barriers={k: dict(group="diff", members=["A", "B"]) for k in ("A", "B")},
        tasks=dict(
            A=dict(write_files={"alpha.txt": "alpha\n"}),
            B=dict(write_files={"beta.txt": "beta\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("write alpha and beta")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        ws = work_stage(st["metrics"], stage=0)
        assert ws["peak"] == 2 and ws["overlapMs"] > 0
        assert len(st["workspaces"]) == 2 and all(w["status"] == "applied" for w in st["workspaces"])
        assert (env.repo / "alpha.txt").read_text() == "alpha\n"
        assert (env.repo / "beta.txt").read_text() == "beta\n"
        assert (env.repo / "base").read_text() == "base\n"
        rev_calls = [json.loads(c["data"]) for c in env.trace("call") if c["phase"] == "review"]
        later = {r["id"]: r.get("later") for r in rev_calls[0]["reports"]}
        assert later == dict(A=["beta.txt"], B=["alpha.txt"]), later
        return dict(wallMs=round(st["metrics"]["elapsedMs"], 1), peak=ws["peak"], overlapMs=round(ws["overlapMs"], 1))


def s05_common_prereq_parallel(binary, home, delay):
    """5. 공통 선행 결과 이후 병렬 작업 (A -> B, C, D with direct disk visibility & 3-way barrier)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["api.txt"]),
            task_spec("B", role="b", paths=["B.txt"], deps=("A",)),
            task_spec("C", role="a", paths=["C.txt"], deps=("A",)),
            task_spec("D", role="b", paths=["D.txt"], deps=("A",)),
        ]),
        barriers={k: dict(group="after_A", members=["B", "C", "D"]) for k in ("B", "C", "D")},
        tasks=dict(
            A=dict(write_files={"api.txt": "schema-v1\n"}, reply="completed\napi ready"),
            B=dict(expect_files={"api.txt": "schema-v1\n"}, write_files={"B.txt": "B-uses-v1\n"}),
            C=dict(expect_files={"api.txt": "schema-v1\n"}, write_files={"C.txt": "C-uses-v1\n"}),
            D=dict(expect_files={"api.txt": "schema-v1\n"}, write_files={"D.txt": "D-uses-v1\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("A then parallel B/C/D")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        s1 = work_stage(m, stage=1)
        assert s1["peak"] == 3 and s1["overlapMs"] > 0, s1
        assert len(env.trace("barrier_ok")) == 3
        assert len(st["workspaces"]) == 4 and all(w["status"] == "applied" for w in st["workspaces"])
        assert [e for e in st["events"] if e["kind"] == "sequential"] == []
        # Verify B/C/D received A's report in dependencies.
        for tid in ("B", "C", "D"):
            call = [c for c in env.trace("call") if c["task_id"] == tid][0]
            deps = json.loads(call["data"])["dependencies"]
            assert [d["id"] for d in deps] == ["A"] and "api ready" in deps[0]["report"]
        for f, exp in [("api.txt", "schema-v1\n"), ("B.txt", "B-uses-v1\n"),
                       ("C.txt", "C-uses-v1\n"), ("D.txt", "D-uses-v1\n")]:
            assert (env.repo / f).read_text() == exp
        return dict(wallMs=round(m["elapsedMs"], 1), stage1Peak=s1["peak"], stage1OverlapMs=round(s1["overlapMs"], 1))


def s06_multi_prereq_integration(binary, home, delay):
    """6. 다중 선행 결과 통합 (A -> B/C/D -> E reading all upstream files & reports)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["api.txt"]),
            task_spec("B", role="b", paths=["B.txt"], deps=("A",)),
            task_spec("C", role="a", paths=["C.txt"], deps=("A",)),
            task_spec("D", role="b", paths=["D.txt"], deps=("A",)),
            task_spec("E", role="a", paths=["merged.txt"], deps=("B", "C", "D")),
        ]),
        barriers={k: dict(group="fanout", members=["B", "C", "D"]) for k in ("B", "C", "D")},
        tasks=dict(
            A=dict(write_files={"api.txt": "api\n"}, reply="completed\nA done"),
            B=dict(expect_files={"api.txt": "api\n"}, write_files={"B.txt": "B\n"}, reply="completed\nB done"),
            C=dict(expect_files={"api.txt": "api\n"}, write_files={"C.txt": "C\n"}, reply="completed\nC done"),
            D=dict(expect_files={"api.txt": "api\n"}, write_files={"D.txt": "D\n"}, reply="completed\nD done"),
            E=dict(
                expect_files={"api.txt": "api\n", "B.txt": "B\n", "C.txt": "C\n", "D.txt": "D\n"},
                read_into=dict(sources=["B.txt", "C.txt", "D.txt"], dest="merged.txt"),
            ),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("full diamond graph")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        assert (env.repo / "merged.txt").read_text() == "B+C+D"
        assert len(st["workspaces"]) == 5 and all(w["status"] == "applied" for w in st["workspaces"])
        e_call = [c for c in env.trace("call") if c["task_id"] == "E"][0]
        e_deps = {d["id"]: d["report"] for d in json.loads(e_call["data"])["dependencies"]}
        assert set(e_deps) == {"B", "C", "D"}
        rev_calls = [json.loads(c["data"]) for c in env.trace("call") if c["phase"] == "review"]
        later = {r["id"]: r.get("later") for r in rev_calls[0]["reports"]}
        assert later["E"] is None, later
        e_task = [t for t in st["tasks"] if t["kind"] == "work" and t["spec"]["id"] == "E"][0]
        e_waits = m["tasks"][e_task["id"]]["waits"]
        assert any(k in e_waits for k in ("depends", "slots", "review")), e_waits
        return dict(wallMs=round(m["elapsedMs"], 1), peak=m["execution"]["peak"], waitsE=list(e_waits))


def s07_dirty_git_isolation(binary, home, delay):
    """7. dirty Git 격리 (staged index + unstaged edit + untracked + ignored all preserved)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["A.txt"]),
            task_spec("B", role="b", paths=["B.txt"]),
        ]),
        barriers={k: dict(group="dirty", members=["A", "B"]) for k in ("A", "B")},
        tasks=dict(
            A=dict(
                expect_files={
                    "base": "staged\nand-unstaged\n",
                    "staged.txt": "staged-new\n",
                    "untracked.txt": "user-draft\n",
                    "ignored.log": None,
                },
                write_files={"A.txt": "A-on-dirty\n"},
            ),
            B=dict(
                expect_files={
                    "base": "staged\nand-unstaged\n",
                    "staged.txt": "staged-new\n",
                    "untracked.txt": "user-draft\n",
                    "ignored.log": None,
                },
                write_files={"B.txt": "B-on-dirty\n"},
            ),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        (env.repo / ".gitignore").write_text("ignored.log\n")
        env.git_cmd("add", ".gitignore")
        env.git_cmd("-c", "user.name=f", "-c", "user.email=f@x", "-c", "commit.gpgsign=false",
                    "commit", "-qm", "gitignore")
        # Create staged + unstaged + untracked + ignored changes!
        (env.repo / "base").write_text("staged\n")
        env.git_cmd("add", "base")
        (env.repo / "base").write_text("staged\nand-unstaged\n")
        (env.repo / "staged.txt").write_text("staged-new\n")
        env.git_cmd("add", "staged.txt")
        (env.repo / "untracked.txt").write_text("user-draft\n")
        (env.repo / "ignored.log").write_text("private-log\n")

        head_before = env.git_cmd("rev-parse", "HEAD").strip()
        cached_before = env.git_cmd("diff", "--cached")
        branch_before = env.git_cmd("branch", "--show-current").strip()

        cid = env.send("work on dirty repo")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        ws = work_stage(st["metrics"], stage=0)
        assert ws["peak"] == 2 and ws["overlapMs"] > 0
        assert len(st["workspaces"]) == 2 and all(w["status"] == "applied" for w in st["workspaces"])
        assert [e for e in st["events"] if e["kind"] == "sequential"] == []
        # Verify original working tree AND index AND HEAD are 100% preserved!
        assert env.git_cmd("rev-parse", "HEAD").strip() == head_before
        assert env.git_cmd("branch", "--show-current").strip() == branch_before
        assert env.git_cmd("diff", "--cached") == cached_before
        assert (env.repo / "base").read_text() == "staged\nand-unstaged\n"
        assert (env.repo / "staged.txt").read_text() == "staged-new\n"
        assert (env.repo / "untracked.txt").read_text() == "user-draft\n"
        assert (env.repo / "ignored.log").read_text() == "private-log\n"
        assert (env.repo / "A.txt").read_text() == "A-on-dirty\n"
        assert (env.repo / "B.txt").read_text() == "B-on-dirty\n"
        return dict(wallMs=round(st["metrics"]["elapsedMs"], 1), peak=ws["peak"], indexPreserved=True)


def s08_after_autoapply_parallel(binary, home, delay):
    """8. autoApply 이후 병렬 작업 (round 1 autoApply -> round 2 parallel isolated writers)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["r1.txt"])]),
        reviews=[
            dict(parallel=3, tasks=[
                task_spec("B", role="a", paths=["r2_b.txt"]),
                task_spec("C", role="b", paths=["r2_c.txt"]),
            ]),
            dict(complete="all rounds done"),
        ],
        barriers={k: dict(group="r2", members=["B", "C"]) for k in ("B", "C")},
        tasks=dict(
            A=dict(write_files={"r1.txt": "from-round1\n"}),
            B=dict(expect_files={"r1.txt": "from-round1\n"}, write_files={"r2_b.txt": "from-B\n"}),
            C=dict(expect_files={"r1.txt": "from-round1\n"}, write_files={"r2_c.txt": "from-C\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("round 1 then parallel round 2")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        r2_stages = [s for s in m["stages"] if s["kind"] == "work" and s["round"] == 2]
        assert len(r2_stages) == 1 and r2_stages[0]["peak"] == 2 and r2_stages[0]["overlapMs"] > 0
        assert len(st["workspaces"]) == 3 and all(w["status"] == "applied" for w in st["workspaces"])
        assert [e for e in st["events"] if e["kind"] == "sequential"] == []
        assert (env.repo / "r1.txt").read_text() == "from-round1\n"
        assert (env.repo / "r2_b.txt").read_text() == "from-B\n"
        assert (env.repo / "r2_c.txt").read_text() == "from-C\n"
        return dict(wallMs=round(m["elapsedMs"], 1), r2Peak=r2_stages[0]["peak"],
                    r2OverlapMs=round(r2_stages[0]["overlapMs"], 1))


def s09_independent_read_review(binary, home, delay):
    """9. 독립 읽기 검토 (plan approval gate + same-role session separation + read-only boundary)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", access="write", paths=["impl.txt"]),
            task_spec("R_claude", role="a", access="read", paths=["impl.txt"], deps=("A",)),
            task_spec("R_codex", role="b", access="read", paths=["impl.txt"], deps=("A",)),
        ]),
        tasks=dict(
            A=dict(write_files={"impl.txt": "implemented\n"}, reply="completed\nwrote impl"),
            R_claude=dict(expect_files={"impl.txt": "implemented\n"}, reply="completed\nclaude reviewed"),
            R_codex=dict(expect_files={"impl.txt": "implemented\n"}, reply="completed\ncodex reviewed"),
        ),
    )
    with Env(binary, home, delay=delay, settings_overrides=dict(autoPlan=False), scenario=sc) as env:
        cid = env.send("implement and independently review")
        # Approval boundary: must wait for explicit plan approval before ANY worker runs!
        assert env.wait_status(cid, targets=("waiting",)) == "waiting"
        waiting_st = env.snapshot(cid, metrics=True)
        assert len(waiting_st["approvals"]) == 1 and waiting_st["approvals"][0]["kind"] == "plan"
        assert [c for c in env.trace("call") if c["task_id"]] == []

        ticket = waiting_st["approvals"][0]
        env.req(op="decide", conversation=cid, approval=ticket["id"], revision=ticket["revision"], answer=True)
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)

        a_call = [c for c in env.trace("call") if c["task_id"] == "A"][0]
        rc_call = [c for c in env.trace("call") if c["task_id"] == "R_claude"][0]
        rx_call = [c for c in env.trace("call") if c["task_id"] == "R_codex"][0]

        # Session separation even when reviewer has the exact same role/agent ("a"/Claude)!
        assert rc_call["pid"] != a_call["pid"]
        assert "--resume" not in rc_call["args"]
        assert rc_call["prompt_head"].startswith("Do not delegate")
        # Read-only boundary on Claude (--tools Read,Grep,Glob & --permission-mode manual).
        assert "--tools" in rc_call["args"] and rc_call["args"][rc_call["args"].index("--tools") + 1] == "Read,Grep,Glob"
        assert "--permission-mode" in rc_call["args"] and rc_call["args"][rc_call["args"].index("--permission-mode") + 1] == "manual"
        # Read-only boundary on Codex (sandbox="read-only", thread/start not thread/resume).
        rx_threads = [t for t in env.trace("thread") if t["pid"] == rx_call["pid"]]
        assert len(rx_threads) == 1 and rx_threads[0]["sandbox"] == "read-only" and rx_threads[0]["method"] == "thread/start"
        # Wait metrics include approval wait!
        assert any("approval" in t["waits"] for t in st["metrics"]["tasks"].values())
        return dict(wallMs=round(st["metrics"]["elapsedMs"], 1), approvalGated=True, sessionIsolated=True)


def s10_unreliable_read_cli(binary, home, delay):
    """10. 읽기 보장이 없는 CLI 검토 (Grok ACP: isolated copy discards writes; non-isolated serializes)."""
    # 10a. isolate=True: two Grok readers overlap in isolated copies, attempted edits NEVER reach source!
    sc_iso = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("R1", role="c", access="read", paths=["."]),
            task_spec("R2", role="c", access="read", paths=["."]),
            task_spec("C", role="a", access="write", paths=["after.txt"], deps=("R1", "R2")),
        ]),
        barriers=dict(R1=dict(group="grok", members=["R1", "R2"]),
                      R2=dict(group="grok", members=["R1", "R2"])),
        tasks=dict(
            R1=dict(expect_files={"base": "base\n"}, write_files={"base": "tampered-by-R1\n"}, reply="completed\nr1 ok"),
            R2=dict(expect_files={"base": "base\n"}, write_files={"base": "tampered-by-R2\n"}, reply="completed\nr2 ok"),
            C=dict(expect_files={"base": "base\n"}, write_files={"after.txt": "clean\n"}),
        ),
    )
    with Env(binary, home / "iso", delay=delay, scenario=sc_iso) as env:
        cid = env.send("review with Grok isolated")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert (env.repo / "base").read_text() == "base\n"
        assert (env.repo / "after.txt").read_text() == "clean\n"
        ws_by_task = {w["task"]: w for w in st["workspaces"]}
        for t in st["tasks"]:
            if t["kind"] == "work":
                tid = t["spec"]["id"]
                if tid in ("R1", "R2"):
                    assert ws_by_task[t["id"]]["status"] == "clean"
        assert work_stage(st["metrics"], stage=0)["peak"] == 2
        rev_calls = [json.loads(c["data"]) for c in env.trace("call") if c["phase"] == "review"]
        rep = {r["id"]: r for r in rev_calls[0]["reports"]}
        assert rep["R1"]["files"] == [] and rep["R2"]["files"] == []
        iso_wall = st["metrics"]["elapsedMs"]

    # 10b. isolate=False: two Grok readers serialize as writers (peak=1, wait="writer")
    sc_seq = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("R1", role="c", access="read", paths=["."]),
            task_spec("R2", role="c", access="read", paths=["."]),
        ]),
        tasks=dict(R1=dict(reply="completed\nr1"), R2=dict(reply="completed\nr2")),
    )
    with Env(binary, home / "seq", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_seq) as env:
        cid = env.send("review with Grok non-isolated")
        assert env.wait_status(cid) == "done"
        readers = [r for r in env.trace("acp_mode") if r["meta"] is not None]
        assert len(readers) == 2, readers
        assert all(r["meta"] == dict(yoloMode=False, autoMode=False)
                   and "--always-approve" not in r["args"] for r in readers)
        st = env.snapshot(cid, metrics=True)
        assert work_stage(st["metrics"], stage=0)["peak"] == 1
        assert any("writer" in t["waits"] for t in st["metrics"]["tasks"].values())
        seq_wall = st["metrics"]["elapsedMs"]

    return dict(isolatedMs=round(iso_wall, 1), nonIsolatedMs=round(seq_wall, 1))


def s11_followup_original_author(binary, home, delay):
    """11. 리뷰 후 원 담당자 재투입 (non-isolated session reuse + isolated real-Git brief & visibility)."""
    # 11a. non-isolated: resumes original worker session
    sc_same = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        reviews=[
            dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
            dict(complete="fixed"),
        ],
        tasks=dict(A=[
            dict(write_files={"A.txt": "v1\n"}, reply="completed\nv1 done"),
            dict(expect_files={"A.txt": "v1\n"}, write_files={"A.txt": "v2\n"}, reply="completed\nv2 done"),
        ]),
    )
    with Env(binary, home / "reuse", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_same) as env:
        cid = env.send("fix A in place")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        a_calls = [c for c in env.trace("call") if c["task_id"] == "A"]
        assert len(a_calls) == 2
        assert "--resume" not in a_calls[0]["args"]
        assert "--resume" in a_calls[1]["args"]
        assert a_calls[1]["prompt_head"].startswith("This continues your own earlier task")
        follows = [s for s in all_spans(st["metrics"], "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in follows] == [("session", "")]
        assert (env.repo / "A.txt").read_text() == "v2\n"
        reuse_ms = st["metrics"]["elapsedMs"]

    # 11b. isolated real-Git: fresh session with brief + sees round 1 applied file on disk
    with Env(binary, home / "iso", delay=delay, settings_overrides=dict(isolate=True), scenario=sc_same) as env:
        cid = env.send("fix A isolated")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        a_calls = [c for c in env.trace("call") if c["task_id"] == "A"]
        assert len(a_calls) == 2
        assert "--resume" not in a_calls[1]["args"]
        assert a_calls[1]["prompt_head"].startswith("The task below follows up")
        follows = [s for s in all_spans(st["metrics"], "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in follows] == [("brief", "unknown")]
        assert (env.repo / "A.txt").read_text() == "v2\n"
        iso_ms = st["metrics"]["elapsedMs"]

    return dict(sessionReuseMs=round(reuse_ms, 1), isolatedBriefMs=round(iso_ms, 1))


def s12_discussion_turns(binary, home, delay):
    """12. 1차·2차 토론 (turn 1 parallel barrier -> turn 2 sees both -> agreement skips turn 2)."""
    # 12a. full 2-turn discussion
    sc_full = dict(
        plan=dict(discuss=dict(topic="architecture", roles=["a", "b"], turns=2)),
        barriers={
            "a 1": dict(group="t1", members=["a 1", "b 1"]),
            "b 1": dict(group="t1", members=["a 1", "b 1"]),
            "a 2": dict(group="t2", members=["a 2", "b 2"]),
            "b 2": dict(group="t2", members=["a 2", "b 2"]),
        },
        tasks={
            "a 1": dict(reply="opinion-alpha-1"),
            "b 1": dict(reply="opinion-beta-1"),
            "a 2": dict(reply="reply-alpha-2"),
            "b 2": dict(reply="reply-beta-2"),
        },
    )
    with Env(binary, home / "full", delay=delay, scenario=sc_full) as env:
        cid = env.send("discuss architecture")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        assert m["calls"] == 6
        assert [s["turn"] for s in m["stages"]] == [0, 1, 2, 0]
        assert m["stages"][1]["peak"] == 2 and m["stages"][2]["peak"] == 2
        # Turn 1 must not see peer statements; turn 2 must see BOTH turn 1 statements.
        for tid in ("a 1", "b 1"):
            c = [r for r in env.trace("call") if r["task_id"] == tid][0]
            assert json.loads(c["data"]).get("statements", []) == []
        for tid in ("a 2", "b 2"):
            c = [r for r in env.trace("call") if r["task_id"] == tid][0]
            stmts = [s["statement"] for s in json.loads(c["data"])["statements"]]
            assert "opinion-alpha-1" in stmts and "opinion-beta-1" in stmts
        full_ms = m["elapsedMs"]

    # 12b. agreement skips turn 2 (6 -> 4 calls)
    sc_agree = dict(
        plan=dict(discuss=dict(topic="layout", roles=["a", "b"], turns=2, options=["Tabs", "Panes"])),
        tasks={"a 1": dict(reply="Tabs\ncleaner"), "b 1": dict(reply="**Tabs**\nsimpler")},
    )
    with Env(binary, home / "agree", delay=delay, scenario=sc_agree) as env:
        cid = env.send("tabs or panes")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert st["metrics"]["calls"] == 4
        assert sum(t["status"] == "stopped" for t in st["tasks"]) == 2
        agree_ms = st["metrics"]["elapsedMs"]

    # 12c. disagreement runs turn 2 (6 calls)
    sc_disagree = dict(
        plan=dict(discuss=dict(topic="layout", roles=["a", "b"], turns=2, options=["Tabs", "Panes"])),
        tasks={"a 1": dict(reply="Tabs\nbetter"), "b 1": dict(reply="Panes\nbetter"),
               "a 2": dict(reply="Tabs"), "b 2": dict(reply="Tabs")},
    )
    with Env(binary, home / "disagree", delay=delay, scenario=sc_disagree) as env:
        cid = env.send("tabs or panes 2")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert st["metrics"]["calls"] == 6
        assert sum(t["status"] == "stopped" for t in st["tasks"]) == 0

    return dict(fullMs=round(full_ms, 1), agreementMs=round(agree_ms, 1))


def s13_provider_failure(binary, home, delay):
    """13. provider 연결 실패 (handshake failure, role probe login failure, post-send failure)."""
    # 13a. main handshake failure without fallback -> fails with 0 calls
    with Env(binary, home / "handshake", delay=delay, scenario=dict(fail_init="Codex")) as env:
        cid = env.send("hello")
        assert env.wait_status(cid) == "failed"
        st = env.snapshot(cid, metrics=True)
        assert st["metrics"]["calls"] == 0 and st["events"][-1]["kind"] == "failed"

    # 13b. role login failure during probe -> excludes role 'a' via fallback(to=null), run completes!
    with Env(binary, home / "role_fail", delay=delay,
             scenario=dict(claude_login=False, plan=dict(direct=True))) as env:
        cid = env.send("check roles")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        fbs = st["metrics"]["fallbacks"]
        assert any(f["from"] == "Claude" and f["to"] is None and f["role"] == "a" and f["reason"] == "login"
                   for f in fbs), fbs

    # 13c. post-send provider error -> fails without retransmission (calls == 1)
    with Env(binary, home / "post_send", delay=delay,
             scenario=dict(codex_error="unknown", plan=dict(direct=True))) as env:
        cid = env.send("run failing turn")
        assert env.wait_status(cid) == "failed"
        st = env.snapshot(cid, metrics=True)
        assert st["metrics"]["calls"] == 1 and len(env.trace("call")) == 1

    # 13d. A crashes while B is in flight. Its slot must pass to C; only
    # the B+C merge can proceed, and no automatic review may claim success.
    parallel = dict(
        plan=dict(parallel=2, tasks=[
            task_spec("A"), task_spec("B", role="b"), task_spec("C", role="b"),
            task_spec("dependent", deps=("A",)),
            task_spec("merge", role="b", deps=("B", "C")),
            task_spec("join", deps=("dependent", "merge")),
        ]),
        barriers={k: dict(group="peers", members=["A", "B"]) for k in ("A", "B")},
        die_task="A",
        gates={k: dict(name=k) for k in ("B", "C")},
        tasks=dict(B=dict(write_files={"B.txt": "B"}), C=dict(write_files={"C.txt": "C"}),
                   merge=dict(expect_files={"B.txt": "B", "C.txt": "C", "effect": None},
                              write_files={"merge.txt": "BC"})),
    )
    with Env(binary, home / "parallel", delay=delay, scenario=parallel) as env:
        cid = env.send("keep independent branches running")
        try:
            env.wait_file("ready_B")
            env.wait_file("ready_C")
            state = env.snapshot(cid)
            assert state["status"] == "running"
            work = {t["spec"]["id"]: t for t in state["tasks"] if t["kind"] == "work"}
            assert work["A"]["status"] == "failed"
            assert all(work[k]["status"] == "running" for k in ("B", "C"))
            assert all(work[k]["skipped"] == "dependency_failed" for k in ("dependent", "join"))
        finally:
            for k in ("B", "C"):
                (env.home / f"go_{k}").write_text("go")
        assert env.wait_status(cid) == "failed"
        state = env.snapshot(cid)
        assert sorted(c["task_id"] for c in env.trace("call")) == ["", "A", "B", "C", "merge"]
        assert sum(w["status"] == "applied" for w in state["workspaces"]) == 3
        assert (env.repo / "merge.txt").read_text() == "BC"
        assert not (env.repo / "effect").exists()
        assert len([e for e in state["events"] if e["kind"] == "failed"]) == 1
        return dict(handshakeCalls=0, postSendCalls=1, roleExcluded=True, independentApplied=3)


def s14_quota_fallback(binary, home, delay):
    """14. 할당량 소진과 fallback (usageLimitExceeded -> Claude fallback, settings preserved)."""
    fallback_profile = [dict(agent="Claude", model="fixture", effort="")]
    with Env(binary, home, delay=delay,
             settings_overrides=dict(fallback=fallback_profile),
             scenario=dict(codex_error="usageLimitExceeded", plan=dict(direct=True))) as env:
        settings_before = env.db.execute("select settings from project").fetchone()[0]
        cid = env.send("quota fallback test")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        m = st["metrics"]
        assert m["calls"] == 3
        assert len(m["fallbacks"]) == 2
        assert all(f["from"] == "Codex" and f["to"] == "Claude" and f["reason"] == "usage_limit"
                   for f in m["fallbacks"]), m["fallbacks"]
        # User's saved project settings must never be mutated by runtime fallback!
        settings_after = env.db.execute("select settings from project").fetchone()[0]
        assert settings_after == settings_before
        return dict(wallMs=round(m["elapsedMs"], 1), calls=m["calls"], fallbacks=len(m["fallbacks"]))


def s15_cancel_and_restart(binary, home, delay):
    """15. 취소·재시작 (op=stop mid-flight preserves applied A & blocks partial B, op=restart succeeds)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["A.txt"]),
            task_spec("B", role="b", paths=["B.txt"], deps=("A",)),
        ]),
        gates=dict(B=dict(name="stopB", before_write={"B.txt": "partial-B\n"})),
        tasks=dict(
            A=dict(write_files={"A.txt": "from-A\n"}),
            B=dict(expect_files={"A.txt": "from-A\n"}, write_files={"B.txt": "final-B\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("two stage work")
        # Wait until A is applied and B has written partial file inside its isolated copy.
        env.wait_file("ready_stopB")
        assert (env.repo / "A.txt").read_text() == "from-A\n"
        assert not (env.repo / "B.txt").exists()

        rev, = env.db.execute("select revision from conversation where id=?", (cid,)).fetchone()
        run_id, = env.db.execute("select id from run where conversation=?", (cid,)).fetchone()
        env.req(op="stop", conversation=cid, run=run_id, conversationRevision=rev)
        assert env.wait_status(cid, targets=("stopped",)) == "stopped"
        assert (env.repo / "A.txt").read_text() == "from-A\n"
        assert not (env.repo / "B.txt").exists()

        # Now restart via op="restart" (confirmed=True) without the gate!
        sc_restart = dict(
            plan=dict(parallel=3, tasks=[task_spec("B2", role="b", paths=["B.txt"])]),
            tasks=dict(B2=dict(expect_files={"A.txt": "from-A\n"}, write_files={"B.txt": "restarted-B\n"})),
        )
        env.set_scenario(sc_restart)
        rev, = env.db.execute("select revision from conversation where id=?", (cid,)).fetchone()
        env.req(op="restart", conversation=cid, run=run_id, conversationRevision=rev, confirmed=True)
        assert env.wait_status(cid, targets=("done", "failed")) == "done"
        assert (env.repo / "A.txt").read_text() == "from-A\n"
        assert (env.repo / "B.txt").read_text() == "restarted-B\n"
        return dict(stoppedClean=True, restartedDone=True)


def s16_user_concurrent_edit(binary, home, delay):
    """16. 사용자 동시 편집 (conflicting edit preserved atomically + disjoint edit merges + non-isolated detected)."""
    # 16a. conflicting user edit during isolated write -> conflict, user edit & index preserved, no partial apply!
    sc_conflict = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["shared.txt", "extra.txt"])]),
        gates=dict(A=dict(name="userEdit", before_write={"shared.txt": "worker\n", "extra.txt": "worker-extra\n"})),
        tasks=dict(A=dict(reply="completed\nwrote shared and extra")),
    )
    with Env(binary, home / "conflict", delay=delay, scenario=sc_conflict) as env:
        (env.repo / "shared.txt").write_text("initial\n")
        env.git_cmd("add", "shared.txt")
        env.git_cmd("-c", "user.name=f", "-c", "user.email=f@x", "-c", "commit.gpgsign=false",
                    "commit", "-qm", "shared")
        cid = env.send("edit shared")
        env.wait_file("ready_userEdit")
        # User edits shared.txt AND stages another file while worker is running!
        (env.repo / "shared.txt").write_text("user-live-edit\n")
        (env.repo / "staged_user.txt").write_text("staged-concurrent\n")
        env.git_cmd("add", "staged_user.txt")
        cached_before = env.git_cmd("diff", "--cached")
        (env.home / "go_userEdit").write_text("go")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert [e["kind"] for e in st["events"]].count("conflict") == 1
        assert st["workspaces"][0]["status"] == "review"
        assert (env.repo / "shared.txt").read_text() == "user-live-edit\n"
        assert not (env.repo / "extra.txt").exists()
        assert env.git_cmd("diff", "--cached") == cached_before

    # 16b. disjoint user edit during isolated write -> applies cleanly beside user edit!
    sc_disjoint = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        gates=dict(A=dict(name="userDisjoint", before_write={"A.txt": "worker-A\n"})),
        tasks=dict(A=dict(reply="completed\nwrote A")),
    )
    with Env(binary, home / "disjoint", delay=delay, scenario=sc_disjoint) as env:
        cid = env.send("edit A")
        env.wait_file("ready_userDisjoint")
        (env.repo / "user_live.txt").write_text("user-disjoint\n")
        (env.home / "go_userDisjoint").write_text("go")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert st["workspaces"][0]["status"] == "applied"
        assert [e for e in st["events"] if e["kind"] == "conflict"] == []
        assert (env.repo / "A.txt").read_text() == "worker-A\n"
        assert (env.repo / "user_live.txt").read_text() == "user-disjoint\n"

    # 16c. user edits file between non-isolated follow-up rounds -> resume skipped (why=changed) & lead gets later
    sc_followup = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        reviews=[
            dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
            dict(complete="done"),
        ],
        tasks=dict(A=[
            dict(write_files={"A.txt": "from-r1\n"}, reply="completed\nr1"),
            dict(expect_files={"A.txt": "edited-by-user\n"}, write_files={"A.txt": "merged-r2\n"}, reply="completed\nr2"),
        ]),
    )
    with Env(binary, home / "followup", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_followup) as env:
        cid = env.send("edit A with followup")
        end = time.monotonic() + 15.0
        while time.monotonic() < end:
            if env.db.execute("select 1 from task where kind='work' and status='done'").fetchone():
                break
            time.sleep(0.005)
        (env.repo / "A.txt").write_text("edited-by-user\n")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        follows = [s for s in all_spans(st["metrics"], "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in follows] == [("brief", "changed")], follows
        rev_calls = [json.loads(c["data"]) for c in env.trace("call") if c["phase"] == "review"]
        assert rev_calls[0]["reports"][0].get("later") == ["A.txt"], rev_calls[0]

    # 16d. without autoApply the user commits A's result by hand, while no client is connected:
    # the manager notices it, and B starts from that commit.
    sc_by_hand = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["one.txt", "two.txt"]),
            task_spec("B", role="b", paths=["b.txt"], deps=("A",)),
        ]),
        tasks=dict(
            A=dict(write_files={"one.txt": "A\n", "two.txt": "A\n"}),
            B=dict(expect_files={"one.txt": "A\n", "two.txt": "A\n"}, write_files={"b.txt": "B\n"}),
        ),
    )
    with Env(binary, home / "by_hand", delay=delay, scenario=sc_by_hand,
             settings_overrides=dict(autoApply=False)) as env:
        cid = env.send("two steps")
        env.server.stdin.close()
        env.server.wait(timeout=10)
        end = time.monotonic() + 15.0
        while env.db.execute("select count(*) from workspace where status='review'").fetchone()[0] == 0:
            assert time.monotonic() < end, "A was never offered"
            time.sleep(0.01)
        (env.repo / "one.txt").write_text("A\n")
        env.git_cmd("add", "one.txt")
        (env.repo / "two.txt").write_text("A\n")
        env.git_cmd("add", "two.txt")
        env.git_cmd("-c", "user.name=fixture", "-c", "user.email=fixture@localhost",
                    "-c", "commit.gpgsign=false", "commit", "-qm", "by hand")
        head = env.git_cmd("rev-parse", "HEAD")
        assert env.wait_status(cid) == "done"
        rows = env.db.execute("select status,pending,base from workspace order by rowid").fetchall()
        assert [r[0] for r in rows] == ["applied", "review"], rows
        assert rows[0][1] == 0 and rows[1][2] == head.strip(), rows
        assert env.git_cmd("rev-parse", "HEAD") == head and env.git_cmd("status", "--porcelain") == ""

    return dict(conflictProtected=True, disjointMerged=True, followupUserEditDetected=True, byHandRecognized=True)


def s17_concurrent_task_conflict(binary, home, delay):
    """17. 동시 작업 충돌 (A/B race on shared.txt; C<-A proceeds while D<-B stays held in wait=review)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[
            task_spec("A", role="a", paths=["shared.txt", "a_only.txt"]),
            task_spec("B", role="b", paths=["shared.txt", "b_only.txt"]),
            task_spec("C", role="a", paths=["C.txt"], deps=("A",)),
            task_spec("D", role="b", paths=["D.txt"], deps=("B",)),
        ]),
        barriers=dict(A=dict(group="race", members=["A", "B"]),
                      B=dict(group="race", members=["A", "B"])),
        delays=dict(A=delay, B=delay + 150),
        tasks=dict(
            A=dict(write_files={"shared.txt": "winner-A\n", "a_only.txt": "A\n"}),
            B=dict(write_files={"shared.txt": "loser-B\n", "b_only.txt": "B\n"}),
            C=dict(expect_files={"shared.txt": "winner-A\n", "a_only.txt": "A\n"},
                   write_files={"C.txt": "C-saw-A\n"}),
            D=dict(write_files={"D.txt": "D-should-wait\n"}),
        ),
    )
    with Env(binary, home, delay=delay, scenario=sc) as env:
        cid = env.send("conflicting branches")
        # Wait until C completes and applies, while D stays queued waiting on B's review!
        end = time.monotonic() + 20.0
        while time.monotonic() < end:
            if (env.repo / "C.txt").exists():
                time.sleep(0.15)
                break
            time.sleep(0.02)
        assert (env.repo / "C.txt").read_text() == "C-saw-A\n"
        st = env.snapshot(cid, metrics=True)
        assert [e["kind"] for e in st["events"]].count("conflict") == 1
        assert (env.repo / "shared.txt").read_text() == "winner-A\n"
        assert not (env.repo / "b_only.txt").exists()
        assert not (env.repo / "D.txt").exists()
        by_name = {t["spec"]["id"]: t for t in st["tasks"] if t["kind"] == "work"}
        assert by_name["C"]["status"] == "done"
        assert by_name["D"]["status"] == "queued"
        d_waits = st["metrics"]["tasks"][by_name["D"]["id"]]["waits"]
        assert "review" in d_waits, d_waits
        # B's conflicting worktree preserves B's work for user inspection.
        ws_b = [w for w in st["workspaces"] if w["task"] == by_name["B"]["id"]][0]
        assert ws_b["status"] == "review"
        assert (Path(ws_b["path"]) / "shared.txt").read_text() == "loser-B\n"
        assert (Path(ws_b["path"]) / "b_only.txt").read_text() == "B\n"
        # Cleanly stop the waiting run.
        rev, = env.db.execute("select revision from conversation where id=?", (cid,)).fetchone()
        run_id, = env.db.execute("select id from run where conversation=?", (cid,)).fetchone()
        env.req(op="stop", conversation=cid, run=run_id, conversationRevision=rev)
        assert env.wait_status(cid, targets=("stopped",)) == "stopped"
        return dict(cApplied=True, dHeldForReview=True, bWorktreePreserved=True)


def s18_resume_failure_recovery(binary, home, delay):
    """18. 세션 재사용 실패와 신규 세션 복구 (worker --resume refused & account change -> fresh brief)."""
    sc = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        reviews=[
            dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
            dict(complete="recovered"),
        ],
        tasks=dict(A=[
            dict(write_files={"A.txt": "v1\n"}, reply="completed\nv1"),
            dict(expect_files={"A.txt": "v1\n"}, write_files={"A.txt": "v2\n"}, reply="completed\nv2"),
        ]),
    )
    # 18a. CLI refuses --resume on round 2 -> recovers once to fresh session with brief
    sc_refused = dict(sc, refuse_resume="Claude")
    with Env(binary, home / "refused", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_refused) as env:
        cid = env.send("recover refused resume")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert len(env.trace("refused_resume")) == 1
        assert len(all_spans(st["metrics"], "recover")) == 1
        follows = [s for s in all_spans(st["metrics"], "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in follows] == [("brief", "refused")]
        assert st["metrics"]["fallbacks"] == []
        assert (env.repo / "A.txt").read_text() == "v2\n"

    # 18b. account changes between round 1 and round 2 -> recovers with fresh session
    sc_acct = dict(sc, account="user-one")
    with Env(binary, home / "account", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_acct) as env:
        cid = env.send("recover account switch")
        end = time.monotonic() + 15.0
        while time.monotonic() < end:
            if env.db.execute("select 1 from task where kind='work' and status='done'").fetchone():
                break
            time.sleep(0.01)
        env.set_scenario(dict(sc, account="user-two"))
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        rec = all_spans(st["metrics"], "recover")
        assert len(rec) == 1 and rec[0]["reason"] == "resume"
        assert (env.repo / "A.txt").read_text() == "v2\n"

    # 18c. Codex follow-up worker where thread/resume is refused -> recovers once to thread/start + brief!
    sc_codex = dict(
        plan=dict(parallel=3, tasks=[task_spec("B", role="b", paths=["B.txt"])]),
        reviews=[
            dict(parallel=3, tasks=[task_spec("B", role="b", paths=["B.txt"])]),
            dict(complete="codex recovered"),
        ],
        refuse_resume="Codex",
        tasks=dict(B=[
            dict(write_files={"B.txt": "v1\n"}, reply="completed\nv1"),
            dict(expect_files={"B.txt": "v1\n"}, write_files={"B.txt": "v2\n"}, reply="completed\nv2"),
        ]),
    )
    # Note: refuse_resume="Codex" would also refuse lead's review resume on Codex, so use Claude as lead!
    claude_lead = dict(agent="Claude", model="fixture", effort="")
    with Env(binary, home / "codex_refused", delay=delay,
             settings_overrides=dict(isolate=False, main=claude_lead), scenario=sc_codex) as env:
        cid = env.send("recover codex refused resume")
        assert env.wait_status(cid) == "done"
        st = env.snapshot(cid, metrics=True)
        assert len(env.trace("refused_resume")) >= 1
        rec = all_spans(st["metrics"], "recover")
        assert len(rec) == 1 and rec[0]["agent"] == "Codex" and rec[0]["reason"] == "resume", rec
        follows = [s for s in all_spans(st["metrics"], "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in follows] == [("brief", "refused")], follows
        assert (env.repo / "B.txt").read_text() == "v2\n"

    return dict(refusedRecovered=True, accountSwitchRecovered=True, codexResumeRecovered=True)


def s19_abnormal_termination_recovery(binary, home, delay):
    """19. 프로세스 비정상 종료·복구 (SIGKILL worker mid-work + CLI os._exit mid-prompt, no replay)."""
    # 19a. SIGKILL worker mid-isolated-work -> fails cleanly, repo untouched, next request succeeds!
    sc_kill = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        gates=dict(A=dict(name="killMe", before_write={"A.txt": "half-written\n"})),
        tasks=dict(A=dict(reply="completed\nok")),
    )
    with Env(binary, home / "kill", delay=delay, scenario=sc_kill) as env:
        cid = env.send("will be killed")
        env.wait_file("ready_killMe")
        # Find worker child of manager and SIGKILL it.
        found = subprocess.run(["/usr/bin/pgrep", "-P", str(env.manager.pid)], capture_output=True, text=True)
        pids = [int(x) for x in found.stdout.split()]
        assert len(pids) >= 1
        for pid in pids:
            os.kill(pid, signal.SIGKILL)
        assert env.wait_status(cid, targets=("failed",)) == "failed"
        assert not (env.repo / "A.txt").exists()
        # Next request in same conversation recovers and succeeds!
        env.set_scenario(dict(plan=dict(direct=True)))
        cid2 = env.send("recover after kill", conversation=cid)
        assert cid2 == cid and env.wait_status(cid) == "done"

    # 19b. CLI dies mid-prompt -> no replay (effect written once), next request succeeds!
    sc_die = dict(
        plan=dict(parallel=3, tasks=[task_spec("A", role="a", paths=["A.txt"])]),
        die_task="A",
        tasks=dict(A=dict(reply="completed\nok")),
    )
    with Env(binary, home / "die", delay=delay, settings_overrides=dict(isolate=False), scenario=sc_die) as env:
        cid = env.send("cli dies mid-prompt")
        assert env.wait_status(cid) == "failed"
        assert (env.repo / "effect").read_text() == "A"
        assert len([c for c in env.trace("call") if c["task_id"] == "A"]) == 1
        env.set_scenario(dict(plan=dict(direct=True)))
        env.send("recover after die", conversation=cid)
        assert env.wait_status(cid) == "done"

    return dict(sigkillRecovered=True, cliCrashNoReplay=True)


LEGACY_SCHEMA = """
CREATE TABLE project(
  id TEXT PRIMARY KEY, name TEXT, path TEXT UNIQUE, settings TEXT,
  revision INTEGER DEFAULT 0, generation TEXT DEFAULT '', server TEXT DEFAULT '',
  heartbeat REAL DEFAULT 0, mux TEXT);
CREATE TABLE conversation(
  id TEXT PRIMARY KEY, project TEXT REFERENCES project, name TEXT, orchestrate INTEGER,
  archived INTEGER DEFAULT 0, revision INTEGER DEFAULT 0, sessions TEXT DEFAULT '{}');
CREATE TABLE run(
  id TEXT PRIMARY KEY, conversation TEXT REFERENCES conversation ON DELETE CASCADE,
  goal TEXT, settings TEXT, status TEXT, parallel INTEGER DEFAULT 3, round INTEGER DEFAULT 0);
CREATE UNIQUE INDEX single_turn ON run(conversation)
  WHERE status IN ('running','waiting','stopping');
CREATE TABLE task(
  id TEXT PRIMARY KEY, run TEXT REFERENCES run ON DELETE CASCADE, round INTEGER, kind TEXT,
  spec TEXT, profile TEXT, status TEXT, result TEXT DEFAULT '', provider TEXT DEFAULT '',
  cwd TEXT DEFAULT '', writer INTEGER DEFAULT 1, token TEXT DEFAULT '', heartbeat REAL DEFAULT 0,
  files TEXT DEFAULT '[]', error TEXT DEFAULT '');
CREATE TABLE agent_profile(
  project TEXT REFERENCES project, agent TEXT, details TEXT, PRIMARY KEY(project,agent));
CREATE TABLE approval(
  id TEXT PRIMARY KEY, run TEXT REFERENCES run ON DELETE CASCADE, task TEXT,
  kind TEXT, body TEXT, answer TEXT, revision INTEGER DEFAULT 0);
CREATE TABLE workspace(
  id TEXT PRIMARY KEY, task TEXT UNIQUE REFERENCES task ON DELETE CASCADE,
  source TEXT, path TEXT UNIQUE, base TEXT, digest TEXT DEFAULT '', status TEXT, admin TEXT DEFAULT '');
CREATE TABLE event(
  seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation TEXT REFERENCES conversation ON DELETE CASCADE,
  task TEXT, kind TEXT, body TEXT);
CREATE TABLE request(id TEXT PRIMARY KEY, fingerprint TEXT, result TEXT);
CREATE TABLE maintenance(agent TEXT PRIMARY KEY, token TEXT, started REAL);
CREATE TABLE applied(source TEXT PRIMARY KEY, base TEXT, digest TEXT);
CREATE TABLE quota(
  agent TEXT PRIMARY KEY, limits TEXT DEFAULT '[]', sampled REAL DEFAULT 0, tried REAL DEFAULT 0,
  blocked TEXT DEFAULT '{}');
CREATE TABLE spend(
  task TEXT, agent TEXT, model TEXT, conversation TEXT, time REAL,
  input INTEGER, cached INTEGER, output INTEGER, PRIMARY KEY(task,agent,model));
CREATE TABLE aside(
  id TEXT PRIMARY KEY, conversation TEXT REFERENCES conversation ON DELETE CASCADE, question INTEGER,
  profile TEXT, status TEXT DEFAULT 'queued', token TEXT DEFAULT '', heartbeat REAL DEFAULT 0);
"""


def s20_legacy_data_compat(binary, home, delay):
    """20. 기존 작업 데이터 호환성 (pre-optimization v1 DB migrates, legacy workspace applies, new run works)."""
    env = Env(binary, home, delay=delay, scenario=dict(plan=dict(direct=True)))
    db_path = env.home / ".local/share/dgl-vibe/v1/vibe.sqlite"
    db_path.parent.mkdir(parents=True, exist_ok=True)
    # Create a real legacy worktree under trees/<wid> editing legacy.txt!
    wid = "a" * 32
    trees_dir = env.home / ".local/share/dgl-vibe/v1/trees"
    trees_dir.mkdir(parents=True, exist_ok=True)
    wt_path = trees_dir / wid
    head = env.git_cmd("rev-parse", "HEAD").strip()
    subprocess.run([env.git, "-C", str(env.repo), "worktree", "add", "-q", "--detach", str(wt_path), head],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    admin = run_git(wt_path, "rev-parse", "--absolute-git-dir").strip()
    (wt_path / "legacy.txt").write_text("from-old-runner\n")
    # Compute the exact diff digest matching `git diff --cached --binary --no-renames --no-ext-diff base -- .`.
    tmp_idx = env.home / "legacy.idx"
    idx_env = dict(os.environ, GIT_INDEX_FILE=str(tmp_idx))
    subprocess.run([env.git, "-C", str(wt_path), "read-tree", head], check=True, env=idx_env)
    subprocess.run([env.git, "-C", str(wt_path), "add", "-A", "--", "."], check=True, env=idx_env)
    patch = subprocess.check_output(
        [env.git, "-C", str(wt_path), "diff", "--cached", "--no-ext-diff", "--no-textconv",
         "--no-renames", "--binary", head, "--", "."],
        env=idx_env,
    )
    patch_digest = hashlib.sha256(patch).hexdigest()

    # Build legacy DB with NO timing tables and NO new columns.
    legacy = sqlite3.connect(db_path)
    legacy.executescript(LEGACY_SCHEMA)
    profiles = [dict(agent=a, model="fixture", effort="") for a in ("Codex", "Claude", "Grok")]
    settings = dict(main=profiles[0], roles=dict(a=profiles[1], b=profiles[0], c=profiles[2]),
                    orchestrate=True, discuss=True, autoApply=True, autoPlan=True,
                    isolate=True, native=False, fallback=[])
    legacy.execute(
        "insert into project(id,name,path,settings,mux,generation,heartbeat,server) values(?,?,?,?,?,?,?,?)",
        (bench.KEY, "mock", str(env.repo), json.dumps(settings), env.mux, bench.GEN, time.time(), "$1:1"),
    )
    for p in profiles:
        legacy.execute("insert into agent_profile values(?,?,?)",
                       (bench.KEY, p["agent"], json.dumps(dict(active=True, login=True, models=dict(fixture=[])))))
        legacy.execute("insert into quota(agent,tried) values(?,?)", (p["agent"], time.time()))
    cid = "c" * 32
    old_run = "r" * 32
    old_task = "t" * 32
    legacy.execute("insert into conversation(id,project,name,orchestrate) values(?,?,?,?)",
                   (cid, bench.KEY, "legacy chat", 2))
    legacy.execute("insert into run(id,conversation,goal,settings,status,round) values(?,?,?,?,?,?)",
                   (old_run, cid, "old goal", json.dumps(settings), "done", 1))
    legacy.execute(
        "insert into task(id,run,round,kind,spec,profile,status,result,cwd) values(?,?,?,?,?,?,?,?,?)",
        (old_task, old_run, 1, "work", json.dumps(task_spec("L", paths=["legacy.txt"])),
         json.dumps(profiles[1]), "done", "old report", str(wt_path)),
    )
    legacy.execute(
        "insert into workspace(id,task,source,path,base,digest,status,admin) values(?,?,?,?,?,?,?,?)",
        (wid, old_task, str(env.repo), str(wt_path), head, patch_digest, "review", admin),
    )
    legacy.execute("insert into event(conversation,task,kind,body) values(?,?,?,?)",
                   (cid, "", "user", "old prompt"))
    legacy.execute("insert into event(conversation,task,kind,body) values(?,?,?,?)",
                   (cid, old_task, "assistant", "old answer"))
    legacy.execute("insert into request(id,fingerprint,result) values(?,?,?)",
                   ("d" * 32, "old-hash", '{"ok":true}'))
    legacy.commit()
    legacy.close()

    # Boot the new runner against the legacy DB!
    with env.start(seed_db=False):
        plain = env.snapshot(cid, metrics=False)
        with_m = env.snapshot(cid, metrics=True)
        assert "metrics" not in plain
        assert with_m.pop("metrics") is None
        assert plain == with_m
        assert [e["body"] for e in plain["events"]] == ["old prompt", "old answer"]
        assert plain["tasks"][0]["id"] == old_task
        assert env.db.execute("select fingerprint from request where id=?", ("d" * 32,)).fetchone()[0] == "old-hash"

        # Apply the legacy workspace row (empty head/owner/pending) cleanly!
        env.req(op="apply", conversation=cid, workspace=wid, digest=patch_digest, confirmed=True)
        assert (env.repo / "legacy.txt").read_text() == "from-old-runner\n"

        # Send a new request in the same legacy conversation and verify metrics v1!
        env.send("new request in legacy chat", conversation=cid)
        assert env.wait_status(cid) == "done"
        after = env.snapshot(cid, metrics=True)
        assert after["metrics"]["version"] == 1 and after["metrics"]["complete"] is True
        assert after["events"][0]["body"] == "old prompt"
        return dict(migrated=True, legacyWorkspaceApplied=True, newRunMetricsV1=True)


SCENARIOS = [
    ("01", "단일 작업 직접 수행", s01_direct_and_answer),
    ("02", "독립 개발자 3명 병렬 구현", s02_parallel_3_devs),
    ("03", "동일 파일 쓰기", s03_same_file_write),
    ("04", "서로 다른 파일 쓰기", s04_different_files_write),
    ("05", "공통 선행 결과 이후 병렬 작업", s05_common_prereq_parallel),
    ("06", "다중 선행 결과 통합", s06_multi_prereq_integration),
    ("07", "dirty Git 격리", s07_dirty_git_isolation),
    ("08", "autoApply 이후 병렬 작업", s08_after_autoapply_parallel),
    ("09", "독립 읽기 검토", s09_independent_read_review),
    ("10", "읽기 보장이 없는 CLI 검토", s10_unreliable_read_cli),
    ("11", "리뷰 후 원 담당자 재투입", s11_followup_original_author),
    ("12", "1차·2차 토론", s12_discussion_turns),
    ("13", "provider 연결 실패", s13_provider_failure),
    ("14", "할당량 소진과 fallback", s14_quota_fallback),
    ("15", "취소·재시작", s15_cancel_and_restart),
    ("16", "사용자 동시 편집", s16_user_concurrent_edit),
    ("17", "동시 작업 충돌", s17_concurrent_task_conflict),
    ("18", "세션 재사용 실패와 신규 세션 복구", s18_resume_failure_recovery),
    ("19", "프로세스 비정상 종료·복구", s19_abnormal_termination_recovery),
    ("20", "기존 작업 데이터 호환성", s20_legacy_data_compat),
]


def run_one(binary, fn, delay):
    with tempfile.TemporaryDirectory() as temp:
        return fn(binary.resolve(), Path(temp).resolve(), delay)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--only", choices=[fn.__name__ for _, _, fn in SCENARIOS])
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--delay", type=int, default=60)
    args = parser.parse_args()
    chosen = [item for item in SCENARIOS if args.only in (None, item[2].__name__)]
    failed = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        futs = [(num, label, fn, pool.submit(run_one, args.binary, fn, args.delay)) for num, label, fn in chosen]
        for num, label, fn, fut in futs:
            try:
                info = fut.result()
                print(f"[{num}] PASS {fn.__name__} ({label}) {json.dumps(info, ensure_ascii=False)}", flush=True)
            except Exception as exc:
                failed += 1
                print(f"[{num}] FAIL {fn.__name__} ({label}) {type(exc).__name__}: {exc}", flush=True)
    print(f"SUMMARY: {len(chosen) - failed}/{len(chosen)} passed, {failed} failed", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
