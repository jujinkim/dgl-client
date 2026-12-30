"""Developer-only retention for this primary checkout's local DGL Vibe copies."""
from contextlib import closing, ExitStack
from dataclasses import dataclass
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import time

from rust_cache import (GRACE_SECONDS, LOCKS, PARTS, Inventory, Keep, cargo_idle, directory, inventory,
                        local_dir, require, tagged)
from vibe_worktree_git import MainHistory, git, linked_checkout, prove, registered, remove


# Mirror the latest-run selection in host/snapshot.rs. A completed sibling may
# still have a pending integration. Re-read the whole decision after slow work.
WORKSPACES = """
SELECT w.id, w.task, w.source, w.path, w.base, w.head, w.admin, w.status, w.pending, w.digest, w.owner,
       t.kind, t.status task_status, t.cwd, t.files, t.run, r.status run_status,
       p.path project_path, r.conversation, tt.finished, rt.ended,
       r.rowid=(SELECT max(rowid) FROM run WHERE conversation=r.conversation) visible,
       EXISTS(SELECT 1 FROM approval a WHERE a.run=r.id AND a.answer IS NULL)
       OR EXISTS(SELECT 1 FROM task s LEFT JOIN workspace sw ON sw.task=s.id WHERE s.run=r.id
                  AND (coalesce(s.status,'') NOT IN ('done','failed','stopped') OR sw.pending<>0)) unsettled,
       EXISTS(SELECT 1 FROM task s WHERE s.id<>w.task AND
              (instr(s.cwd,w.id) OR instr(s.spec,w.id) OR instr(s.result,w.id) OR instr(s.basis,w.id)))
       OR EXISTS(SELECT 1 FROM workspace v WHERE v.id<>w.id AND instr(v.source,w.id))
       OR EXISTS(SELECT 1 FROM project q WHERE instr(q.path,w.id) OR instr(q.settings,w.id))
       OR EXISTS(SELECT 1 FROM run u WHERE instr(u.settings,w.id) OR instr(u.goal,w.id))
       OR EXISTS(SELECT 1 FROM event e WHERE e.state='queued' AND instr(e.body,w.id)) referenced
FROM workspace w
LEFT JOIN task t ON t.id=w.task LEFT JOIN run r ON r.id=t.run
LEFT JOIN conversation c ON c.id=r.conversation LEFT JOIN project p ON p.id=c.project
LEFT JOIN task_timing tt ON tt.task=t.id LEFT JOIN run_timing rt ON rt.run=r.id
WHERE (w.source=:root OR p.path=:root) AND (:id IS NULL OR w.id=:id)
"""
FINISHED = ("done", "failed", "stopped")
ID = re.compile("[0-9a-f]{32}")


def rows(database, root, key=None):
    # A closed WAL database on macOS can refuse mode=ro without -shm. Only use
    # immutable for a *single* query of a stable, fully checkpointed file. Never
    # ignore a live WAL, even between preview and the last check before removal.
    wal, shm, journal = (Path(str(database) + ext) for ext in ("-wal", "-shm", "-journal"))
    require(database.is_file() and not any(p.is_symlink() for p in (database, wal, shm, journal))
            and not journal.exists() and wal.exists() == shm.exists(), "unsafe or changing Vibe database")
    before = database.stat()
    require(before.st_uid == os.getuid() and before.st_nlink == 1, "unexpected Vibe database owner or link")
    live = wal.exists()
    uri = database.as_uri() + ("?mode=ro" if live else "?mode=ro&immutable=1")
    with closing(sqlite3.connect(uri, uri=True, timeout=1)) as db:
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        result = [dict(r) for r in db.execute(WORKSPACES, {"root": str(root), "id": key})]
    after = database.lstat()
    require(os.path.samestat(before, after) and (live or (
        before.st_ctime_ns == after.st_ctime_ns and not any(os.path.lexists(p) for p in (wal, shm, journal)))),
        "Vibe database changed during inspection")
    return result


def eligible(root, tree, row):
    require(row["status"] in ("clean", "applied"), f"workspace {row['status']}")
    require(row["project_path"] == row["source"] == str(root) and row["cwd"] == row["path"] == str(tree)
            and row["kind"] == "work" and row["task"] and row["run"] and row["conversation"],
            "project, task or managed path mismatch")
    require((row["head"] and ID.fullmatch(row["owner"])) or row["owner"] == row["head"] == "",
            "unknown workspace owner")
    require(row["task_status"] in FINISHED and row["run_status"] in FINISHED,
            f"task {row['task_status']}, run {row['run_status']}")
    require(row["status"] != "applied" or row["task_status"] == "done", "inconsistent applied task")
    require(row["pending"] == 0 and not row["unsettled"], "pending integration, task or approval")
    require(not row["referenced"], "referenced by another project, task or request")


