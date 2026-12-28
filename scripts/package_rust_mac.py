#!/usr/bin/env python3
"""Create a separate local GPUI candidate app; never installs or changes the default app."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
from app_version import from_cargo, version_code
from collect_rust_notices import collect, host_target
from prune_rust_cache import after_build
from build_vibe_runners import build as build_vibe_runners

ROOT = Path(__file__).resolve().parents[1]

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--release", action="store_true")
    args = parser.parse_args()
    env = dict(os.environ, DGL_VIBE_RUNNERS_DIR=build_vibe_runners(), DEVELOPER_DIR="/Applications/Xcode.app/Contents/Developer")
    subprocess.run(["cargo", "build", "--locked", "-p", "dgl-desktop"] + (["--release"] if args.release else []), cwd=ROOT, env=env, check=True)
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT))
    version = from_cargo(next(p["version"] for p in metadata["packages"] if p["name"] == "dgl-desktop"))
    release, revision = version.rsplit(".", 1)
    output = ROOT / "artifacts/rust-candidate/mac"
    app = output / "DaGaLi.app/Contents"
    (app / "MacOS").mkdir(parents=True, exist_ok=True)
    (app / "Resources").mkdir(exist_ok=True)
    binary = app / "MacOS/dgl-desktop"
    shutil.copy2(Path(metadata["target_directory"]) / ("release" if args.release else "debug") / "dgl-desktop", binary)
    shutil.copy2(ROOT / "desktop/resources/dgl.icns", app / "Resources/dgl.icns")
    (app / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "kim.jujin.dglc", "CFBundleName": "DaGaLi", "CFBundleDisplayName": "DaGaLi",
        "CFBundleExecutable": "dgl-desktop", "CFBundlePackageType": "APPL", "CFBundleVersion": revision, "CFBundleShortVersionString": release,
        "NSHighResolutionCapable": True, "CFBundleIconFile": "dgl.icns"}))
    for name in ["NOTICE", "LICENSE-APACHE-GPUI"]:
        shutil.copy2(ROOT / "desktop" / name, app / "Resources" / name)
    shutil.copy2(ROOT / "licenses/simple-icons-LICENSE.md", app / "Resources/simple-icons-LICENSE.md")
    # cargo build above has no --target, so the bundled binary is built for the host triple.
    collect("dgl-desktop", app / "Resources/third-party-rust", target=host_target())
    # Local ad-hoc signing only; no Developer ID or notarization is claimed.
    subprocess.run(["codesign", "--force", "--sign", "-", str(app.parent)], check=True)
    subprocess.run(["codesign", "--verify", "--strict", str(app.parent)], check=True)
    (output / "build.json").write_text(json.dumps({"version": version, "versionCode": version_code(version),
        "profile": "release" if args.release else "debug", "arch": "aarch64-apple-darwin",
        "signing": "local-ad-hoc", "notarized": False, "binarySha256": hashlib.sha256(binary.read_bytes()).hexdigest()}, indent=2) + "\n")
    print(app.parent)
    after_build(ROOT, metadata["target_directory"])

if __name__ == "__main__":
    main()
