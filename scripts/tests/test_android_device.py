import importlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import android_device as device
from verify_android_results import EXPECTED_ANDROID, expected_for_selection, verify_runs

ROOT = Path(__file__).resolve().parents[2]


class AndroidDeviceTest(unittest.TestCase):
    def test_permission_revocation_is_external_and_restores_the_previous_grant(self):
        method = device.NOTIFICATION_TEST.replace("Test.", "Test#")
        other = device.PACKAGE + ".AndroidMobileInputTest#landscapeInputStaysAboveImeWithExpandedPaneTools"
        for original in (False, True):
            for selection in (method, device.NOTIFICATION_CLASS + "," + other, None):
                with self.subTest(granted=original, selection=selection):
                    granted = original
                    calls = []
                    def run(args, **kwargs):
                        nonlocal granted
                        calls.append(args)
                        if args[1] == "dumpsys":
                            value = f"{device.POST_NOTIFICATIONS}: granted={str(granted).lower()}, flags=[]"
                        elif args[1] == "pm":
                            granted = args[2] == "grant"
                            value = ""
                        else:
                            self.assertEqual(args[1:3], ["am", "instrument"])
                            if "dgl.notificationDenied" in args:
                                self.assertFalse(granted)
                                self.assertEqual(calls[-3][2], "revoke")
                                granted = True
                            if "notClass" in args:
                                self.assertEqual(args[-2], device.NOTIFICATION_CLASS)
                                names = EXPECTED_ANDROID - expected_for_selection(device.NOTIFICATION_CLASS)
                            else:
                                names = expected_for_selection(args[args.index("class") + 1])
                            value = ""
                            for name in names:
                                cls, test = name.rsplit(".", 1)
                                value += f"INSTRUMENTATION_STATUS: class={cls}\nINSTRUMENTATION_STATUS: test={test}\nINSTRUMENTATION_STATUS_CODE: 0\n"
                            value += f"OK ({len(names)} tests)"
                        return subprocess.CompletedProcess(args, 0, value.encode())
                    expected = expected_for_selection(selection) if selection else EXPECTED_ANDROID
                    runs = device.instrument(run, selection)
                    self.assertEqual(granted, original)
                    self.assertEqual(len(expected), verify_runs(runs, expected)["passed"])
                    with self.assertRaises(ValueError):
                        verify_runs(runs[:-1], expected)
                    with self.assertRaises(ValueError):
                        verify_runs(runs + runs, expected)

    def test_notification_restore_runs_after_failure_and_unrelated_tests_leave_permissions_alone(self):
        with patch.object(device, "notification_granted", side_effect=[True, False, True]), \
                patch("subprocess.run") as run:
            run.side_effect = [None, subprocess.TimeoutExpired("instrument", 1), None]
            with self.assertRaises(subprocess.TimeoutExpired):
                device.instrument(run, device.NOTIFICATION_CLASS)
            self.assertEqual(run.call_args.args[0], ["shell", "pm", "grant", device.PACKAGE, device.POST_NOTIFICATIONS])
        with patch("subprocess.run") as run:
            device.instrument(run, device.NOTIFICATION_CLASS + "#nativeInboxDeduplicatesVisibleReadAndDoesNotResolveObservation")
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0][1], "am")

    def test_adb_base_uses_sdk_platform_tools_and_serial(self):
        self.assertEqual(device.adb_base("emulator-5554", sdk="/sdk"), [str(Path("/sdk/platform-tools/adb")), "-s", "emulator-5554"])
        with patch.dict(os.environ, {"ANDROID_HOME": "/home-sdk"}):
            self.assertEqual(device.adb_base("emulator-5580")[0], str(Path("/home-sdk/platform-tools/adb")))

    def test_restore_setting_deletes_unset_values(self):
        self.assertEqual(device.restore_setting("secure", "show_ime_with_hard_keyboard", "null"),
                         ["shell", "settings", "delete", "secure", "show_ime_with_hard_keyboard"])
        self.assertEqual(device.restore_setting("system", "font_scale", "1.15"),
                         ["shell", "settings", "put", "system", "font_scale", "1.15"])
        self.assertEqual(device.restore_setting("global", "window_animation_scale", "0"),
                         ["shell", "settings", "put", "global", "window_animation_scale", "0"])

    def test_ssh_fixture_reads_files_and_keeps_fields(self):
        with tempfile.TemporaryDirectory() as temporary:
            files = {}
            for name in ("KEY", "RSA", "ENCRYPTED"):
                path = Path(temporary) / name
                path.write_text(name.lower() + "-é\n", encoding="utf-8")
                files[f"DGL_TEST_{name}_FILE"] = str(path)
            env = dict(files, DGL_TEST_PORT="2222", DGL_TEST_USER="tester", DGL_TEST_FINGERPRINT="SHA256:x", DGL_TEST_PASSPHRASE="secret")
            self.assertEqual(device.ssh_fixture(env), {"port": 2222, "user": "tester", "fingerprint": "SHA256:x", "key": "key-é\n",
                                                       "rsa": "rsa-é\n", "encrypted": "encrypted-é\n", "passphrase": "secret"})

    def test_fixture_commands_stay_inside_app_cache(self):
        self.assertEqual(device.WRITE_FIXTURE, ["shell", "run-as", "kim.jujin.dglc", "sh", "-c", '"mkdir -p cache && cat > cache/integration.json"'])
        self.assertEqual(device.REMOVE_FIXTURE, ["shell", "run-as", "kim.jujin.dglc", "rm", "-f", "cache/integration.json"])
        self.assertEqual(device.RUNNER, "kim.jujin.dglc.test/androidx.test.runner.AndroidJUnitRunner")
        self.assertEqual(device.APKS[0], "androidApp/build/outputs/apk/debug/androidApp-debug.apk")

    def test_pull_cache_png_requires_success_and_png_header(self):
        cases = [(0, b"\x89PNG\r\n", b"\x89PNG\r\n"), (0, b"cat: no such file", None), (1, b"\x89PNG", None)]
        for returncode, stdout, expected in cases:
            with self.subTest(returncode=returncode, stdout=stdout), \
                 patch.object(device.subprocess, "run", return_value=subprocess.CompletedProcess([], returncode, stdout, b"")) as run:
                self.assertEqual(device.pull_cache_png(["adb", "-s", "e"], "ui-failure", timeout=10), expected)
                run.assert_called_once_with(["adb", "-s", "e", "exec-out", "run-as", "kim.jujin.dglc", "cat", "cache/ui-failure.png"],
                                            capture_output=True, timeout=10)


