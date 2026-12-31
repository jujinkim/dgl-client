#!/usr/bin/env python3
"""Keep the Vibe runner's own version (yymmdd.build) in step with what is built into it.

The app version changes on every build. The runner version changes only with the runner,
so an unchanged runner keeps the same bytes and hosts don't have to reinstall it.
"""
import argparse
from datetime import date
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
CRATE = "crates/dgl-vibe"
RECORD = CRATE + "/runner-source.sha256"
# Cargo needs a third part. It is always 0 and never shown.
VERSION = re.compile(r'^version = "([1-9][0-9]{5})\.([1-9][0-9]{0,4})\.0"$', re.M)
LOCKED = re.compile(r'(\nname = "dgl-vibe"\nversion = ")[^"]+(")')


def text(root, path):
    return (root / path).read_text(encoding="utf-8")


def version(root):
    match = VERSION.search(text(root, CRATE + "/Cargo.toml"))
    if not match:
        raise ValueError(f'{CRATE}/Cargo.toml needs version = "<yymmdd>.<build>.0"')
    return int(match[1]), int(match[2])


def show(value):
    return "{}.{}".format(*value)


def test_only(path):
    return path.name in ("tests.rs", "test_support.rs", "fixture.rs") or "tests" in path.parts


def locked_packages(root):
    """Exact versions and checksums of the runner's dependencies, not of the rest of the app."""
    packages = {}
    for block in text(root, "Cargo.lock").split("[[package]]")[1:]:
        fields = dict(re.findall(r'^(name|version|checksum) = "([^"]+)"', block, re.M))
        listed = re.search(r"^dependencies = \[(.*?)\]", block, re.M | re.S)
        fields["needs"] = re.findall(r'"([^"]+)"', listed[1]) if listed else []
        packages.setdefault(fields["name"], []).append(fields)
    found, queue = {}, list(packages["dgl-vibe"][0]["needs"])
    while queue:
        name, exact = (queue.pop().split() + [None])[:2]
        for package in packages[name]:
            key = (name, package["version"])
            if exact in (None, package["version"]) and key not in found:
                found[key] = package.get("checksum", "")
                queue.extend(package["needs"])
    return [" ".join((*key, found[key])) for key in sorted(found)]


def digest(root):
    source = root / CRATE / "src"
    parts = {p.relative_to(root).as_posix(): p.read_text(encoding="utf-8") for p in sorted(source.rglob("*"))
             if p.is_file() and p.suffix in (".rs", ".py", ".sql") and not test_only(p.relative_to(source))}
    for path in ("crates/dgl-core/agent/observer.py", "scripts/vibe-build-tools.txt"):
        parts[path] = text(root, path)
    parts["manifest"] = VERSION.sub("", text(root, CRATE + "/Cargo.toml"))
    workspace = text(root, "Cargo.toml")
    parts["workspace"] = "\n".join(
        re.findall(r"^serde(?:_json)? = .*$|^edition = .*$", workspace, re.M)
        + re.findall(r"^\[profile\.(?:release|vibe)\]\n(?:[^\[\n].*\n?)*", workspace, re.M))
    parts["lock"] = "\n".join(locked_packages(root))
    result = hashlib.sha256()
    for name, body in sorted(parts.items()):
        for data in (name.encode(), body.encode()):
            result.update(len(data).to_bytes(8, "big") + data)
    return result.hexdigest()


def check(root=ROOT):
    current = show(version(root))
    if text(root, RECORD).split() != [current, digest(root)]:
        raise ValueError("The Vibe runner changed without a new version. "
                         "Run python3 scripts/vibe_runner_version.py --bump")
    return current


def bump(root=ROOT, today=None):
    """Take today's next build if the runner changed since the last bump, otherwise do nothing."""
    current, source = version(root), digest(root)
    if (root / RECORD).is_file():
        recorded, known = text(root, RECORD).split()
        if (recorded, known) == (show(current), source):
            return recorded
        current = max(current, tuple(map(int, recorded.split("."))))
        day = int((today or date.today()).strftime("%y%m%d"))
        # A clock or time zone behind the last bump must not lower the version.
        current = (day, 1) if day > current[0] else (current[0], current[1] + 1)
    for path, pattern, value in (
            (CRATE + "/Cargo.toml", VERSION, f'version = "{show(current)}.0"'),
            ("Cargo.lock", LOCKED, rf"\g<1>{show(current)}.0\g<2>")):
        changed, count = pattern.subn(value, text(root, path))
        if count != 1:
            raise ValueError(f"Expected one runner version in {path}")
        (root / path).write_bytes(changed.encode())
    (root / RECORD).write_bytes(f"{show(current)} {source}\n".encode())
    return show(current)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bump", action="store_true", help="Set the next version if the runner changed")
    args = parser.parse_args()
    try:
        print(f"Vibe runner {bump() if args.bump else check()}")
    except ValueError as error:
        parser.exit(1, f"{error}\n")
