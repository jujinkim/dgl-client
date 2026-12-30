"""Cargo locks shared by both retention policies, and the Vibe-only debug inventory."""
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass, field
import json
import os
import re
import stat

GRACE_SECONDS = 30 * 60
TAG = b"Signature: 8a477f597d28d172789f06886806bc55"
LOCKS = (".cargo-build-lock", ".cargo-artifact-lock", ".cargo-lock")
PARTS = ("deps", "incremental", "build", ".fingerprint")


def local_dir(path):
    return path.is_dir() and path.resolve() == path


@contextmanager
def cargo_idle(profile, *, pins=None):
    """Acquire existing Cargo locks without waiting or creating lock files."""
    with ExitStack() as stack:
        for name in LOCKS:
            path = profile / name
            if name == ".cargo-artifact-lock" and not os.path.lexists(path):
                continue
            if not path.is_file() or path.resolve() != path:
                yield False
                return
            handle = stack.enter_context(path.open("r+b"))
            try:
                if os.name == "nt":
                    import msvcrt
                    msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                locked = os.fstat(handle.fileno())
            except OSError:
                yield False
                return
            if not os.path.samestat(locked, path.lstat()):
                yield False
                return
            if pins is not None:
                pins[name] = stamp(locked)
        yield True


def tagged(base):
    tag = base / "CACHEDIR.TAG"
    return local_dir(base) and tag.is_file() and not tag.is_symlink() and tag.read_bytes().startswith(TAG)


class Keep(Exception):
    """A safeguard failed. Leave the affected copy alone."""


def require(condition, message):
    if not condition:
        raise Keep(message)


# Only Cargo-shaped leaves in these four directories are disposable. In particular
# never recursively delete a build script's out/, or swallow diagnostics and logs.
UNIT = re.compile(r"[\w.-]+-([a-f0-9]{16})", re.ASCII)
OBJECT = r"\.(?:[a-z0-9]{25}\.[a-z0-9]{7}|\w+\.[0-9a-f]+-cgu\.\d+)\.rcgu\.o"
DEP = re.compile(r"\w+-([a-f0-9]{16})(?:\.(?:d|rlib|rmeta|dylib|so|a|pdb|exe)|" + OBJECT + ")?", re.ASCII)
BINDING = re.compile(r"dgl_uniffi(?:" + OBJECT + r"|\.d)|libdgl_uniffi\.(?:rlib|dylib|so)")
FINGERPRINT = re.compile(r"invoked\.timestamp|(?:dep-)?(?:(?:test-)?(?:integration-test|bin|lib|example|test|bench)-([\w-]+)"
                         r"|(?:run-)?build-script-build-script-build)(?:\.json)?", re.ASCII)
BUILD = re.compile(r"build-script-build|build_script_build-[0-9a-f]{16}(?:\.d|" + OBJECT + r")?|invoked\.timestamp")
GENERATED = re.compile(r"[\da-f]{16}-[\w.-]+\.o|lib\w+\.a|flag_check(?:\.c)?|host-target\.txt|"
                       r"(?:bindings?|bindgen|built|depfile_tests|dispatch_sys|mime_types_generated|"
                       r"private(?:_test)?|tests|vibe_runners)\.rs|scene\.h|stitched_shaders\.metal|"
                       r"(?:linux|darwin|windows)-(?:aarch64|x86_64)\.zlib|version\.expr", re.ASCII)


def cargo_units(fingerprints):
    """Associate hashes with real crate names, including separately named test binaries."""
    units = {}
    for path in fingerprints.iterdir():
        package = UNIT.fullmatch(path.name)
        if not package or not stat.S_ISDIR(path.lstat().st_mode):
            continue
        names = units.setdefault(package[1], set())
        names.update((path.name, path.name[:-17].replace("-", "_")))
        for marker in path.iterdir():
            match = FINGERPRINT.fullmatch(marker.name)
            if match and match[1]:
                names.add(match[1].replace("-", "_"))
    return units


