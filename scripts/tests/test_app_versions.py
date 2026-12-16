from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from app_version import from_cargo, version_code
from verify_app_versions import android_version_code


class AndroidVersionCodeTest(unittest.TestCase):
    def code(self, version):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            return int(android_version_code(root))

    def test_fixed_width_components(self):
        for version, expected in (("0.0.0+1", 1), ("0.4.2+402", 40_200_402),
                                  ("1.2.3+45", 1_020_300_045), ("2.10.0+0", 2_100_000_000)):
            with self.subTest(version=version):
                self.assertEqual(self.code(version), expected)

    def test_desktop_can_represent_the_entire_code(self):
        self.assertEqual(from_cargo("1.2.3+45"), "1.2.3.45")
        self.assertEqual(version_code("99.99.99.99999"), 99_999_999_999)
        for version in ("100.0.0+1", "0.100.0+1", "0.0.100+1", "0.0.0+100000",
                        "1.2.3", "1.2.3+4.5", "1.2.3.4", "1.2.3-beta+4", "1.2.3+-1"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                from_cargo(version)

    def test_overflow_and_zero_are_rejected(self):
        for version in ("0.0.0+0", "2.10.0+1", "99.99.99+99999"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                self.code(version)

if __name__ == "__main__":
    unittest.main()
