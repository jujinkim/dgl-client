"""Offline stdio peers. Only the fixed mock plan determines file names and output."""
import json
import os
from pathlib import Path
import sys
import time


def send(**message):
    print(json.dumps(message), flush=True)


def log(kind, **fields):
    with (home / "trace").open("a") as out:
        out.write(json.dumps(dict(kind=kind, agent=agent, pid=os.getpid(),
                                  time=time.time_ns(), **fields)) + "\n")


def task(name, deps="", read=False, path=None):
    return dict(id=name, goal=name, done="check", depends=list(deps),
                paths=[(path or name) + ".txt"], access="read" if read else "write",
                role="a" if name in "ACE" else "b")


def plan():
    if case in ("direct", "failure", "fallback"):
        return dict(direct=True)
    if case == "answer":
        return dict(complete="ok")
    if case in ("discussion", "agreement"):
        options = dict(options=["Tabs", "Panes"]) if case == "agreement" else {}
        return dict(discuss=dict(topic="mock", roles=["a", "b"], turns=2, **options))
    if case == "blocked":
        return dict(tasks=[task("A"), task("B", "A"), task("C", "B"), task("D")])
    if case == "graph":
        return dict(tasks=[task("A"), *[task(k, "A") for k in "BCD"], task("E", "BCD")])
    if case == "read-review":
        return dict(tasks=[task("A"), task("B", "A", True)])
    if case == "followup":
        return dict(tasks=[task("A")])
    if case == "independent":
        return dict(tasks=[task(k, read=True) for k in "ABC"])
    return dict(parallel=1 if case == "after-apply" else 3,
                tasks=[task("A"), task("B", path="A" if case == "same" else "B")])


def reply(prompt):
    data = json.loads(prompt.splitlines()[-1]) if prompt.endswith("}") else {}
    log("call", size=len(prompt.encode()), data=json.dumps(data))
    # Only the regression test synchronizes these peers. Timing benchmarks keep
    # their original delays, even when starting the next worktree takes longer.
    if os.environ.get("SYNC_GRAPH"):
        name = data.get("task", {}).get("id")
        if name in ("B", "C", "D"):
            (home / f"ready-{name}").touch()
            deadline = time.monotonic() + 10
            while not all((home / f"ready-{peer}").exists() for peer in "BCD"):
                if time.monotonic() >= deadline:
                    raise TimeoutError(f"{name} waited for parallel work on B, C and D")
                time.sleep(0.01)
    time.sleep(int(os.environ.get("DELAY", 60)) / 1000)
    if data.get("phase") == "plan":
        result = json.dumps(plan())
    elif data.get("phase") == "review":
        first = data["reports"][0]
        # Older runners send the whole specification as a string.
        name = first.get("id") or json.loads(first.get("spec", "{}")).get("id")
        again = case == "followup" and name == "A"
        result = json.dumps(dict(tasks=[task("B")]) if again else dict(complete="ok"))
    else:
        spec = data.get("task", {})
        result = "Tabs" if "options" in data else "ok"
        if case == "blocked" and spec.get("id") == "A":
            result = "blocked\nmissing"
        elif spec.get("access") == "write" and case != "blocked":
            Path(spec["paths"][0]).write_text(spec["id"])
    log("end")
    return result


def codex(m):
    method = m["method"]
    if method == "initialized":
        return
    if method == "turn/start":
        send(id=m["id"], result=dict(turn=dict(id="t")))
        scope = dict(threadId="s", turnId="t")
        answer = reply(m["params"]["input"][0]["text"])
        if case in ("failure", "fallback"):
            info = "usageLimitExceeded" if case == "fallback" else "unknown"
            turn = dict(status="failed", id="t", error=dict(codexErrorInfo=info))
        else:
            counts = dict(inputTokens=10, cachedInputTokens=2, outputTokens=3)
            send(method="thread/tokenUsage/updated",
                 params=dict(**scope, tokenUsage=dict(total=counts, last=counts)))
            send(method="item/completed", params=dict(**scope, item=dict(
                type="agentMessage", phase="final_answer", text=answer)))
            turn = dict(status="completed", id="t")
        send(method="turn/completed", params=dict(**scope, turn=turn))
        return
    if method == "thread/resume":
        log("resume")
    hook = dict(enabled=True, trustStatus="trusted", handlerType="command",
                eventName="start", command="fixture")
    thread = dict(thread=dict(id="s"), sandbox=dict(type="readOnly"),
                  approvalsReviewer="auto_review", approvalPolicy="on-request")
    send(id=m["id"], result={
        "initialize": {}, "account/read": dict(account=dict(type="mock")),
        "account/rateLimits/read": {}, "hooks/list": dict(data=[dict(hooks=[hook])]),
        "model/list": dict(data=[dict(model="fixture")]),
        "thread/start": thread, "thread/resume": thread,
    }[method])


def claude(m):
    if m["type"] == "control_request":
        send(type="control_response", response=dict(
            request_id=m["request_id"], subtype="success",
            response=dict(models=[dict(value="fixture")])))
    else:
        send(type="result", subtype="success", session_id="s",
             result=reply(m["message"]["content"]),
             usage=dict(input_tokens=8, cache_read_input_tokens=2, output_tokens=3))


def grok(m):
    # A second distinct non-lead provider in the role set, probed only.
    send(jsonrpc="2.0", id=m["id"], result={
        "initialize": dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)),
        "session/new": dict(sessionId="s", models=dict(availableModels=[dict(modelId="fixture")])),
    }[m["method"]])


agent = sys.argv[1]
case = os.environ["CASE"]
home = Path.home()
if sys.argv[2:3] == ["auth"]:
    send(loggedIn=True)
    sys.exit()
log("start")
if "--resume" in sys.argv:
    log("resume")
proof = home / ".local/share/dgl-vibe/v1/probes" / os.environ["DGL_VIBE_CHALLENGE"]
proof.write_text(agent + ":active")
for line in sys.stdin:
    {"Codex": codex, "Claude": claude, "Grok": grok}[agent](json.loads(line))
