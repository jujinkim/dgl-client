"""Host-side Git inspections. Never clean up, commit, reset or push user work."""
import hashlib
import stat
from collections import deque
from contextlib import contextmanager
import os
from pathlib import Path
import subprocess
import tempfile

from store import ROOT, Problem, require, uid, busy


def inside(root, relative, exists=True):
    require(isinstance(relative, str) and relative and '\0' not in relative, 'path')
    root = Path(root).resolve(strict=True)
    name = Path(relative)
    require(not name.anchor and '..' not in name.parts and
            not any(p.lower() == '.git' for p in name.parts), 'path')
    path = (root / name).resolve(strict=exists)
    require(root == path or root in path.parents, 'path')
    return path


def git(path, *args, data=None, index=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
    env.update(GIT_TERMINAL_PROMPT='0', GIT_OPTIONAL_LOCKS='0', GIT_LITERAL_PATHSPECS='1')
    if index:
        env['GIT_INDEX_FILE'] = str(index)
        env['GIT_OBJECT_DIRECTORY'] = str(index.parent / 'objects')
        env['GIT_ALTERNATE_OBJECT_DIRECTORIES'] = str((index.parent / 'alternate').read_text())
    try:
        return subprocess.run(['git', '-c', 'core.fsmonitor=false', '-C', str(path), *args],
                              input=data or b'', stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              check=True, timeout=40, env=env).stdout
    except (OSError, subprocess.SubprocessError):
        raise Problem('git') from None


def text(path, *args):
    return git(path, *args).decode('utf8').rstrip('\n')


def repo(path):
    try:
        return Path(text(path, 'rev-parse', '--show-toplevel')).resolve() == Path(path).resolve()
    except Problem:
        return False


def head(path):
    try:
        return text(path, 'rev-parse', '--verify', 'HEAD')
    except Problem:
        return ''


def status(path):
    return git(path, 'status', '--porcelain=v1', '-z', '--untracked-files=all',
               '--no-renames', '--ignore-submodules=none')


def names(raw):
    return [entry[3:].decode('utf8', 'replace') for entry in raw.split(b'\0') if entry]


def changed_files(path):
    """Track filesystem metadata only. Avoid reporting pre-existing dirty files as worker output."""
    path = Path(path)
    result = {}
    if repo(path):
        entries = names(status(path))
    else:
        def ordinary():
            for folder, dirs, files in os.walk(path):
                dirs[:] = [d for d in dirs if d != '.git']
                for name in files:
                    yield str((Path(folder) / name).relative_to(path))
        entries = ordinary()
    for name in entries:
        if len(result) >= 50000:
            break
        try:
            st = (path / name).lstat()
            result[name] = st.st_mtime_ns, st.st_size, st.st_mode, st.st_ino
        except FileNotFoundError:
            result[name] = 'deleted'
    return result


def committed(path, base):
    """Files in the commits added on top of base. Switched or rewritten history is not attributed."""
    current = head(path)
    # A plain folder, or one inside a larger repository, is compared file by file.
    if current == base or not repo(path):
        return []
    try:
        if not base:
            raw = git(path, 'ls-tree', '-r', '-z', '--name-only', current)
        elif text(path, 'merge-base', base, current) == base:
            raw = git(path, 'diff', '--name-only', '--no-renames', '-z', base, current, '--')
        else:
            return []
    except Problem:
        return []
    return [name.decode('utf8', 'replace') for name in raw.split(b'\0') if name]


def in_scope(files, paths):
    return all(any(Path(name) == Path(p) or Path(p) in Path(name).parents for p in paths)
               for name in files)


def modules(root, path=None, depth=0):
    path = Path(path or root)
    require(depth < 24, 'git')
    if not (path / '.gitmodules').exists():
        return []
    result, seen = [], set()
    for line in git(path, 'ls-files', '-s', '-z').split(b'\0'):
        if not line.startswith(b'160000 '):
            continue
        meta, name = line.decode('utf8').split('\t', 1)
        if name in seen:
            continue
        seen.add(name)
        child = inside(path, name, False)
        require(child == path / name and child != path, 'path')
        _, commit, stage = meta.split()
        initialized = (child / '.git').exists() and repo(child)
        current = head(child) if initialized else ''
        dirty = initialized and bool(status(child))
        result.append(dict(path=child.relative_to(root).as_posix(), commit=commit, current=current,
                           initialized=initialized, dirty=dirty, conflict=stage != '0',
                           mismatch=bool(current and current != commit), parent=str(path), name=name))
        if initialized:
            result.extend(modules(root, child, depth + 1))
    return result


def inspect(path):
    if not repo(path):
        return dict(git=False, files=[], modules=[])
    raw = status(path)
    files = names(raw)[:500]
    base = head(path)
    changes = []
    for entry, name in zip(raw.split(b'\0'), files):
        status_code = entry[:2].strip().decode('ascii')
        changes.append(dict(name=name, status='A' if status_code in ('??','A') else
                            'D' if 'D' in status_code else 'M', added=0, removed=0))
    # Use one alternate index for the entire tree, including untracked files.
    if files:
        counts = patch(path, base, stats=True)
        by_name = {c['name']: c for c in changes}
        for line in counts.split(b'\0'):
            if not line:
                continue
            added, removed, name = line.split(b'\t',2)
            change = by_name.get(name.decode('utf8','replace'))
            if change and added.isdigit() and removed.isdigit():
                change.update(added=int(added), removed=int(removed))
    return dict(git=True, base=base, files=files, changes=changes, modules=modules(path))


def submodule(path, target, commit, current=''):
    item = next((m for m in modules(path) if m['path'] == target), None)
    require(item and item['commit'] == commit and item['current'] == current
            and not item['dirty'] and not item['conflict'], 'conflict')
    child = Path(item['parent']) / item['name']
    if not item['initialized']:
        require(not child.exists() or (child.is_dir() and not any(child.iterdir())), 'conflict')
    # An inventory of nested modules can take time. Recheck the selected
    # gitlink and checkout immediately before asking Git to change it.
    require(git(item['parent'], 'ls-files', '-s', '-z', '--', item['name']) ==
            f"160000 {commit} 0\t{item['name']}\0".encode(), 'conflict')
    if item['initialized']:
        require(head(child) == current and not status(child), 'conflict')
    git(item['parent'], 'submodule', 'update', '--init', '--checkout', '--', item['name'])
    require(head(child) == commit, 'conflict')


def target(path, name):
    if name == '.':
        return Path(path)
    require(any(m['path'] == name and m['initialized'] and not m['conflict']
                for m in modules(path)), 'path')
    return inside(path, name)


def has_modules(path):
    # The index can still contain gitlinks after .gitmodules was removed.
    return (Path(path) / '.gitmodules').exists() or any(
        row.startswith(b'160000 ') for row in git(path, 'ls-files', '-s', '-z').split(b'\0'))


def isolatable(path):
    return repo(path) and head(path) and not has_modules(path) and not status(path)


def allocate(db, task, source):
    key = uid()
    folder = ROOT / 'trees' / key
    require(not folder.exists() and not folder.is_symlink() and not folder.parent.is_symlink(), 'conflict')
    db.execute("INSERT INTO workspace(id, task, source, path, base, status) VALUES(?,?,?,?,?,'creating')",
               (key, task, str(source), str(folder), head(source)))
    return folder


def create(work):
    source, path = work['source'], Path(work['path'])
    require(isolatable(source) and head(source) == work['base'] and not path.exists()
            and not path.is_symlink(), 'conflict')
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    git(source, 'worktree', 'add', '--detach', str(path), work['base'])
    # The private administrative directory distinguishes a replacement at the same path.
    return text(path, 'rev-parse', '--absolute-git-dir')


def check_tree(work):
    path = Path(work['path'])
    require(path == ROOT / 'trees' / work['id'] and path.resolve() == path and
            (path / '.git').is_file() and not (path / '.git').is_symlink() and
            text(path, 'rev-parse', '--absolute-git-dir') == work['admin'], 'conflict')
    source = Path(work['source'])
    admin = Path(work['admin'])
    # The worktree may have been moved elsewhere and its old .git file copied
    # back. Check Git's reverse pointer as well as the path in the workspace.
    pointer = (admin / 'gitdir').read_text(encoding='utf8').rstrip('\n')
    require((admin / pointer).resolve() == path / '.git' and
            source.resolve() == source and repo(source) and
            (source / text(source, 'rev-parse', '--git-common-dir')).resolve() ==
            (path / text(path, 'rev-parse', '--git-common-dir')).resolve() and
            head(path) == work['base'] and not text(path, 'branch', '--show-current') and
            not git(path, 'ls-files', '-u'), 'conflict')


def patch(path, base, file=None, stats=False):
    # An alternate index includes untracked files without touching the user's staging area.
    with tempfile.TemporaryDirectory(dir=ROOT) as temp:
        index = Path(temp) / 'index'
        (index.parent / 'objects').mkdir()
        objects = Path(path) / text(path, 'rev-parse', '--git-path', 'objects')
        (index.parent / 'alternate').write_text(str(objects.resolve()))
        git(path, 'read-tree', base or '--empty', index=index)
        paths = ['--', file] if file else ['--', '.']
        git(path, 'add', '-A', *paths, index=index)
        if stats:
            return git(path, 'diff', '--cached', '--numstat', '-z', '--no-ext-diff', '--no-textconv',
                       '--no-renames', *([base] if base else []), *paths, index=index)
        diff = git(path, 'diff', '--cached', '--binary', '--no-ext-diff', '--no-textconv',
                   '--no-renames', *([base] if base else []), *paths, index=index)
        require(len(diff) <= 16 * 1024 * 1024, 'large')
        return diff


def digest(data):
    return hashlib.sha256(data).hexdigest()


def review(db, work):
    check_tree(work)
    data = patch(work['path'], work['base'])
    db.execute('UPDATE workspace SET digest=?, status=? WHERE id=?',
               (digest(data), 'review' if data else 'clean', work['id']))


def baseline(db, source, base):
    require(head(source) == base and not git(source, 'diff', '--cached', '--name-only'), 'conflict')
    if status(source):
        # A previous clean patch in this batch may already have landed. All other
        # changes, even to unrelated paths, require manual reconciliation.
        applied = db.execute('SELECT digest FROM applied WHERE source=? AND base=?', (source, base)).fetchone()
        require(applied and digest(patch(source, base)) == applied[0], 'conflict')


def apply(db, work, expected):
    require(work['status'] == 'review' and expected == work['digest'], 'stale')
    source = work['source']
    require(not busy(db, source) and not busy(db, work['path']), 'busy')
    check_tree(work)
    data = patch(work['path'], work['base'])
    require(data and digest(data) == expected, 'conflict')
    baseline(db, source, work['base'])
    require(not set(names(status(source))).intersection(names(status(work['path']))), 'conflict')
    # No --3way, --reject or --index. Refuse external edits, including ignored new files.
    git(source, 'apply', '--check', '--binary', '-', data=data)
    check_tree(work)
    require(not has_modules(source) and not has_modules(work['path']), 'conflict')
    require(digest(patch(work['path'], work['base'])) == expected, 'conflict')
    baseline(db, source, work['base'])
    git(source, 'apply', '--binary', '-', data=data)
    db.execute("UPDATE workspace SET status='applied' WHERE id=?", (work['id'],))
    db.execute('INSERT OR REPLACE INTO applied VALUES(?,?,?)', (source, work['base'], digest(patch(source, work['base']))))


LIMIT = 256 * 1024


def visible_part(name):
    return (name.rstrip(' .').casefold() != '.git' and not name.startswith('.dgl-edit-')
            and not any(c in '\\:' or ord(c) < 32 or 127 <= ord(c) <= 159 or
                        0xd800 <= ord(c) <= 0xdfff for c in name))


def linked(info):
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)


