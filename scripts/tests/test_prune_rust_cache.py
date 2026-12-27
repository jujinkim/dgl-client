from contextlib import redirect_stderr
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import prune_rust_cache as cache


class RustCacheTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.target = self.root / "target"
        self.profile = self.prepare(self.target, "debug")
        self.start = int(time.time()) - 3600
        capture = redirect_stderr(io.StringIO())
        capture.__enter__()
        self.addCleanup(capture.__exit__, None, None, None)

    def prepare(self, target, relative):
        profile = target / relative
        for name in ("deps", ".fingerprint", "build", "incremental"):
            (profile / name).mkdir(parents=True)
        (target / "CACHEDIR.TAG").write_bytes(cache.TAG + b"\n")
        for lock in (".cargo-build-lock", ".cargo-lock"):
            (profile / lock).touch()
        return profile

    def generation(self, number, profile=None, unit="lib-dgl_core", package="dgl-core"):
        profile = profile or self.profile
        suffix = f"{number:016x}"
        marker = profile / ".fingerprint" / f"{package}-{suffix}"
        marker.mkdir()
        (marker / f"{unit}.json").write_text("{}")
        output = profile / "deps" / f"lib{package.replace('-', '_')}-{suffix}.rlib"
        output.touch()
        stamp = self.start + number
        for path in (output, marker, marker / f"{unit}.json"):
            os.utime(path, (stamp, stamp))
        return output

    def test_preview_then_prune_keeps_recent_units_and_unrelated_files(self):
        libs = [self.generation(n) for n in range(6)]
        test = self.generation(10, unit="test-lib-dgl_core")
        external = [self.generation(n, package="serde", unit="lib-serde") for n in range(6)]
        binary = self.profile / "dgl-desktop"
        binary.touch()
        unrelated = libs[0].with_suffix(".txt")
        unrelated.touch()
        # A newly written output protects its old fingerprint as well.
        libs[1].touch()
        self.assertEqual(cache.prune(self.root), 4)
        self.assertTrue(all(p.exists() for p in libs))
        cache.after_build(self.root, self.target)
        self.assertFalse(libs[0].exists() or libs[2].exists())
        self.assertTrue(all(p.exists() for p in [*external, test, binary, unrelated, libs[1], *libs[3:]]))
        self.assertTrue((self.profile / ".fingerprint/dgl-core-0000000000000001").exists())
        self.assertEqual(cache.prune(self.root, apply=True), 0)

    def test_build_script_outputs_and_objects_follow_the_correct_fingerprint(self):
        for number in range(5):
            self.generation(number, package="dgl-desktop", unit="build-script-build-script-build")
        folder = self.profile / "build/dgl-desktop-0000000000000000"
        folder.mkdir()
        (folder / "build-script-build").touch()
        obj = self.profile / "deps/dgl_desktop-0000000000000000.component.abc1234.rcgu.o"
        obj.touch()
        for path in (folder, obj):
            os.utime(path, (self.start, self.start))
        external = self.profile / "deps/serde-0000000000000000.component.abc1234.rcgu.o"
        external.touch()
        os.utime(external, (self.start, self.start))
        cache.prune(self.root, apply=True)
        self.assertFalse(folder.exists() or obj.exists())
        self.assertTrue(external.is_file())

    def test_incremental_and_binding_outputs_keep_three_generations_per_kind(self):
        sets = []
        for n in range(6):
            files = [self.profile / "incremental" / f"dgl_desktop-{n:013}",
                     self.profile / "deps" / f"dgl_uniffi.abcdef.{n:07}.rcgu.o",
                     self.profile / "deps" / f"dgl_uniffi.dgl_uniffi.{n:016x}-cgu.02.rcgu.o"]
            files[0].mkdir()
            for path in files[1:]:
                path.touch()
            for path in files:
                os.utime(path, (self.start + n, self.start + n))
            sets.append(files)
        dependency = self.profile / "incremental/build_script_build-0123456789abc"
        dependency.mkdir()
        cache.prune(self.root, apply=True)
        self.assertTrue(dependency.is_dir())
        self.assertEqual([[p.exists() for p in group] for group in sets], [[False] * 3] * 3 + [[True] * 3] * 3)

    def test_run_lock_precreated_root_only_allows_tagged_triple(self):
        base = self.target / "dgl-run-build"
        host = self.prepare(base, "debug")
        (base / "CACHEDIR.TAG").unlink()
        (base / "run.lock").touch()
        windows = self.prepare(base / "x86_64-pc-windows-msvc", "debug")
        groups = [[self.generation(n, profile) for n in range(4)] for profile in (host, windows)]
        cache.after_build(self.root, base)
        self.assertEqual([items[0].exists() for items in groups], [True, False])
        self.assertTrue((base / "run.lock").is_file())

    def test_alternate_profiles_locks_and_external_target(self):
        android = self.prepare(self.target / "android", "aarch64-linux-android/release")
        win = self.prepare(self.target / "dgl-run-build", "x86_64-pc-windows-msvc/release")
        groups = [[self.generation(n, profile) for n in range(4)] for profile in [self.profile, android, win]]
        cache.after_build(self.root, self.root / "shared")
        self.assertTrue(all(items[0].exists() for items in groups))
        with cache.cargo_idle(self.profile) as held:
            self.assertTrue(held)
            cache.after_build(self.root, self.target)
        self.assertEqual([items[0].exists() for items in groups], [True, False, False])
        (self.target / "CACHEDIR.TAG").unlink()
        self.assertEqual(cache.prune(self.root, apply=True), 0)
        self.assertTrue(groups[0][0].exists())

    def test_linked_cache_cannot_delete_outside_this_checkout(self):
        paths = [self.generation(n) for n in range(5)]
        outside = self.root / "elsewhere"
        (self.profile / "deps").rename(outside)
        link = self.profile / "deps"
        if os.name == "nt":
            # Directory junctions work without Windows developer mode.
            subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", "deps", str(outside)],
                           cwd=self.profile, check=True, stdout=subprocess.PIPE)
            self.addCleanup(link.rmdir)
        else:
            link.symlink_to(outside, target_is_directory=True)
        self.assertEqual(cache.prune(self.root, apply=True), 0)
        self.assertTrue(all(path.exists() for path in paths))

    def test_cleanup_failure_does_not_fail_a_completed_build(self):
        with patch.object(cache, "prune", side_effect=PermissionError) as prune:
            cache.after_build(self.root, self.target)
        prune.assert_called_once_with(self.root, apply=True)
