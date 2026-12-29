"""Offline checks and timing of CLI starts and sessions across several requests.

    python3 -I crates/dgl-vibe/src/jobs/worker/lifecycle.py target/debug/dgl-vibe
    python3 -I crates/dgl-vibe/src/jobs/worker/lifecycle.py <old runner> --baseline --only repeat

Uses the runner, manager, store and scheduler of tests/benchmark.py with its mock CLIs.
No account, model, Git repository or real CLI takes part.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import signal
import sqlite3
from statistics import median
import subprocess
import sys
import tempfile
import time

TESTS = Path(__file__).resolve().parents[3] / "tests"
sys.dont_write_bytecode = True
sys.path.insert(0, str(TESTS))
import benchmark as bench  # noqa: E402

# Placed before the mock's own main part. `home/state` changes a running host.
OVERRIDES = '''
def state():
    path = home / "state"
    return json.loads(path.read_text()) if path.exists() else {}


inner = codex
def codex(m):
    if "sandbox" in m.get("params", {}):
        log("thread", sandbox=m["params"]["sandbox"])
    inner(m)


def turns(kind, who):
    rows = [json.loads(r) for r in (home / "trace").read_text().splitlines()]
    return sum(r["kind"] == kind and r["agent"] == who for r in rows)


def plan():
    return dict(direct=True) if case == "repeat" else dict(tasks=[task("A")])


original = reply
def reply(prompt):
    log("prompt", text=prompt, args=sys.argv[2:])
    if state().get("die") == agent and prompt.startswith(("You", "Do not", "This", "The task")) and '"task":' in prompt:
        spec = json.loads(prompt.splitlines()[-1])["task"]
        (Path.cwd() / "effect").open("a").write(spec["id"])
        os._exit(1)
    data = json.loads(prompt.splitlines()[-1]) if prompt.endswith("}") else {}
    if data.get("phase") == "review" and case != "repeat" and turns("work", "Codex") == 0:
        log("work")
        original(prompt)
        return json.dumps(dict(tasks=[task("A", read=case == "review")]))
    return original(prompt)
'''
MAIN = '''
if sys.argv[2:3] == ["auth"]:
    log("auth")
    send(loggedIn=state().get("login", True), email=state().get("account", "me"))
    sys.exit()
if state().get("hang") == agent:
    log("hang")
    time.sleep(10)
if state().get("no-resume") == agent and "--resume" in sys.argv:
    log("refused")
    sys.exit(1)
'''


class Host:
    def __init__(self, binary, home, case, **settings):
        self.home, self.case = home, case
        self.env, self.mux = bench.install(home, "followup" if case != "repeat" else "direct")
        self.env["CASE"] = case
        source = (home / "provider.py").read_text()
        head, tail = source.split("agent = sys.argv[1]\n")
        setup, rest = tail.split('if sys.argv[2:3] == ["auth"]:\n    send(loggedIn=True)\n    sys.exit()\n')
        (home / "provider.py").write_text(head + OVERRIDES + "agent = sys.argv[1]\n" + setup + MAIN + rest)
        (home / ".codex").mkdir()
        (home / ".codex/auth.json").write_text("{}")
        # The benchmark's session IDs are constant, which is enough: one session per CLI.
        self.server = subprocess.Popen([binary, "serve", self.mux, self.mux], cwd=home, env=self.env,
                                       text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        assert json.loads(self.server.stdout.readline().strip())["installed"]
        self.db = sqlite3.connect(home / ".local/share/dgl-vibe/v1/vibe.sqlite")
        bench.setup(self.db, home, self.mux, "direct")
        stored = json.loads(self.db.execute("select settings from project").fetchone()[0])
        self.db.execute("update project set settings=?", (json.dumps(dict(stored, **settings)),))
        self.db.commit()
        self.manager = subprocess.Popen([binary, "manage", bench.KEY, bench.GEN, self.env["DGL_VIBE_PYTHON"]],
                                        cwd=home, env=self.env)
        self.sent = 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.manager.terminate()
        self.manager.wait()
        self.server.stdin.close()
        self.server.wait()
        self.server.stdout.close()
        self.db.close()

    def state(self, **fields):
        (self.home / "state").write_text(json.dumps(fields))

    def trace(self, kind=None):
        path = self.home / "trace"
        rows = [json.loads(r) for r in path.read_text().splitlines()] if path.exists() else []
        return [r for r in rows if kind in (None, r["kind"])]

    def send(self, conversation=""):
        self.sent += 1
        value, = self.db.execute("select revision from project").fetchone()
        revision = dict(projectRevision=value)
        if conversation:
            value, = self.db.execute("select revision from conversation where id=?", (conversation,)).fetchone()
            revision = dict(conversationRevision=value)
        state = bench.request(self.server, op="send", id=f"{self.sent:032x}", text="goal",
                              conversation=conversation, **revision)
        return state["conversation"]

    def wait(self, conversation):
        end = time.monotonic() + 25
        while True:
            status, = self.db.execute("select status from run where conversation=? order by rowid desc limit 1",
                                      (conversation,)).fetchone()
            if status in ("done", "failed"):
                break
            assert time.monotonic() < end and self.manager.poll() is None, (self.case, status)
            time.sleep(0.01)
        return bench.request(self.server, op="snapshot", conversation=conversation, metrics=True)

    def turn(self, conversation=""):
        """One request: its state and only the CLI activity that belongs to it."""
        before = len(self.trace())
        conversation = self.send(conversation)
        state = self.wait(conversation)
        time.sleep(0.05)
        return conversation, state, self.trace()[before:]


def count(rows, kind, agent=None):
    return sum(r["kind"] == kind and agent in (None, r["agent"]) for r in rows)


def spans(state, kind):
    return [s for t in state["metrics"]["tasks"].values() for s in t["spans"] or [] if s["kind"] == kind]


def sources(state):
    return {s["agent"]: s["source"] for s in spans(state, "checked")}


def wall(state):
    seq = max(e["seq"] for e in state["events"] if e["kind"] == "user")
    rows = [e for e in state["events"] if e["seq"] >= seq]
    return (rows[-1]["time"] - rows[0]["time"]) * 1000


def repeat(binary, home, baseline):
    """The same chat three times: what every further request costs."""
    with Host(binary, home, "repeat") as host:
        result, chat = [], ""
        for _ in range(3):
            chat, state, rows = host.turn(chat)
            assert state["status"] == "done"
            result.append(dict(wall=round(wall(state)), starts=count(rows, "start"), auth=count(rows, "auth"),
                               taskMs=round(state["metrics"]["execution"]["sumMs"])))
            if not baseline:
                assert sources(state)["Claude"] == ("new" if len(result) == 1 else "cached")
                assert sources(state)["Grok"] == "new"
        return result


def changes(binary, home, _):
    """Every change behind a saved check ends it."""
    with Host(binary, home, "repeat") as host:
        chat, state, _ = host.turn()
        assert sources(state)["Claude"] == "new"

        def check(expected, starts):
            _, state, rows = host.turn(chat)
            assert state["status"] == "done"
            assert (sources(state).get("Claude"), count(rows, "start", "Claude")) == (expected, starts), (expected, state["events"][-4:])
            return state

        check("cached", 0)
        host.state(account="other")
        check("new", 1)
        check("cached", 0)
        cli = host.home / "bin/claude"
        text = cli.read_text()
        cli.unlink()
        cli.write_text(text)
        cli.chmod(0o700)
        check("new", 1)
        (host.home / ".claude").mkdir()
        (host.home / ".claude/settings.json").write_text("{}")
        check("new", 1)
        check("cached", 0)
        host.db.execute("update agent_profile set details=json_set(details,'$.version','next') where agent='Claude'")
        host.db.commit()
        check("new", 1)
        host.state(login=False)
        state = check("failed", 0)
        left = [json.loads(e["body"]) for e in state["events"] if e["kind"] == "fallback"]
        assert left[-1] == dict({"from": "Claude"}, role="a", reason="login"), left
        # Recorded as signed out, so the next request does not even ask.
        _, state, rows = host.turn(chat)
        assert "Claude" not in sources(state) and not count(rows, "auth")


def codex_role(binary, home, _):
    """As a role Codex reuses only a provable file-based login."""
    main = dict(agent="Claude", model="fixture", effort="")
    with Host(binary, home, "repeat", main=main) as host:
        chat = ""

        def check(expected):
            nonlocal chat
            chat, state, rows = host.turn(chat)
            assert state["status"] == "done"
            assert sources(state)["Codex"] == expected, sources(state)
            assert count(rows, "start", "Codex") == int(expected == "new")

        check("new")
        check("cached")
        (home / ".codex/auth.json").write_text('{"changed":true}')
        check("new")
        check("cached")
        folder = home / "fixture/.codex"
        folder.mkdir()
        (folder / "config.toml").write_text('cli_auth_credentials_store = "keyring"')
        check("new")
        check("new")


def direct(binary, home, _):
    """The plan only reads. The answer is a new process that asks for its own permissions."""
    with Host(binary, home, "repeat") as host:
        _, state, rows = host.turn()
        threads = [r for r in rows if r["kind"] == "thread"]
        assert [r["sandbox"] for r in threads] == ["read-only", "workspace-write"], threads
        assert threads[0]["pid"] != threads[1]["pid"] and state["metrics"]["resumes"] == 1


def until(host, kind):
    end = time.monotonic() + 20
    while not host.trace(kind):
        assert time.monotonic() < end, kind
        time.sleep(0.01)


def stopped(binary, home, _):
    """Stopping a request ends a check that is still running."""
    with Host(binary, home, "repeat") as host:
        host.state(hang="Claude")
        chat = host.send()
        until(host, "hang")
        revision, = host.db.execute("select revision from conversation").fetchone()
        run, = host.db.execute("select id from run").fetchone()
        begin = time.monotonic()
        bench.request(host.server, op="stop", id="f" * 32, run=run, conversation=chat,
                      conversationRevision=revision)
        while host.db.execute("select status from run").fetchone()[0] != "stopped":
            assert time.monotonic() - begin < 10
            time.sleep(0.01)
        host.state()
        _, state, _ = host.turn(chat)
        assert state["status"] == "done" and sources(state)["Claude"] == "new"


def killed(binary, home, _):
    """A worker that dies during a check leaves neither a lock nor evidence."""
    with Host(binary, home, "repeat") as host:
        host.state(hang="Claude")
        chat = host.send()
        until(host, "hang")
        # Only this check's own manager has this worker.
        found = subprocess.run(["/usr/bin/pgrep", "-P", str(host.manager.pid)], capture_output=True, text=True)
        worker, = map(int, found.stdout.split())
        os.kill(worker, signal.SIGKILL)
        assert host.wait(chat)["status"] == "failed"
        host.state()
        begin = time.monotonic()
        _, state, _ = host.turn(chat)
        assert state["status"] == "done" and sources(state)["Claude"] == "new"
        assert time.monotonic() - begin < 10


def shared(binary, home, _):
    """Two chats that plan at the same time ask each CLI once."""
    with Host(binary, home, "repeat") as host:
        chats = [host.send(), host.send()]
        found = sorted(sources(host.wait(c))["Claude"] for c in chats)
        assert found[0] in ("cached", "new") and found.count("new") == 1, found
        assert count(host.trace(), "start", "Claude") == 1


def work(host):
    _, state, rows = host.turn()
    prompts = [r for r in rows if r["kind"] == "prompt" and '"task":' in r["text"]]
    return state, prompts, rows


def session(binary, home, _):
    """The same worker continues its own work in the same folder."""
    with Host(binary, home, "continue", isolate=False) as host:
        state, (first, second), rows = work(host)
        assert state["status"] == "done", state["events"]
        assert "--resume" not in first["args"]
        assert second["args"][second["args"].index("--resume") + 1] == "s"
        assert second["text"].startswith("This continues your own earlier task")
        start = [s for s in spans(state, "prompt") if s.get("follow")]
        assert [(s["follow"], s["why"]) for s in start] == [("session", "")]
        assert first["pid"] != second["pid"]
        return dict(resumes=state["metrics"]["resumes"], bytes=[len(first["text"]), len(second["text"])])


def brief(binary, home, _):
    """In a copy of its own the follow-up gets a brief instead."""
    with Host(binary, home, "continue") as host:
        state, (first, second), _ = work(host)
        assert state["status"] == "done", state["events"]
        assert "--resume" not in second["args"]
        assert second["text"].startswith("The task below follows up") and "A.txt" in second["text"]
        assert [s["why"] for s in spans(state, "prompt") if s.get("follow")] == ["unknown"]


def review(binary, home, _):
    """A reading task of the same name and role never sees the author's session."""
    with Host(binary, home, "review", isolate=False) as host:
        state, (first, second), _ = work(host)
        assert state["status"] == "done", state["events"]
        assert "--resume" not in second["args"] and second["text"].startswith("Do not delegate")
        assert not [s for s in spans(state, "prompt") if s.get("follow")]


