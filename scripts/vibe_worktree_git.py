"""Read-only Git provenance checks for DGL Vibe. Only remove() changes Git state."""
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
from typing import NamedTuple

from rust_cache import Keep, require, stamp


def git(path, *args, data=None):
    # Do not inherit a hook's repository, index, alternate objects or pathspecs.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0", GIT_LITERAL_PATHSPECS="1",
               GIT_NO_REPLACE_OBJECTS="1", GIT_NO_LAZY_FETCH="1")
    return subprocess.run(["git", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null",
                           "-c", "core.splitIndex=false", "-C", path, *args],
                          check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          input=data, env=env, timeout=60).stdout


def registered(root):
    records = git(root, "worktree", "list", "--porcelain", "-z").decode().rstrip("\0").split("\0\0")
    found = {}
    for row in records:
        marker, *fields = row.split("\0")
        path = marker.removeprefix("worktree ")
        require(marker.startswith("worktree ") and path not in found, "ambiguous Git worktree registration")
        found[path] = fields
    require(next(iter(found)) == str(root) and "branch refs/heads/main" in found[str(root)]
            and (root / ".git").resolve(strict=True) == root / ".git"
            and (root / ".git").is_dir(), "requires the primary DGL checkout on main")
    return found


def read_control(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size <= 16384,
            f"unsafe Git control file {path.name}")
    return path.read_text(encoding="utf-8").rstrip("\n")


def linked_checkout(root, tree, row, listing):
    """Validate both pointers and reject locks, moved HEADs and private per-tree Git state."""
    base = row["base"]
    admin = root / ".git/worktrees" / tree.name
    require(row["admin"] == str(admin) and admin.resolve(strict=True) == admin
            and tree.resolve(strict=True) == tree and tree.is_dir() and admin.is_dir()
            and tree.stat().st_uid == admin.stat().st_uid == os.getuid(),
            "admin directory, worktree owner or path mismatch")
    require(listing.get(str(tree)) == ["HEAD " + base, "detached"],
            "not registered, locked, attached or HEAD moved")
    require(read_control(tree / ".git") == f"gitdir: {admin}"
            and read_control(admin / "gitdir") == str(tree / ".git")
            and read_control(admin / "commondir") == "../.."
            and read_control(admin / "HEAD") == base, "Git pointers or HEAD mismatch")
    allowed = {"HEAD", "ORIG_HEAD", "index", "commondir", "gitdir", "logs", "refs"}
    require(all(p.name in allowed and not p.is_symlink() for p in admin.iterdir()),
            "Git lock, operation or extra per-worktree data")
    if (admin / "ORIG_HEAD").exists():
        require(read_control(admin / "ORIG_HEAD") == base, "different ORIG_HEAD")
    refs = admin / "refs"
    require(not refs.exists() or not any(refs.iterdir()), "worktree has private refs")
    logs = admin / "logs"
    if logs.exists():
        require(list(logs.iterdir()) == [logs / "HEAD"], "extra Git logs")
        entries = read_control(logs / "HEAD").splitlines()
        require(len(entries) == 1 and entries[0].split()[:2] == ["0" * len(base), base],
                "worktree has separate commit or checkout history")
    index = admin / "index"
    require(index.is_file() and index.lstat().st_nlink == 1, "missing or shared Git index")
    identity = git(tree, "rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir",
                   "--git-common-dir", "HEAD").decode().splitlines()
    require(identity == [str(tree), str(admin), str(root / ".git"), base], "repository mismatch")
    staged = {}
    for entry in git(tree, "ls-files", "--stage", "-v", "-z").decode().split("\0")[:-1]:
        meta, name = entry.split("\t", 1)
        flag, mode, oid, stage = meta.split()
        require(flag == "H" and stage == "0" and mode in ("100644", "100755"),
                "hidden, unresolved, linked or submodule index entry")
        staged[name] = (mode, oid)
    return staged, tuple(stamp(p.lstat()) for p in (tree, tree / ".git", admin, admin / "HEAD", index))


def different(before, after):
    """A rename is a deletion and an addition. Absence, mode and blob must all match."""
    return {name: after.get(name) for name in before.keys() | after.keys() if before.get(name) != after.get(name)}


class MainHistory:
    """Cache immutable objects by full object ID, never a mutable ref or working tree."""
    def __init__(self, root):
        self.root = root
        self.tip = git(root, "rev-parse", "--verify", "refs/heads/main^{commit}").decode().strip()
        self.tree = lru_cache(maxsize=64)(self._tree)
        self.history = lru_cache(maxsize=64)(self._history)

    def _tree(self, commit):
        result = {}
        for entry in git(self.root, "ls-tree", "-rz", commit).decode().split("\0")[:-1]:
            meta, name = entry.split("\t", 1)
            mode, _, oid = meta.split()
            result[name] = (mode, oid)
        return result

    def _history(self, head):
        try:
            git(self.root, "merge-base", "--is-ancestor", head, self.tip)
        except subprocess.CalledProcessError as exc:
            raise Keep("source commit is not verifiably on main") from exc
        return git(self.root, "rev-list", "--ancestry-path", f"{head}..{self.tip}").decode().splitlines()

    def origin(self, row, staged):
        base, head = row["base"], row["head"] or row["base"]  # pre-snapshot runner
        require(all(re.fullmatch(r"[a-f0-9]{40}|[a-f0-9]{64}", v) for v in (base, head)),
                "invalid base or head")
        self.history(head)
        if head != base:
            # Match the synthetic commit format in dgl-vibe/src/git/workspace.rs.
            raw = git(self.root, "cat-file", "commit", base).decode()
            tree = git(self.root, "rev-parse", "--verify", f"{base}^{{tree}}").decode().strip()
            timestamp = git(self.root, "show", "-s", "--format=%ct", head).decode().strip()
            who = f"DGL Vibe <dgl-vibe@localhost> {timestamp} +0000"
            require(raw == f"tree {tree}\nparent {head}\nauthor {who}\ncommitter {who}\n\n"
                    "DGL Vibe snapshot\n\nUncommitted work at the start of a task. On no branch.\n",
                    "unrecognized DGL Vibe snapshot")
        original = self.tree(base)
        require(all(mode in ("100644", "100755") for mode, _ in original.values()),
                "base contains links or submodules")
        require(not any(n.split("/", 1)[0].lower() in ("target", ".gitmodules")
                        for n in original.keys() | staged.keys()), "tracked target or submodule")
        return head

    def witness(self, head, edits, kind):
        if not edits:
            return ""
        for commit in self.history(head):
            files = self.tree(commit)
            if all(files.get(name) == value for name, value in edits.items()):
                return commit
        raise Keep(f"no single main commit matches all {kind} paths ({len(edits)})")


