#!/usr/bin/env python3
"""Preview stale local Rust outputs and finished DGL Vibe copies. Use --apply to clean up."""
import argparse
from collections import defaultdict
import os
from pathlib import Path
import re
import shutil
import sys
import time

if __name__ == "__main__":
    sys.dont_write_bytecode = True  # Keep a preview from populating scripts/__pycache__.

from rust_cache import GRACE_SECONDS, TAG, cargo_idle, local_dir, tagged
from prune_vibe_worktrees import prune_worktrees


KEEP = 3
DESKTOP = ("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu", "x86_64-unknown-linux-gnu",
           "aarch64-apple-darwin", "x86_64-apple-darwin")
ANDROID = ("aarch64-linux-android", "armv7-linux-androideabi", "i686-linux-android", "x86_64-linux-android")
PACKAGE = re.compile(r"(dgl-(?:core|desktop|uniffi|vibe))-([0-9a-f]{16})")
UNIT = (r"dgl_core|dgl_desktop|dgl_uniffi|dgl_vibe|uniffi_bindgen|contract|password_shell|"
        r"local_integration|ssh_integration|psmux_fixture|client_timings|vibe_frame_probe")
INCREMENTAL = re.compile(rf"({UNIT})-[0-9a-z]{{13}}")
OUTPUT = re.compile(rf"(?:lib)?(?:{UNIT})-([0-9a-f]{{16}})(?:\.(?:d|rlib|rmeta|pdb|exe|[\w.-]+\.rcgu\.o))?")
# With a fixed library filename Cargo omits the package hash from these objects.
BINDING_OBJECT = re.compile(r"dgl_uniffi\.(?:[a-z0-9]+\.([a-z0-9]{7})|dgl_uniffi\.([a-f0-9]{16})-cgu\.\d+)\.rcgu\.o")


def stale(groups, cutoff):
    for entries in groups.values():
        for stamp, item in sorted(entries, reverse=True)[KEEP:]:
            if stamp < cutoff:
                yield item


def candidates(profile, cutoff):
    """Match dependencies to their DGL fingerprints. Never glob-delete a deps directory."""
    fingerprints, deps = profile / ".fingerprint", profile / "deps"
    build, incremental = profile / "build", profile / "incremental"
    if not all(local_dir(path) for path in (fingerprints, deps, build, incremental)):
        return
    groups = defaultdict(list)
    for path in fingerprints.iterdir():
        match = PACKAGE.fullmatch(path.name)
        if not match or not local_dir(path):
            continue
        # Unit names separate libraries, binaries, build scripts and each test suite.
        markers = list(path.glob("*.json"))
        if len(markers) != 1 or markers[0].is_symlink():
            continue
        marker = markers[0]
        stamp = max(path.stat().st_mtime, marker.stat().st_mtime)
        groups[match[1], marker.name].append((stamp, path))
    old = {path.name[-16:]: path for path in stale(groups, cutoff)}
    objects = defaultdict(list)
    outputs = defaultdict(list)
    for entry in os.scandir(deps):
        match = OUTPUT.fullmatch(entry.name)
        binding = BINDING_OBJECT.fullmatch(entry.name)
        if not (binding or (match and match[1] in old)) or not entry.is_file(follow_symlinks=False):
            continue
        stamp = entry.stat().st_mtime
        if binding:
            objects[binding[1] or binding[2]].append((stamp, Path(entry.path)))
        else:
            outputs[match[1]].append((stamp, Path(entry.path)))
    generations = defaultdict(list)
    for key, files in objects.items():
        kind = "incremental" if len(key) == 7 else "codegen"
        generations[kind].append((max(t for t, _ in files), key))
    for key in stale(generations, cutoff):
        for _, path in objects[key]:
            yield path
    for key, path in old.items():
        output = build / path.name
        if local_dir(output):
            outputs[key].append((output.stat().st_mtime, output))
        # Keep the index for retry if any output is recent or cannot be removed.
        if any(stamp >= cutoff for stamp, _ in outputs[key]):
            continue
        for _, item in outputs[key]:
            yield item
        yield path

    # rustc uses a separate hash for incremental directories. Generic names like
    # build_script_build could belong to dependencies, so leave them alone.
    groups.clear()
    for path in incremental.iterdir():
        match = INCREMENTAL.fullmatch(path.name)
        if match and local_dir(path):
            groups[match[1]].append((path.stat().st_mtime, path))
    yield from stale(groups, cutoff)


def preview_bytes(paths):
    """Estimate reclaimable bytes without counting external or duplicate hard links."""
    links = defaultdict(int)
    size = 0
    for path in paths:
        for file in path.rglob("*") if path.is_dir() else (path,):
            if file.is_symlink() or not file.is_file():
                continue
            info = file.stat()
            key = (info.st_dev, info.st_ino)
            links[key] += 1
            if links[key] == info.st_nlink:
                size += info.st_blocks * 512 if hasattr(info, "st_blocks") else info.st_size
    return size


def prune(root, *, apply=False):
    target = root.resolve() / "target"
    cutoff = time.time() - GRACE_SECONDS
    count = 0
    runners = DESKTOP + ("x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl")
    for base, triples in ((target, DESKTOP), (target / "android", ANDROID),
                          (target / "vibe-host", runners), (target / "vibe-cross", runners),
                          (target / "dgl-run-build", ("x86_64-pc-windows-msvc",))):
        if not local_dir(base):
            continue
        marked = tagged(base)
        for triple in ("", *triples):
            # run.lock can pre-create the target root before Cargo writes its cache tags.
            if not marked and not (triple and tagged(base / triple)):
                continue
            for mode in ("debug", "release", "vibe"):
                profile = base / triple / mode
                if not local_dir(profile):
                    continue
                with cargo_idle(profile) as idle:
                    if not idle:
                        print(f"Rust cache: skipped busy or unrecognized {profile}", file=sys.stderr)
                        continue
                    paths = list(candidates(profile, cutoff))
                    if not paths:
                        continue
                    if apply:
                        for path in paths:
                            if path.is_dir():
                                shutil.rmtree(path)
                            else:
                                path.unlink()
                    count += len(paths)
                    action = "removed" if apply else "would remove"
                    estimate = "" if apply else f" (estimated {preview_bytes(paths)} B)"
                    print(f"Rust cache: {action} {len(paths)} files/directories in {profile}{estimate}", file=sys.stderr)
    return count


def after_build(root, target_dir):
    # Never prune an arbitrary shared CARGO_TARGET_DIR or fail a finished package.
    if Path(target_dir) not in (root / "target", root / "target/dgl-run-build"):
        return
    try:
        prune(root, apply=True)
    except Exception as exc:
        print(f"Rust cache cleanup deferred: {exc}", file=sys.stderr)
    try:
        prune_worktrees(root, apply=True, quiet=True)
    except Exception as exc:
        print(f"Vibe worktree cleanup deferred: {exc}", file=sys.stderr)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply", action="store_true", help="apply only verified cleanup actions")
    parser.add_argument("--worktrees-only", action="store_true", help="leave the current checkout's target untouched")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    if not args.worktrees_only and not prune(root, apply=args.apply):
        print("No stale DGL build intermediates found in idle profiles.")
    prune_worktrees(root, apply=args.apply)
