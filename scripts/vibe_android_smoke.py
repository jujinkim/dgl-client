#!/usr/bin/env python3
"""Run inside integration.py --agent-home, using the dedicated API 36 AVD and built APKs."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time

from android_device import (APKS, PACKAGE, REMOVE_FIXTURE, RUNNER, WRITE_FIXTURE, adb_base,
                            pull_cache_png, restore_setting, ssh_fixture)
from verify_android_results import expected_for_selection, verify

TEST = PACKAGE + '.AndroidVibeTest'
SCREENS = ('home', 'chat', 'ime', 'approval', 'diff', 'read', 'edit',
           'ssh-home', 'ssh-chat', 'ssh-read', 'ssh-edit', 'ssh-saved', 'ssh-terminal')


def prepare():
    # Bootstrap the real runner through SSH. Seed only the disposable host with a completed
    # conversation, so the screenshot check requires no provider credentials or paid calls.
    root = Path(os.environ['DGL_TEST_ROOT']).resolve()
    home = root / 'home'
    if not root.name.startswith('dgl-integration-') or not home.is_dir() or home.is_symlink():
        raise ValueError('Run with scripts/integration.py --agent-home on a fresh fixture')
    subprocess.run(['cargo', 'test', '--locked', '-p', 'dgl-core', '--test', 'ssh_integration',
                    'vibe_host_consent_and_handoff', '--', '--ignored', '--exact'], check=True)
    db = sqlite3.connect(home / '.local/share/dgl-vibe/v1/vibe.sqlite')
    try:
        with db:
            project, path = db.execute('SELECT id,path FROM project').fetchone()
            if Path(path).resolve() != home / 'reconnect':
                raise ValueError('Unexpected fixture project')
            chat, = db.execute('SELECT id FROM conversation WHERE project=?', (project,)).fetchone()
            db.execute("UPDATE project SET name='DGL' WHERE id=?", (project,))
            db.execute("UPDATE conversation SET name='Review reconnection' WHERE id=?", (chat,))
            db.execute("""INSERT INTO run(id,conversation,status,settings,goal)
                          VALUES('run',?,'done',?,'Review reconnection')""",
                       (chat, json.dumps({'main': {'agent': 'Codex'}})))
            db.execute("""INSERT INTO task(id,run,kind,status,spec,profile,files,result)
                          VALUES('review','run','main','done','{}',?,'["connection.rs"]',?)""",
                       (json.dumps({'agent': 'Codex', 'model': 'fixture'}), 'Check the session generation.'))
            for kind, body in [('user', 'Check the reconnect path when a laptop wakes from sleep.'),
                               ('tool', 'Read   connection.rs'),
                               ('assistant', '### Reconnection check\nVerify the generation before selecting the pane in '
                                             '[connection.rs](connection.rs).\n\n- Preserve the target pane.\n'
                                             '- Keep unsent input in the editor.')]:
                db.execute('INSERT INTO event(conversation,task,kind,body,time) VALUES(?,?,?,?,?)',
                           (chat, 'review' if kind != 'user' else '', kind, body, time.time()))
    finally:
        db.close()
    doc = home / 'reconnect/connection.rs'
    with doc.open('x', encoding='utf8') as output:
        output.write('''// Reattach after refresh
fn restore(s: &mut Session) {
    let id = s.generation();
    s.refresh();
    if id != s.generation() {
        return;
    }
    s.resume();
}
''')
    return doc


def main():
    base = adb_base(os.environ['ANDROID_SERIAL'])

    def adb(*args, **kwargs):
        return subprocess.run(base + list(args), check=True, capture_output=True,
                              timeout=120, **kwargs).stdout.decode().strip()

    if (adb('shell', 'getprop', 'ro.build.version.sdk') != '36' or
            adb('emu', 'avd', 'name').splitlines()[0] != 'Dgl_API36'):
        raise ValueError('Select Dgl_API36')
    doc = prepare()
    out = Path('artifacts/vibe-ux/android/integrated/390dp-en')
    out.mkdir(parents=True, exist_ok=True)
    for apk in APKS:
        adb('install', '-r', '-t', apk)
    old = adb('shell', 'settings', 'get', 'secure', 'show_ime_with_hard_keyboard')
    screen = {}
    for key in ('size', 'density'):
        override = adb('shell', 'wm', key).partition('Override ' + key + ': ')[2]
        screen[key] = override.strip() or 'reset'
    port = 'tcp:' + os.environ['DGL_TEST_PORT']
    adb('reverse', port, port)
    try:
        adb('shell', 'wm', 'density', '320')
        adb('shell', 'wm', 'size', '780x1704')
        adb('shell', 'settings', 'put', 'secure', 'show_ime_with_hard_keyboard', '1')
        adb('shell', 'am', 'force-stop', PACKAGE)
        names = ['vibe-' + name for name in (*SCREENS, 'failure')]
        adb('shell', 'run-as', PACKAGE, 'rm', '-f', *[f'cache/{n}.png' for n in names])
        adb(*WRITE_FIXTURE, input=json.dumps(ssh_fixture()).encode())
        log = adb('shell', 'am', 'instrument', '-w', '-r', '-e', 'class', TEST, '-e', 'language', 'en',
                  '-e', 'dgl.vibe.ime', 'true', '-e', 'dgl.vibe.fixture', 'true', RUNNER)
        (out / 'result.log').write_text(log + '\n')
        for name in names:
            dest = out / f'{name}.png'
            dest.unlink(missing_ok=True)
            png = pull_cache_png(base, name)
            if png:
                dest.write_bytes(png)
        print(log)
        verify(log, expected_for_selection(TEST))
        if any(not (out / f'vibe-{n}.png').is_file() for n in SCREENS):
            raise ValueError('Missing capture')
        if doc.read_bytes() != b'// Checked on API 36\nfn reconnect() {}\n':
            raise ValueError('SSH file did not match the acknowledged edit')
        listing = subprocess.check_output([os.environ['DGL_TEST_TMUX_WRAPPER'], 'list-panes', '-a',
                                           '-F', '#{session_name}|#{pane_current_path}'], text=True)
        paths = [Path(line.partition('|')[2]).resolve() for line in listing.splitlines()
                 if line.startswith('dgl-project-')]
        if paths != [doc.parent]:
            raise ValueError('The user terminal must open in the registered folder')
        name = next(line.partition('|')[0] for line in listing.splitlines() if line.startswith('dgl-project-'))
        pane = subprocess.check_output([os.environ['DGL_TEST_TMUX_WRAPPER'], 'capture-pane', '-pt', name], text=True)
        if 'Vibe ready' not in pane.splitlines():
            raise ValueError('Terminal did not receive the user command')
    finally:
        adb(*REMOVE_FIXTURE)
        adb('reverse', '--remove', port)
        adb('shell', 'am', 'force-stop', PACKAGE)
        adb(*restore_setting('secure', 'show_ime_with_hard_keyboard', old))
        for key, value in screen.items():
            adb('shell', 'wm', key, value)


if __name__ == '__main__':
    main()