def file_entry(tree, name, info, oid_length, crlf):
    data = (tree / name).read_bytes()
    # The DGL checkout has eol=crlf for batch files. Never normalize arbitrary
    # binary data, mixed endings or a user-edited CRLF file with no such rule.
    if crlf:
        normalized = data.replace(b"\r\n", b"\n")
        require(b"\0" not in data and normalized.replace(b"\n", b"\r\n") == data,
                "noncanonical CRLF checkout")
        data = normalized
    blob = hashlib.new("sha1" if oid_length == 40 else "sha256")
    blob.update(f"blob {len(data)}\0".encode())
    blob.update(data)
    return ("100755" if info.st_mode & stat.S_IXUSR else "100644", blob.hexdigest())


def disk_files(tree, names, oid_length):
    """Read every file, including ignored/hidden contents, independently of Git stat caches."""
    result = {}
    paths = b"".join(name.encode() + b"\0" for name in names)
    attrs = git(tree, "check-attr", "-z", "--stdin", "eol", data=paths).decode().split("\0")[:-1]
    require(len(attrs) == len(names) * 3, "unknown checkout attributes")
    crlf = {name for name, rule in zip(attrs[::3], attrs[2::3]) if rule == "crlf"}
    directories = {str(p) for name in names for p in Path(name).parents}
    device = tree.stat().st_dev
    size = 0

    def visit(folder, prefix):
        nonlocal size
        with os.scandir(folder) as entries:
            for entry in entries:
                name = prefix + entry.name
                if name in (".git", "target"):
                    continue  # validated separately
                info = entry.stat(follow_symlinks=False)
                require(info.st_dev == device, "mounted directory")
                if stat.S_ISDIR(info.st_mode):
                    require(name in directories, f"extra directory {name!r}")
                    visit(entry.path, name + "/")
                else:
                    require(stat.S_ISREG(info.st_mode) and name in names,
                            f"unique, linked or unrecorded file {name!r}")
                    result[name] = file_entry(tree, name, info, oid_length, name in crlf)
                    require(stamp(os.lstat(entry.path)) == stamp(info), "file changed during verification")
                    if info.st_nlink == 1:
                        size += info.st_blocks * 512
    visit(tree, "")
    return result, size


def sealed(tree, row, witness, changes):
    # All postimages already match on disk. Recreate only the changed paths of
    # that commit. This needs neither git add nor writes to any index/object DB.
    args = ["diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--binary"]
    defaults = ["--no-color", "--unified=3", "--inter-hunk-context=0", "--src-prefix=a/", "--dst-prefix=b/"]
    # The default Git abbreviation can change after repacking (Vibe's intact()).
    for extra in [[], *[defaults + [f"--abbrev={n}"] for n in range(7, 13)]]:
        patch = git(tree, *args, *extra, row["base"], witness, "--", *sorted(changes))
        if patch and hashlib.sha256(patch).hexdigest() == row["digest"]:
            return True
    return False


class Proof(NamedTuple):
    snapshot: str
    commit: str
    size: int


def prove(history, row, tree, staged, head):
    base = history.tree(row["base"])
    snapshot = history.witness(head, different(history.tree(head), base), "snapshot")
    ignored = git(tree, "ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z")
    extras = [p for p in ignored.decode().split("\0") if p not in ("target/", "")]
    if extras:
        raise Keep(f"ignored data {extras[0]!r}")
    names = json.loads(row["files"])
    require(isinstance(names, list) and all(isinstance(n, str) and n and "\0" not in n
            and not Path(n).is_absolute() and ".." not in Path(n).parts for n in names)
            and len(names) == len(set(names)), "invalid task file list")
    actual, size = disk_files(tree, base.keys() | set(names), len(head))
    changes = different(base, actual)
    require(set(changes) == set(names), "actual changes differ from task file list")
    require(all(n in changes and value == changes[n] for n, value in different(base, staged).items()),
            "unrecorded staged content")
    if row["status"] == "clean":
        require(not changes and row["digest"] in ("", hashlib.sha256(b"").hexdigest()),
                "clean copy has edits or a nonempty patch")
        return Proof(snapshot, "", size)
    require(changes, "applied copy has no matching changes")
    commit = history.witness(head, changes, "task result")
    require(sealed(tree, row, commit, changes), "Vibe patch digest mismatch")
    return Proof(snapshot, commit, size)


def remove(root, tree, proof):
    # A single --force is necessary only for the sealed patch proven in main.
    # A clean tree always retains Git's own uncommitted-change check.
    git(root, "worktree", "remove", *(["--force"] if proof.commit else []), "--", tree)
    require(not os.path.lexists(tree) and str(tree) not in registered(root), "Git removal incomplete")