def safe_item(root, name):
    root = Path(root)
    require(root.resolve(strict=True) == root and not linked(root.lstat())
            and not any(p.casefold() == '.git' for p in root.parts)
            and isinstance(name, str) and name and not Path(name).anchor, 'path')
    item = root
    if name != '.':
        for part in name.split('/'):
            require(part not in ('', '.', '..') and visible_part(part), 'path')
            item /= part
            require(not linked(item.lstat()), 'path')
    managed = ROOT.resolve()
    require(item.resolve(strict=True) == item and managed not in (item, *item.parents), 'path')
    return item


@contextmanager
def parent_handle(item):
    # A directory swap must not redirect a relative rename to a different project.
    fd = None
    if os.name == 'posix':
        fd = os.open(item.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        yield fd
    finally:
        if fd is not None:
            os.close(fd)


def document(root, name, parent=None):
    item = safe_item(root, name)
    info = item.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, 'path')
    require(info.st_size <= LIMIT, 'large')
    flags = os.O_RDONLY | getattr(os, 'O_BINARY', 0) | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0)
    fd = os.open(item.name if parent is not None else item, flags, dir_fd=parent)
    with os.fdopen(fd, 'rb') as stream:
        require(os.path.samestat(info, os.fstat(fd)), 'changed')
        data = stream.read(LIMIT + 1)
        current = os.fstat(fd)
    require(len(data) == info.st_size and info.st_mtime_ns == current.st_mtime_ns and
            info.st_ctime_ns == current.st_ctime_ns and current.st_nlink == 1 and
            os.path.samestat(current, item.lstat()), 'changed')
    try:
        raw = data.decode('utf-8-sig')
    except UnicodeDecodeError:
        raise Problem('unsupported') from None
    require(not any((ord(c) < 32 or 127 <= ord(c) <= 159) and c not in '\t\n\r' for c in raw), 'unsupported')
    ending = '\r\n' if '\r\n' in raw else '\r' if '\r' in raw else '\n'
    text_value = raw.replace(ending, '\n')
    require('\r' not in text_value and text_value.replace('\n', ending) == raw, 'unsupported')
    identity = (str(item), info.st_dev, info.st_ino, info.st_mtime_ns, info.st_ctime_ns, info.st_mode)
    revision = digest(repr(identity).encode() + b'\0' + data)
    return dict(file=name, text=text_value, revision=revision, bom=data.startswith(b'\xef\xbb\xbf'),
                newline={'\n': 'LF', '\r': 'CR', '\r\n': 'CRLF'}[ending],
                editable=os.access(item, os.W_OK) and os.access(item.parent, os.W_OK))