def refused(binary, home, _):
    """A session that cannot be opened is replaced once, before anything is sent."""
    with Host(binary, home, "continue", isolate=False) as host:
        host.state(**{"no-resume": "Claude"})
        state, prompts, rows = work(host)
        assert state["status"] == "done" and count(rows, "refused") == 1
        assert len(prompts) == 2 and prompts[1]["text"].startswith("The task below follows up")
        assert len(spans(state, "recover")) == 1
        assert [s["why"] for s in spans(state, "prompt") if s.get("follow")] == ["refused"]
        assert not [e for e in state["events"] if e["kind"] == "fallback"]


def edited(binary, home, _):
    """The user changed the worker's file between the rounds."""
    with Host(binary, home, "continue", isolate=False) as host:
        chat = host.send()
        end = time.monotonic() + 20
        while not host.db.execute("select 1 from task where kind='work' and status='done'").fetchone():
            assert time.monotonic() < end
            time.sleep(0.005)
        (host.home / "fixture/A.txt").write_text("by the user")
        state = host.wait(chat)
        found = [s["why"] for s in spans(state, "prompt") if s.get("follow")]
        assert found == ["changed"], (found, state["events"])
        # The lead learns that the report is about an older state.
        asked = [json.loads(r["text"].splitlines()[-1]) for r in host.trace("prompt") if '"phase":"review"' in r["text"]]
        assert asked[0]["reports"][0]["later"] == ["A.txt"], asked[0]


