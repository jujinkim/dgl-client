#!/usr/bin/env python3
"""Shared adb argument builders for the dedicated-emulator Android instrumentation scripts."""
import os
from pathlib import Path
import re
import subprocess
from verify_android_results import EXPECTED_ANDROID, expected_for_selection

PACKAGE = "kim.jujin.dglc"
RUNNER = PACKAGE + ".test/androidx.test.runner.AndroidJUnitRunner"
NOTIFICATION_CLASS = PACKAGE + ".AgentNotificationTest"
NOTIFICATION_TEST = NOTIFICATION_CLASS + ".channelPermissionAndClickIntentRetainOnlyEventId"
POST_NOTIFICATIONS = "android.permission.POST_NOTIFICATIONS"
# Repository-relative; the single Debug APK and its instrumentation APK.
APKS = ("androidApp/build/outputs/apk/debug/androidApp-debug.apk",
        "androidApp/build/outputs/apk/androidTest/debug/androidApp-debug-androidTest.apk")
# Disposable SSH credentials go over stdin into app-private cache, never as adb arguments.
WRITE_FIXTURE = ["shell", "run-as", PACKAGE, "sh", "-c", '"mkdir -p cache && cat > cache/integration.json"']
REMOVE_FIXTURE = ["shell", "run-as", PACKAGE, "rm", "-f", "cache/integration.json"]


def adb_base(serial, sdk=None):
    return [str(Path(sdk if sdk is not None else os.environ["ANDROID_HOME"]) / "platform-tools/adb"), "-s", serial]


def restore_setting(namespace, key, value):
    """adb args putting back a value read by `settings get`; "null" means it was unset."""
    if value == "null":
        return ["shell", "settings", "delete", namespace, key]
    return ["shell", "settings", "put", namespace, key, value]


def notification_granted(run):
    state = run(["shell", "dumpsys", "package", PACKAGE]).stdout.decode()
    values = re.findall(r"^\s*" + re.escape(POST_NOTIFICATIONS) + r": granted=(true|false)\b", state, re.M)
    if len(values) != 1:
        raise ValueError("Cannot determine the dedicated emulator's notification permission")
    return values[0] == "true"


def instrument(run, selection=None):
    """Run the permission test in its own process before other tests can grant notifications."""
    expected = EXPECTED_ANDROID if selection is None else expected_for_selection(selection)

    def launch(options, names):
        args = ["shell", "am", "instrument", "-w", "-r", "-e", "dgl.fixture", "true", *options, RUNNER]
        return run(args, timeout=240).stdout.decode(), names

    def classes(value):
        return ["-e", "class", value] if value else []

    if NOTIFICATION_TEST not in expected:
        return [launch(classes(selection), expected)]

    def permission(grant):
        run(["shell", "pm", "grant" if grant else "revoke", PACKAGE, POST_NOTIFICATIONS])
        if notification_granted(run) != grant:
            raise ValueError("Failed to change notification permission")

    original = notification_granted(run)
    try:
        # Always exercise a real grant -> revoke transition, outside the instrumented process.
        if not original:
            permission(True)
        permission(False)
        group = {name for name in expected if name.startswith(NOTIFICATION_CLASS + ".")}
        selected = selection.split(",") if selection else [NOTIFICATION_CLASS]
        notifications = [item for item in selected if item.split("#")[0] == NOTIFICATION_CLASS]
        runs = [launch([*classes(",".join(notifications)), "-e", "dgl.notificationDenied", "true"], group)]
        if expected - group:
            others = [item for item in selected if item not in notifications]
            options = classes(",".join(others)) if selection else ["-e", "notClass", NOTIFICATION_CLASS]
            runs.append(launch(options, expected - group))
        return runs
    finally:
        permission(original)


def ssh_fixture(environ=None):
    """Fixture JSON fields exported by scripts/integration.py's isolated SSH server."""
    env = os.environ if environ is None else environ
    read = lambda name: Path(env[name]).read_text(encoding="utf-8")
    return {"port": int(env["DGL_TEST_PORT"]), "user": env["DGL_TEST_USER"], "fingerprint": env["DGL_TEST_FINGERPRINT"],
            "key": read("DGL_TEST_KEY_FILE"), "rsa": read("DGL_TEST_RSA_FILE"),
            "encrypted": read("DGL_TEST_ENCRYPTED_FILE"), "passphrase": env["DGL_TEST_PASSPHRASE"]}


def pull_cache_png(base, name, timeout=None):
    """Return cache/<name>.png from the app sandbox, or None when absent or not a PNG."""
    image = subprocess.run(base + ["exec-out", "run-as", PACKAGE, "cat", f"cache/{name}.png"], capture_output=True, timeout=timeout)
    return image.stdout if image.returncode == 0 and image.stdout.startswith(b"\x89PNG") else None
