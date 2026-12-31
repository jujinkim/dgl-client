"""Small stdin bootstrap for the native Vibe host. No project or CLI imports."""
import hashlib
import json
import os
import re
from pathlib import Path
import stat
import sys


def reply(**fields):
    print('\x1e' + json.dumps(fields), flush=True)


def platform_target():
    if os.name == 'nt':
        import platform
        arch = platform.machine().lower()
    else:
        arch = os.uname().machine.lower()
    arch = {'amd64': 'x86_64', 'arm64': 'aarch64'}.get(arch, arch)
    system = 'windows' if os.name == 'nt' else sys.platform
    return f'{system}-{arch}'


def check(path, directory):
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    if stat.S_ISLNK(info.st_mode) or getattr(info, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError()
    if os.name != 'nt' and (info.st_uid != os.geteuid() or info.st_mode & 0o022):
        raise ValueError()
    if directory:
        if not stat.S_ISDIR(info.st_mode):
            raise ValueError()
    elif not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError()
    return True


def matches(exe, size, sha):
    if not check(exe, False):
        return False
    with exe.open('rb') as f:
        info = os.fstat(f.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size != size:
            return False
        return hashlib.sha256(f.read(size + 1)).hexdigest() == sha


def version(value):
    """Runners are versioned yymmdd.build. The first ones carried the app version and sort below."""
    if not isinstance(value, str):
        raise ValueError()
    own = re.fullmatch(r'[1-9][0-9]{5}\.[1-9][0-9]{0,4}', value)
    if not own and not re.fullmatch(r'(?:[0-9]{1,2}\.){3}[0-9]{1,5}', value):
        raise ValueError()
    return (bool(own), *map(int, value.split('.')))


def read_version(path):
    with path.open('rb') as f:
        info = os.fstat(f.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or
                not 0 < info.st_size <= 64 * 1024 * 1024):
            raise ValueError()
        data = f.read(info.st_size + 1)
    if hashlib.sha256(data).hexdigest() != path.parent.name:
        raise ValueError()
    if b'DGL-VIBE-RUNNER:' not in data:
        return None  # Verified legacy build with no version record.
    match = re.search(rb'DGL-VIBE-RUNNER:([0-9.]+(?:\+[0-9]+)?)!', data)
    if not match:
        raise ValueError()
    return version(match[1].decode('ascii').replace('+', '.'))


def installed_version(exe, offered):
    """Read data only. An old executable is never trusted to report its own version."""
    root = exe.parent.parent
    if not check(root, True):
        return ''
    latest = None
    legacy = uncertain = False
    try:
        folders = list(root.iterdir())
    except OSError:
        return '?'
    for folder in folders:
        if not re.fullmatch('[0-9a-f]{64}', folder.name):
            continue
        try:
            if not check(folder, True):
                continue
            path = folder / exe.name
            if not check(path, False):
                legacy |= check(folder / 'runner.py', False)
                continue
            found = read_version(path)
            if found is None:
                legacy = True
            else:
                latest = max(latest or found, found)
        except (OSError, ValueError):
            # A broken build must neither authorize an automatic upload nor
            # hide another verified build newer than the one offered.
            uncertain = True
    if latest is None:
        return '?' if legacy or uncertain else ''
    if uncertain and latest < offered:
        return '?'
    return '.'.join(map(str, latest[1:]))


def install_lock(root):
    # The OS releases the lock on disconnect/crash, including on Windows.
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    check(root.parent, True)
    check(root, True)
    path = root / 'install.lock'
    check(path, False)
    lock = path.open('a+b')
    try:
        check(path, False)
        if os.name == 'nt':
            import msvcrt
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return lock
    except Exception:
        lock.close()
        raise


def install(exe, sha, size, compressed):
    import tempfile
    import zlib
    reply(upload=True)
    stream = zlib.decompressobj()
    packed = sys.stdin.buffer.read(compressed)
    if len(packed) != compressed:
        raise ValueError()
    raw = stream.decompress(packed, size + 1)
    if (not stream.eof or stream.unused_data or stream.unconsumed_tail or
            len(raw) != size or hashlib.sha256(raw).hexdigest() != sha):
        raise ValueError()
    # Incomplete transfers never become executable. A different build lives in
    # another directory, so updating cannot replace a running manager.
    exe.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    check(exe.parent.parent, True)
    check(exe.parent, True)
    fd, name = tempfile.mkstemp(prefix='.dgl-', dir=exe.parent)
    try:
        with os.fdopen(fd, 'wb') as f:
            f.write(raw)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(name, 0o700)
        os.replace(name, exe)
    finally:
        if os.path.exists(name):
            os.unlink(name)


def launch():
    if sys.version_info < (3, 9):
        reply(error='python')
        return
    os.umask(0o077)
    reply(target=platform_target())
    header = json.loads(sys.stdin.buffer.readline(512))
    sha, size, compressed = header['sha256'], header['size'], header['compressed']
    if (not isinstance(sha, str) or len(sha) != 64 or not all(c in '0123456789abcdef' for c in sha)
            or not all(type(n) is int and 0 < n <= 64 * 1024 * 1024 for n in (size, compressed))):
        raise ValueError()
    root = Path.home() / '.local/share/dgl-vibe/v1'
    exe = root / sha / ('dgl-vibe.exe' if os.name == 'nt' else 'dgl-vibe')
    for directory in (root.parent, root, exe.parent):
        check(directory, True)
    installing = sys.argv[1] == 'vibe-install'
    # Old test/benchmark clients don't request inventory or pass a prior observation.
    offered = version(header['version']) if 'version' in header else None
    if not installing:
        if not matches(exe, size, sha) or not os.access(exe, os.X_OK):
            if offered:
                reply(installed=False, installedVersion=installed_version(exe, offered))
            else:
                reply(installed=False)
            return
    else:
        from contextlib import nullcontext
        with install_lock(root) if offered else nullcontext():
            if not matches(exe, size, sha):
                if offered:
                    found = installed_version(exe, offered)
                    # A newer build is fine only when the user saw that exact version
                    # and chose to downgrade. It stays installed beside this one.
                    if found != header.get('expected'):
                        reply(installed=False, installedVersion=found)
                        return
                install(exe, sha, size, compressed)
                if not matches(exe, size, sha):
                    raise ValueError()
            os.chmod(exe, 0o700)
    tmux = sys.argv[sys.argv.index('--tmux') + 1]
    extra = json.loads(sys.argv[sys.argv.index('--tmux-args') + 1]) if '--tmux-args' in sys.argv else []
    mux = [tmux, *extra]
    session_mux = mux.copy()
    if os.name != 'nt' and not extra:
        mux.extend(['-L', 'dgl-vibe-v1', '-f', '/dev/null'])
    os.environ['DGL_VIBE_PYTHON'] = sys.executable
    argv = [str(exe), 'serve', json.dumps(mux), json.dumps(session_mux)]
    if os.name == 'nt':
        import subprocess
        sys.exit(subprocess.call(argv))
    os.execv(argv[0], argv)


def main(source=''):
    try:
        launch()
    except Exception:
        reply(error='storage')
        sys.exit(1)


if __name__ == '__main__':
    main()