def save_document(root, name, revision, value):
    """Called inside BEGIN IMMEDIATE, also held by jobs.schedule and Git apply."""
    require(isinstance(value, str) and not any((ord(c) < 32 or 127 <= ord(c) <= 159) and
            c not in '\n\t' for c in value), 'unsupported')
    item = safe_item(root, name)
    with parent_handle(item) as parent:
        original = document(root, name, parent)
        require(original['revision'] == revision, 'changed')
        require(original['editable'], 'path')
        ending = {'LF': '\n', 'CR': '\r', 'CRLF': '\r\n'}[original['newline']]
        data = value.replace('\n', ending).encode('utf-8-sig' if original['bom'] else 'utf-8')
        require(len(data) <= LIMIT and (original['bom'] or not value.startswith('\ufeff')), 'unsupported')
        dest = item.name if parent is not None else item
        temp = '.dgl-edit-' + uid()
        if parent is None:
            temp = item.parent / temp
        mode = stat.S_IMODE(item.lstat().st_mode) & 0o777
        fd = os.open(temp, os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, 'O_BINARY', 0), 0o600, dir_fd=parent)
        written = None
        try:
            with os.fdopen(fd, 'wb') as stream:
                written = os.fstat(fd)
                stream.write(data)
                stream.flush()
                if parent is not None:
                    os.fchmod(fd, mode)
                os.fsync(fd)
            staged = os.stat(temp, dir_fd=parent, follow_symlinks=False)
            require(os.path.samestat(written, staged) and staged.st_nlink == 1, 'changed')
            require(document(root, name, parent)['revision'] == revision, 'changed')
            if parent is not None:
                require(os.path.samestat(os.fstat(parent), item.parent.lstat()), 'changed')
            os.replace(temp, dest, src_dir_fd=parent, dst_dir_fd=parent)
        except Exception:
            try:
                if written is not None and os.path.samestat(written, os.stat(temp, dir_fd=parent, follow_symlinks=False)):
                    os.unlink(temp, dir_fd=parent)
            except FileNotFoundError:
                pass
            raise
        # A writer outside the SQLite lock can win immediately after rename.
        # Never return that writer's revision as the receipt for our own edit.
        latest = document(root, name, parent)
        require(os.path.samestat(written, item.lstat()) and latest['text'] == value and
                latest['bom'] == original['bom'] and
                ('\n' not in value or latest['newline'] == original['newline']), 'changed')
        return latest['revision']


