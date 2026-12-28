#!/usr/bin/env python3
"""Build a DEB and an AppImage from one Ubuntu 24.04 x86_64 release binary."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import tempfile
import urllib.request
from app_version import from_cargo, version_code
from collect_rust_notices import collect
from prune_rust_cache import after_build
from build_vibe_runners import build as build_vibe_runners
ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-gnu"
DOC_DIR = Path("usr/share/doc/dagali")
ENTRY = Path("usr/share/applications/kim.jujin.dglc.desktop")
ICON_NAME = "kim.jujin.dglc.png"
BINARY = Path("usr/bin/dgl-desktop")
TOOLS = {
    "appimagetool": ("https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage",
                     "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"),
    "runtime": ("https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64",
                "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"),
}
APP_RUN = '''#!/bin/sh
set -eu
APPDIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export APPDIR
exec "$APPDIR/usr/bin/dgl-desktop" "$@"
'''
DESKTOP = '''[Desktop Entry]
Type=Application
Name=DaGaLi
Comment=Persistent SSH and local tmux workspaces
Exec=dgl-desktop
Icon=kim.jujin.dglc
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass=kim.jujin.dglc
'''


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tool(name, cache):
    url, digest = TOOLS[name]
    cache.mkdir(parents=True, exist_ok=True)
    path = cache / f"{name}-{digest[:16]}"
    if not path.exists():
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as out:
            temporary = Path(out.name)
            try:
                with urllib.request.urlopen(url, timeout=120) as source:
                    shutil.copyfileobj(source, out)
                out.close()
                if sha256(temporary) != digest:
                    raise ValueError(f"{name} SHA-256 mismatch")
                temporary.replace(path)
            finally:
                temporary.unlink(missing_ok=True)
    if sha256(path) != digest:
        raise ValueError(f"{name} SHA-256 mismatch; remove corrupt cache file")
    path.chmod(0o755)
    return path


def verify_executable(path):
    with path.open('rb') as binary:
        header = binary.read(64)
    if len(header) < 64 or header[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", header, 18)[0] != 62:
        raise ValueError("Expected an x86_64 Linux ELF executable")


def stage(binary, root, version):
    verify_executable(binary)
    for path in [BINARY, ENTRY, DOC_DIR / "copyright"]:
        (root / path).parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(binary, root / BINARY)
    (root / BINARY).chmod(0o755)
    (root / ENTRY).write_text(DESKTOP)
    for size in (48, 256):
        icons = root / f"usr/share/icons/hicolor/{size}x{size}/apps"
        icons.mkdir(parents=True)
        shutil.copy2(ROOT / f"assets/app-icon/linux-{size}.png", icons / ICON_NAME)
    docs = root / DOC_DIR
    shutil.copy2(ROOT / "LICENSE", docs / "copyright")
    for source in ["desktop/NOTICE", "desktop/LICENSE-APACHE-GPUI", "licenses/simple-icons-LICENSE.md", "docs/LINUX.md"]:
        shutil.copy2(ROOT / source, docs)
    build = {"version": version, "versionCode": version_code(version), "profile": "release", "arch": TARGET, "minimumOs": "Ubuntu 24.04",
             "binarySha256": sha256(binary), "runtimeValidation": "not-performed", "tools": TOOLS}
    (docs / "build.json").write_text(json.dumps(build, indent=2) + "\n")
    return build


def prepare_appimage(appdir):
    (appdir / "AppRun").write_text(APP_RUN)
    (appdir / "AppRun").chmod(0o755)
    shutil.copy2(appdir / ENTRY, appdir / ENTRY.name)
    for name in [ICON_NAME, ".DirIcon"]:
        shutil.copy2(ROOT / "assets/app-icon/icon.png", appdir / name)
    docs = appdir / DOC_DIR
    runtime_notices = ROOT / "desktop/resources/linux"
    provenance = json.loads((runtime_notices / "AppImage-runtime-source.json").read_text())
    if provenance["runtimeSha256"] != TOOLS["runtime"][1]:
        raise ValueError("AppImage runtime source evidence does not match the pinned runtime")
    if sha256(runtime_notices / "AppImage-runtime-LICENSE") != provenance["licenseSha256"]:
        raise ValueError("AppImage runtime license SHA-256 mismatch")
    for source in runtime_notices.iterdir():
        if source.is_file():
            shutil.copy2(source, docs)


def prepare_deb(root, version):
    control = root / "DEBIAN/control"
    control.parent.mkdir(mode=0o755)
    control.write_text(f"""Package: dagali