def recognized(parts, folder, units, size):
    """Names relative to debug/. A directory match only permits inspecting its children."""
    area, name, *tail = parts
    if area == "deps":
        match = DEP.fullmatch(name)
        if folder:
            return False
        if match:
            unit = name.partition("-")[0]
            return bool({unit, unit.removeprefix("lib")} & units.get(match[1], set()))
        return BINDING.fullmatch(name) and any("dgl_uniffi" in aliases for aliases in units.values())
    if area == "incremental":
        if not re.fullmatch(r"[a-zA-Z0-9_]+-[a-z0-9]{13}", name):
            return False
        if not tail:
            return folder
        session = r"s-[a-z0-9]{10}-[a-z0-9]{7}"
        if len(tail) == 1:
            return re.fullmatch(session + (r"-(?:[a-z0-9]{25}|working)" if folder else r"\.lock"), tail[0])
        return len(tail) == 2 and not folder and re.fullmatch(
            r"[a-z0-9]{25}\.o|(?:query-cache|dep-graph(?:\.part)?|work-products)\.bin|metadata\.rmeta", tail[1])
    match = UNIT.fullmatch(name)
    if not match or name not in units.get(match[1], ()):
        return False
    if not tail:
        return folder
    if area == ".fingerprint":
        return len(tail) == 1 and not folder and FINGERPRINT.fullmatch(tail[0])
    if len(tail) == 1:
        if folder:
            return tail[0] == "out"
        return BUILD.fullmatch(tail[0]) or tail[0] in ("output", "root-output") or (tail[0] == "stderr" and not size)
    if folder:
        return "/".join(tail) in ("out/build", "out/include", "out/include/git2", "out/include/git2/sys")
    if tail[1] == "include":
        return name.startswith("libgit2-sys-") and re.fullmatch(r"[\w-]+\.h", tail[-1])
    return GENERATED.fullmatch(tail[-1])


def stamp(info):
    # ctime and link counts change as other hard links to the same object disappear.
    return info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns


@contextmanager
def directory(path, parent=None):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    try:
        yield fd
    finally:
        os.close(fd)


@dataclass
class Inventory:
    files: dict = field(default_factory=dict)
    dirs: dict = field(default_factory=dict)
    controls: dict = field(default_factory=dict)
    extra: str = ""
    size: int = 0

    def preserve(self, name):
        if not self.extra:
            self.extra = f"protected or unknown target entry {name!r}"

    def remove(self, tree):
        """Walk from pinned descriptors. Never follow links or remove unlisted entries."""
        def clean(fd, parts):
            require(stamp(os.fstat(fd)) == self.dirs[parts], "cache directory changed")
            for name in os.listdir(fd):
                key = (*parts, name)
                if key in self.dirs:
                    with directory(name, fd) as child:
                        empty = clean(child, key)
                    if empty:
                        current = os.stat(name, dir_fd=fd, follow_symlinks=False)
                        require(stamp(current)[:3] == self.dirs[key][:3], "cache directory replaced")
                        os.rmdir(name, dir_fd=fd)
                elif key in self.files:
                    now = os.stat(name, dir_fd=fd, follow_symlinks=False)
                    require(stamp(now) == self.files[key], "cache file changed")
                    os.unlink(name, dir_fd=fd)
            return not os.listdir(fd)

        with directory(tree) as root, directory("target", root) as target, directory("debug", target) as debug:
            require(stamp(os.fstat(debug)) == self.controls["debug"], "debug profile changed")
            for area in PARTS:
                with directory(area, debug) as fd:
                    clean(fd, (area,))


def cargo_metadata(path):
    if path.stat().st_size > 1024 * 1024:
        return False
    try:
        info = json.loads(path.read_bytes())
        return (isinstance(info, dict) and set(info) == {"rustc_fingerprint", "outputs", "successes"}
                and isinstance(info["rustc_fingerprint"], int) and isinstance(info["outputs"], dict)
                and isinstance(info["successes"], dict))
    except ValueError:
        return False


