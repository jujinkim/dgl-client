import os
import re
from pathlib import Path
import struct
import json
import hashlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import package_rust_linux as package

class LinuxPackageTests(unittest.TestCase):
    def test_locked_libc_still_has_what_the_xattr_of_gpui_needs_on_linux(self):
        # macOS and Windows build without it, so only this check or the Linux CI notices.
        lock = (SCRIPTS.parent / "Cargo.lock").read_text(encoding="utf-8")
        versions = dict(re.findall(r'name = "(libc|xattr)"\nversion = "([^"]+)"', lock))
        if versions.get("xattr") == "0.2.3":
            self.assertLessEqual(tuple(map(int, versions["libc"].split("."))), (0, 2, 189),
                                 "libc 0.2.190 removed ENOATTR on Linux")

    def test_both_packages_use_the_same_payload_and_host_libraries(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "dgl-desktop"
            header = bytearray(64)
            header[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", header, 18, 62)
            binary.write_bytes(header)
            for kind in ("deb", "AppImage"):
                with self.subTest(kind=kind):
                    dest = root / kind
                    build = package.stage(binary, dest, "0.1.2.3")
                    self.assertEqual(build["versionCode"], 10_200_003)
                    if kind == "deb":
                        package.prepare_deb(dest, "0.1.2.3")
                        control = (dest / "DEBIAN/control").read_text()
                        self.assertIn("Version: 0.1.2.3\n", control)
                        depends = next(line for line in control.splitlines() if line.startswith("Depends:"))
                        for dep in ["libwayland-client0", "libxcb1", "libvulkan1", "libxkbcommon-x11-0"]:
                            self.assertIn(dep, depends)
                        self.assertFalse((dest / "AppRun").exists())
                        self.assertFalse((dest / package.DOC_DIR / "AppImage-runtime-LICENSE").exists())
                    else:
                        package.prepare_appimage(dest)
                        self.assertTrue((dest / "AppRun").stat().st_mode & 0o111)
                        self.assertTrue((dest / ".DirIcon").is_file())
                        self.assertTrue((dest / package.DOC_DIR / "AppImage-runtime-LICENSE").is_file())
                    package.verify_payload(dest, build)
                    self.assertEqual(build["runtimeValidation"], "not-performed")
                    self.assertTrue((dest / package.DOC_DIR / "NOTICE").is_file())
                    self.assertTrue((dest / package.DOC_DIR / "copyright").is_file())
                    self.assertTrue((dest / package.ENTRY).is_file())
                    for size in (48, 256):
                        icon = dest / f"usr/share/icons/hicolor/{size}x{size}/apps/kim.jujin.dglc.png"
                        self.assertEqual(struct.unpack_from(">II", icon.read_bytes(), 16), (size, size))
                    self.assertFalse((dest / "usr/bin/tmux").exists())
                    libs = dest / "usr/lib"
                    libs.mkdir()
                    (libs / "libwayland-client.so.0").touch()
                    with self.assertRaisesRegex(ValueError, "libwayland-client"):
                        package.verify_payload(dest, build)
            binary.write_bytes(b"MZ" + bytes(62))
            with self.assertRaises(ValueError):
                package.verify_executable(binary)

    def test_corrupt_cached_tools_are_rejected_before_execution(self):
        with tempfile.TemporaryDirectory() as temp:
            cache = Path(temp)
            digest = package.TOOLS["appimagetool"][1]
            (cache / f"appimagetool-{digest[:16]}").write_bytes(b"corrupt")
            with patch.object(package.urllib.request, "urlopen", side_effect=AssertionError("no network")):
                with self.assertRaises(ValueError):
                    package.tool("appimagetool", cache)

    @unittest.skipIf(os.name == "nt", "AppRun uses POSIX sh")
    def test_apprun_preserves_the_host_loader_path_and_arguments(self):
        with tempfile.TemporaryDirectory(prefix="AppDir with spaces ") as temp:
            root = Path(temp)
            binary = root / package.BINARY
            binary.parent.mkdir(parents=True)
            binary.write_text('#!/bin/sh\nprintf "%s\\n" "$LD_LIBRARY_PATH" "$APPDIR" "$@"\n')
            binary.chmod(0o755)
            (root / "AppRun").write_text(package.APP_RUN)
            lines = subprocess.check_output(["sh", root / "AppRun", "two words"], text=True,
                                            env={**os.environ, "LD_LIBRARY_PATH": "/host/libs"}).splitlines()
            self.assertEqual(lines, ["/host/libs", str(root), "two words"])

    def test_linux_version_verifier_rejects_changed_package_bytes(self):
        import verify_app_versions as versions
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.1.2+3"\n')
            output = root / "artifacts/rust-candidate/linux"
            output.mkdir(parents=True)
            metadata = output / "build.json"
            metadata.write_text(json.dumps({"version": "0.1.2.3", "versionCode": 10_200_003, "arch": package.TARGET}))
            image = output / "DaGaLi-0.1.2.3-x86_64.AppImage"
            image.write_bytes(b"synthetic package checksum fixture")
            deb = output / "dagali_0.1.2.3_amd64.deb"
            deb.write_bytes(b"synthetic deb checksum fixture")
            (output / "SHA256SUMS").write_text("".join(
                f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in [deb, image, metadata]))
            def output_for(command, **kwargs):
                if command[0] == "dpkg-deb":
                    return "Package: dagali\nVersion: 0.1.2.3\nArchitecture: amd64\n"
                return b'{"packages":[{"name":"dgl-desktop","version":"0.1.2+3"}]}'
            with patch.object(versions, "ROOT", root), patch.object(sys, "argv", ["verify_app_versions.py", "--linux"]), patch.object(versions.subprocess, "check_output", side_effect=output_for):
                versions.main()
                for path in (deb, image):
                    original = path.read_bytes()
                    path.write_bytes(b"changed package")
                    with self.assertRaisesRegex(AssertionError, "Linux package checksum"):
                        versions.main()
                    path.write_bytes(original)