def usage():
    """One process snapshot. Fail closed if open files or command lines cannot be checked."""
    mac = sys.platform == "darwin"
    out = subprocess.run(["lsof", "-nP", "-F0pftGn" if mac else "-F0pftn"],
                         capture_output=True, check=True, timeout=15)
    require(out.stdout and not out.stderr, "incomplete open-file check")
    active, watchers = [], set()
    pid = None
    for record in out.stdout.split(b"\0\n"):
        if record.startswith(b"p"):
            pid = int(record[1:])
            continue
        fields = {v[:1]: v[1:] for v in record.split(b"\0")}
        name = os.fsdecode(fields.get(b"n", b""))
        if not name.startswith("/"):
            continue
        if pid == os.getpid() and fields.get(b"f", b"").isdigit() and name.rsplit("/", 1)[-1] in LOCKS:
            continue  # our own Cargo locks during the last check
        # On macOS a directory opened solely for notifications (O_EVTONLY)
        # protects the directory itself, but does not use a descendant cache.
        if mac and fields.get(b"t") == b"DIR" and fields.get(b"G", b"").split(b";")[0] == b"0x8001":
            watchers.add(name)
        else:
            active.append(name)
    commands = subprocess.run(["ps", "-axww", "-o", "pid=,command="], check=True,
                              capture_output=True, timeout=15)
    require(commands.stdout and not commands.stderr, "incomplete process check")
    return ("\n".join(active) + "\n" + os.fsdecode(commands.stdout)).casefold(), watchers


def process_check(snapshot, tree, admin):
    active, watchers = snapshot
    require(str(tree).casefold() not in active and admin.casefold() not in active
            and not any(p.startswith((str(tree) + "/", admin)) for p in watchers),
            "worktree or Git directory in use by a process")
    return str(tree) in watchers


@dataclass
class Result:
    key: str
    status: str
    reason: str = ""
    cache_files: int = 0
    cache_bytes: int = 0
    remove: bool = False
    tree_bytes: int = 0

    def describe(self, apply):
        actions = []
        if self.cache_files:
            actions.append(f"{'pruned' if apply else 'would prune'} {self.cache_files} files ({self.cache_bytes} B)")
        if self.remove:
            actions.append(f"{'removed' if apply else 'would remove'} worktree ({self.tree_bytes} B)")
        else:
            actions.append("keep worktree")
        return f"{self.key} {self.status} | {', '.join(actions)} | {self.reason}"