@contextmanager
def directory(root, folder):
    # Pin each component while descending. A symlink swapped in after listing
    # a parent must not redirect a recursive scan.
    if os.name != 'posix':
        yield safe_item(root, folder.relative_to(root).as_posix())
        return
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    fd = os.open(root, flags)
    try:
        for part in folder.relative_to(root).parts:
            child = os.open(part, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        yield fd
    finally:
        os.close(fd)


def children(root, folder):
    managed = ROOT.resolve()
    with directory(root, folder) as handle, os.scandir(handle) as entries:
        for entry in entries:
            if not visible_part(entry.name):
                continue
            item = folder / entry.name
            name = item.relative_to(root).as_posix()
            if item == managed or len(name.encode()) > 4096:
                continue
            try:
                info = entry.stat(follow_symlinks=False)
            except OSError:
                continue
            if linked(info):
                continue
            if stat.S_ISDIR(info.st_mode):
                yield name, True
            elif stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
                yield name, False


def browse(path, name):
    item = safe_item(path, name)
    if item.is_dir():
        entries = sorted(children(Path(path), item), key=lambda pair: (not pair[1], pair[0].casefold()))
        return dict(folder=name, parent=Path(name).parent.as_posix(),
                    entries=[dict(name=n, directory=d) for n, d in entries[:500]])
    return dict(document=document(path, name))


def references(path):
    """A bounded, metadata-only listing. No user query or file contents."""
    root = safe_item(path, '.')
    folders = deque([root])
    paths = []
    remaining = 1024 * 1024
    visited = 0
    truncated = False
    while folders:
        folder = folders.popleft()
        try:
            for name, is_dir in children(root, folder):
                visited += 1
                if visited > 20000:
                    return dict(paths=sorted(paths), truncated=True)
                if is_dir:
                    folders.append(root / name)
                else:
                    remaining -= len(name.encode())
                    if remaining < 0:
                        return dict(paths=sorted(paths), truncated=True)
                    paths.append(name)
        except (OSError, Problem):
            truncated = True
    return dict(paths=sorted(paths), truncated=truncated)
