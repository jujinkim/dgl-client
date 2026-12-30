"""Use real linked Git worktrees and an isolated copy of the v1 schema."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import prune_rust_cache as prune
import prune_vibe_worktrees as vibe
import rust_cache


def git(cwd, *args, data=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    return subprocess.run(["git", "-C", cwd, *args], input=data, check=True, env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout


def oid(cwd, *args):
    return git(cwd, *args).decode().strip()


def age(folder):
    old = time.time() - 3600
    for path in [*folder.rglob("*"), folder]:
        os.utime(path, (old, old), follow_symlinks=False)


def snapshot_state(folder):
    return {str(p.relative_to(folder)): (p.stat().st_mode, p.stat().st_mtime_ns,
                                         p.read_bytes() if p.is_file() else None) for p in folder.rglob("*")}


@unittest.skipUnless(os.name == "posix", "requires POSIX directory descriptors")
class VibeWorktreeTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.enter(patch.dict(os.environ, HOME=str(self.home)))
        self.enter(redirect_stdout(io.StringIO()))
        self.errors = self.enter(redirect_stderr(io.StringIO()))
        self.process = self.enter(patch.object(vibe, "usage", return_value=("", set())))
        self.root = self.home / "DGL project"
        self.root.mkdir()
        git(self.root, "init", "-q", "-b", "main")
        git(self.root, "config", "user.name", "Fixture")
        git(self.root, "config", "user.email", "test@localhost")
        (self.root / ".gitignore").write_text("/target/\nartifacts/\n*.log\n.settings\n")
        for name in ("a", "b", "before", "delete", "script"):
            (self.root / name).write_text("base " + name)
        schema = self.root / "crates/dgl-vibe/src/schema.sql"
        schema.parent.mkdir(parents=True)
        shutil.copyfile(SCRIPTS.parent / "crates/dgl-vibe/src/schema.sql", schema)
        self.start = self.commit()
        self.data = self.home / ".local/share/dgl-vibe/v1"
        self.trees = self.data / "trees"
        self.trees.mkdir(parents=True)
        self.file = self.data / "vibe.sqlite"
        self.db = sqlite3.connect(self.file, isolation_level=None)
        self.addCleanup(self.db.close)
        self.db.executescript(schema.read_text())
        self.db.executescript("""
          ALTER TABLE workspace ADD COLUMN head TEXT DEFAULT '';
          ALTER TABLE workspace ADD COLUMN owner TEXT DEFAULT '';
          ALTER TABLE workspace ADD COLUMN pending REAL DEFAULT 0;
          ALTER TABLE task ADD COLUMN basis TEXT DEFAULT '';
          ALTER TABLE event ADD COLUMN state TEXT;
          INSERT INTO conversation(id,project) VALUES('c','p');
          INSERT INTO run(id,conversation,status) VALUES('job','c','done'),('new','c','done');
        """)
        self.db.execute("INSERT INTO project(id,path) VALUES('p',?)", (str(self.root),))
        self.counter = 0

    def enter(self, manager):
        result = manager.__enter__()
        self.addCleanup(manager.__exit__, None, None, None)
        return result

    def commit(self):
        git(self.root, "add", "-A")
        git(self.root, "commit", "-qm", "fixture")
        return oid(self.root, "rev-parse", "HEAD")

    def workspace(self, base=None, status="clean", head=None):
        self.counter += 1
        key = f"{self.counter:032x}"
        base = base or self.start
        path = self.trees / key
        git(self.root, "worktree", "add", "--detach", "-q", path, base)
        admin = oid(path, "rev-parse", "--absolute-git-dir")
        self.db.execute("INSERT INTO task(id,run,status,kind,cwd) VALUES(?,'job','done','work',?)",
                        ("t" + key, str(path)))
        self.db.execute("""INSERT INTO workspace(id,task,source,path,base,head,admin,status,owner,digest)
                         VALUES (?,?,?,?,?,?,?,?,?,?)""",
                        (key, "t" + key, str(self.root), str(path), base, head or self.start, admin,
                         status, "a" * 32, hashlib.sha256(b"").hexdigest()))
        return path

    def seal(self, tree, keep_staged=False):
        git(tree, "add", "-A")
        patch_bytes = git(tree, "diff", "--cached", "--binary", "--no-ext-diff", "--no-textconv",
                          "--no-renames", "--abbrev=8", "HEAD", "--", ".")
        names = git(tree, "diff", "--cached", "--name-only", "--no-renames", "-z", "HEAD").decode().split("\0")[:-1]
        self.db.execute("UPDATE workspace SET status='applied',digest=? WHERE id=?",
                        (hashlib.sha256(patch_bytes).hexdigest(), tree.name))
        self.db.execute("UPDATE task SET files=? WHERE id=?", (json.dumps(names), "t" + tree.name))
        if not keep_staged:
            git(tree, "read-tree", "HEAD")

    def snapshot(self):
        (self.root / "scratch").write_bytes(b"unsaved\0user data")
        git(self.root, "add", "scratch")
        tree = oid(self.root, "write-tree")
        when = oid(self.root, "show", "-s", "--format=%ct", self.start)
        who = f"DGL Vibe <dgl-vibe@localhost> {when} +0000"
        raw = (f"tree {tree}\nparent {self.start}\nauthor {who}\ncommitter {who}\n\nDGL Vibe snapshot\n\n"
               "Uncommitted work at the start of a task. On no branch.\n")
        return git(self.root, "hash-object", "-t", "commit", "-w", "--stdin", data=raw.encode()).decode().strip()

    def cache(self, tree):
        target = tree / "target"
        debug = target / "debug"
        for name in rust_cache.PARTS:
            (debug / name).mkdir(parents=True)
        (target / "CACHEDIR.TAG").write_bytes(prune.TAG + b"\n")
        for name in rust_cache.LOCKS:
            (debug / name).touch()
        unit = "serde-0123456789abcdef"
        fp = debug / ".fingerprint" / unit
        fp.mkdir()
        (fp / "lib-serde.json").write_text("{}")
        (fp / "invoked.timestamp").touch()
        (debug / "deps" / ("lib" + unit + ".rlib")).write_bytes(b"x" * 16000)
        build = debug / "build" / unit / "out"
        build.mkdir(parents=True)
        (build / "private.rs").write_text("// generated")
        session = debug / "incremental" / "serde-0123456789abc" / ("s-abcdefghij-1234567-" + "a" * 25)
        session.mkdir(parents=True)
        (session / "dep-graph.bin").write_bytes(b"graph")
        age(target)
        return debug

    def scan(self, apply=True):
        return {r.key: r for r in vibe.prune_worktrees(self.root, apply=apply)}

    def test_preview_is_read_only_then_clean_removal_is_idempotent(self):
        tree = self.workspace()
        self.cache(tree)
        (self.root / "a").write_text("independent local change")
        (self.root / "untracked").write_text("keep me")
        before = snapshot_state(self.home)
        result = self.scan(False)[tree.name]
        self.assertTrue(result.remove)
        self.assertGreater(result.cache_bytes, 0)
        self.assertEqual(result.cache_files, 5)
        self.assertEqual(before, snapshot_state(self.home))
        self.assertTrue(self.scan()[tree.name].remove)
        self.assertFalse(tree.exists())
        self.assertEqual(self.scan(), {})
        self.assertEqual(before[".local/share/dgl-vibe/v1/vibe.sqlite"][2], self.file.read_bytes())
        self.assertEqual((self.root / "a").read_text(), "independent local change")
        self.assertEqual((self.root / "untracked").read_text(), "keep me")
        self.assertEqual(oid(self.root, "rev-parse", "HEAD"), self.start)
        self.assertNotIn(tree.name, oid(self.root, "worktree", "list"))

    def test_sealed_binary_mode_rename_deletion_and_untracked_match_one_historical_commit(self):
        def edit(path):
            (path / "a").write_text("change")
            (path / "script").chmod(0o755)
            (path / "delete").unlink()
            (path / "before").rename(path / "after [1]\n한글")
            (path / "new.bin").write_bytes(b"\x00\xff\x01")
        tree = self.workspace()
        edit(tree)
        self.seal(tree)
        self.assertIn("no single main commit", self.scan()[tree.name].reason)
        edit(self.root)
        revision = self.commit()
        (self.root / "a").write_text("subsequent edit on main")
        self.commit()
        self.assertIn(revision, self.scan()[tree.name].reason)
        self.assertFalse(tree.exists())

    def test_partial_matches_across_different_commits_are_not_a_proof(self):
        tree = self.workspace()
        for name in ("a", "b"):
            (tree / name).write_text("applied")
        self.seal(tree)
        (self.root / "a").write_text("applied")
        self.commit()
        self.assertFalse(self.scan()[tree.name].remove)
        (self.root / "a").write_text("new")
        (self.root / "b").write_text("applied")
        self.commit()
        self.assertFalse(self.scan()[tree.name].remove)
        self.assertTrue(tree.is_dir())

    def test_later_change_even_if_it_also_reached_main_must_match_the_seal(self):
        tree = self.workspace()
        (tree / "a").write_text("sealed")
        self.seal(tree)
        for folder in (tree, self.root):
            (folder / "a").write_text("later")
        self.commit()
        self.assertIn("digest", self.scan()[tree.name].reason)
        self.assertEqual((tree / "a").read_text(), "later")

    def test_exact_snapshot_requires_its_own_main_witness_even_when_task_overwrites_it(self):
        snapshot = self.snapshot()
        clean = self.workspace(snapshot)
        modified = self.workspace(snapshot)
        (modified / "scratch").write_text("task output")
        self.seal(modified)
        (self.root / "scratch").write_text("task output")
        self.commit()
        self.assertTrue(all("snapshot" in r.reason and not r.remove for r in self.scan().values()))
        (self.root / "scratch").write_bytes(b"unsaved\0user data")
        revision = self.commit()
        results = self.scan()
        self.assertEqual(len(results), 2)
        for tree in (clean, modified):
            self.assertIn(revision, results[tree.name].reason)
            self.assertFalse(tree.exists())

    def test_keeps_untracked_ignored_index_only_and_hidden_files(self):
        for name in ("unique.txt", ".settings", "evidence.log", "artifacts/unique.txt"):
            tree = self.workspace()
            file = tree / name
            file.parent.mkdir(exist_ok=True)
            file.write_text("unique")
        tree = self.workspace()
        (tree / "a").write_text("index only")
        git(tree, "add", "a")
        (tree / "a").write_text("base a")
        hidden = self.workspace()
        git(hidden, "update-index", "--assume-unchanged", "a")
        (hidden / "a").write_text("not reported by Git")
        results = self.scan()
        self.assertEqual(len(results), 6)
        self.assertTrue(all(not r.remove for r in results.values()))
        self.assertEqual(oid(tree, "show", ":a"), "index only")
        self.assertEqual((hidden / "a").read_text(), "not reported by Git")

    def test_status_pending_parent_and_late_approval_exclude_even_caches(self):
        trees = [self.workspace(status=s) for s in ("review", "working", "creating", "clean")]
        for tree in trees:
            self.cache(tree)
        self.db.execute("UPDATE workspace SET pending=1 WHERE id=?", (trees[-1].name,))
        for sql in (None, "UPDATE run SET status='running' WHERE id='job'",
                    "UPDATE task SET status='running'", "INSERT INTO approval(id,run) VALUES('a','job')"):
            if sql:
                self.db.executescript("UPDATE workspace SET pending=0; UPDATE run SET status='done';"
                                      "UPDATE task SET status='done';" + sql)
            results = self.scan()
            self.assertEqual(len(results), 4)
            self.assertTrue(all(not r.remove and not r.cache_files for r in results.values()))
        self.assertTrue(all(list((t / "target/debug/deps").iterdir()) for t in trees))

    def test_latest_run_and_follow_up_reference(self):
        visible = self.workspace()
        self.db.execute("DELETE FROM run WHERE id='new'")
        self.assertIn("latest", self.scan()[visible.name].reason)
        self.db.execute("INSERT INTO run(id,conversation,status) VALUES('new','c','done')")
        self.db.execute("INSERT INTO task(id,run,status,cwd) VALUES('follow','new','done',?)", (str(visible / "sub"),))
        self.assertIn("referenced", self.scan()[visible.name].reason)
        self.assertTrue(visible.is_dir())

    def test_private_commit_lock_branch_and_mismatched_admin_are_kept(self):
        moved = self.workspace()
        (moved / "b").write_text("separate commit")
        git(moved, "commit", "-qam", "separate")
        locked = self.workspace()
        git(self.root, "worktree", "lock", locked)
        attached = self.workspace()
        git(attached, "switch", "-qc", "temporary-fixture")
        wrong = self.workspace()
        self.db.execute("UPDATE workspace SET admin=? WHERE id=?", (str(self.root / ".git"), wrong.name))
        for tree in (moved, locked, attached, wrong):
            self.cache(tree)
        self.assertTrue(all(not r.remove and not r.cache_files for r in self.scan().values()))
        self.assertEqual((moved / "b").read_text(), "separate commit")
        self.assertEqual(len(list(self.trees.iterdir())), 4)

    def test_other_project_manual_worktree_and_tampered_database_paths(self):
        other = self.home / "another"
        other.mkdir()
        git(other, "init", "-q")
        one = self.workspace()
        two = self.workspace()
        manual = self.trees / "unmanaged"
        git(self.root, "worktree", "add", "-q", "--detach", manual, "HEAD")
        self.db.execute("UPDATE workspace SET source=? WHERE id=?", (str(other), one.name))
        self.db.execute("UPDATE workspace SET path=? WHERE id=?", (str(manual), two.name))
        for tree in (one, two, manual):
            self.cache(tree)
        results = self.scan()
        self.assertTrue(all(not r.remove and not r.cache_files for r in results.values()))
        self.assertTrue(all(list((t / "target/debug/deps").iterdir()) for t in (one, two, manual)))

    def test_linked_target_cache_leaf_and_worktree_never_followed(self):
        outside = self.home / "elsewhere"
        outside.mkdir()
        debug = self.cache(outside)
        one = self.workspace()
        (one / "target").symlink_to(outside / "target")
        two = self.workspace()
        inside = self.cache(two)
        (inside / "deps/link").symlink_to(debug)
        age(two / "target")
        three = self.workspace()
        three.rename(self.home / "moved")
        three.symlink_to(self.home / "moved")
        self.assertTrue(all(not r.remove and not r.cache_files for r in self.scan().values()))
        self.assertEqual(len(list((debug / "deps").iterdir())), 1)
        self.assertTrue(three.is_symlink())

    def test_locked_recent_or_unmarked_profiles_are_never_cleaned(self):
        locked, recent, unmarked, missing = [self.workspace() for _ in range(4)]
        profiles = [self.cache(t) for t in (locked, recent, unmarked, missing)]
        next((profiles[1] / "deps").iterdir()).touch()
        (unmarked / "target/CACHEDIR.TAG").write_text("not Cargo")
        age(unmarked / "target")
        (profiles[3] / ".cargo-lock").unlink()
        age(missing / "target")
        with prune.cargo_idle(profiles[0]) as held:
            self.assertTrue(held)
            results = self.scan()
        self.assertEqual(len(results), 4)
        self.assertIn("locks", results[locked.name].reason)
        self.assertIn("30 minutes", results[recent.name].reason)
        self.assertIn("CACHEDIR.TAG", results[unmarked.name].reason)
        self.assertTrue(all(list((p / "deps").iterdir()) for p in profiles))

    def test_only_selected_intermediates_removed_logs_and_unknown_data_survive(self):
        tree = self.workspace()
        profile = self.cache(tree)
        protected = ["verified.log", "results.json", "release/dgl", "debug/dgl", "debug/deps/notes.txt",
                     "debug/build/serde-0123456789abcdef/out/proof.json", "debug/incremental/custom/keep",
                     "debug/.fingerprint/serde-0123456789abcdef/output-lib-serde", "debug/deps/other-1111111111111111.d"]
        for name in protected:
            path = tree / "target" / name
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_text("retain")
        age(tree / "target")
        result = self.scan()[tree.name]
        self.assertEqual(result.cache_files, 5)
        self.assertFalse(result.remove)
        self.assertFalse(list((profile / "deps").glob("*.rlib")))
        for name in protected:
            self.assertEqual((tree / "target" / name).read_text(), "retain")
        self.assertTrue(all((profile / d).is_dir() for d in rust_cache.PARTS))
        self.assertEqual(self.scan()[tree.name].cache_files, 0)

    def test_interrupted_cache_cleanup_is_retryable_without_losing_files(self):
        tree = self.workspace()
        self.cache(tree)
        (tree / "private.log").write_text("retain")
        real = os.unlink
        def partial(name, **kwargs):
            if name == "dep-graph.bin":
                raise PermissionError("simulated interruption")
            return real(name, **kwargs)
        with patch("os.unlink", side_effect=partial):
            self.assertIn("interruption", self.scan()[tree.name].reason)
        self.assertEqual((tree / "private.log").read_text(), "retain")
        self.assertFalse(self.scan()[tree.name].remove)
        age(tree / "target")
        self.assertEqual(self.scan()[tree.name].cache_files, 4)
        self.assertEqual((tree / "private.log").read_text(), "retain")

    def test_database_is_rechecked_immediately_before_cleanup(self):
        tree = self.workspace()
        debug = self.cache(tree)
        def changed():
            if self.process.call_count == 2:
                self.db.execute("UPDATE workspace SET status='review'")
            return "", set()
        self.process.side_effect = changed
        self.assertIn("changed", self.scan()[tree.name].reason)
        self.assertTrue(list((debug / "deps").iterdir()))

    def test_process_and_concurrent_cleaner_block_removal(self):
        import fcntl
        tree = self.workspace()
        self.process.return_value = (str(tree / "file").casefold(), set())
        self.assertIn("process", self.scan()[tree.name].reason)
        self.process.return_value = ("", set())
        with rust_cache.directory(self.trees) as fd:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertEqual(self.scan(), {})
            self.assertIn("another worktree cleanup", self.errors.getvalue())
            self.assertTrue(tree.is_dir())
        self.assertTrue(self.scan()[tree.name].remove)

    def test_unknown_process_status_and_unreadable_schema_defer_cleanup(self):
        tree = self.workspace()
        self.process.side_effect = OSError("no lsof")
        self.assertFalse(self.scan())
        self.process.side_effect = None
        self.db.execute("DROP TABLE task_timing")
        self.assertFalse(self.scan())
        self.assertTrue(tree.is_dir())

    def test_live_wal_is_read_and_closed_wal_never_creates_sidecars(self):
        tree = self.workspace()
        self.db.execute("PRAGMA journal_mode=WAL").fetchall()
        self.db.execute("UPDATE workspace SET status='review'")
        self.assertIn("review", self.scan()[tree.name].reason)
        self.assertEqual(self.db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(), (0, 0, 0))
        self.db.close()
        # Apple's SQLite can keep an empty WAL after close. Reproduce the Rust
        # runner's fully checkpointed standalone file without assuming otherwise.
        checkpoint = self.home / "closed.sqlite"
        shutil.copyfile(self.file, checkpoint)
        before = snapshot_state(self.home)
        self.assertEqual(vibe.rows(checkpoint, self.root)[0]["status"], "review")
        self.assertEqual(before, snapshot_state(self.home))

    def test_post_build_is_nonfatal_and_external_target_is_untouched(self):
        with patch.object(prune, "prune_worktrees", side_effect=sqlite3.DatabaseError) as work, \
                patch.object(prune, "prune", side_effect=PermissionError) as local:
            prune.after_build(self.root, self.root / "shared")
            self.assertFalse(work.called or local.called)
            prune.after_build(self.root, self.root / "target")
            work.assert_called_once_with(self.root, apply=True, quiet=True)
            local.assert_called_once_with(self.root, apply=True)
        self.assertIn("Vibe worktree cleanup deferred", self.errors.getvalue())

    def test_an_editor_writing_during_last_process_check_blocks_force_removal(self):
        tree = self.workspace()
        for folder in (tree, self.root):
            (folder / "a").write_text("verified")
        self.seal(tree, keep_staged=True)
        self.commit()

        def edit():
            if self.process.call_count == 2:
                (tree / "a").write_text("new local work")
            return "", set()

        self.process.side_effect = edit
        self.assertFalse(self.scan()[tree.name].remove)
        self.assertEqual((tree / "a").read_text(), "new local work")

    def test_cache_swap_during_last_check_never_touches_external_files(self):
        tree = self.workspace()
        debug = self.cache(tree)
        outside = self.home / "external"

        def replace():
            if self.process.call_count == 2:
                (debug / "deps").rename(outside)
                (debug / "deps").symlink_to(outside)
                age(debug)
            return "", set()

        self.process.side_effect = replace
        result = self.scan()[tree.name]
        self.assertFalse(result.remove or result.cache_files)
        self.assertEqual(next(outside.iterdir()).read_bytes(), b"x" * 16000)

    def test_extra_git_state_or_invalid_snapshot_stays_in_place(self):
        snapshot = self.snapshot()
        tree = self.workspace(snapshot)
        self.db.execute("UPDATE workspace SET head=base")
        dirty = self.workspace()
        admin = Path(oid(dirty, "rev-parse", "--absolute-git-dir"))
        (admin / "notes").write_text("user notes")
        locked = self.workspace()
        (Path(oid(locked, "rev-parse", "--absolute-git-dir")) / "index.lock").touch()
        for t in (tree, dirty, locked):
            self.cache(t)
        results = self.scan()
        self.assertEqual(len(results), 3)
        self.assertTrue(all(not r.remove and not r.cache_files for r in results.values()))
        self.assertTrue((admin / "notes").exists())

    def test_actual_other_repository_is_not_a_target_even_when_database_claims_it(self):
        other = self.home / "other"
        git(self.home, "clone", "-q", self.root, other)
        key = "f" * 32
        tree = self.trees / key
        git(other, "worktree", "add", "-q", "--detach", tree, "HEAD")
        admin = oid(tree, "rev-parse", "--absolute-git-dir")
        self.db.execute("INSERT INTO task(id,run,status,kind,cwd) VALUES('foreign','job','done','work',?)",
                        (str(tree),))
        self.db.execute("""INSERT INTO workspace(id,task,source,path,base,head,admin,status,owner)
                           VALUES (?,'foreign',?,?,?,?,?,'clean',?)""",
                        (key, str(self.root), str(tree), self.start, self.start, admin, "a" * 32))
        self.cache(tree)
        before = snapshot_state(tree)
        self.assertFalse(self.scan()[key].remove)
        self.assertEqual(before, snapshot_state(tree))

    def test_tracked_target_and_nonempty_compiler_diagnostics_are_protected(self):
        one = self.workspace()
        debug = self.cache(one)
        git(one, "add", "-f", next((debug / "deps").iterdir()))
        two = self.workspace()
        build = self.cache(two) / "build/serde-0123456789abcdef"
        for name in ("stdout", "stderr", "output", "root-output"):
            (build / name).write_text("user diagnostic")
        age(two / "target")
        result = self.scan()
        self.assertFalse(result[one.name].cache_files)
        self.assertTrue(list((debug / "deps").iterdir()))
        self.assertFalse(result[two.name].remove)
        self.assertEqual(result[two.name].cache_files, 5)
        for name in ("stdout", "stderr", "output", "root-output"):
            self.assertEqual((build / name).read_text(), "user diagnostic")

    def test_main_mode_and_binary_content_must_match(self):
        tree = self.workspace()
        (tree / "script").chmod(0o755)
        (tree / "file.bin").write_bytes(b"x\x00a")
        self.seal(tree, keep_staged=True)
        (self.root / "file.bin").write_bytes(b"x\x00a")
        self.commit()
        self.assertFalse(self.scan()[tree.name].remove)
        (self.root / "script").chmod(0o755)
        (self.root / "file.bin").write_bytes(b"x\x00b")
        self.commit()
        self.assertFalse(self.scan()[tree.name].remove)
        (self.root / "file.bin").write_bytes(b"x\x00a")
        self.commit()
        self.assertTrue(self.scan()[tree.name].remove)

    def test_successful_build_uses_same_guarded_vibe_policy(self):
        tree = self.workspace()
        protected = self.workspace(status="working")
        self.cache(tree)
        self.cache(protected)
        prune.after_build(self.root, self.root / "target")
        self.assertFalse(tree.exists())
        self.assertTrue(list((protected / "target/debug/deps").iterdir()))

    @unittest.skipUnless(shutil.which("lsof") and shutil.which("ps"), "requires process inventory tools")
    def test_real_cli_and_open_directory_in_another_process(self):
        scripts = self.root / "scripts"
        scripts.mkdir()
        for name in ("prune_rust_cache", "prune_vibe_worktrees", "rust_cache", "vibe_worktree_git"):
            shutil.copyfile(SCRIPTS / (name + ".py"), scripts / (name + ".py"))
        tree = self.workspace()
        self.cache(tree)
        self.cache(self.root)
        # Disable the interpreter's own standard-library cache under the temporary HOME.
        command = [sys.executable, "-B", str(scripts / "prune_rust_cache.py"), "--worktrees-only"]

        def run(*args):
            process = subprocess.run([*command, *args], cwd=self.root, capture_output=True, text=True,
                                     check=True, timeout=30)
            return process.stdout + process.stderr

        before = snapshot_state(self.home)
        self.assertIn("would remove worktree", run())
        self.assertEqual(before, snapshot_state(self.home))
        with subprocess.Popen([sys.executable, "-c", "import sys; print('ready', flush=True); sys.stdin.read()"],
                              cwd=tree, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
            try:
                self.assertEqual(process.stdout.readline(), b"ready\n")
                self.assertIn("in use by a process", run("--apply"))
                self.assertTrue(tree.is_dir())
            finally:
                process.communicate(b"", timeout=10)
        self.assertIn("removed worktree", run("--apply"))
        self.assertFalse(tree.exists())
        self.assertTrue(list((self.root / "target/debug/deps").iterdir()))

    def test_hard_link_estimate_and_final_product_outside_cache(self):
        tree = self.workspace()
        debug = self.cache(tree)
        library = next((debug / "deps").iterdir())
        final = debug / "product"
        os.link(library, final)
        age(tree / "target")
        self.assertEqual(prune.preview_bytes([library]), 0)
        self.assertEqual(prune.preview_bytes([library, final]), library.stat().st_blocks * 512)
        result = self.scan()[tree.name]
        self.assertFalse(result.remove)
        self.assertFalse(library.exists())
        self.assertEqual(final.read_bytes(), b"x" * 16000)

    def test_missing_dgl_marker_aborts_even_if_other_git_pointers_match(self):
        tree = self.workspace()
        (self.root / "crates/dgl-vibe/src/schema.sql").unlink()
        self.commit()
        self.assertEqual(self.scan(), {})
        self.assertIn("not the DGL repository", self.errors.getvalue())
        self.assertTrue(tree.exists())

    def test_only_cargo_declared_absent_environment_values_are_disposable(self):
        for suffix, removable in (("CC = None", True), ("CC = /custom/cc", False),
                                  ("UNKNOWN = None", False), ("cargo:warning=diagnostic", False)):
            with self.subTest(suffix=suffix):
                tree = self.workspace()
                record = self.cache(tree) / "build/serde-0123456789abcdef/output"
                record.write_text("cargo:rerun-if-env-changed=CC\n" + suffix + "\n")
                age(tree / "target")
                self.assertEqual(self.scan()[tree.name].remove, removable)
                self.assertEqual(record.exists(), not removable)

    def test_hash_collision_with_an_unrelated_name_is_not_a_cargo_output(self):
        tree = self.workspace()
        debug = self.cache(tree)
        other = debug / "deps/libprivate-0123456789abcdef.rlib"
        other.write_bytes(b"local")
        binding = debug / "deps/libdgl_uniffi.dylib"
        binding.write_bytes(b"local")
        separate = debug / "build/other-0123456789abcdef"
        separate.mkdir()
        (separate / "build-script-build").write_bytes(b"local")
        (debug / ".fingerprint/serde-0123456789abcdef/test-integration-test-smoke.json").touch()
        test = debug / "deps/smoke-0123456789abcdef"
        test.write_bytes(b"generated")
        age(tree / "target")
        result = self.scan()[tree.name]
        self.assertFalse(result.remove)
        self.assertFalse(test.exists())
        for file in (other, binding, separate / "build-script-build"):
            self.assertEqual(file.read_bytes(), b"local")
