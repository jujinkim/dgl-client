"""Exercise both runner packaging paths without installing toolchains or using the network."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_vibe_runners as runners


class VibeBuildTest(unittest.TestCase):
    def test_explicit_directory_has_to_cover_every_host_and_never_runs_an_installer(self):
        with tempfile.TemporaryDirectory() as folder, \
                patch.dict(os.environ, {"DGL_VIBE_RUNNERS_DIR": folder}), \
                patch.object(runners, "tool_path") as tools, patch.object(runners, "subprocess") as process:
            root = Path(folder).resolve()
            for name in runners.TARGETS:
                with self.assertRaisesRegex(ValueError, name):
                    runners.build()
                (root / name).write_bytes(b'fixture')
            self.assertEqual(runners.build(), str(root))
            tools.assert_not_called()
            self.assertEqual(process.mock_calls, [])

    def test_cross_build_is_separate_from_the_client_and_keeps_identical_outputs(self):
        with tempfile.TemporaryDirectory(prefix="vibe build ") as folder, \
                patch.object(runners, "ROOT", Path(folder)), \
                patch.dict(os.environ, {"DGL_VIBE_RUNNERS_DIR": "", "CARGO_TARGET_DIR": "client path",
                                        "RUSTFLAGS": "client flags", "CC": "client compiler"}), \
                patch.object(runners, "tool_path", return_value="fixture"), \
                patch.object(runners, "check_version") as version, \
                patch.object(runners.subprocess, "check_output", return_value="aarch64-apple-darwin\n"), \
                patch.object(runners.subprocess, "run") as run:
            triples = set(runners.TARGETS.values())
            self.assertEqual(len(triples), 5)
            for triple in triples:
                path = Path(folder) / 'target/vibe-cross' / triple / 'vibe'
                path.mkdir(parents=True)
                binary = 'dgl-vibe.exe' if 'windows' in triple else 'dgl-vibe'
                (path / binary).write_bytes(triple.encode())
            staged = Path(runners.build())
            self.assertEqual(run.call_count, 2)
            version.assert_called_once_with()
            install, build = run.call_args_list
            self.assertEqual(install.args[0], ["rustup", "target", "add", *sorted(triples - {"aarch64-apple-darwin"})])
            command = build.args[0]
            self.assertEqual(command[:7], ['cargo', 'zigbuild', '--locked', '-p', 'dgl-vibe', '--profile', 'vibe'])
            self.assertEqual({command[i + 1] for i, arg in enumerate(command) if arg == "--target"}, triples)
            env = build.kwargs["env"]
            self.assertFalse({"CC", "RUSTFLAGS", "CARGO_TARGET_DIR"}.intersection(env))
            self.assertIn("--remap-path-prefix", env["CARGO_ENCODED_RUSTFLAGS"])
            for name, triple in runners.TARGETS.items():
                self.assertEqual((staged / name).read_bytes(), triple.encode())
                os.utime(staged / name, (100000, 100000))
            runners.build()
            for name in runners.TARGETS:
                self.assertEqual((staged / name).stat().st_mtime, 100000)