def account(binary, home, _):
    """Another login between the rounds. The old session is not sent to it."""
    with Host(binary, home, "continue", isolate=False) as host:
        chat = host.send()
        end = time.monotonic() + 20
        while not host.db.execute("select 1 from task where kind='work' and status='done'").fetchone():
            assert time.monotonic() < end
            time.sleep(0.005)
        host.state(account="other")
        state = host.wait(chat)
        assert state["status"] == "done"
        assert [s["why"] for s in spans(state, "prompt") if s.get("follow")] == ["refused"]
        assert [s["reason"] for s in spans(state, "recover")] == ["resume"]
        assert count(host.trace(), "resume", "Claude") == 0


def died(binary, home, _):
    """A CLI that ends in the middle of its work is not asked again."""
    with Host(binary, home, "continue", isolate=False) as host:
        host.state(die="Claude")
        state, prompts, _ = work(host)
        assert state["status"] == "failed" and len(prompts) == 1
        assert (host.home / "fixture/effect").read_text() == "A"
        kept, = host.db.execute("select sessions from conversation").fetchone()
        assert "work" not in json.loads(kept)


CHECKS = [changes, codex_role, direct, stopped, killed, shared, session, brief, review, refused, edited, account, died]


def run(check, args):
    with tempfile.TemporaryDirectory() as temp:
        return check(args.binary.resolve(), Path(temp).resolve(), args.baseline)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--only", choices=["repeat"] + [c.__name__ for c in CHECKS])
    parser.add_argument("--baseline", action="store_true", help="a runner without these features, for `repeat`")
    args = parser.parse_args()
    failed = False
    if args.only != "repeat":
        # Behavior does not depend on timing. Each check has its own home and store.
        with ThreadPoolExecutor(3) as pool:
            chosen = [c for c in CHECKS if args.only in (None, c.__name__)]
            for check, result in [(c, pool.submit(run, c, args)) for c in chosen]:
                try:
                    print(check.__name__, "ok", result.result() or "", flush=True)
                except Exception as e:
                    failed = True
                    print(check.__name__, "FAILED", type(e).__name__, e, flush=True)
    if args.only in (None, "repeat"):
        samples = [run(repeat, args) for _ in range(args.repeat)]
        for i, request in enumerate(zip(*samples), 1):
            print("request", i, {k: median(s[k] for s in request) for k in request[0]}, flush=True)
    sys.exit(failed)