Version: {version}
Architecture: amd64
Maintainer: Jujin Kim <jujinkim@users.noreply.github.com>
Section: x11
Priority: optional
Homepage: https://ddal.ggak.life
Depends: libc6 (>= 2.39), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libvulkan1, hicolor-icon-theme
Recommends: mesa-vulkan-drivers | vulkan-icd, fontconfig, xdg-desktop-portal
Suggests: tmux
Description: GUI terminal for persistent SSH and tmux sessions
 DaGaLi reconnects SSH sessions and reattaches remote tmux workspaces.
""")


def verify_payload(root, build):
    verify_executable(root / BINARY)
    if sha256(root / BINARY) != build["binarySha256"]:
        raise ValueError("Packaged binary does not match Release build")
    for path in root.rglob("*.so*"):
        if path.name.endswith(".so") or ".so." in path.name:
            raise ValueError(f"Shared library must come from the host: {path.relative_to(root)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "artifacts/rust-candidate/linux")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("Build natively on Ubuntu 24.04 x86_64 (see docs/LINUX.md)")
    os_release = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    os_release = {key: value.strip('"\'') for key, value in os_release.items()}
    if os_release.get("ID") != "ubuntu" or os_release.get("VERSION_ID") != "24.04":
        parser.error("The distribution build baseline is Ubuntu 24.04; newer OS builds can break compatibility")
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "dgl-desktop", "--target", TARGET],
                   env=dict(os.environ, DGL_VIBE_RUNNERS_DIR=build_vibe_runners()), cwd=ROOT, check=True)
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT))
    version = from_cargo(next(p["version"] for p in metadata["packages"] if p["name"] == "dgl-desktop"))
    binary = Path(metadata["target_directory"]) / TARGET / "release/dgl-desktop"
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    cache = ROOT / ".tools/appimage"
    appimagetool, runtime = tool("appimagetool", cache), tool("runtime", cache)
    with tempfile.TemporaryDirectory(prefix="dgl-linux-", dir=output) as temp:
        work = Path(temp)
        deb_root = work / "dagali"
        appdir = work / "DaGaLi.AppDir"
        build = stage(binary, deb_root, version)
        collect("dgl-desktop", deb_root / DOC_DIR / "third-party-rust", target=TARGET)
        subprocess.run(["desktop-file-validate", deb_root / ENTRY], check=True)
        shutil.copytree(deb_root / "usr", appdir / "usr")

        prepare_deb(deb_root, version)
        deb = work / f"dagali_{version}_amd64.deb"
        subprocess.run(["dpkg-deb", "--root-owner-group", "--build", deb_root, deb], check=True)
        deb_extracted = work / "deb-extracted"
        subprocess.run(["dpkg-deb", "--extract", deb, deb_extracted], check=True)
        verify_payload(deb_extracted, build)

        prepare_appimage(appdir)
        image = work / f"DaGaLi-{version}-x86_64.AppImage"
        subprocess.run([appimagetool, "--appimage-extract-and-run", "--runtime-file", runtime, appdir, image],
                       env={**os.environ, "ARCH": "x86_64", "VERSION": version}, check=True)
        image.chmod(0o755)
        subprocess.run([image, "--appimage-extract"], cwd=work, check=True, stdout=subprocess.DEVNULL)
        verify_payload(work / "squashfs-root", build)

        metadata_path = work / "build.json"
        shutil.copy2(deb_root / DOC_DIR / "build.json", metadata_path)
        files = [deb, image, metadata_path]
        sums = work / "SHA256SUMS"
        sums.write_text("".join(f"{sha256(path)}  {path.name}\n" for path in files))
        for path in [*files, sums]:
            path.replace(output / path.name)
    print(output / deb.name)
    print(output / image.name)
    after_build(ROOT, metadata["target_directory"])


if __name__ == "__main__":
    main()
