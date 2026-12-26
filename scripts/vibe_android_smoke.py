#!/usr/bin/env python3
"""Run inside integration.py --agent-home, using the dedicated API 36 AVD and built APKs."""
import argparse
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import time

from android_device import (APKS, PACKAGE, REMOVE_FIXTURE, RUNNER, WRITE_FIXTURE, adb_base,
                            pull_cache_png, restore_setting, ssh_fixture)
from verify_android_results import expected_for_selection, verify

TEST = PACKAGE + '.AndroidVibeTest'
# Height in dp, density, language. Keep the larger AVD framebuffers small.
PROFILES = {320: (640, 320, 'ko'), 390: (852, 320, 'en'), 720: (900, 240, 'en'),
            900: (700, 240, 'ja'), 1240: (860, 160, 'ko')}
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--width', type=int, choices=PROFILES, default=390)
    width = parser.parse_args().width
    height, density, language = PROFILES[width]
    selection = TEST if width == 390 else TEST + '#overviewApprovalAndReadOnlyEditor'
    screens = list(SCREENS)
    options = []
    if width in (320, 390):
        options += ['-e', 'dgl.vibe.rotate', 'true']
        screens += ['ime-landscape', 'ime-return']
    if width == 390:
        screens += ['question', 'offline', 'retry', 'reference', 'tasks', 'body', 'home-logs', 'log-detail']
    if width == 720:
        options += ['-e', 'dgl.vibe.sheet', 'true']
        screens += ['projects', 'recreated', 'unsaved', 'conflict']
    base = adb_base(os.environ['ANDROID_SERIAL'])

    def adb(*args, **kwargs):
        return subprocess.run(base + list(args), check=True, capture_output=True,
                              timeout=180, **kwargs).stdout.decode().strip()

    if (adb('shell', 'getprop', 'ro.build.version.sdk') != '36' or
            adb('emu', 'avd', 'name').splitlines()[0] != 'Dgl_API36'):
        raise ValueError('Select Dgl_API36')
    doc = prepare()
    out = Path('artifacts/vibe-ux/android/integrated') / f'{width}dp-{language}'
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
        adb('shell', 'wm', 'density', str(density))
        size = (width * density // 160, height * density // 160)
        adb('shell', 'wm', 'size', f'{size[0]}x{size[1]}')
        adb('shell', 'settings', 'put', 'secure', 'show_ime_with_hard_keyboard', '1')
        adb('shell', 'am', 'force-stop', PACKAGE)
        names = ['vibe-' + name for name in (*screens, 'failure')]
        adb('shell', 'run-as', PACKAGE, 'rm', '-f', *[f'cache/{n}.png' for n in names])
        adb(*WRITE_FIXTURE, input=json.dumps(ssh_fixture()).encode())
        log = adb('shell', 'am', 'instrument', '-w', '-r', '-e', 'class', selection, '-e', 'language', language,
                  '-e', 'dgl.vibe.ime', 'true', '-e', 'dgl.vibe.fixture', 'true', *options, RUNNER)
        (out / 'result.log').write_text(log + '\n')
        for name in names:
            dest = out / f'{name}.png'
            dest.unlink(missing_ok=True)
            png = pull_cache_png(base, name)
            if png:
                dest.write_bytes(png)
        print(log)
        verify(log, expected_for_selection(selection))
        for name in screens:
            path = out / f'vibe-{name}.png'
            expected = size[::-1] if name == 'ime-landscape' else size
            if not path.is_file() or struct.unpack('>II', path.read_bytes()[16:24]) != expected:
                raise ValueError(f'Missing or incorrectly sized capture: {path} (expected {expected})')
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
