#!/usr/bin/env python3
"""Check the built APKs on Dgl_API36 with --sample-only or inside integration.py --agent-home."""
import argparse
from contextlib import closing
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
from build_vibe_runners import build as build_vibe_runners

TEST = PACKAGE + '.AndroidVibeTest'
# Height in dp, density, language. Keep the larger AVD framebuffers small.
PROFILES = {320: (640, 320, 'ko'), 390: (852, 320, 'en'), 720: (900, 240, 'en'),
            900: (700, 240, 'ja'), 1240: (860, 160, 'ko')}
SCREENS = ('home', 'chat', 'ime', 'approval', 'diff', 'read', 'edit',
           'ssh-home', 'ssh-chat', 'ssh-read', 'ssh-edit', 'ssh-saved', 'ssh-terminal')


def seed_conversation(home):
    # The normal screenshot profiles only need a completed conversation.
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


def start_handoff(home):
    # The isolated login shell and its tmux server both put this directory first.
    # Keep even an unexpected provider selection inside the disposable fixture.
    tools = Path(os.environ['DGL_TEST_TMUX_WRAPPER']).resolve().parent
    if os.environ['DGL_TEST_TMUX_LOGIN_PATH'] != '1' or tools.parent != home.parent:
        raise ValueError('Use --tmux-login-path with the private tmux wrapper')
    fixture = Path(__file__).with_name('tests').joinpath('vibe_cli_fixture.py').read_text(encoding='utf8')
    for exe in ('codex', 'claude', 'agy', 'grok'):
        path = tools / exe
        with path.open('x', encoding='utf8') as out:
            out.write('#!/usr/bin/env python3\n' + fixture)
        path.chmod(0o700)
    (home / 'scenario').write_text('contract')
    subprocess.run(['cargo', 'test', '--locked', '-p', 'dgl-desktop',
                    'vibe::tests::leave_question_for_android', '--', '--ignored', '--exact'], check=True)
    # The GPUI process has exited. Capture the IDs before Android is launched.
    with closing(sqlite3.connect(home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db:
        ticket, = db.execute("""SELECT r.conversation,r.id,t.id,a.id FROM run r
            JOIN task t ON t.run=r.id JOIN approval a ON a.task=t.id
            WHERE r.status='running' AND t.status='running' AND a.kind='question' AND a.answer IS NULL""")
    if (home / 'answers').exists() or (home / 'writes').exists():
        raise ValueError('Desktop answered or changed a file before handoff')
    return ticket


def verify_handoff(home, ticket):
    chat, run, task, question = ticket
    with closing(sqlite3.connect(home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db:
        results = db.execute("""SELECT r.conversation,r.id,t.id,r.status,t.status,t.result
            FROM run r JOIN task t ON t.run=r.id""").fetchall()
        if results != [(chat, run, task, 'done', 'done', 'direct answer')]:
            raise ValueError('Android did not complete the original task exactly once')
        answers = db.execute('SELECT id,task,kind,answer FROM approval ORDER BY rowid').fetchall()
        if (len(answers) != 2 or answers[0] != (question, task, 'question', '"new.txt"')
                or answers[1][1:] != (task, 'permission', 'true')):
            raise ValueError('Unexpected question or permission decisions')
        kinds = [row[0] for row in db.execute(
            "SELECT kind FROM event WHERE conversation=? AND kind!='stream' ORDER BY seq", (chat,))]
        if kinds != ['user', 'question', 'answer', 'tool', 'permission', 'approved', 'assistant']:
            raise ValueError('Unexpected handoff events: ' + str(kinds))
    for name, expected in [('prompts', ['codex']), ('answers', ['codex question', 'codex approval']),
                           ('writes', ['codex'])]:
        if (home / name).read_text().splitlines() != expected:
            raise ValueError('Missing or repeated provider effect: ' + name)
    if (home / 'reconnect/new.txt').read_bytes() != b'from worker\n':
        raise ValueError('Missing approved fixture write')
    print('GPUI → Android: one question, answer, permission, write and result on the original task')


def prepare(handoff=False):
    root = Path(os.environ['DGL_TEST_ROOT']).resolve()
    home = root / 'home'
    if not root.name.startswith('dgl-integration-') or not home.is_dir() or home.is_symlink() or any(home.iterdir()):
        raise ValueError('Run with scripts/integration.py --agent-home on a fresh fixture')
    # The seed client must install the exact same bytes as the Android client.
    os.environ['DGL_VIBE_RUNNERS_DIR'] = build_vibe_runners()
    if handoff:
        (home / 'reconnect').mkdir()
    else:
        seed_conversation(home)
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
    return doc, start_handoff(home) if handoff else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--width', type=int, choices=PROFILES, default=390)
    parser.add_argument('--handoff', action='store_true', help='Take over a live GPUI question with a mock CLI at 390dp')
    parser.add_argument('--sample-only', action='store_true',
                        help='Check the IDE layout using only the in-memory fixture on Dgl_API36')
    parser.add_argument('--theme', choices=('light', 'dark'), help='Override the in-memory sample theme')
    args = parser.parse_args()
    if (args.handoff and args.sample_only) or (args.theme and not args.sample_only):
        parser.error('--theme requires --sample-only, which excludes --handoff')
    width = args.width
    if args.handoff and width != 390:
        parser.error('--handoff requires the 390dp profile')
    height, density, language = PROFILES[width]
    selection = TEST if width == 390 and not args.handoff else TEST + '#overviewApprovalAndReadOnlyEditor'
    screens = list(SCREENS)
    options = []
    if args.sample_only:
        selection = TEST + '#ideToolsKeepDraftAndEditorAcrossDialogs'
        screens = [name for name in screens if not name.startswith('ssh-')] + ['settings']
        if args.theme:
            options += ['-e', 'dgl.vibe.theme', args.theme]
    if args.handoff:
        options += ['-e', 'dgl.vibe.handoff', 'true']
        screens += ['ssh-question', 'ssh-permission', 'ssh-result']
    elif width in (320, 390):
        options += ['-e', 'dgl.vibe.rotate', 'true']
        screens += ['ime-landscape', 'ime-return']
    if selection == TEST:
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
    if args.sample_only:
        out = Path('artifacts/vibe-ux/android/ide') / f'{width}dp-{language}-{args.theme or "default"}'
    else:
        doc, ticket = prepare(args.handoff)
        out = Path('artifacts/vibe-ux/android/integrated') / ('handoff' if args.handoff else f'{width}dp-{language}')
    out.mkdir(parents=True, exist_ok=True)
    for apk in APKS:
        adb('install', '-r', '-t', apk)
    old = adb('shell', 'settings', 'get', 'secure', 'show_ime_with_hard_keyboard')
    screen = {}
    for key in ('size', 'density'):
        override = adb('shell', 'wm', key).partition('Override ' + key + ': ')[2]
        screen[key] = override.strip() or 'reset'
    if not args.sample_only:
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
        if not args.sample_only:
            adb(*WRITE_FIXTURE, input=json.dumps(ssh_fixture()).encode())
            options += ['-e', 'dgl.vibe.fixture', 'true']
        log = adb('shell', 'am', 'instrument', '-w', '-r', '-e', 'class', selection, '-e', 'language', language,
                  '-e', 'dgl.vibe.ime', 'true', *options, RUNNER)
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
        if args.sample_only:
            return
        if doc.read_bytes() != b'// Checked on API 36\nfn reconnect() {}\n':
            raise ValueError('SSH file did not match the acknowledged edit')
        if ticket:
            verify_handoff(doc.parent.parent, ticket)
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
        if not args.sample_only:
            adb(*REMOVE_FIXTURE)
            adb('reverse', '--remove', port)
        adb('shell', 'am', 'force-stop', PACKAGE)
        adb(*restore_setting('secure', 'show_ime_with_hard_keyboard', old))
        for key, value in screen.items():
            adb('shell', 'wm', key, value)


if __name__ == '__main__':
    main()
