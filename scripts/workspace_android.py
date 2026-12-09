#!/usr/bin/env python3
"""Bounded API36 workspace and compact-input regression checks; restore display settings."""
import argparse
import os
from pathlib import Path
import subprocess

from android_device import APKS, PACKAGE, RUNNER, adb_base, pull_cache_png, restore_setting
from verify_android_results import expected_for_selection, verify

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts/android-workspace"
SERIAL = os.environ["ANDROID_SERIAL"]
ADB = adb_base(SERIAL)
MOBILE_SCREENSHOTS = ("mobile-light-portrait", "mobile-dark-landscape", "mobile-composer-portrait",
                      "mobile-composer-landscape", "mobile-failure")


def run(*args, timeout=120):
    return subprocess.run(ADB + list(args), check=True, capture_output=True, timeout=timeout).stdout.decode().strip()


def run_section(name, classes):
    log = OUT / f"{name}.txt"
    log.unlink(missing_ok=True)
    screenshots = MOBILE_SCREENSHOTS if name == "mobile-capture" else ()
    for image in screenshots:
        (OUT / f"{image}.png").unlink(missing_ok=True)
        run("shell", "run-as", PACKAGE, "rm", "-f", f"cache/{image}.png")
    try:
        result = run("shell", "am", "instrument", "-w", "-r", "-e", "class", classes, RUNNER, timeout=240)
        log.write_text(result + "\n")
        print(result)
        verify(result, expected_for_selection(classes))
    finally:
        for image in screenshots:
            data = pull_cache_png(ADB, image, timeout=10)
            if data is not None:
                (OUT / f"{image}.png").write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--section", action="append", choices=("workspace", "mobile-input", "compact", "mobile-capture"),
                        help="Run selected sections. Default: workspace, mobile-input and compact.")
    args = parser.parse_args()
    assert SERIAL.startswith("emulator-"), "Use a dedicated emulator"
    assert run("shell", "getprop", "ro.build.version.sdk") == "36"
    OUT.mkdir(parents=True, exist_ok=True)
    for apk in APKS:
        run("install", "-r", str(ROOT / apk))
    original = {}
    for key in ("size", "density"):
        output = run("shell", "wm", key)
        original[key] = next((line.split(": ", 1)[1] for line in output.splitlines() if line.startswith("Override")), "reset")
    settings = {("secure", "show_ime_with_hard_keyboard"): "1", ("system", "font_scale"): "1.0",
                ("global", "window_animation_scale"): "0", ("global", "transition_animation_scale"): "0"}
    old_settings = {key: run("shell", "settings", "get", *key) for key in settings}
    try:
        for key, value in settings.items():
            run("shell", "settings", "put", *key, value)
        run("shell", "wm", "density", "160")
        run("shell", "wm", "size", "839x1000")
        selections = [("workspace", "kim.jujin.dglc.AndroidWorkspaceTest", None),
                      ("mobile-input", "kim.jujin.dglc.AndroidMobileInputTest", "320x760"),
                      ("compact", "kim.jujin.dglc.AndroidVolumeKeyTest,kim.jujin.dglc.AndroidHierarchyTest", "411x914"),
                      ("mobile-capture", "kim.jujin.dglc.AndroidMobileInputTest,kim.jujin.dglc.AndroidPlatformTest", "320x760")]
        sections = args.section or ("workspace", "mobile-input", "compact")
        for name, classes, size in selections:
            if name not in sections:
                continue
            if size:
                run("shell", "am", "force-stop", "kim.jujin.dglc")
                run("shell", "wm", "size", size)
            run_section(name, classes)
    finally:
        run("shell", "am", "force-stop", "kim.jujin.dglc")
        for key, value in original.items():
            run("shell", "wm", key, value)
        for key, value in old_settings.items():
            run(*restore_setting(*key, value))


if __name__ == "__main__":
    main()
