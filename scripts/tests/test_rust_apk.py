import hashlib
import io
import sys
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from collect_rust_android import verify_rust_payload

ABIS = ("arm64-v8a", "armeabi-v7a", "x86", "x86_64")


class RustApkTest(unittest.TestCase):
    def archive(self, abis=ABIS, extra_dex=b"", rust_dex=True, foreign_abi=False):
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as apk:
            for abi in abis:
                apk.writestr(f"lib/{abi}/libdgl_uniffi.so", abi.encode())
            if foreign_abi:
                apk.writestr("lib/mips/libjnidispatch.so", b"unsupported fixture")
            apk.writestr("assets/third-party-rust/DEPENDENCIES.json", "[]")
            apk.writestr("classes.dex", b"Lkim/jujin/dglc/RustClientConnection;\0"
                         b"Lkim/jujin/dglc/RustKeyTools;\0Luniffi/dgl_core/NativeConnection;"
                         if rust_dex else b"")
            apk.writestr("classes2.dex", extra_dex)
        return zipfile.ZipFile(data)

    def test_rust_app_has_four_library_hashes(self):
        with self.archive() as apk:
            self.assertEqual(verify_rust_payload(apk), {abi: hashlib.sha256(abi.encode()).hexdigest() for abi in ABIS})

    def test_missing_or_foreign_abis_are_rejected(self):
        for options in ({"abis": ["arm64-v8a"]}, {"foreign_abi": True}):
            with self.subTest(**options), self.archive(**options) as apk, self.assertRaisesRegex(ValueError, "four Rust ABIs"):
                verify_rust_payload(apk)

    def test_test_only_engine_and_dependencies_rejected_in_secondary_dex(self):
        for descriptor in (b"Lkim/jujin/dglc/ClientModel;", b"Lkim/jujin/dglc/ssh/SshjTransport;",
                           b"Lkim/jujin/dglc/core/ControlParser;", b"Lkim/jujin/dglc/core/TmuxWire;",
                           b"Lkim/jujin/rovessh/ClientModel;", b"Lkim/jujin/rovessh/MainActivity;",
                           b"Lnet/schmizz/sshj/SSHClient;",
                           b"Lorg/bouncycastle/crypto/CipherParameters;"):
            with self.subTest(descriptor=descriptor), self.archive(extra_dex=descriptor) as apk:
                with self.assertRaisesRegex(ValueError, "Retired engine/dependency"):
                    verify_rust_payload(apk)

    def test_unused_native_libraries_do_not_prove_rust_execution(self):
        with self.archive(rust_dex=False) as apk, self.assertRaisesRegex(ValueError, "Rust implementation missing"):
            verify_rust_payload(apk)