def build_record(fd, name, parent, size):
    # Cargo saves arbitrary build-script stdout here, sometimes mixed with log
    # lines. Keep such output and all nonempty stderr, even in an old cache.
    if size > 1024 * 1024:
        return False
    with os.fdopen(os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=fd), "rb") as handle:
        data = handle.read()
    if name == "root-output":
        return data.strip() == os.fsencode(parent / "out")
    # cc-rs also records absent environment variables alongside Cargo's
    # rerun-if-env-changed directives. No assigned values or diagnostics.
    lines = set(data.splitlines())
    for line in lines:
        if not line.strip() or line.startswith((b"cargo:rustc-", b"cargo:rerun-if-")):
            continue
        key = line.removesuffix(b" = None")
        if key == line or b"cargo:rerun-if-env-changed=" + key not in lines:
            return False
    return True


def inventory(tree, cutoff):
    """Must run with all profile locks held. cutoff=None only after our own cleanup."""
    result = Inventory()
    target = tree / "target"
    profile = target / "debug"
    device = tree.stat().st_dev
    links = {}

    def check(info):
        require(info.st_uid == os.getuid() and info.st_dev == device
                and (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode)),
                "link, owner, device boundary or special cache entry")
        require(cutoff is None or info.st_mtime < cutoff, "debug cache used within 30 minutes")

    for base, allowed in ((target, ("debug", "CACHEDIR.TAG", ".rustc_info.json", "tmp")),
                          (profile, (*PARTS, *LOCKS, "examples"))):
        require(local_dir(base), "linked or missing Cargo directory")
        check(base.lstat())
        for item in sorted(base.iterdir()):
            name = item.name
            info = item.lstat()
            check(info)
            if name not in allowed:
                result.preserve(str(item.relative_to(target)))
                continue
            if name in ("debug", *PARTS, "examples", "tmp"):
                require(stat.S_ISDIR(info.st_mode), "invalid Cargo folder")
                if name in ("examples", "tmp") and any(item.iterdir()):
                    result.preserve(name)
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "invalid Cargo metadata")
                if name in LOCKS:
                    require(not info.st_size, "unexpected Cargo lock contents")
                elif name == ".rustc_info.json" and not cargo_metadata(item):
                    result.preserve(name)
                elif name == "CACHEDIR.TAG":
                    lines = item.read_bytes().splitlines()
                    require(lines and lines[0] == TAG, "invalid Cargo CACHEDIR.TAG")
                    if lines[1:] not in ([], [b"# This file is a cache directory tag created by cargo.",
                                             b"# For information about cache directory tags see https://bford.info/cachedir/"]):
                        result.preserve(name)
            result.controls[name] = stamp(info)
    require(tagged(target) and all(name in result.controls for name in (".cargo-lock", ".cargo-build-lock", *PARTS)),
            "missing Cargo tag, locks or debug structure")
    units = cargo_units(profile / ".fingerprint")

    def scan(fd, parts):
        info = os.fstat(fd)
        check(info)
        result.dirs[parts] = stamp(info)
        with os.scandir(fd) as entries:
            for entry in entries:
                key = (*parts, entry.name)
                info = entry.stat(follow_symlinks=False)
                check(info)
                folder = stat.S_ISDIR(info.st_mode)
                if not recognized(key, folder, units, info.st_size):
                    result.preserve("debug/" + "/".join(key))
                elif folder:
                    with directory(entry.name, fd) as child:
                        scan(child, key)
                elif parts[0] == "build" and entry.name in ("output", "root-output") and not build_record(
                        fd, entry.name, profile.joinpath(*parts), info.st_size):
                    result.preserve("debug/" + "/".join(key))
                else:
                    result.files[key] = stamp(info)
                    # Count shared incremental/deps objects once, excluding links
                    # still held by final binaries outside the four directories.
                    links[info.st_ino] = links.get(info.st_ino, 0) + 1
                    if links[info.st_ino] == info.st_nlink:
                        result.size += info.st_blocks * 512

    for area in PARTS:
        with directory(profile / area) as fd:
            scan(fd, (area,))
    return result
