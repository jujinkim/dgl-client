#!/usr/bin/env python3
"""Compare local Vibe starts and SQLite reads. No SSH, tmux session or model."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
import zlib


def populate(db, project):
    with closing(sqlite3.connect(db)) as conn, conn:
        conn.execute("""INSERT INTO project(id,name,path,settings,mux)
                        VALUES('p','project',?,'{}','["tmux"]')""", (str(project),))
        for index in range(5):
            chat = f'c{index}'
            conn.execute("INSERT INTO conversation(id,project,name,orchestrate) VALUES(?,'p',?,1)", (chat, chat))
            conn.execute("""INSERT INTO run(id,conversation,status,settings,goal)
                            VALUES(?,?,'done','{}','test')""", ('r' + chat, chat))
            conn.executemany("""INSERT INTO event(conversation,task,kind,body,time)
                                VALUES(?,'','assistant',?,?)""",
                             [(chat, '한글 response line ' * 18, n + 1000000) for n in range(300)])


def prepare(root, path, legacy):
    """Simulate an existing installation, outside the measured interval."""
    storage = root / '.local/share/dgl-vibe/v1'
    python = [sys.executable, '-I', '-X', 'utf8', '-u']
    if legacy:
        files = {name: (path.parent / name).read_text(encoding='utf8') for name in
                 ('adapters.py', 'jobs.py', 'observer.py', 'runner.py', 'store.py', 'workspace.py')}
        raw = json.dumps(files, ensure_ascii=False, separators=(',', ':')).encode()
        sha = hashlib.sha256(raw).hexdigest()
        directory = storage / sha
        directory.mkdir(parents=True)
        for name, body in files.items():
            (directory / name).write_bytes(body.encode())
        command = [*python, str(directory / 'runner.py')]
        restart = [sys.executable, '-X', 'utf8', '-u', str(directory / 'observer.py'), 'vibe', '--token', sha]
        return command, restart, None, len(raw)
    raw = path.read_bytes()
    sha = hashlib.sha256(raw).hexdigest()
    exe = storage / sha / 'dgl-vibe'
    exe.parent.mkdir(parents=True)
    exe.write_bytes(raw)
    exe.chmod(0o700)
    loader = Path(__file__).resolve().parents[1] / 'crates/dgl-core/agent/vibe.py'
    compressed = len(zlib.compress(raw))
    header = json.dumps(dict(sha256=sha, size=len(raw), compressed=compressed)).encode() + b'\n'
    return [str(exe)], [*python, '-S', str(loader), 'vibe'], header, compressed


def restarted(command, header, root, env):
    start = time.perf_counter_ns()
    with subprocess.Popen([*command, '--framed', '--tmux', 'tmux'], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        if header:
            if 'target' not in json.loads(proc.stdout.readline()[1:]):
                raise RuntimeError('Missing host identification')
            proc.stdin.write(header)
            proc.stdin.flush()
        if json.loads(proc.stdout.readline()[1:]) != {'installed': True}:
            raise RuntimeError('Installed runner did not start')
        elapsed = time.perf_counter_ns() - start
        proc.stdin.close()
        if proc.wait(timeout=10):
            raise RuntimeError('Runner stopped unexpectedly')
        return elapsed


def measure(path, legacy=False, starts=21, samples=120):
    if os.name == 'nt':
        raise SystemExit('Run this pipe benchmark on macOS or Linux.')
    result = {}

    def record(name, timings):
        result[name] = dict(samples=len(timings), medianMs=round(statistics.median(timings) / 1e6, 4),
                            p95Ms=round(sorted(timings)[(95 * len(timings) - 1) // 100] / 1e6, 4))

    with tempfile.TemporaryDirectory() as name:
        root = Path(name).resolve()
        project = root / 'project'
        project.mkdir()
        env = dict(HOME=str(root), PATH='/usr/bin:/bin', LC_ALL='C', PYTHONUTF8='1')
        command, restart, header, size = prepare(root, path.resolve(), legacy)
        result["payloadBytes"] = size
        record("verifiedStartup", [restarted(restart, header, root, env) for _ in range(starts)])
        startup = []
        for i in range(starts):
            begin = time.perf_counter_ns()
            with subprocess.Popen([*command, 'serve', '["tmux"]', '["tmux"]'], cwd=root,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env) as proc:
                try:
                    if json.loads(proc.stdout.readline()[1:]) != {'installed': True}:
                        raise RuntimeError('Unexpected runner handshake')
                    startup.append(time.perf_counter_ns() - begin)
                    if i != starts - 1:
                        continue
                    record('startup', startup)
                    populate(root / '.local/share/dgl-vibe/v1/vibe.sqlite', project)
                    for label, request, count in [
                        ('questions', dict(op='questions'), 0),
                        ('home', dict(op='snapshot', summary=True), 120),
                        ('chat', dict(op='snapshot', project='p', conversation='c4'), 300),
                    ]:
                        line = json.dumps(request).encode() + b'\n'
                        times = []
                        for _ in range(samples + 1):
                            begin = time.perf_counter_ns()
                            proc.stdin.write(line)
                            proc.stdin.flush()
                            response = proc.stdout.readline()
                            times.append(time.perf_counter_ns() - begin)
                            state = json.loads(response[1:])
                            if (not response.startswith(b'\x1e') or state.get('error') or
                                    len(state['summaries']) != 5 or len(state.get('events', [])) != count):
                                raise RuntimeError(f'Unexpected {label} reply')
                        record(label, times[1:])  # Exclude the first request for each view.
                finally:
                    proc.stdin.close()
                    try:
                        if proc.wait(timeout=10):
                            raise RuntimeError('Runner stopped unexpectedly')
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        raise
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='Native dgl-vibe executable')
    parser.add_argument('--legacy', type=Path, help='Optional trusted original runner.py with its five sibling modules')
    args = parser.parse_args()
    if args.legacy:
        print(json.dumps({'python': measure(args.legacy, legacy=True)}))
    print(json.dumps({'rust': measure(args.binary)}))
