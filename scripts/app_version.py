"""Convert Cargo SemVer to the app's four components and platform version codes."""
import re


def version_code(version):
    if not re.fullmatch(r"(?:[0-9]{1,2}\.){3}[0-9]{1,5}", version):
        raise ValueError(f"Expected major.minor.patch.revision (2/2/2/5 digits): {version}")
    major, minor, patch, revision = map(int, version.split("."))
    return ((major * 100 + minor) * 100 + patch) * 100_000 + revision


def from_cargo(cargo_version):
    release, separator, revision = cargo_version.partition("+")
    if not separator or "." in revision:
        raise ValueError(f"Expected Cargo major.minor.patch+revision: {cargo_version}")
    version = f"{release}.{revision}"
    version_code(version)
    return version


def msix_version(version):
    # Store requires a nonzero first field and reserves the fourth. Encode the
    # whole 11-digit code in 3/4/4 decimal digits, offsetting the first by one.
    high, low = divmod(version_code(version), 10_000)
    first, middle = divmod(high, 10_000)
    return f"{first + 1}.{middle}.{low}.0"