def examine(database, history, listing, processes, tree, row, result, apply):
    root = history.root
    eligible(root, tree, row)
    require(not any(path.startswith(str(tree) + "/") for path in listing), "nested Git worktree")
    watching = process_check(processes, tree, row["admin"])
    staged, identity = linked_checkout(root, tree, row, listing)
    head = history.origin(row, staged)
    target = tree / "target"
    cutoff = time.time() - GRACE_SECONDS

    def recheck(removing=False):
        watched = process_check(usage(), tree, row["admin"])
        require(not removing or not watched, "worktree directory watched")
        current = registered(root)
        require("HEAD " + history.tip in current[str(root)] and not any(
            path.startswith(str(tree) + "/") for path in current), "main or registrations changed")
        require(linked_checkout(root, tree, row, current) == (staged, identity), "checkout changed")
        if removing:
            require(prove(history, row, tree, staged, head) == proof, "worktree contents changed")
            require(os.path.lexists(target) == bool(cache.controls), "target appeared or disappeared")
            if cache.controls:
                after = inventory(tree, None if cache.files else cutoff)
                require(not after.files and not after.extra and all(
                    after.controls.get(k) == v for k, v in cache.controls.items() if k not in PARTS),
                    "unexpected files or changed locks after cache cleanup")
        else:
            require(inventory(tree, cutoff) == cache, "cache changed during inspection")
        require(rows(database, root, tree.name) == [row], "workspace or references changed")
        final = registered(root)
        require(final.get(str(tree)) == current[str(tree)] and final[str(root)] == current[str(root)],
                "HEAD or worktree lock changed")

    with ExitStack() as stack:
        cache = Inventory()
        if os.path.lexists(target):
            require(local_dir(target) and tagged(target), "missing or invalid Cargo CACHEDIR.TAG")
            require(local_dir(target / "debug"), "missing or linked debug profile")
            require(not git(tree, "ls-files", "--others", "--exclude-standard", "-z", "--", "target"),
                    "untracked non-ignored target files")
            require(max(row["finished"] or 0, row["ended"] or 0) < cutoff, "recent task or run")
            pins = {}
            require(stack.enter_context(cargo_idle(target / "debug", pins=pins)), "busy or missing Cargo locks")
            cache = inventory(tree, cutoff)
            require(pins == {k: v for k, v in cache.controls.items() if k in LOCKS}, "Cargo locks replaced")
        proof = None
        try:
            require(not row["visible"], "latest run shown in Vibe")
            require(not watching, "worktree directory watched")
            candidate = prove(history, row, tree, staged, head)
            require(not cache.extra, cache.extra)
            proof = candidate
        except Keep as exc:
            result.reason = str(exc)
            if cache.extra and cache.extra != result.reason:
                result.reason += " / " + cache.extra

        if cache.files:
            if apply:
                recheck()
                cache.remove(tree)
            result.cache_files, result.cache_bytes = len(cache.files), cache.size
        if proof:
            if apply:
                recheck(removing=True)
                remove(root, tree, proof)
            result.remove, result.tree_bytes = True, proof.size
            result.reason = f"main {proof.commit or 'unchanged'}"
            if proof.snapshot:
                result.reason += f" / snapshot {proof.snapshot}"


def inspect_all(root, data, apply):
    import fcntl
    trees = data / "trees"
    database = data / "vibe.sqlite"
    require(all(local_dir(p) and p.stat().st_uid == os.getuid() for p in (data, trees))
            and root not in trees.parents and trees not in root.parents, "unexpected Vibe storage path or owner")
    with directory(trees) as fd:
        # No lock file, including during preview. Kernel releases it on interruption.
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Keep("another worktree cleanup is running")
        listing = registered(root)
        history = MainHistory(root)
        require("crates/dgl-vibe/src/schema.sql" in history.tree(history.tip), "not the DGL repository")
        processes = usage()
        existing = set(os.listdir(fd))
        managed = {Path(p).name for p in listing if Path(p).parent == trees}
        results = []
        for row in rows(database, root):
            key = row["id"]
            if not isinstance(key, str) or not ID.fullmatch(key):
                results.append(Result(repr(key), row["status"], "invalid workspace ID"))
                continue
            if key not in existing and key not in managed:
                continue  # Git removed a previous copy. Vibe owns the historical row.
            managed.discard(key)
            result = Result(key, row["status"])
            try:
                examine(database, history, listing, processes, trees / key, row, result, apply)
            except (Keep, OSError, ValueError, TypeError, RuntimeError, sqlite3.Error, subprocess.SubprocessError) as exc:
                result.reason = str(exc) or type(exc).__name__
            results.append(result)
        results.extend(Result(key, "unknown", "no matching DGL workspace") for key in sorted(managed))
        return results


def prune_worktrees(root, *, apply=False, quiet=False):
    data = Path.home() / ".local/share/dgl-vibe/v1"
    if not (data / "trees").exists() or not (root / ".git").is_dir():
        if not quiet:
            print("No local DGL Vibe trees or not a primary checkout.")
        return []
    try:
        require(os.name == "posix", "open-file and descriptor checks unavailable on this platform")
        results = inspect_all(root, data, apply)
    except (Keep, OSError, ValueError, RuntimeError, sqlite3.Error, subprocess.SubprocessError) as exc:
        print(f"Vibe worktree cleanup deferred: {exc}", file=sys.stderr)
        return []
    if not quiet:
        for result in results:
            print(result.describe(apply))
    trees = sum(r.remove for r in results)
    caches = sum(bool(r.cache_files) for r in results)
    size = sum(r.cache_bytes + r.tree_bytes for r in results)
    if not quiet or trees or caches:
        print(f"Vibe {'applied' if apply else 'preview'}: {trees} worktrees, {caches} debug caches, "
              f"{len(results) - trees} retained, estimated {size} B ({size / 1e9:.2f} GB)", file=sys.stderr)
    return results