class WorkspaceScriptTest(unittest.TestCase):
    def setUp(self):
        with patch.dict(os.environ, {"ANDROID_HOME": "/sdk", "ANDROID_SERIAL": "emulator-5580"}):
            sys.modules.pop("workspace_android", None)
            self.workspace = importlib.import_module("workspace_android")

    def test_settings_and_display_are_restored_after_failure(self):
        calls = []
        replies = {("shell", "getprop", "ro.build.version.sdk"): "36", ("shell", "wm", "size"): "Physical size: 1080x2400",
                   ("shell", "wm", "density"): "Physical density: 420\nOverride density: 300",
                   ("shell", "settings", "get", "system", "font_scale"): "1.15"}

        def fake(command, **kwargs):
            args = tuple(command[3:])
            calls.append(args)
            if args[:3] == ("shell", "am", "instrument"):
                raise subprocess.CalledProcessError(1, command)
            return subprocess.CompletedProcess(command, 0, replies.get(args, "null").encode(), b"")

        workspace = self.workspace
        with tempfile.TemporaryDirectory() as temporary, patch.object(workspace, "OUT", Path(temporary)), \
             patch.object(workspace.subprocess, "run", side_effect=fake), patch.object(sys, "argv", ["workspace_android.py"]):
            with self.assertRaises(subprocess.CalledProcessError):
                workspace.main()
        self.assertIn(("install", "-r", str(ROOT / device.APKS[0])), calls)
        self.assertIn(("install", "-r", str(ROOT / device.APKS[1])), calls)
        restored = calls[calls.index(("shell", "am", "force-stop", "kim.jujin.dglc")):]
        self.assertEqual(restored[1:], [
            ("shell", "wm", "size", "reset"), ("shell", "wm", "density", "300"),
            ("shell", "settings", "delete", "secure", "show_ime_with_hard_keyboard"),
            ("shell", "settings", "put", "system", "font_scale", "1.15"),
            ("shell", "settings", "delete", "global", "window_animation_scale"),
            ("shell", "settings", "delete", "global", "transition_animation_scale")])

    def test_mobile_capture_collects_current_failure_screenshot_and_clears_stale_images(self):
        workspace = self.workspace
        png = b"\x89PNG\r\n"
        classes = "kim.jujin.dglc.AndroidMobileInputTest,kim.jujin.dglc.AndroidPlatformTest"

        def fake_run(*args, **kwargs):
            if args == ("shell", "getprop", "ro.build.version.sdk"):
                return "36"
            if args[:3] == ("shell", "am", "instrument"):
                raise subprocess.CalledProcessError(1, args)
            return "null"

        def screenshot(base, name, timeout):
            return png if name == "mobile-failure" else None

        with tempfile.TemporaryDirectory() as temporary, patch.object(workspace, "OUT", Path(temporary)), \
             patch.object(workspace, "run", side_effect=fake_run) as run, \
             patch.object(workspace, "pull_cache_png", side_effect=screenshot), \
             patch.object(sys, "argv", ["workspace_android.py", "--section", "mobile-capture"]):
            stale = Path(temporary) / "mobile-light-portrait.png"
            stale.write_bytes(png)
            log = Path(temporary) / "mobile-capture.txt"
            log.write_text("previous run")
            with self.assertRaises(subprocess.CalledProcessError):
                workspace.main()
            self.assertFalse(stale.exists())
            self.assertFalse(log.exists())
            self.assertEqual((Path(temporary) / "mobile-failure.png").read_bytes(), png)
            run.assert_any_call("shell", "run-as", device.PACKAGE, "rm", "-f", "cache/mobile-failure.png")
            run.assert_any_call("shell", "am", "instrument", "-w", "-r", "-e", "class", classes, device.RUNNER, timeout=240)


if __name__ == "__main__":
    unittest.main()
