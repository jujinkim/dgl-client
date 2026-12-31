"""The runner version follows the runner's own inputs and nothing else."""
from datetime import date
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import vibe_runner_version as runner


class VibeRunnerVersionTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for path in ("Cargo.toml", "Cargo.lock", "crates/dgl-vibe/Cargo.toml", runner.RECORD,
                     "crates/dgl-core/agent/observer.py", "scripts/vibe-build-tools.txt"):
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(runner.ROOT / path, self.root / path)
        shutil.copytree(runner.ROOT / "crates/dgl-vibe/src", self.root / "crates/dgl-vibe/src")
        runner.bump(self.root)

    def edit(self, path, old, new):
        file = self.root / path
        body = file.read_text(encoding="utf-8")
        self.assertIn(old, body)
        file.write_text(body.replace(old, new, 1), encoding="utf-8")

    def test_the_committed_runner_has_its_own_version(self):
        runner.check()

    def test_app_versions_and_runner_tests_keep_the_version(self):
        before = runner.check(self.root)
        app = next(line for line in (self.root / "Cargo.toml").read_text().splitlines() if line.startswith("version"))
        self.edit("Cargo.toml", app, 'version = "9.8.7+654"')
        self.edit("Cargo.lock", 'name = "dgl-core"\nversion = "', 'name = "dgl-core"\nversion = "9')
        self.edit("crates/dgl-vibe/src/host/tests.rs", "\n", "\n// more\n")
        self.assertEqual(runner.check(self.root), before)
        self.assertEqual(runner.bump(self.root, date(2098, 1, 2)), before)

    def test_every_runner_input_needs_a_new_version(self):
        day = date(2098, 1, 2)
        for build, (path, old, new) in enumerate((
                ("crates/dgl-vibe/src/main.rs", "\n", "\n// changed\n"),
                ("crates/dgl-vibe/src/schema.sql", "\n", "\n-- changed\n"),
                ("crates/dgl-core/agent/observer.py", "\n", "\n# changed\n"),
                ("crates/dgl-vibe/Cargo.toml", "[dependencies]", "[dependencies]\n# changed"),
                ("Cargo.toml", 'opt-level = "s"', 'opt-level = "z"'),
                ("Cargo.lock", 'name = "rusqlite"\nversion = "', 'name = "rusqlite"\nversion = "9')), 1):
            with self.subTest(path=path):
                self.edit(path, old, new)
                with self.assertRaisesRegex(ValueError, "--bump"):
                    runner.check(self.root)
                for _ in range(2):
                    self.assertEqual(runner.bump(self.root, day), f"980102.{build}")
                self.assertEqual(runner.check(self.root), f"980102.{build}")
                self.assertIn(f'name = "dgl-vibe"\nversion = "980102.{build}.0"',
                              (self.root / "Cargo.lock").read_text())
        for day, expected in ((date(2098, 1, 1), "980102.7"), (date(2098, 1, 3), "980103.1")):
            self.edit("crates/dgl-vibe/src/main.rs", "\n", "\n// again\n")
            self.assertEqual(runner.bump(self.root, day), expected)


if __name__ == "__main__":
    unittest.main()
