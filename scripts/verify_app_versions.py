#!/usr/bin/env python3
"""Check displayed/generated versions against Cargo's workspace version and built packages."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
from xml.etree import ElementTree
import zipfile
from app_version import from_cargo, msix_version, version_code

ROOT = Path(__file__).resolve().parents[1]


def workspace_version(root=None):
    root = root or ROOT  # Read at call time so a patched ROOT applies.
    section = (root / "Cargo.toml").read_text().split("[workspace.package]", 1)[1].split("\n[", 1)[0]
    match = re.search(r'^version\s*=\s*"([^"]+)"\s*$', section, re.M)
    if not match:
        raise ValueError("Cargo.toml is missing workspace.package.version")
    return from_cargo(match[1])


def android_version_code(root=None):
    version = workspace_version(root)
    code = version_code(version)
    if not 1 <= code <= 2_100_000_000:
        raise ValueError(f"versionCode {code} for {version} is outside Google Play's supported range")
    return str(code)


def check_build(output, version):
    build = json.loads((output / "build.json").read_text())
    assert build["version"] == version and build["versionCode"] == version_code(version), output
    return build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--android", action="store_true", help="Check Kotlin and the Debug APK (default when no platform is selected)")
    parser.add_argument("--mac", action="store_true", help="Check the packaged macOS app")
    parser.add_argument("--windows", action="store_true", help="Check the native Windows package metadata")
    parser.add_argument("--linux", action="store_true", help="Check DEB and AppImage versions and checksums")
    args = parser.parse_args()
    version = workspace_version()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT))
    for package in metadata["packages"]:
        if package["name"] == "dgl-vibe":
            continue  # Versioned on its own by vibe_runner_version.py.
        assert from_cargo(package["version"]) == version, package["name"]
    checked = ["Cargo"]
    if args.android or not (args.mac or args.windows or args.linux):
        kotlin = (ROOT / "app/build/generated/appVersion/kim/jujin/dglc/AppVersion.kt").read_text()
        assert f'const val APP_VERSION = "{version}"' in kotlin, "Kotlin display version"
        sdk = Path(os.environ.get("ANDROID_HOME", str(Path.home() / "Library/Android/sdk")))
        apk = ROOT / "androidApp/build/outputs/apk/debug/androidApp-debug.apk"
        badging = subprocess.check_output([str(sdk / "build-tools/36.0.0/aapt"), "dump", "badging", str(apk)], text=True)
        assert re.search(r"versionCode='([^']+)' versionName='([^']+)'", badging).groups() == (android_version_code(), version), "APK version"
        checked.append("Kotlin/Android")
    if args.mac:
        output = ROOT / "artifacts/rust-candidate/mac"
        info = plistlib.loads((output / "DaGaLi.app/Contents/Info.plist").read_bytes())
        assert (info["CFBundleShortVersionString"], info["CFBundleVersion"]) == tuple(version.rsplit(".", 1)), "macOS bundle version"
        check_build(output, version)
        checked.append("macOS")
    if args.windows:
        output = ROOT / "artifacts/rust-candidate/windows"
        build = check_build(output, version)
        with zipfile.ZipFile(output / "dgl-rust-windows-x64.zip") as archive:
            assert json.loads(archive.read("dgl-rust-windows-x64/build.json")) == build, "Windows ZIP metadata"
        msix = output / "dgl-rust-windows-x64.msix"
        if msix.is_file():  # Optional; ZIP-only builds remove any earlier MSIX.
            with zipfile.ZipFile(msix) as package:
                identity = ElementTree.fromstring(package.read("AppxManifest.xml")).find(
                    "{http://schemas.microsoft.com/appx/manifest/foundation/windows10}Identity")
                assert identity.get("Version") == build["msixVersion"] == msix_version(version), "Windows MSIX version"
        checked.append("Windows ZIP/MSIX" if msix.is_file() else "Windows ZIP")
    if args.linux:
        output = ROOT / "artifacts/rust-candidate/linux"
        build = check_build(output, version)
        assert build["arch"] == "x86_64-unknown-linux-gnu", "Linux build metadata"
        image = output / f"DaGaLi-{version}-x86_64.AppImage"
        deb = output / f"dagali_{version}_amd64.deb"
        checksums = dict(line.split("  ", 1)[::-1] for line in (output / "SHA256SUMS").read_text().splitlines())
        for path in [deb, image, output / "build.json"]:
            assert hashlib.sha256(path.read_bytes()).hexdigest() == checksums[path.name], "Linux package checksum"
        fields = subprocess.check_output(["dpkg-deb", "--field", deb, "Package", "Version", "Architecture"], text=True)
        control = dict(line.split(": ", 1) for line in fields.splitlines())
        assert control == {"Package": "dagali", "Version": version, "Architecture": "amd64"}, "Linux DEB control"
        checked.append("Linux DEB/AppImage")
    print(f"App/package versions match Cargo.toml: {version} ({', '.join(checked)})")


if __name__ == "__main__":
    main()
