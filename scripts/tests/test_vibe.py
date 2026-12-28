"""No user tmux server, repositories, HOME, API credentials or live CLI requests."""
import hashlib
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parents[1] / 'crates/dgl-core/agent'
sys.path.insert(0, str(SOURCE))
sys.path.insert(0, str(SOURCE / 'vibe'))
import adapters
import jobs
import runner
import store
import workspace
from store import Problem

CODEX = dict(agent='Codex', model='gpt-test', effort='high')
CLAUDE = dict(agent='Claude', model='sonnet')
PROFILES = (CODEX, dict(CLAUDE, effort='high'), dict(agent='Agy', model='acp-test', effort=''),
            dict(agent='Grok', model='acp-test', effort=''))
SETTINGS = dict(main=CODEX, roles={'implementation': CLAUDE}, orchestrate=True,
                autoPlan=False, autoApply=False, isolate=True)


def git(path, *args):
    return subprocess.check_output(['git', '-C', str(path), *args], stderr=subprocess.PIPE)


def initialize(path):
    git(path, 'init', '-q')
    (path / 'base').write_text('old\n')
    git(path, 'add', 'base')
    git(path, '-c', 'user.name=fixture', '-c', 'user.email=test@example.org', 'commit', '-qm', 'base')


def bundle():
    files = {p.name: p.read_text() for p in [*sorted((SOURCE / 'vibe').glob('*.py')), SOURCE / 'observer.py']}
    return json.dumps(files, ensure_ascii=False, separators=(',', ':'), sort_keys=True).encode()


class HostTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name).resolve()
        self.path = self.home / 'project with spaces'
        self.path.mkdir()
        self.root = self.home / '.local/share/dgl-vibe/v1'
        for module in (store, workspace, runner, adapters):
            switch = patch.object(module, 'ROOT', self.root)
            switch.start()
            self.addCleanup(switch.stop)
        self.db = store.open_store()
        self.addCleanup(self.db.close)
        self.mux = [shutil.which('tmux') or 'tmux', '-L', 'fixture-' + store.uid(), '-f', '/dev/null']

    def register(self):
        result = runner.mutation(self.db, dict(op='register', text=str(self.path), id=store.uid()), self.mux)
        return result['project']

    def test_project_folder_picker_lists_only_one_level_without_registering(self):
        child = self.path / '한 글 日本語'
        child.mkdir()
        (self.path / '.hidden').mkdir()
        (self.path / 'file').write_text('not a folder')
        (self.path / 'link').symlink_to(child, target_is_directory=True)
        (self.path / 'broken').symlink_to(self.path / 'missing')
        (self.path / 'bad\nname').mkdir()

        def browse(path='', page=0):
            return runner.handle(self.db, dict(op='folders', path=str(path), page=page, id=store.uid()), self.mux)

        with patch.object(Path, 'home', return_value=self.home), patch.dict(os.environ, HOME=str(self.home)):
            listing = browse()
        self.assertEqual(listing['path'], str(self.home))
        self.assertEqual(listing['entries'][0], dict(name=self.path.name, path=str(self.path)))
        listing = browse(listing['entries'][0]['path'])
        self.assertEqual(listing['parent'], str(self.home))
        self.assertEqual([item['name'] for item in listing['entries']], ['link', child.name, '.hidden'])
        target = browse(listing['entries'][0]['path'])
        self.assertEqual(target['path'], str(child))
        self.assertEqual(target['entries'], [])
        self.assertFalse(target['more'])
        for i in range(101):
            (child / f'entry-{i:03}').mkdir()
        self.assertTrue(browse(child)['more'])
        self.assertEqual(browse(child, 1)['entries'], [dict(name='entry-100', path=str(child / 'entry-100'))])
        for invalid in ['relative', self.path / 'missing', self.path / 'file']:
            with self.assertRaisesRegex(Problem, 'path'):
                browse(invalid)
        with patch.object(os, 'scandir', side_effect=PermissionError), self.assertRaisesRegex(Problem, 'path'):
            browse(child)
        with self.assertRaises(Problem):
            browse(child, -1)
        for table in ['request', 'project']:
            self.assertEqual(self.db.execute(f'SELECT count(*) FROM {table}').fetchone()[0], 0)
        self.assertNotIn('error', runner.mutation(self.db, dict(op='register', text=target['path'], id=store.uid()), self.mux))
        self.assertEqual(self.db.execute('SELECT path FROM project').fetchone()[0], str(child))

    def race(self, first, second):
        """Two independent runner connections start the mutation together."""
        barrier = threading.Barrier(2, timeout=10)

        def run(request):
            db = store.open_store()
            try:
                barrier.wait()
                return runner.mutation(db, request, self.mux)
            except Problem as exc:
                return str(exc)
            finally:
                db.close()

        with ThreadPoolExecutor(max_workers=2) as pool:
            return list(pool.map(run, (first, second)))

    def test_first_send_applies_options_once_and_leaves_project_defaults_unchanged(self):
        db, key = self.db, self.register()
        with db:
            db.execute("INSERT INTO agent_profile VALUES(?,?,?)",
                       (key, 'Codex', store.encode(dict(active=True, login=True, models={'gpt-test': ['high', 'low']}))))
        defaults = dict(runner.DEFAULTS, main=CODEX, roles={'review': CODEX})
        self.assertEqual((defaults['orchestrate'], defaults['discuss']), (True, False))
        runner.mutation(db, dict(op='settings', id=store.uid(), project=key, projectRevision=0,
                                 settings=defaults), self.mux)
        profile = dict(CODEX, effort='low')
        request = dict(op='send', project=key, projectRevision=1, id=store.uid(), text='새 대화',
                       initial=dict(profile=profile, orchestrate=False))
        for bad in [dict(request, projectRevision=0),
                    dict(request, initial=dict(profile=dict(profile, effort='missing'))),
                    dict(request, initial=dict(orchestrate=4)),
                    dict(request, initial=dict(orchestrate='1')),
                    dict(request, initial=dict(autoApply=True))]:
            with self.assertRaises(Problem):
                runner.mutation(db, bad, self.mux)
            self.assertEqual(db.execute('SELECT count(*) FROM conversation').fetchone()[0], 0)
            self.assertEqual(db.execute('SELECT revision FROM project').fetchone()[0], 1)
        first = runner.mutation(db, request, self.mux)
        self.assertEqual(runner.mutation(db, request, self.mux), first)
        self.assertEqual(db.execute('SELECT count(*) FROM run').fetchone()[0], 1)
        state = runner.snapshot(db, first)
        self.assertEqual(state['projects'][0]['settings'], defaults)
        self.assertEqual(state['conversations'][0]['profile'], profile)
        self.assertEqual(state['conversations'][0]['orchestrate'], 0)
        self.assertEqual(state['tasks'][0]['kind'], 'main')
        self.assertEqual(state['tasks'][0]['profile'], profile)
        with self.assertRaises(Problem):
            runner.mutation(db, dict(request, id=store.uid(), conversation=first['conversation'],
                                     conversationRevision=1), self.mux)
        second = runner.mutation(db, dict(op='send', project=key, projectRevision=2, id=store.uid(),
                                          text='次の会話'), self.mux)
        new = runner.snapshot(db, second)
        self.assertEqual(new['tasks'][0]['kind'], 'plan')
        self.assertEqual(new['tasks'][0]['profile'], CODEX)
        self.assertEqual(new['projects'][0]['settings'], defaults)
        direct = dict(defaults, orchestrate=False)
        runner.mutation(db, dict(op='settings', id=store.uid(), project=key, projectRevision=3,
                                 settings=direct), self.mux)
        plan = runner.mutation(db, dict(request, projectRevision=4, id=store.uid(),
                                        initial=dict(orchestrate=1)), self.mux)
        state = runner.snapshot(db, plan)
        self.assertEqual(state['tasks'][0]['kind'], 'plan')
        self.assertEqual(state['tasks'][0]['profile'], CODEX)
        self.assertEqual(state['projects'][0]['settings'], direct)

    def test_model_setup_is_incremental_but_the_main_agent_must_be_checked_at_send(self):
        db, key = self.db, self.register()

        def save(revision, settings):
            return runner.mutation(db, dict(op='settings', id=store.uid(), project=key,
                                            projectRevision=revision, settings=settings), self.mux)

        def checked(agent, model):
            with db:
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, agent, store.encode(
                    dict(active=True, login=True, models={model: ['high', 'low']}))))

        checked('Claude', 'sonnet')
        roles = dict(runner.DEFAULTS, roles=SETTINGS['roles'])
        save(0, roles)  # Choose a role before choosing the main agent.
        with self.assertRaisesRegex(Problem, 'unchecked'):
            save(1, SETTINGS)
        checked('Codex', 'gpt-test')
        save(1, SETTINGS)
        with db:
            db.execute("DELETE FROM agent_profile WHERE agent='Claude'")
        changed = dict(SETTINGS, main=dict(CODEX, effort='low'))
        save(2, changed)
        with self.assertRaisesRegex(Problem, 'unchecked'):
            save(3, dict(changed, roles={'new': CLAUDE}))
        with self.assertRaisesRegex(Problem, 'model'):
            save(3, dict(changed, main=dict(CODEX, model='missing')))
        send = dict(op='send', project=key, projectRevision=3, id=store.uid(), text='goal')
        with db:
            db.execute("DELETE FROM agent_profile WHERE agent='Codex'")
        with self.assertRaisesRegex(Problem, 'unchecked'):
            runner.mutation(db, send, self.mux)
        self.assertFalse(runner.snapshot(db, dict(project=key))['conversations'])
        checked('Codex', 'gpt-test')
        save(3, dict(changed, orchestrate=False))
        direct = runner.mutation(db, dict(send, projectRevision=4), self.mux)
        self.assertEqual(runner.snapshot(db, direct)['tasks'][0]['profile'], changed['main'])

    def test_a_copied_setup_is_saved_whole_or_not_at_all_and_leaves_chats_and_the_source_alone(self):
        """The client copies another project's agents with one ordinary save of the target's settings."""
        db, target = self.db, self.register()
        other = self.home / 'other'
        other.mkdir()
        source = runner.mutation(db, dict(op='register', text=str(other), id=store.uid()), self.mux)['project']

        def checked(project, *agents):
            with db:
                db.execute('DELETE FROM agent_profile WHERE project=?', (project,))
                for agent, model in agents:
                    db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (project, agent, store.encode(
                        dict(active=True, login=True, models={model: ['high', 'low']}))))

        def save(project, revision, settings):
            return runner.mutation(db, dict(op='settings', id=store.uid(), project=project, confirmed=True,
                                            projectRevision=revision, settings=settings), self.mux)

        def project(key):
            return next(p for p in runner.snapshot(db, dict(project=target))['projects'] if p['id'] == key)

        both = (('Codex', 'gpt-test'), ('Claude', 'sonnet'))
        checked(source, *both)
        save(source, 0, dict(runner.DEFAULTS, main=CODEX, roles={'review': CLAUDE, 'test': CODEX},
                             fallback=[CLAUDE, CODEX], discuss=True, autoApply=True))
        checked(target, both[1])
        save(target, 0, dict(runner.DEFAULTS, main=CLAUDE, roles={'docs': CLAUDE}, orchestrate=False,
                             isolate=True, autoPlan=True))
        sent = runner.mutation(db, dict(op='send', project=target, projectRevision=1, id=store.uid(), text='goal',
                                        initial=dict(profile=dict(CLAUDE, effort='low'), orchestrate=0)), self.mux)

        def untouched():
            return [[tuple(row) for row in db.execute('SELECT * FROM ' + table)]
                    for table in ('conversation', 'run', 'task', 'event')]

        chats, before, original = untouched(), project(target), project(source)
        copied = dict(before['settings'], **{key: original['settings'][key] for key in
                                             ('main', 'roles', 'fallback', 'orchestrate', 'discuss', 'native')})
        # The source's agents work in their own project. Only the target's checks count here.
        with self.assertRaisesRegex(Problem, 'unchecked'):
            save(target, 2, copied)
        checked(target, both[1], ('Codex', 'another-model'))
        with self.assertRaisesRegex(Problem, 'model'):
            save(target, 2, copied)
        checked(target, *both)
        with self.assertRaisesRegex(Problem, 'stale'):
            save(target, 1, copied)
        self.assertEqual((project(target), untouched()), (before, chats))
        self.assertEqual(save(target, 2, copied), dict(project=target, conversation=''))
        after = project(target)
        self.assertEqual((after['settings'], after['revision']), (copied, 3))
        self.assertEqual([after['settings'][key] for key in ('isolate', 'autoPlan', 'autoApply')], [True, True, False])
        self.assertEqual((project(source), untouched()), (original, chats))
        # The chat keeps its own model and level, and its running request the settings it started with.
        state = runner.snapshot(db, sent)
        self.assertEqual((state['conversations'][0]['profile'], state['conversations'][0]['orchestrate']),
                         (dict(CLAUDE, effort='low'), 0))
        # A copy is no link. Later changes of the source stay there.
        save(source, 1, dict(original['settings'], roles={}))
        self.assertEqual(project(target), after)

    def test_project_editor_preserves_encoding_and_refuses_stale_and_busy_writes(self):
        key = self.register()
        file = self.path / 'notes.txt'
        file.write_bytes(b'\xef\xbb\xbfhello\r\n')
        file.chmod(0o750)
        read = dict(op='file', project=key, name=file.name)
        doc = runner.handle(self.db, read, self.mux)['detail']['document']
        self.assertEqual((doc['text'], doc['newline'], doc['bom']), ('hello\n', 'CRLF', True))
        save = dict(read, op='save', text='안녕\n', id=store.uid(), revision=doc['revision'])
        with patch.object(runner, 'busy', return_value=True), self.assertRaisesRegex(Problem, 'busy'):
            runner.handle(self.db, save.copy(), self.mux)
        self.assertEqual(file.read_bytes(), b'\xef\xbb\xbfhello\r\n')
        # An explicit retry after a rejected save gets its own receipt.
        save['id'] = store.uid()
        result = runner.handle(self.db, save, self.mux)
        updated = result['detail']['document']
        self.assertNotEqual(doc['revision'], updated['revision'])
        self.assertEqual(file.read_bytes(), b'\xef\xbb\xbf' + '안녕\r\n'.encode())
        if os.name == 'posix':
            self.assertEqual(file.stat().st_mode & 0o777, 0o750)
        # Repeated receipt is idempotent, and a different writer wins over an old revision.
        self.assertEqual(runner.handle(self.db, save.copy(), self.mux)['detail']['document'], updated)
        file.write_text('external')
        conflict = runner.handle(self.db, dict(save, id=store.uid()), self.mux)
        self.assertEqual(conflict['error'], 'changed')
        self.assertEqual(conflict['detail']['document']['text'], 'external')
        self.assertEqual(file.read_text(), 'external')

    def test_two_saves_and_lost_reply_never_replace_a_newer_edit(self):
        key = self.register()
        file = self.path / 'draft'
        file.write_text('original')
        rev = workspace.document(self.path, file.name)['revision']
        a = dict(op='save', id=store.uid(), project=key, name=file.name, text='a', revision=rev)
        b = dict(a, id=store.uid(), text='b')
        results = self.race(a, b)
        self.assertEqual(results.count('changed'), 1)
        winner = 1 - results.index('changed')
        request = (a, b)[winner]
        self.assertEqual(file.read_text(), request['text'])
        file.write_text('later')
        with patch.object(workspace, 'save_document', side_effect=AssertionError):
            self.assertEqual(runner.mutation(self.db, request, self.mux), results[winner])
            self.assertEqual(runner.handle(self.db, request, self.mux)['error'], 'changed')
            with self.assertRaisesRegex(Problem, 'stale'):
                runner.mutation(self.db, dict(request, text='different'), self.mux)
        self.assertEqual(file.read_text(), 'later')

    def test_save_detects_external_replace_before_and_after_rename(self):
        key = self.register()
        file = self.path / 'draft'
        other = self.path / 'other'
        replace = os.replace
        sync = os.fsync
        for moment in ('before', 'after'):
            with self.subTest(moment=moment):
                file.write_text('original')
                other.write_text('external')
                rev = workspace.document(self.path, file.name)['revision']
                request = dict(op='save', id=store.uid(), project=key, name=file.name,
                               text='mine', revision=rev)

                def race_sync(fd):
                    sync(fd)
                    if moment == 'before':
                        replace(other, file)

                def race_replace(*args, **kwargs):
                    replace(*args, **kwargs)
                    if moment == 'after':
                        replace(other, file)

                with patch.object(os, 'fsync', race_sync), patch.object(os, 'replace', race_replace):
                    state = runner.handle(self.db, request, self.mux)
                self.assertEqual(state['error'], 'changed')
                self.assertEqual(state['detail']['document']['text'], 'external')
                self.assertEqual(file.read_text(), 'external')
                self.assertFalse(list(self.path.glob('.dgl-edit-*')))
                self.assertEqual(request['text'], 'mine')

    def test_scheduler_waits_for_save_then_an_active_writer_blocks_new_saves(self):
        scope = self.start_plan()
        key = scope['project']
        with self.db:
            self.db.execute("UPDATE task SET kind='main'")
        file = self.path / 'draft'
        file.write_text('original')
        rev = workspace.document(self.path, file.name)['revision']
        save = dict(scope, op='save', id=store.uid(), name=file.name, text='mine', revision=rev)
        ready, saving, claiming = (threading.Event() for _ in range(3))

        def schedule():
            db = store.open_store()
            try:
                db.set_trace_callback(lambda sql: claiming.set() if sql == 'BEGIN IMMEDIATE' else None)
                ready.set()
                self.assertTrue(saving.wait(5))
                return jobs.schedule(db, key, '')[1]
            finally:
                db.close()

        replace = os.replace
        with ThreadPoolExecutor(max_workers=1) as pool:
            claim = pool.submit(schedule)
            self.assertTrue(ready.wait(5))

            def before_rename(*args, **kwargs):
                saving.set()
                self.assertTrue(claiming.wait(5))
                self.assertTrue(self.db.in_transaction)
                self.assertFalse(claim.done())
                replace(*args, **kwargs)

            with patch.object(os, 'replace', before_rename):
                saved = runner.mutation(self.db, save, self.mux)
            self.assertIsNotNone(claim.result(timeout=10))
        self.assertTrue(store.busy(self.db, self.path))
        with self.assertRaisesRegex(Problem, 'busy'):
            runner.mutation(self.db, dict(save, id=store.uid(), revision=saved['saved'], text='late'), self.mux)
        self.assertEqual(file.read_text(), 'mine')

    def test_editor_rejects_unsafe_paths_formats_and_failed_replacements(self):
        file = self.path / 'safe'
        file.write_bytes(b'safe')
        for name, data in [('binary', b'\x00'), ('latin', b'\xff'), ('mixed', b'a\r\nb\n'),
                           ('large', b'x' * (workspace.LIMIT + 1))]:
            (self.path / name).write_bytes(data)
            with self.assertRaises(Problem):
                workspace.document(self.path, name)
        rev = workspace.document(self.path, 'safe')['revision']
        with patch.object(workspace.os, 'replace', side_effect=OSError), self.assertRaises(OSError):
            workspace.save_document(self.path, 'safe', rev, 'edited')
        self.assertFalse(list(self.path.glob('.dgl-edit-*')))
        self.assertEqual(file.read_text(), 'safe')
        (self.path / 'alias').symlink_to(file)
        (self.path / 'sub').symlink_to(self.home)
        for name in ('alias', 'sub/project with spaces/safe', '../project with spaces/safe', '.git/config', str(file)):
            with self.assertRaises(Problem):
                workspace.save_document(self.path, name, rev, 'edited')
        # Registration of an ancestor never authorizes edits to managed trees or the runner.
        with self.assertRaises(Problem):
            workspace.document(self.home, '.local/share/dgl-vibe/v1/vibe.sqlite')
        self.assertEqual(file.read_text(), 'safe')

    def test_references_only_list_safe_names_without_recording_a_request_or_opening_files(self):
        key = self.register()
        folder = self.path / '한 글'
        folder.mkdir()
        (folder / '日本 語.rs').write_text('unsent code')
        outside = self.home / 'private'
        outside.write_text('private')
        (folder / 'link').symlink_to(outside)
        (self.path / 'loop').symlink_to(self.path)
        (self.path / 'external').symlink_to(self.home)
        os.link(outside, folder / 'hard')
        for name in ('.GiT', '.dgl-edit-temp'):
            (folder / name).mkdir()
            (folder / name / 'secret').touch()
        (folder / 'fake\nmessage').touch()
        (self.path / 'normal').touch()
        before = self.db.total_changes
        q = dict(op='references', project=key, id=store.uid())
        with patch.object(workspace, 'document', side_effect=AssertionError):
            reply = runner.handle(self.db, q, self.mux)
            self.assertEqual(reply, dict(installed=True, project=key, paths=['normal', '한 글/日本 語.rs'],
                                         truncated=False))
            self.assertEqual(workspace.browse(self.path, '한 글')['entries'],
                             [dict(name='한 글/日本 語.rs', directory=False)])
        for extra in (dict(text='draft'), dict(name='..'), dict(workspace='other'), dict(project='other')):
            with self.assertRaises(Problem):
                runner.handle(self.db, {**q, **extra}, self.mux)
        self.assertEqual(before, self.db.total_changes)
        self.assertIsNone(self.db.execute('SELECT * FROM request WHERE id=?', (q['id'],)).fetchone())
        for name in ('../private', 'loop/normal', 'external/private', '한 글/link', '한 글/hard',
                     '한 글/.GiT/secret', '한 글/.dgl-edit-temp/secret', '한 글/fake\nmessage'):
            with self.assertRaises(Problem, msg=name):
                workspace.browse(self.path, name)
        self.assertNotIn('.local/share/dgl-vibe/v1/vibe.sqlite', workspace.references(self.home)['paths'])
        self.assertFalse(workspace.browse(self.home, '.local/share/dgl-vibe')['entries'])
        for root in (self.root, folder / '.GiT'):
            with self.assertRaises(Problem):
                workspace.references(root)

    def test_reference_scan_is_bounded_and_does_not_follow_replaced_directories(self):
        for entries, count in (((('f' + str(n), False) for n in range(20001)), 20000),
                               ((('한' * 1024, False) for _ in range(500)), 1024 // 3)):
            with patch.object(workspace, 'children', return_value=entries):
                result = workspace.references(self.path)
                self.assertTrue(result['truncated'])
                self.assertEqual(count, len(result['paths']))
        child = self.path / 'before'
        child.mkdir()
        outside = self.home / 'outside'
        outside.mkdir()
        (outside / 'private').touch()
        original = workspace.children

        def replace_after_listing(root, folder):
            if folder == child:
                child.rmdir()
                child.symlink_to(outside, target_is_directory=True)
            yield from original(root, folder)

        with patch.object(workspace, 'children', side_effect=replace_after_listing):
            self.assertEqual(workspace.references(self.path), dict(paths=[], truncated=True))

    def test_home_events_keep_their_own_project_and_conversation_without_a_task_or_time(self):
        db = self.db
        first = self.register()
        self.path = self.home / 'second'
        self.path.mkdir()
        second = self.register()
        query = dict(summary=True, project=first, conversation='current')
        self.assertEqual(runner.snapshot(db, query)['events'], [])
        with db:
            db.executemany('INSERT INTO conversation(id,project,name,orchestrate,archived) VALUES(?,?,?,0,?)',
                           [('current', first, 'First', 0), ('other', second, '보관된 대화', 1)])
            db.execute("INSERT INTO event(conversation,task,kind,body) VALUES('other','','user','legacy')")
            store.event(db, 'current', '', 'stream', 'partial')
            store.event(db, 'current', '', 'user', '목' * 300)
        home = runner.snapshot(db, query)
        self.assertEqual([s['conversation'] for s in home['summaries']], ['current'])
        legacy, recent = home['events']
        self.assertEqual((legacy['project'], legacy['conversation'], legacy['conversationName'], legacy['time']),
                         (second, 'other', '보관된 대화', None))
        self.assertEqual((recent['project'], recent['conversation'], recent['conversationName'], recent['body']),
                         (first, 'current', 'First', '목' * 240))
        self.assertEqual(runner.snapshot(db, dict(summary=True))['events'], home['events'])
        with db:
            db.execute("DELETE FROM conversation WHERE id='other'")
        self.assertEqual(runner.snapshot(db, query)['events'], [recent])

    def test_home_history_limits_utf8_body_and_reads_only_requested_non_stream_events(self):
        db, key = self.db, self.register()
        body = '첫 줄\n' + '🍀' * 90000 + 'needle'
        with db:
            db.execute("INSERT INTO conversation(id,project,name,orchestrate) VALUES('c',?,'chat',0)", (key,))
            for i in range(241):
                store.event(db, 'c', '', 'tool', body if i < 2 else '한' * 240)
            store.event(db, 'c', '', 'stream', 'skip')
        initial = runner.snapshot(db, dict(summary=True))
        self.assertTrue(initial['homeOlder'])
        self.assertFalse(initial['events'][0]['truncated'])
        def read(**args):
            return runner.handle(db, args, self.mux)
        older = read(op='homeOlder', before=initial['events'][0]['seq'])
        self.assertTrue(older['homeOlder'])
        first = read(op='homeOlder', before=older['events'][0]['seq'])
        self.assertFalse(first['homeOlder'])
        self.assertEqual([e['seq'] for e in first['events'] + older['events'] + initial['events']], list(range(1,242)))
        self.assertTrue(first['events'][0]['truncated'])
        self.assertEqual(first['events'][0]['body'], body[:240])
        full = read(op='homeBody', seqs=[242, 1, 2])
        self.assertEqual(full['missing'], [242])
        self.assertEqual(full['events'], [dict(seq=1, body=body, project=key, conversation='c')])
        self.assertEqual(runner.snapshot(db, dict(summary=True)), initial)
        for invalid in ([], [True], [0], [1]*121, 'query'):
            with self.assertRaises(Problem):
                read(op='homeBody', seqs=invalid)
        with db:
            db.execute("DELETE FROM conversation WHERE id='c'")
        self.assertEqual(read(op='homeBody', seqs=[1])['missing'], [1])

    def test_summaries_name_open_questions_without_their_text(self):
        db, scope = self.db, self.start_plan()
        run = runner.snapshot(db, scope)['run']
        with db:
            db.execute('DELETE FROM approval')
            db.execute("INSERT INTO task(id,run,kind,spec,profile,status) VALUES('side',?,'main','{}',?,'waiting')",
                       (run, store.encode(CLAUDE)))
            for key, task, kind, answer in [('b', 'side', 'permission', None), ('a', '', 'question', None),
                                            ('done', 'side', 'question', 'true')]:
                db.execute('INSERT INTO approval(id,run,task,kind,body,answer) VALUES(?,?,?,?,?,?)',
                           (key, run, task, kind, 'private text', answer))
        asks = [dict(id='b', kind='permission', agent='Claude'), dict(id='a', kind='question', agent='Codex')]
        for state in (runner.snapshot(db, scope), runner.snapshot(db, dict(summary=True))):
            summary, = state['summaries']
            self.assertEqual((summary['asks'], summary['approvals']), (asks, 2))
        with patch.object(runner, 'ensure', side_effect=AssertionError), \
                patch.object(runner, 'snapshot', side_effect=AssertionError):
            state = runner.handle(db, dict(op='questions'), self.mux)
        self.assertEqual(set(state), {'installed', 'projects', 'summaries'})
        self.assertEqual([p['id'] for p in state['projects']], [scope['project']])
        self.assertEqual(state['summaries'][0]['asks'], asks)
        self.assertNotIn('private text', store.encode(state))
        with db:
            db.execute("UPDATE approval SET answer='true'")
        self.assertEqual(runner.handle(db, dict(op='questions'), self.mux)['summaries'][0]['asks'], [])

    def test_first_message_summary_paging_and_legacy_migration(self):
        db = self.db
        key = self.register()
        with db:
            db.execute("INSERT INTO agent_profile VALUES(?,?,?)",
                       (key, 'Codex', store.encode(dict(active=True, login=True, models={'gpt-test':['high']}))))
        runner.mutation(db, dict(op='settings', project=key, projectRevision=0, id=store.uid(),
                                 settings=dict(runner.DEFAULTS, main=CODEX)), self.mux)
        request = dict(op='send', project=key, projectRevision=1, id=store.uid(), text='Fix\n  login')
        chat = runner.mutation(db, request, self.mux)
        state = runner.snapshot(db, chat)
        self.assertEqual(state['conversations'][0]['name'], 'Fix login')
        self.assertEqual(state['summaries'][0]['agent'], 'Codex')
        self.assertGreater(state['events'][0]['time'], 0)
        with db:
            for i in range(304):
                store.event(db, chat['conversation'], '', 'tool', str(i))
        page = runner.snapshot(db, chat)
        self.assertTrue(page['older'])
        older = runner.snapshot(db, dict(chat, before=page['events'][0]['seq']))
        self.assertEqual(len(older['events']), 5)
        self.assertEqual(len(runner.snapshot(db, dict(chat, summary=True))['events']), 120)
        # Re-open the original v1 schema without synthetic timestamps for legacy messages.
        legacy = self.home / 'legacy'
        legacy.mkdir()
        old = sqlite3.connect(legacy / 'vibe.sqlite')
        old.executescript("""
            CREATE TABLE conversation(id TEXT PRIMARY KEY, name TEXT);
            CREATE TABLE event(seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation TEXT, task TEXT, kind TEXT, body TEXT);
            INSERT INTO conversation VALUES('c','existing');
            INSERT INTO event(conversation,body) VALUES('c','history');
        """)
        old.close()
        with patch.object(store, 'ROOT', legacy):
            upgraded = store.open_store()
            self.addCleanup(upgraded.close)
            self.assertEqual(store.one(upgraded, 'SELECT name,profile FROM conversation'), dict(name='existing',profile=None))
            self.assertEqual(store.one(upgraded, 'SELECT body,time FROM event'), dict(body='history',time=None))

    def test_cyclic_escape_and_unconfirmed_roles_are_rejected(self):
        spec = dict(id='a', depends=[], access='write', paths=['src'], role='implementation', done='x', goal='x')
        for bad in (dict(depends=['a']), dict(depends=['b']), dict(role='unknown'),
                    dict(paths=['../escape']), dict(paths=['.git/config']), dict(access='root')):
            with self.assertRaises(Problem):
                jobs.validate_plan(dict(tasks=[dict(spec, **bad)]), SETTINGS, self.path)
        (self.path / 'link').symlink_to(self.home)
        with self.assertRaises(Problem):
            jobs.validate_plan(dict(tasks=[dict(spec, paths=['link/escape'])]), SETTINGS, self.path)
        self.assertEqual(jobs.validate_plan(dict(tasks=[spec]), SETTINGS, self.path)[1], 3)
        for deps in (['b'], ['missing'], ['c', 'c']):
            with self.assertRaisesRegex(Problem, 'plan'):
                jobs.validate_plan(dict(tasks=[dict(spec, depends=deps), dict(spec, id='b', depends=['a']),
                                               dict(spec, id='c')]), SETTINGS, self.path)
        with self.assertRaises(Problem):
            jobs.participants(self.db, self.register(), SETTINGS)

    def start_plan(self):
        db, key = self.db, self.register()
        with db:
            for profile in (CODEX, CLAUDE):
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, profile['agent'], store.encode(
                    dict(active=True, login=True, models={profile['model']: ['high']}))))
        runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=0,
                                 settings=dict(SETTINGS, autoPlan=True)), self.mux)
        return runner.mutation(db, dict(id=store.uid(), op='send', project=key, projectRevision=1,
                                        text='test'), self.mux)

    def propose(self, scope, graph, parallel=3):
        db = self.db
        # Simulate just the provider response; use the real scheduler, transactions
        # and snapshots for planning, admission and follow-up reviews.
        _, (task, _) = jobs.schedule(db, scope['project'], '')
        job = store.one(db, """SELECT t.*,r.conversation,r.settings FROM task t JOIN run r ON t.run=r.id
                               WHERE t.id=?""", task)
        self.assertIn(job['kind'], ('plan', 'review'))
        tasks = [dict(id=k, depends=v, goal=k, role='implementation', done='ok', access='read',
                      paths=['src']) for k, v in graph.items()]
        with db:
            db.execute("UPDATE task SET status='done' WHERE id=?", (task,))
            jobs.finish_main(db, dict(job, path=str(self.path)), store.encode(dict(tasks=tasks, parallel=parallel)))
        return runner.snapshot(db, scope)

    def test_large_stream_and_selected_result_keep_the_opening_fence(self):
        scope = self.start_plan()
        task = runner.snapshot(self.db, scope)['tasks'][0]['id']
        body = '```text\n' + '한' * 9000 + '\n[example](inside.rs)\n```'
        with self.db:
            self.db.execute("UPDATE task SET kind='main',status='running',result=? WHERE id=?", (body, task))
        self.assertEqual(runner.snapshot(self.db, scope)['tasks'][0]['result'], body)
        with self.db:
            self.db.execute("UPDATE task SET status='done' WHERE id=?", (task,))
        self.assertEqual(runner.snapshot(self.db, scope)['tasks'][0]['result'], '')
        self.assertEqual(runner.snapshot(self.db, dict(scope, task=task))['tasks'][0]['result'], body)
        self.assertEqual(runner.snapshot(self.db, dict(scope, resultTask=task))['tasks'][0]['result'], body)
        self.assertEqual(runner.snapshot(self.db, dict(scope, resultTask=task, task=''))['tasks'][0]['result'], '')

    def test_two_clients_can_only_approve_and_claim_a_plan_once(self):
        scope = self.start_plan()
        plan = self.propose(scope, {'a': []}, parallel=4)
        ticket = plan['approvals'][0]
        request = dict(scope, op='decide', id=store.uid(), approval=ticket['id'],
                       revision=ticket['revision'], answer=True)
        requests = [request, dict(request, id=store.uid())]
        results = self.race(*requests)
        self.assertCountEqual(results, [scope, 'stale'])
        winner = requests[results.index(scope)]
        # The winning connection lost its response. Re-reading its durable
        # receipt from a third connection must not emit another event.
        self.assertEqual(runner.mutation(self.db, winner, self.mux), scope)
        state = runner.snapshot(self.db, scope)
        self.assertEqual([e['kind'] for e in state['events']].count('approved'), 1)
        self.assertFalse(state['approvals'])
        self.assertEqual(len([t for t in state['tasks'] if t['status'] == 'queued']), 1)
        self.assertIsNotNone(jobs.schedule(self.db, scope['project'], '')[1])
        self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])

    def test_approval_racing_reassignment_respects_the_winning_revision(self):
        scope = self.start_plan()
        plan = self.propose(scope, {'a': []}, parallel=4)
        ticket = plan['approvals'][0]
        task = next(t for t in plan['tasks'] if t['status'] == 'proposed')
        decision = dict(scope, id=store.uid(), op='decide', approval=ticket['id'], revision=0, answer=True)
        assignment = dict(scope, id=store.uid(), op='assign', approval=ticket['id'], revision=0,
                          task=task['id'], profile=CODEX)
        results = self.race(decision, assignment)
        self.assertCountEqual(results, [scope, 'stale'])
        state = runner.snapshot(self.db, scope)
        result = next(t for t in state['tasks'] if t['id'] == task['id'])
        if results[0] == scope:
            self.assertFalse(state['approvals'])
            self.assertEqual((result['status'], result['profile']), ('queued', CLAUDE))
        else:
            self.assertEqual(state['approvals'][0]['revision'], 1)
            self.assertEqual((result['status'], result['profile']), ('proposed', CODEX))
            self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])

    def test_parallel_branches_wait_for_both_reports_and_ignore_previous_round_names(self):
        scope = self.start_plan()
        db, key = self.db, scope['project']
        graph = {'join': ['left', 'right'], 'right': ['root'], 'root': [], 'left': ['root']}
        state = self.propose(scope, graph)
        def workers():
            return {t['spec']['id']: t for t in runner.snapshot(db, scope)['tasks'] if t['kind'] == 'work'}

        by_name = workers()
        self.assertEqual({k: t['stage'] for k, t in by_name.items()}, dict(root=0, left=1, right=1, join=2))
        self.assertTrue(all(t['round'] == 1 and t['access'] == 'read' for t in by_name.values()))
        def claim(name):
            self.assertEqual(jobs.schedule(db, key, '')[1][0], by_name[name]['id'])

        def complete(name):
            with db:
                db.execute("UPDATE task SET status='done',result=? WHERE id=? AND status='running'",
                           (name, by_name[name]['id']))

        claim('root')
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        complete('root')
        claim('right')
        claim('left')
        self.assertEqual([workers()[k]['status'] for k in ('left', 'right')], ['running', 'running'])
        complete('left')
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        self.assertEqual(workers()['join']['wait'], 'depends')
        complete('right')
        claim('join')
        prompt = jobs.instruction(db, dict(kind='work', run=state['run'], round=1, spec=store.encode(by_name['join']['spec'])))
        self.assertCountEqual(json.loads(prompt.split('\n')[-1])['dependencies'], ['left', 'right'])
        complete('join')
        self.assertIsNone(jobs.schedule(db, key, '')[1])  # enqueue review
        self.propose(scope, graph)
        by_name = workers()
        self.assertEqual(by_name['join']['round'], 2)
        self.assertEqual(by_name['join']['wait'], 'depends')
        claim('root')
        complete('root')
        claim('right')
        claim('left')
        complete('left')
        with db:
            jobs.fail(db, by_name['right']['id'], 'interrupted')
        self.assertEqual(workers()['join']['status'], 'stopped')
        self.assertEqual(workers()['right']['status'], 'failed')
        self.assertEqual(runner.snapshot(db, scope)['status'], 'failed')
        self.assertEqual(jobs.schedule(db, key, ''), (False, None))

    def test_limit_survives_reassignment_revision_and_repeated_task_names(self):
        scope = self.start_plan()
        db, key = self.db, scope['project']
        state = self.propose(scope, {str(i): [] for i in range(16)}, parallel=3)
        self.assertFalse(state['approvals'])
        self.assertNotIn('wait', state['tasks'][-1])
        for _ in range(3):
            self.assertIsNotNone(jobs.schedule(db, key, '')[1])
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        self.assertEqual(runner.snapshot(db, scope)['tasks'][-1]['wait'], 'slots')
        with db:
            db.execute("UPDATE task SET status='done' WHERE kind='work'")
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        state = self.propose(scope, {'0': []})
        plan = state['approvals'][0]
        self.assertEqual(plan['kind'], 'limit')
        self.assertEqual(json.loads(plan['body']), dict(total=17, tasks=1, parallel=3))
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        job = state['tasks'][-1]
        self.assertEqual(job['wait'], 'approval')
        ticket = dict(scope, approval=plan['id'], revision=plan['revision'])
        def change(op, ticket, **fields):
            return runner.mutation(db, dict(ticket, op=op, id=store.uid(), **fields), self.mux)
        with self.assertRaisesRegex(Problem, 'stale'):
            change('assign', ticket, task=state['tasks'][1]['id'], profile=CODEX)
        change('assign', ticket, task=job['id'], profile=CODEX)
        changed = runner.snapshot(db, scope)
        self.assertEqual(changed['tasks'][-1]['profile'], CODEX)
        self.assertEqual(changed['approvals'][0]['revision'], 1)
        for op, fields in [('decide', dict(answer=True)), ('assign', dict(task=job['id'], profile=CLAUDE)),
                           ('revise', dict(text='stale'))]:
            with self.assertRaisesRegex(Problem, 'stale'):
                change(op, ticket, **fields)
        change('orchestrate', scope, conversationRevision=1)
        change('revise', dict(ticket, revision=1), text='revise')
        replacement = self.propose(scope, {'0': []})
        self.assertNotEqual(replacement['run'], state['run'])
        new = replacement['approvals'][0]
        self.assertEqual((new['kind'], json.loads(new['body'])['total']), ('limit', 17))
        self.assertNotEqual(new['id'], plan['id'])
        with self.assertRaisesRegex(Problem, 'stale'):
            change('decide', dict(ticket, revision=1), answer=True)
        current = dict(scope, approval=new['id'], revision=new['revision'])
        with self.assertRaisesRegex(Problem, 'stale'):
            change('assign', current, task=job['id'], profile=CODEX)
        change('decide', current, answer=True)
        self.assertEqual(jobs.schedule(db, key, '')[1][0], replacement['tasks'][-1]['id'])

    def test_collaboration_levels_need_enough_roles(self):
        db, key = self.db, self.register()
        with db:
            for profile in (CODEX, CLAUDE):
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, profile['agent'], store.encode(
                    dict(active=True, login=True, models={profile['model']: ['high']}))))
        revision = 0
        # The last level is up to the main agent alone.
        for roles, expected in (({}, [('main', 0)] * 3 + [('main', 3)]),
                                ({'ux': CLAUDE}, [('main', 0), ('plan', 1), ('plan', 1), ('main', 3)]),
                                ({'ux': CLAUDE, 'core': CODEX}, [('main', 0), ('plan', 1), ('plan', 2), ('main', 3)])):
            settings = dict(runner.DEFAULTS, main=CODEX, roles=roles)
            runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=revision,
                                     settings=settings), self.mux)
            for level, (kind, effective) in enumerate(expected):
                scope = runner.mutation(db, dict(id=store.uid(), op='send', project=key, projectRevision=revision + 1 + level,
                                                 text='test', initial=dict(orchestrate=level)), self.mux)
                state = runner.snapshot(db, scope)
                self.assertEqual((state['tasks'][0]['kind'], state['conversations'][0]['orchestrate']), (kind, level))
                frozen = json.loads(store.one(db, 'SELECT settings FROM run WHERE id=?', state['run'])['settings'])
                self.assertEqual(jobs.level(frozen), effective)
                prompt = jobs.instruction(db, dict(kind='plan', run=state['run'], round=0, goal='x', path=str(self.path), spec='{}',
                                                   conversation=scope['conversation'], settings=store.encode(frozen)))
                self.assertEqual('"discuss"' in prompt, effective == 2)
            revision += 5
        # The next request uses the chosen level. Clients from before the levels only flip it.
        for level, stored in ((2, 2), (0, 0), (None, 1), (None, 0), (3, 3), (1, 1)):
            conversation = store.one(db, 'SELECT revision FROM conversation WHERE id=?', scope['conversation'])
            change = dict(scope, id=store.uid(), op='orchestrate', conversationRevision=conversation['revision'])
            for bad in (4, -1, '1', None):
                with self.assertRaisesRegex(Problem, 'invalid'):
                    runner.mutation(db, dict(change, level=bad), self.mux)
            runner.mutation(db, change if level is None else dict(change, level=level), self.mux)
            self.assertEqual(store.one(db, 'SELECT orchestrate FROM conversation WHERE id=?',
                                       scope['conversation'])['orchestrate'], stored)
        # The project keeps both parts, and an older client cannot clear the one it does not know.
        old = {k: v for k, v in dict(settings, discuss=True).items()}
        runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=revision, settings=old), self.mux)
        del old['discuss']
        runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=revision + 1,
                                 settings=dict(old)), self.mux)
        scope = runner.mutation(db, dict(id=store.uid(), op='send', project=key, projectRevision=revision + 2,
                                         text='default'), self.mux)
        self.assertEqual(runner.snapshot(db, scope)['conversations'][0]['orchestrate'], 2)
        native = dict(settings, orchestrate=False, discuss=False, native=True)
        runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=revision + 3, settings=native), self.mux)
        scope = runner.mutation(db, dict(id=store.uid(), op='send', project=key, projectRevision=revision + 4,
                                         text='default'), self.mux)
        self.assertEqual(runner.snapshot(db, scope)['conversations'][0]['orchestrate'], 3)

    def test_roles_answer_each_other_before_the_main_agent_decides(self):
        db, scope = self.db, self.start_plan()
        key = scope['project']
        roles = {'ux': CLAUDE, 'core': CODEX}
        settings = dict(SETTINGS, roles=roles, discuss=True, autoPlan=True, isolate=True)
        def respond(**answer):
            _, (task, _) = jobs.schedule(db, key, '')
            job = store.one(db, "SELECT t.*,r.conversation,r.settings,r.goal FROM task t JOIN run r ON t.run=r.id WHERE t.id=?", task)
            with db:
                db.execute("UPDATE task SET status='done' WHERE id=?", (task,))
                jobs.finish_main(db, dict(job, path=str(self.path)), store.encode(answer))
            return job
        def speak():
            _, (task, _) = jobs.schedule(db, key, '')
            job = store.one(db, "SELECT t.*,r.goal,r.settings FROM task t JOIN run r ON t.run=r.id WHERE t.id=?", task)
            prompt = jobs.instruction(db, job)
            spec = json.loads(job['spec'])
            with db:
                db.execute("UPDATE task SET status='done',result=? WHERE id=?", (f"{spec['id']} says", task))
            return spec['id'], prompt
        with db:
            db.execute('UPDATE run SET settings=?', (store.encode(settings),))
        talk = dict(topic='Tabs or panes?', roles=['ux', 'core'])
        for bad in (dict(talk, roles=['ux']), dict(talk, roles=['ux', 'ux']), dict(talk, roles=['ux', 'none']),
                    dict(talk, turns=3), dict(talk, turns=True), dict(talk, topic=' '), dict(talk, extra=1), 'ux'):
            with self.assertRaises(Problem):
                jobs.discussion(bad, settings)
        with self.assertRaisesRegex(Problem, 'plan'):
            jobs.discussion(talk, dict(settings, discuss=False))
        respond(discuss=talk)
        state = runner.snapshot(db, scope)
        self.assertFalse(state['approvals'])
        started = state['events'][-1]
        self.assertEqual((started['kind'], started['body'], started['agent']), ('discuss', 'Tabs or panes?', 'Codex'))
        self.assertEqual(started['exchange'], dict(members=[dict(role='ux', agent='Claude'), dict(role='core', agent='Codex')]))
        turns = [t for t in state['tasks'] if t['kind'] == 'work']
        self.assertEqual([(t['spec']['id'], t['stage'], t['access']) for t in turns],
                         [('ux 1', 0, 'read'), ('core 1', 0, 'read'), ('ux 2', 1, 'read'), ('core 2', 1, 'read')])
        said = [speak() for _ in range(4)]
        self.assertEqual([name for name, _ in said], ['ux 1', 'core 1', 'ux 2', 'core 2'])
        for name, prompt in said[:2]:
            self.assertNotIn(' says', prompt)
        for name, prompt in said[2:]:
            self.assertIn('Do not edit files', prompt)
            heard = json.loads(prompt.split('\n')[-1])
            self.assertEqual((heard['topic'], heard['request']), ('Tabs or panes?', 'test'))
            self.assertEqual([s['statement'] for s in heard['statements']], ['ux 1 says', 'core 1 says'])
        self.assertIsNone(jobs.schedule(db, key, '')[1])  # enqueue review
        review = respond(direct=True)
        self.assertEqual(review['kind'], 'review')
        self.assertIn('core 2 says', jobs.instruction(db, dict(review, path=str(self.path))))
        _, (task, _) = jobs.schedule(db, key, '')
        main = store.one(db, "SELECT t.*,r.goal,r.settings,r.conversation FROM task t JOIN run r ON t.run=r.id WHERE t.id=?", task)
        self.assertEqual(main['kind'], 'main')
        self.assertIn('ux 2 says', jobs.instruction(db, main))

    def test_another_discussion_and_work_after_delegation_ask_the_user(self):
        db, scope = self.db, self.start_plan()
        settings = dict(SETTINGS, roles={'ux': CLAUDE, 'core': CODEX}, discuss=True, autoPlan=True)
        run = runner.snapshot(db, scope)['run']
        job = dict(run=run, conversation=scope['conversation'], id='a', kind='review', path=str(self.path),
                   settings=store.encode(settings), round=0)
        def tickets():
            return [a['kind'] for a in runner.snapshot(db, scope)['approvals']]
        talk = store.encode(dict(discuss=dict(topic='x', roles=['ux', 'core'], turns=1)))
        with db:
            jobs.finish_main(db, job, talk)
            jobs.finish_main(db, dict(job, round=1), talk)
            self.assertEqual(tickets(), [])
            jobs.finish_main(db, dict(job, round=2), talk)
            self.assertEqual(tickets(), ['limit'])
            # Once work was delegated its changes may still wait for review.
            task = dict(id='a', role='ux', goal='x', depends=[], paths=['src'], access='write', done='x')
            jobs.finish_main(db, dict(job, round=3), store.encode(dict(tasks=[task])))
            with self.assertRaisesRegex(Problem, 'plan'):
                jobs.finish_main(db, dict(job, round=4), store.encode(dict(direct=True)))
        with db:
            jobs.finish_main(db, dict(job, settings=store.encode(dict(settings, autoPlan=False))), talk)
        self.assertEqual(tickets(), ['limit', 'limit'])

    def test_auto_plan_requires_approval_for_each_limit_independently(self):
        scope = self.start_plan()
        for count, parallel in [(1, 4), (17, 3)]:
            state = self.propose(scope, {str(i): [] for i in range(count)}, parallel)
            ticket = state['approvals'][0]
            self.assertEqual(ticket['kind'], 'limit')
            self.assertEqual(json.loads(ticket['body'])['total'], count)
            self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])
            if count == 1:
                runner.mutation(self.db, dict(scope, id=store.uid(), op='revise', text='smaller batches',
                                              approval=ticket['id'], revision=0), self.mux)

    def test_yolo_is_frozen_per_run_and_starts_plans_but_never_a_limit(self):
        db, scope = self.db, self.start_plan()
        key = scope['project']
        def change(op, **fields):
            conversation = store.one(db, 'SELECT revision FROM conversation WHERE id=?', scope['conversation'])
            return runner.mutation(db, dict(scope, op=op, id=store.uid(),
                                            conversationRevision=conversation['revision'], **fields), self.mux)
        def frozen():
            return json.loads(store.rows(db, 'SELECT settings FROM run ORDER BY rowid')[-1]['settings'])
        settings = dict(SETTINGS, autoPlan=False)
        runner.mutation(db, dict(id=store.uid(), op='settings', project=key, projectRevision=2, settings=settings), self.mux)
        # Only an actual boolean on a new run is a choice. Older clients send nothing.
        self.assertIs(frozen()['yolo'], False)
        run = runner.snapshot(db, scope)['run']
        for op, fields in (('send', dict(text='x', yolo=1)), ('stop', dict(run=run, yolo=True)),
                           ('orchestrate', dict(yolo=False))):
            with self.assertRaisesRegex(Problem, 'invalid'):
                change(op, **fields)
        change('stop', run=run)
        for yolo, kind in ((False, 'plan'), (True, None)):
            change('send', text='test', yolo=yolo)
            state = self.propose(scope, {'a': []})
            self.assertEqual([a['kind'] for a in state['approvals']], [kind] if kind else [])
            self.assertEqual(state['status'], 'waiting' if kind else 'running')
            change('stop', run=state['run'])
        change('restart', run=state['run'], confirmed=True, yolo=True)
        state = self.propose(scope, {'a': []}, parallel=4)
        ticket, = state['approvals']
        self.assertEqual(ticket['kind'], 'limit')
        # Revising keeps the mode of the request it replaces, and the project never stores it.
        runner.mutation(db, dict(scope, id=store.uid(), op='revise', text='smaller', approval=ticket['id'], revision=0), self.mux)
        self.assertIs(frozen()['yolo'], True)
        self.assertFalse(self.propose(scope, {'a': []})['approvals'])
        self.assertNotIn('yolo', runner.snapshot(db, scope)['projects'][0]['settings'])

    def lead(self, scope, answer='', files=()):
        """Run one step of the main agent with a made-up answer. Returns what it was asked and the new snapshot."""
        db = self.db
        _, claim = jobs.schedule(db, scope['project'], '')
        job = store.one(db, """SELECT t.*,r.goal,r.settings,r.conversation FROM task t JOIN run r ON t.run=r.id
                               WHERE t.id=?""", claim[0])
        with db:
            prompt = jobs.instruction(db, dict(job, path=str(self.path)))
            store.mark_notes(db, job['conversation'], 'sent', 'queued', 'sending')
        if callable(answer):
            answer = answer()
        with db:
            db.execute("UPDATE task SET status='done',result=? WHERE id=?", (answer, job['id']))
            job = store.one(db, """SELECT t.*,r.goal,r.settings,r.conversation FROM task t JOIN run r ON t.run=r.id
                                   WHERE t.id=?""", claim[0])
            jobs.finish_main(db, dict(job, path=str(self.path)), answer, files)
        return prompt, runner.snapshot(db, scope)

    def act(self, scope, op, **args):
        """An action on the chat with its current revision, as a client sends it."""
        chat = next(c for c in runner.snapshot(self.db, scope)['conversations'] if c['id'] == scope['conversation'])
        return runner.mutation(self.db, dict(dict(scope, op=op, id=store.uid(), conversationRevision=chat['revision']), **args), self.mux)

    def notes(self, scope):
        return [(e['body'], e['state']) for e in runner.snapshot(self.db, scope)['events'] if e['kind'] == 'note']

    def start_alone(self, orchestrate=0, **args):
        scope = self.start_plan()
        with self.db:
            jobs.stop(self.db, runner.snapshot(self.db, scope)['run'])
        return self.first(scope, orchestrate, **args)

    def first(self, scope, orchestrate, **args):
        revision = runner.snapshot(self.db, scope)['projects'][0]['revision']
        return runner.mutation(self.db, dict(op='send', id=store.uid(), project=scope['project'], projectRevision=revision,
                                             text='build it', initial=dict(orchestrate=orchestrate), **args), self.mux)

    def test_an_added_message_joins_the_running_request_and_is_never_lost_as_it_ends(self):
        scope = self.start_alone()
        run = runner.snapshot(self.db, scope)['run']

        def during():
            self.act(scope, 'send', text='use tabs', yolo=True)
            self.act(scope, 'send', text='and test it')
            self.assertEqual(self.notes(scope), [('use tabs', 'queued'), ('and test it', 'queued')])
            return 'first answer'

        prompt, state = self.lead(scope, during)
        self.assertTrue(prompt.endswith('build it'))
        # The turn did not take them in, so the same request goes on with exactly these words.
        self.assertEqual((state['run'], state['status']), (run, 'running'))
        self.assertEqual([t['kind'] for t in state['tasks']], ['main', 'main'])
        prompt, state = self.lead(scope, 'second answer')
        self.assertTrue(prompt.endswith('use tabs\n\nand test it'))
        self.assertNotIn('build it', prompt)
        self.assertEqual(state['status'], 'done')
        self.assertEqual({s for _, s in self.notes(scope)}, {'sent'})
        self.assertEqual([e['body'] for e in state['events'] if e['kind'] == 'assistant'], ['first answer', 'second answer'])
        # A message that arrives after the end is the next request, with its own permission mode.
        self.act(scope, 'send', text='one more', yolo=True)
        state = runner.snapshot(self.db, scope)
        self.assertNotEqual(state['run'], run)
        self.assertTrue(json.loads(store.one(self.db, 'SELECT settings FROM run WHERE id=?', state['run'])['settings'])['yolo'])
        self.assertEqual(state['events'][-1]['kind'], 'user')

    def test_an_added_message_can_never_race_past_the_end_of_a_request(self):
        scope = self.start_alone()
        _, claim = jobs.schedule(self.db, scope['project'], '')
        job = store.one(self.db, 'SELECT t.*,r.goal,r.settings,r.conversation FROM task t JOIN run r ON t.run=r.id WHERE t.id=?',
                        claim[0])
        barrier = threading.Barrier(2, timeout=10)

        def finish():
            with closing(store.open_store()) as db:
                barrier.wait()
                with db:
                    db.execute('BEGIN IMMEDIATE')
                    db.execute("UPDATE task SET status='done' WHERE id=?", (claim[0],))
                    jobs.finish_main(db, dict(job, path=str(self.path)), 'answer')

        def send():
            with closing(store.open_store()) as db:
                barrier.wait()
                runner.mutation(db, dict(scope, op='send', id=store.uid(), conversationRevision=1, text='late'), self.mux)

        with ThreadPoolExecutor(max_workers=2) as pool:
            for job_done in [pool.submit(finish), pool.submit(send)]:
                job_done.result()
        prompt, state = self.lead(scope, 'heard')
        self.assertTrue(prompt.endswith('late'))
        self.assertEqual(state['status'], 'done')

    def test_a_decision_made_without_the_last_message_is_made_again(self):
        scope = self.start_plan()
        plan = store.encode(dict(tasks=[dict(id='a', depends=[], goal='x', role='implementation', done='ok', access='read',
                                             paths=['src'])]))

        def during():
            self.act(scope, 'send', text='leave src alone')
            return plan

        _, state = self.lead(scope, during)
        self.assertEqual([(t['kind'], t['status']) for t in state['tasks']], [('plan', 'done'), ('plan', 'queued')])
        prompt, state = self.lead(scope, plan)
        self.assertEqual(json.loads(prompt.split('\n')[-1])['added'], ['leave src alone'])
        self.assertEqual([t['kind'] for t in state['tasks']], ['plan', 'plan', 'work'])
        # Workers do not see it, but every later decision still does.
        self.act(scope, 'send', text='be quick')
        with self.db:
            self.db.execute("UPDATE task SET status='done' WHERE kind='work'")
        self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])
        prompt, state = self.lead(scope, '{"complete":"ok"}')
        self.assertEqual(json.loads(prompt.split('\n')[-1])['added'], ['leave src alone', 'be quick'])
        self.assertEqual(state['status'], 'done')

    def test_a_stopped_request_names_unread_messages_and_a_restart_brings_them_along(self):
        scope = self.start_alone()
        self.act(scope, 'send', text='use tabs')
        with self.assertRaisesRegex(Problem, 'large'):
            self.act(scope, 'send', text='x' * jobs.REQUEST)
        with self.assertRaisesRegex(Problem, 'busy'):
            self.act(scope, 'send', text='plan', plan=True)
        run = runner.snapshot(self.db, scope)['run']
        self.act(scope, 'stop', run=run)
        self.assertEqual(self.notes(scope), [('use tabs', 'unsent')])
        self.act(scope, 'restart', run=run, confirmed=True)
        self.assertEqual(self.notes(scope), [('use tabs', 'sent')])
        state = runner.snapshot(self.db, scope)
        self.assertEqual(state['events'][-1]['body'], 'build it\n\nuse tabs')
        # While the request is still stopping nobody could read another message.
        jobs.schedule(self.db, scope['project'], '')
        self.act(scope, 'stop', run=state['run'])
        with self.assertRaisesRegex(Problem, 'busy'):
            self.act(scope, 'send', text='too late')

    def test_plan_mode_stops_in_every_mode_until_the_user_approves(self):
        scope = self.start_alone(plan=True, yolo=True)
        for level, step in ((0, 'main'), (1, 'plan')):
            with self.subTest(level=level):
                scope = self.first(scope, level, plan=True, yolo=True) if level else scope
                prompt, state = self.lead(scope, 'step one', ['oops.txt'])
                self.assertTrue(prompt.startswith('Plan first'))
                self.assertEqual((state['status'], [t['kind'] for t in state['tasks']]), ('waiting', ['propose']))
                ticket, = state['approvals']
                self.assertEqual((ticket['kind'], json.loads(ticket['body'])), ('proposal', dict(files=['oops.txt'])))
                self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])
                # Both the card and a plain message answer the plan. The agent writes it again in the same request.
                decide = lambda ticket, op='decide', **args: runner.mutation(self.db, dict(
                    scope, op=op, id=store.uid(), approval=ticket['id'], revision=0, **args), self.mux)
                decide(ticket, 'revise', text='smaller steps')
                with self.assertRaisesRegex(Problem, 'stale'):
                    decide(ticket, answer=True)
                prompt, state = self.lead(scope, 'step two')
                self.assertTrue(prompt.startswith('Plan first') and prompt.endswith('\nsmaller steps'))
                self.assertEqual(state['status'], 'waiting')
                self.act(scope, 'send', text='use tabs')
                self.assertEqual(runner.snapshot(self.db, scope)['approvals'], [])
                prompt, state = self.lead(scope, 'step three')
                self.assertTrue(prompt.startswith('Plan first') and prompt.endswith('\nuse tabs'))
                self.assertEqual(self.notes(scope), [('smaller steps', 'sent'), ('use tabs', 'sent')])
                self.assertEqual([e['body'] for e in state['events'] if e['kind'] == 'user'], ['build it'])
                ticket, = state['approvals']
                decide(ticket, answer=True)
                self.act(scope, 'send', text='start small')
                plan = store.encode(dict(tasks=[dict(id='a', depends=[], goal='x', role='implementation', done='ok',
                                                     access='read', paths=['src'])]))
                prompt, state = self.lead(scope, plan if level else 'done')
                self.assertEqual([t['kind'] for t in state['tasks']][:4], ['propose'] * 3 + [step])
                self.assertIn('step three', prompt)
                self.assertIn('start small', prompt)
                # The approved plan already holds what was said before it.
                self.assertNotIn('use tabs', prompt)
                self.assertNotIn('step two', prompt)
                # The approved plan needs no second approval to be split.
                self.assertEqual((state['status'], state['approvals']), ('running' if level else 'done', []))
                if level:
                    with self.db:
                        jobs.stop(self.db, state['run'], True)
                    self.act(scope, 'restart', run=state['run'], confirmed=True)
                    self.assertEqual([t['kind'] for t in runner.snapshot(self.db, scope)['tasks']], ['propose'])

    def test_a_declined_plan_never_starts(self):
        scope = self.start_alone(plan=True)
        _, state = self.lead(scope, 'step one')
        ticket, = state['approvals']
        runner.mutation(self.db, dict(scope, op='decide', id=store.uid(), approval=ticket['id'], revision=0, answer=False), self.mux)
        state = runner.snapshot(self.db, scope)
        self.assertEqual((state['status'], len(state['tasks'])), ('stopped', 1))
        self.assertIsNone(jobs.schedule(self.db, scope['project'], '')[1])

    def test_a_message_is_marked_before_it_leaves_and_only_a_refusal_sends_it_again(self):
        scope = self.start_alone()
        _, claim = jobs.schedule(self.db, scope['project'], '')
        job = store.one(self.db, """SELECT t.*,r.conversation,r.settings FROM task t JOIN run r ON t.run=r.id WHERE t.id=?""", claim[0])
        worker = jobs.Worker(self.db, job)
        self.assertIsNone(worker.take())
        self.act(scope, 'send', text='one')
        self.act(scope, 'send', text='two')
        self.assertIsNone(worker.take())  # asked a moment ago
        worker.asked = 0
        seq, text = worker.take()
        self.assertEqual((text, self.notes(scope)), ('one', [('one', 'sending'), ('two', 'queued')]))
        worker.settle(seq, False)
        worker.asked = 0
        self.assertEqual(worker.take(), (seq, 'one'))
        worker.settle(seq, True)
        worker.asked = 0
        self.assertEqual(worker.take()[1], 'two')
        # The process ends before the CLI has confirmed the second one. Nobody may guess.
        with self.db:
            jobs.fail(self.db, claim[0], 'interrupted')
        self.assertEqual(self.notes(scope), [('one', 'sent'), ('two', 'unsure')])

    def test_side_questions_run_beside_the_work_one_at_a_time_and_leave_the_chat_alone(self):
        scope = self.start_alone()
        db, key = self.db, scope['project']
        _, work = jobs.schedule(db, key, '')
        for text in ('one', 'two', 'three', 'four'):
            self.act(scope, 'aside', text=text)
        with self.assertRaisesRegex(Problem, 'busy'):
            self.act(scope, 'aside', text='five')
        with self.assertRaisesRegex(Problem, 'busy'):
            runner.maintain(db, key, dict(op='update', agent='Codex', confirmed=True, id=store.uid()), self.mux)
        active, claim = jobs.schedule(db, key, '')
        self.assertTrue(active and claim)
        self.assertIsNone(jobs.schedule(db, key, '')[1])
        states = lambda: [e['state'] for e in runner.snapshot(db, scope)['events'] if e['kind'] == 'aside']
        self.assertEqual(states(), ['running', 'queued', 'queued', 'queued'])
        with patch.object(jobs.Aside, 'execute', return_value='because'):
            jobs.worker(claim[0], 'wrong token')
            self.assertEqual(states()[0], 'running')
            jobs.worker(*claim)
            jobs.worker(*claim)
        reply, = [e for e in runner.snapshot(db, scope)['events'] if e['kind'] == 'reply']
        self.assertEqual((reply['body'], reply['agent'], reply['exchange']), ('because', 'Codex', dict(question='one')))
        # A lost process and a worker that ends with an error are answered too, and the next one goes on.
        _, claim = jobs.schedule(db, key, '')
        with db:
            jobs.interrupted(db, claim[0])
        _, claim = jobs.schedule(db, key, '')
        with patch.object(jobs.Aside, 'execute', side_effect=Problem('login')):
            jobs.worker(*claim)
        jobs.schedule(db, key, '')
        with db:
            db.execute("UPDATE aside SET heartbeat=0 WHERE status='running'")
        jobs.schedule(db, key, '')
        self.assertEqual(states(), ['done', 'failed', 'failed', 'failed'])
        self.assertEqual([e['body'] for e in runner.snapshot(db, scope)['events'] if e['kind'] == 'reply'],
                         ['because', 'interrupted', 'login', 'interrupted'])
        state = runner.snapshot(db, scope)
        self.assertEqual((state['status'], state['tasks'][0]['id'], len(state['tasks'])), ('running', work[0], 1))
        # Neither the next request nor another agent ever hears of them.
        turns, _ = jobs.history(db, scope['conversation'], 10 ** 9, moved=True)
        self.assertEqual([t['text'] for t in turns], ['build it'])

    def test_the_manager_stays_for_a_side_question_after_the_work(self):
        scope = self.start_alone()
        self.lead(scope, 'done')
        key = scope['project']
        self.assertFalse(runner.pending(self.db, key))
        self.act(scope, 'aside', text='why?')
        self.assertTrue(runner.pending(self.db, key))
        self.assertEqual([p['project'] for p in runner.active_projects(self.db)], [key])
        data = jobs.progress(self.db, scope['conversation'])
        self.assertEqual((data['status'], data['request'], data['tasks'][0]['step']), ('done', 'build it', 'main'))
        _, claim = jobs.schedule(self.db, key, '')
        self.assertTrue(claim)
        self.act(scope, 'delete', confirmed=True)
        self.assertFalse(runner.pending(self.db, key))
        jobs.worker(*claim)  # The question went with its chat.

    def test_only_parallel_tasks_are_told_never_to_commit(self):
        spec = store.encode(dict(id='a', depends=[], goal='x'))
        job = dict(goal='commit this', run='run', round=1, spec=spec, settings=store.encode(SETTINGS), path=str(self.path),
                   conversation='')
        main, work, plan = (jobs.instruction(self.db, dict(job, kind=kind)) for kind in ('main', 'work', 'plan'))
        self.assertTrue(main.endswith('commit this'))
        self.assertIn('only as the user or the project instructions direct', main)
        self.assertIn('Do not delegate, launch another agent, commit, push', work)
        self.assertIn('handle it yourself with {"direct":true}', plan)

    def test_main_agent_knows_its_team_and_which_changes_still_wait(self):
        scope = self.start_plan()
        db, key = self.db, scope['project']
        def prompt():
            _, (task, _) = jobs.schedule(db, key, '')
            job = store.one(db, "SELECT t.*,r.goal,r.settings,r.conversation FROM task t JOIN run r ON t.run=r.id WHERE t.id=?", task)
            text = jobs.instruction(db, dict(job, path=str(self.path)))
            with db:
                db.execute("UPDATE task SET status='queued' WHERE id=?", (task,))
            return text, json.loads(text.split('\n')[-1])
        text, data = prompt()
        self.assertEqual((data['phase'], data['roles']), ('plan', {'implementation': CLAUDE}))
        # An answer that this phase does not accept would fail the whole request.
        self.assertNotIn('{"complete":', text)
        state = self.propose(scope, {'waits': [], 'here': []})
        text, _ = prompt()
        self.assertIn('completed, partial or blocked', text)
        self.assertIn(f'only the first {jobs.REPORT} characters', text)
        tasks = {t['spec']['id']: t['id'] for t in state['tasks'] if t['kind'] == 'work'}
        with db:
            db.execute("UPDATE task SET status='done',result='completed' WHERE kind='work'")
            db.execute("INSERT INTO workspace(id,task,path,status) VALUES('w',?,'x','review')", (tasks['waits'],))
        self.assertIsNone(jobs.schedule(db, key, '')[1])  # enqueue review
        text, data = prompt()
        self.assertIn('{"complete":', text)
        self.assertEqual((data['phase'], [(json.loads(r['spec'])['id'], r['workspace']) for r in data['reports']]),
                         ('review', [('waits', 'review'), ('here', None)]))

    def test_the_example_in_the_instructions_is_a_valid_plan(self):
        # The example is all a model sees of the format, so it has to pass the same check as its answer.
        decoder, examples = json.JSONDecoder(), {}
        for text in (jobs.PLAN, jobs.REVIEW, jobs.TALK):
            for start in (i for i, c in enumerate(text) if c == '{'):
                try:
                    example, _ = decoder.raw_decode(text[start:])
                    examples.setdefault(next(iter(example)), example)
                except ValueError:
                    self.fail(text[start:start + 60])
        self.assertLessEqual({'direct', 'parallel', 'complete', 'discuss'}, examples.keys())
        jobs.validate_plan(examples['parallel'], SETTINGS, self.path)
        jobs.discussion(examples['discuss']['discuss'], dict(SETTINGS, discuss=True, roles=dict(a=CODEX, b=CLAUDE)))

    def test_committed_files_are_only_attributed_to_commits_added_on_the_same_branch(self):
        self.assertEqual(workspace.committed(self.path, ''), [])
        git(self.path, 'init', '-q')
        initialize(self.path)
        base = workspace.head(self.path)
        self.assertEqual(workspace.committed(self.path, ''), ['base'])
        self.assertEqual(workspace.committed(self.path, base), [])
        (self.path / '새 파일.txt').write_text('new')
        (self.path / 'base').rename(self.path / 'moved')
        git(self.path, 'add', '-A')
        commit = ['-c', 'user.name=fixture', '-c', 'user.email=test@example.org', 'commit', '-qm']
        git(self.path, *commit, 'next')
        self.assertEqual(sorted(workspace.committed(self.path, base)), ['base', 'moved', '새 파일.txt'])
        (self.path / 'folder').mkdir()
        self.assertEqual(workspace.committed(self.path / 'folder', base), [])
        latest = workspace.head(self.path)
        git(self.path, 'checkout', '-q', '-b', 'other', base)
        self.assertEqual(workspace.committed(self.path, latest), [])

    def test_a_finished_codex_turn_ends_with_its_last_confirmation_and_not_with_the_deadline(self):
        scope = dict(threadId='thread', turnId='turn')
        for taken in (True, False):
            with self.subTest(taken=taken):
                client, inbox, added = adapters.Protocol('Codex', self.path, session='thread'), Mock(), [(1, 'more words')]
                inbox.take.side_effect = lambda: added.pop() if added else None
                client.turn = 'turn'

                def send(**message):
                    # The turn is already over in the queue when the CLI answers the added message.
                    self.assertEqual(message['method'], 'turn/steer')
                    client.messages.put(dict(id=message['id'], **(dict(result={}) if taken else dict(error=dict(code=-32600)))))

                client.messages.put(dict(method='item/completed', params=dict(scope, item=dict(
                    type='agentMessage', phase='final_answer', text='answer'))))
                client.messages.put(dict(method='turn/completed', params=dict(threadId='thread', turn=dict(id='turn', status='completed'))))
                begun = time.monotonic()
                with patch.object(client, 'submit'), patch.object(client, 'send', side_effect=send):
                    self.assertEqual(client.prompt('go', lambda *_: None, lambda *_: None, lambda _: None, inbox), 'answer')
                self.assertLess(time.monotonic() - begun, 5)
                inbox.settle.assert_called_once_with(1, taken)
                self.assertFalse(client.outbox)

    def test_every_agent_has_its_own_session_and_an_unknown_one_never_borrows_another(self):
        self.assertEqual(set(adapters.SESSIONS), set(adapters.AGENTS))
        for agent, kind in adapters.SESSIONS.items():
            with self.subTest(agent=agent):
                client = adapters.Protocol(agent, self.path)  # A class that lacks a required method cannot be created.
                self.assertIs(type(client), kind)
                self.assertEqual(client.agent, agent)
        promised = {trait: {agent for agent in adapters.AGENTS if getattr(adapters.traits(agent), trait)}
                    for trait in ('steerable', 'forkable', 'enforces_readonly', 'parallel', 'quota_per_model')}
        both = {'Codex', 'Claude'}
        self.assertEqual(promised, dict(steerable=both, forkable=both, enforces_readonly=both, parallel=both,
                                        quota_per_model={'Agy'}))
        with self.assertRaisesRegex(Problem, 'invalid'):
            adapters.Protocol('Other', self.path)
        unknown = adapters.traits('Other')
        self.assertFalse(any(getattr(unknown, trait) for trait in promised))
        self.assertFalse(jobs.readonly('work', dict(access='read'), dict(agent='Other')))

    def test_only_the_main_agent_of_the_native_level_may_start_agents(self):
        def client(agent, **args):
            return adapters.Protocol(agent, self.path, **args)

        for args in ({}, dict(native=True, readonly=True), dict(native=True, fork=True)):
            codex, claude = client('Codex', **args), client('Claude', **args)
            self.assertFalse(codex.native or claude.native)
            self.assertEqual(codex.arguments()[-2:], ['-c', 'agents.enabled=false'])
            line = claude.arguments()
            self.assertEqual(set(line[line.index('--disallowedTools') + 1].split(',')),
                             {'Agent', 'Task', 'Workflow', 'TeamCreate', 'EnterWorktree'})
            self.assertEqual(claude.environment(), dict(CLAUDE_CODE_DISABLE_WORKFLOWS='1'))
            self.assertNotIn('ultracode', ' '.join(line))
        self.assertIn('agents.enabled=true', client('Codex', native=True).arguments())
        claude = client('Claude', native=True)
        self.assertIn('{"ultracode":true}', claude.arguments())
        for agent in ('Agy', 'Grok'):
            self.assertFalse(client(agent, native=True).native)
            self.assertEqual(client(agent, native=True).arguments(), client(agent).arguments())
        # Choosing the level is the consent to agents, but not to what they do or to a place outside the folder.
        cards = []
        claude.session, claude.events = 'session', lambda *_: None
        claude.answer = lambda kind, detail: cards.append(detail['tool'])
        with patch.object(claude, 'send') as send:
            for tool, behavior in (('Agent', 'allow'), ('Workflow', 'allow'), ('TeamCreate', 'deny'), ('EnterWorktree', 'deny'),
                                   ('Write', 'deny')):
                claude.handle(dict(type='control_request', request_id='id-' + tool, request=dict(
                    subtype='can_use_tool', tool_name=tool, agent_id='inner', input=dict(command='x' * 70000))))
                self.assertEqual(send.call_args.kwargs['response']['response']['behavior'], behavior, tool)
        self.assertEqual(cards, ['Write'])

    def native(self, agent, *messages, **args):
        """A session at the native level that has read these messages, with everything it told the task."""
        client, told = adapters.Protocol(agent, self.path, session='thread', native=True, **args), []
        client.events, client.turn = lambda kind, value, key=None: told.append((kind, value)), 'turn'
        for message in messages:
            client.handle(message)
        return client, told

    def test_claude_ends_only_after_its_last_agent_has_reported(self):
        def system(subtype, **values):
            return dict(type='system', subtype=subtype, **values)

        def state(value):
            return system('session_state_changed', state=value)

        def result(text, **values):
            return dict(dict(type='result', subtype='success', result=text, num_turns=1), **values)

        def call(key, name, **values):
            return dict(type='assistant', message=dict(content=[dict(type='tool_use', id=key, name=name, input=values)]))

        spoken = dict(type='assistant', message=dict(content=[]))
        returned = dict(type='user', message=dict(content=[dict(type='tool_result', tool_use_id='call')]))
        started = system('task_started', task_id='t', tool_use_id='call', task_type='local_agent', is_backgrounded=True)
        reported = system('task_notification', task_id='t', tool_use_id='call', status='completed')
        inner = dict(type='assistant', parent_tool_use_id='call', message=dict(content=[
            dict(type='tool_use', id='inner', name='Bash', input={})]))
        begin = [state('running'), call('call', 'Agent', description='Docs'), started, returned, inner, result('started')]
        client, told = self.native('Claude', *begin)
        self.assertFalse(client.done)
        self.assertEqual(told, [('tool', 'Agent: Docs'), ('crew', 1)])
        for message in (reported, spoken, result('checked')):
            client.handle(message)
            self.assertFalse(client.done)
        self.assertEqual(told[2:], [('crew', 0), ('end', 'done')])
        client.handle(state('idle'))
        self.assertTrue(client.done)
        self.assertEqual(client.answers, ['started', 'checked'])
        # The result can also be the last word, and one of several reports has a result without any.
        client, _ = self.native('Claude', *begin, reported, result('', num_turns=0), spoken, state('idle'))
        self.assertFalse(client.done)
        client.handle(result('checked'))
        self.assertTrue(client.done)
        self.assertEqual(client.answers, ['started', 'checked'])
        # A report whose turn never comes holds the answer back only for a moment.
        client, _ = self.native('Claude', *begin, reported, state('idle'))
        self.assertFalse(client.done)
        self.assertLess(client.deadline - time.monotonic(), 11)
        client.handle(state('running'))
        self.assertIsNone(client.deadline)
        # Work that only the full list knows holds the end back too. A dev server does not.
        for kind, done in (('local_workflow', False), ('local_bash', True)):
            client, _ = self.native('Claude', state('running'), system('background_tasks_changed', tasks=[
                dict(task_id='w', task_type=kind)]), spoken, result('ok'), state('idle'))
            self.assertIs(client.done, done, kind)
        # Without any agent, and with a CLI that says nothing about its state, the first result is the end.
        self.assertTrue(self.native('Claude', state('running'), spoken, result('ok'), state('idle'))[0].done)
        self.assertTrue(self.native('Claude', spoken, result('ok'))[0].done)
        # A workflow is named by its script, and a failed start names itself.
        told = self.native('Claude', call('call', 'Workflow', script='x'), system(
            'task_started', task_id='t', tool_use_id='call', task_type='local_workflow', workflow_name='audit'))[1]
        self.assertEqual(told, [('tool', 'Workflow: audit'), ('crew', 1)])
        failed = dict(type='user', message=dict(content=[dict(type='tool_result', tool_use_id='call', is_error=True)]))
        told = self.native('Claude', call('call', 'Workflow', script='x'), failed)[1]
        self.assertEqual(told, [('tool', 'Workflow'), ('end', 'failed')])

    def test_codex_agents_never_break_a_turn_and_their_work_is_checked(self):
        scope, child = dict(threadId='thread', turnId='turn'), dict(threadId='child', turnId='other')

        def item(event, where, **values):
            return dict(method='item/' + event, params=dict(where, item=values))

        def turn(event, thread, key, **values):
            return dict(method='turn/' + event, params=dict(threadId=thread, turn=dict(values, id=key)))

        spawn = item('started', scope, id='s', type='subAgentActivity', kind='started', agentThreadId='child', agentPath='/root/docs')
        begin = [spawn, turn('started', 'child', 'other'), dict(method='item/agentMessage/delta', params=dict(child, delta='inner')),
                 item('completed', scope, type='agentMessage', phase='final_answer', text='started')]
        over, ended = turn('completed', 'thread', 'turn', status='completed'), turn('completed', 'child', 'other', status='completed')
        client, told = self.native('Codex', *begin, ended, over)
        self.assertTrue(client.done)
        self.assertEqual((client.answers, told), (['started'], [('tool', 'Agent: docs'), ('crew', 1), ('end', 'done'), ('crew', 0)]))
        # An agent can end before Codex says that it was started.
        told = self.native('Codex', turn('started', 'child', 'other'), ended, spawn)[1]
        self.assertEqual(told, [('crew', 1), ('crew', 0), ('tool', 'Agent: docs'), ('end', 'done')])
        # What it wants to run is asked like everything else, and a wrong turn of the main agent is still an error.
        cards = []
        client, _ = self.native('Codex', *begin, item('started', child, id='file', type='fileChange', changes=[dict(path='a')]))
        client.answer = lambda kind, detail: cards.append(detail['changes']) is None
        with patch.object(client, 'send') as send:
            client.handle(dict(id=1, method='item/fileChange/requestApproval', params=dict(child, itemId='file')))
            send.assert_called_with(id=1, result=dict(decision='accept'))
        self.assertEqual(cards, [[dict(path='a')]])
        with self.assertRaisesRegex(Problem, 'protocol'):
            client.handle(item('started', dict(scope, turnId='old'), id='x', type='webSearch'))
        # The answer came first. The main agent goes on once the last agent has ended.
        client.handle(over)
        self.assertFalse(client.done)
        self.assertFalse(client.steerable)
        with patch.object(client, 'rpc', return_value=dict(turn=dict(id='next'))) as rpc:
            client.forward()
            client.handle(ended)
            client.forward()
            rpc.assert_not_called()
            client.rest_until = 0
            client.forward()
            self.assertEqual(rpc.call_args.args, ('turn/start',))
            client.forward()
            rpc.assert_called_once()
        self.assertTrue(client.steerable)
        # Its report on the turn before can be late.
        client.handle(item('completed', scope, id='subagent-completed-other', type='subAgentActivity', kind='completed'))
        client.handle(item('completed', dict(scope, turnId='next'), type='agentMessage', phase='final_answer', text='checked'))
        client.handle(turn('completed', 'thread', 'next', status='completed'))
        self.assertTrue(client.done)
        self.assertEqual(client.answers, ['started', 'checked'])
        # Codex can also wake the main agent by itself.
        client, _ = self.native('Codex', *begin, over, turn('started', 'thread', 'woken'), ended)
        self.assertEqual((client.turn, client.resting, client.steerable), ('woken', False, True))
        # Every thread counts from where it stood before.
        spent = []
        client, _ = self.native('Codex', meter=lambda kind, value: spent.append(value))
        for where, total, last in ((scope, 5100, 100), (child, 40, 40), (scope, 5150, 50), (child, 90, 50)):
            usage = [dict(inputTokens=n, cachedInputTokens=0, outputTokens=0) for n in (total, last)]
            client.handle(dict(method='thread/tokenUsage/updated', params=dict(where, tokenUsage=dict(total=usage[0], last=usage[1]))))
        self.assertEqual([value['input'] for value in spent], [100, 140, 190, 240])
        # Older versions report calls instead.
        told = self.native('Codex', item('started', scope, id='c', type='collabAgentToolCall', tool='spawnAgent', status='inProgress'),
                           item('completed', scope, id='c', type='collabAgentToolCall', tool='spawnAgent', status='completed',
                                receiverThreadIds=['child'], prompt='Check the docs'), ended)[1]
        self.assertEqual(told, [('tool', 'spawnAgent'), ('tool', 'Agent: Check the docs'), ('crew', 1), ('end', 'done'),
                                ('end', 'done'), ('crew', 0)])

    def test_root_and_read_only_tasks_never_request_a_bypass(self):
        def client(readonly=False, mode='yolo'):
            return adapters.Protocol('Claude', self.path, readonly=readonly, mode=mode)
        with patch.object(os, 'geteuid', return_value=501):
            self.assertEqual([client(mode=m).claude_mode() for m in (None, 'auto', 'yolo')],
                             ['manual', 'auto', 'bypassPermissions'])
            self.assertEqual(client(readonly=True).claude_mode(), 'manual')
        with patch.object(os, 'geteuid', return_value=0):
            self.assertEqual(client().claude_mode(), 'auto')
        self.assertIsNone(client(readonly=True).effective)

    def test_request_generation_and_one_writer_across_conversations(self):
        db = self.db
        key = self.register()
        project = store.one(db, 'SELECT * FROM project WHERE id=?', key)
        with db:
            for i in range(2):
                req = dict(id=store.uid(), op='new', project=key, projectRevision=i, text='test')
                result = runner.mutation(db, req, self.mux)
                self.assertEqual(result, runner.mutation(db, req, self.mux))
                with self.assertRaises(Problem):
                    runner.mutation(db, dict(req, text='other'), self.mux)
                db.execute("INSERT INTO run(id,conversation,status,settings) VALUES(?,?,'running',?)",
                           (str(i), result['conversation'], store.encode(SETTINGS)))
                jobs.add(db, str(i), 0, 'main', {}, CODEX)
                db.commit()
        runs = store.rows(db, 'SELECT * FROM run ORDER BY id')
        self.assertTrue(jobs.admit(db, project, runs[0]))
        self.assertIsNone(jobs.admit(db, project, runs[1]))
        self.assertFalse(jobs.readonly('work', dict(access='read'), dict(agent='Grok')))
        self.assertTrue(jobs.readonly('work', dict(access='read'), CODEX))
        with db:
            db.execute('UPDATE task SET heartbeat=0')
        jobs.schedule(db, key, '')
        self.assertEqual(db.execute("SELECT status FROM run WHERE id='0'").fetchone()[0], 'failed')
        self.assertEqual(db.execute("SELECT count(*) FROM task WHERE run='0'").fetchone()[0], 1)

    def test_worker_claim_is_single_use_and_late_callbacks_cannot_cross_stop(self):
        scope = self.start_plan()
        _, claim = jobs.schedule(self.db, scope['project'], '')
        with patch.object(jobs.Worker, 'execute', autospec=True) as execute:
            with ThreadPoolExecutor(max_workers=2) as pool:
                list(pool.map(lambda _: jobs.worker(*claim), range(2)))
            execute.assert_called_once()
            job = execute.call_args.args[0].job
        self.assertNotEqual(job['token'], claim[1])
        worker = jobs.Worker(self.db, job)
        stale = jobs.Worker(self.db, dict(job, token=claim[1]))
        with self.assertRaisesRegex(Problem, 'stale'):
            stale.emit('tool', 'wrong token')
        worker.emit('delta', 'partial')
        with self.db:
            jobs.stop(self.db, job['run'])
        for callback in (lambda: worker.emit('tool', 'late'),
                         lambda: worker.ask('permission', {}, lambda: None),
                         lambda: worker.save_session('late', {}, True, 'key')):
            with self.assertRaisesRegex(Problem, 'stale'):
                callback()
        with self.db:
            jobs.fail(self.db, job['id'], 'interrupted')
        state = runner.snapshot(self.db, scope)
        self.assertEqual(state['status'], 'stopped')
        self.assertEqual([e['kind'] for e in state['events']], ['user'])
        self.assertFalse(self.db.execute('SELECT 1 FROM approval').fetchone())
        self.assertEqual(store.one(self.db, 'SELECT sessions FROM conversation')['sessions'], '{}')

    def test_replacement_manager_expires_orphans_without_reissuing_claim_or_answer(self):
        scope = self.start_plan()
        db, key = self.db, scope['project']
        _, (task, token) = jobs.schedule(db, key, '')
        with db:
            run = store.one(db, 'SELECT run FROM task')['run']
            ticket = store.approval(db, run, task, 'question', dict(question='File?'))
            db.execute("UPDATE project SET generation='replacement'")
        with self.assertRaisesRegex(Problem, 'stale'):
            jobs.schedule(db, key, '')
        self.assertEqual(jobs.schedule(db, key, 'replacement'), (True, None))
        with db:
            db.execute('UPDATE task SET heartbeat=0')
        with self.assertRaisesRegex(Problem, 'stale'):
            runner.mutation(db, dict(scope, id=store.uid(), op='decide', approval=ticket,
                                     revision=0, answer='late'), self.mux)
        self.assertEqual(jobs.schedule(db, key, 'replacement'), (False, None))
        with patch.object(jobs.Worker, 'execute') as execute:
            jobs.worker(task, token)
            execute.assert_not_called()
        self.assertEqual(jobs.schedule(db, key, 'replacement'), (False, None))
        state = runner.snapshot(db, scope)
        self.assertEqual(state['status'], 'failed')
        self.assertFalse(state['approvals'])
        self.assertEqual([(t['id'], t['error']) for t in state['tasks']], [(task, 'interrupted')])
        self.assertEqual([e['kind'] for e in state['events']], ['user', 'failed'])

    def test_a_tool_keeps_the_first_report_and_closes_with_its_task(self):
        scope = self.start_plan()
        _, claim = jobs.schedule(self.db, scope['project'], '')
        with patch.object(jobs.Worker, 'execute', autospec=True) as execute:
            jobs.worker(*claim)
            worker = jobs.Worker(self.db, execute.call_args.args[0].job)
        states = lambda: [e['state'] for e in runner.snapshot(self.db, scope)['events'] if e['kind'] == 'tool']
        for key in 'abc':
            worker.emit('tool', 'Read', key)
        worker.emit('end', 'done', 'b')
        worker.emit('end', 'failed', 'b')
        worker.emit('end', 'failed', 'unknown')
        self.assertEqual(states(), ['running', 'done', 'running'])
        # The next agent starts its own tools and may reuse the same IDs.
        worker.profile = CODEX
        worker.move(CODEX, CLAUDE, 'usage_limit')
        self.assertEqual(states(), ['stopped', 'done', 'stopped'])
        worker.emit('end', 'done', 'a')
        worker.emit('tool', 'Read', 'a')
        self.assertEqual(states(), ['stopped', 'done', 'stopped', 'running'])
        with self.db:
            jobs.fail(self.db, worker.job['id'], 'interrupted')
        self.assertEqual(states(), ['stopped', 'done', 'stopped', 'stopped'])

    def test_every_cli_reports_the_end_of_its_tools_once_and_only_for_known_ones(self):
        scope = dict(threadId='thread', turnId='turn')
        def codex(key, method='item/completed', **item):
            return dict(method=method, params=dict(scope, item=dict(dict(type='commandExecution', command='test', id=key), **item)))
        def claude(kind, *items):
            return dict(type=kind, message=dict(content=list(items)))
        def acp(kind, key, **update):
            return dict(method='session/update', params=dict(sessionId='thread', update=dict(update, sessionUpdate=kind, toolCallId=key)))
        def result(key, **item):
            return claude('user', dict(item, type='tool_result', tool_use_id=key))
        cases = dict(
            Codex=[*(codex(key, 'item/started') for key in 'abcd'), codex('e', 'item/started', type='webSearch'),
                   codex('a', status='completed'), codex('a', status='failed'), codex('b', status='failed'),
                   codex('c', status='declined'), codex('d', status='interrupted'), codex('e', type='webSearch'),
                   codex('other', status='completed'), codex('text', type='reasoning')],
            Claude=[claude('assistant', *(dict(type='tool_use', id=key, name='Read') for key in 'abc')),
                    result('a', is_error=False), result('a', is_error=True), result('b', is_error=True), result('c'),
                    result('other'), dict(type='user', message=dict(content='text')), claude('user', 'text', dict(type='text'))],
            Agy=[*(acp('tool_call', key, title='Read', status='pending') for key in 'ab'), acp('tool_call', 'c', title='Read', status='completed'),
                 acp('tool_call_update', 'a', status='in_progress'), acp('tool_call_update', 'a'), acp('tool_call_update', 'a', status='completed'),
                 acp('tool_call_update', 'a', status='failed'), acp('tool_call_update', 'b', status='failed'),
                 acp('tool_call_update', 'other', status='completed')])
        expected = dict(Codex=[('done', 'a'), ('failed', 'b'), ('declined', 'c'), ('stopped', 'd'), ('done', 'e')],
                        Claude=[('done', 'a'), ('failed', 'b'), ('done', 'c')], Agy=[('done', 'c'), ('done', 'a'), ('failed', 'b')])
        cases['Grok'], expected['Grok'] = cases['Agy'], expected['Agy']
        for agent, messages in cases.items():
            with self.subTest(agent=agent):
                client, ends = adapters.Protocol(agent, self.path, session='thread'), []
                client.turn = 'turn'
                client.events = lambda kind, value, key=None: ends.append((value, key)) if kind == 'end' else None
                for message in messages:
                    client.handle(message)
                self.assertEqual(ends, expected[agent])

    def test_provider_mismatches_and_ambiguous_permissions_never_grant_access(self):
        scope = dict(threadId='thread', turnId='turn', itemId='write')
        codex = adapters.Protocol('Codex', self.path, session='thread')
        codex.turn = 'turn'
        claude = adapters.Protocol('Claude', self.path, session='thread')
        acp = adapters.Protocol('Grok', self.path, session='thread')
        for client in (codex, claude, acp):
            client.events = lambda *_: None
            client.answer = lambda *_: self.fail('unexpected card')
        with patch.object(codex, 'send') as send:
            for i, params in enumerate([scope, dict(scope, command='write', availableDecisions=['acceptForSession'])]):
                codex.handle(dict(id=i, method='item/commandExecution/requestApproval', params=params))
                send.assert_called_with(id=i, result=dict(decision='decline'))
            codex.handle(dict(id=3, method='item/fileChange/requestApproval', params=scope))
            send.assert_called_with(id=3, result=dict(decision='decline'))
            path = dict(type='path', path='/project/new.txt')
            for permissions in ({}, dict(network=dict(enabled=1)), dict(fileSystem=dict(write='root')),
                                dict(network=None, fileSystem=None), dict(fileSystem=dict(entries=[{}])),
                                dict(fileSystem=dict(entries=None, globScanMaxDepth=None)),
                                dict(fileSystem=dict(entries=False, write=['file'])),
                                dict(fileSystem=dict(globScanMaxDepth=2, write=['file'])),
                                dict(fileSystem=dict(entries=[dict(access='write', path=path, extra=True)])),
                                dict(fileSystem=dict(entries=[dict(access='read', path=dict(path, extra=True))]))):
                codex.handle(dict(id=4, method='item/permissions/requestApproval', params=dict(scope, permissions=permissions)))
                send.assert_called_with(id=4, result=dict(permissions={}, scope='turn'))
            with self.assertRaisesRegex(Problem, 'protocol'):
                codex.handle(dict(id=5, method='item/commandExecution/requestApproval',
                                  params=dict(scope, turnId='old', command='write')))
            codex.handle(dict(id=6, method='session/request_permission', params=scope))
            self.assertEqual(send.call_args.kwargs['error']['code'], -32601)
            codex.readonly = True
            codex.handle(dict(id=7, method='item/commandExecution/requestApproval', params=dict(scope, command='write')))
            send.assert_called_with(id=7, result=dict(decision='decline'))
        with patch.object(claude, 'send') as send:
            for tool in ('Agent', 'Task', 'Workflow', 'TeamCreate', 'EnterWorktree', ''):
                claude.handle(dict(type='control_request', request_id='id-' + tool, request=dict(
                    subtype='can_use_tool', tool_name=tool, input=dict(command='write'))))
                self.assertEqual(send.call_args.kwargs['response']['response']['behavior'], 'deny')
            with self.assertRaisesRegex(Problem, 'protocol'):
                claude.handle(dict(type='control_request', request_id='question', request=dict(
                    subtype='can_use_tool', tool_name='AskUserQuestion', input=dict(questions=[]))))
        with patch.object(acp, 'send') as send:
            for options in ([], [dict(kind='allow_always', optionId='all')],
                            [dict(kind='allow_once', optionId='same'), dict(kind='reject_once', optionId='same')]):
                acp.handle(dict(id=1, method='session/request_permission', params=dict(sessionId='thread',
                    options=options, toolCall=dict(toolCallId='call', title='write'))))
                send.assert_called_with(id=1, result=dict(outcome=dict(outcome='cancelled')))
            acp.handle(dict(id=2, method='elicitation/create', params=dict(sessionId='thread', mode='url')))
            send.assert_called_with(id=2, result=dict(action='decline'))
            with self.assertRaisesRegex(Problem, 'protocol'):
                acp.handle(dict(id=3, method='session/request_permission', params=dict(sessionId='other')))

    def test_codex_requires_its_own_start_proof_before_a_permission_or_result(self):
        client = adapters.Protocol('Codex', self.path, session='thread')
        client.turn = 'turn'
        client.events = lambda *_: self.fail('unverified output')
        client.answer = lambda *_: self.fail('unverified permission')
        client.proof.parent.mkdir()
        client.proof.write_text('Claude:active')
        client.hook_deadline = time.monotonic() + 25
        scope = dict(threadId='thread', turnId='turn')
        with patch.object(client, 'send') as send:
            for message in (
                dict(id=1, method='item/commandExecution/requestApproval',
                     params=dict(scope, itemId='command', command='write')),
                dict(method='turn/completed', params=dict(threadId='thread', turn=dict(id='turn', status='completed')))
            ):
                with self.assertRaisesRegex(Problem, 'codex_session'):
                    client.handle(message)
            send.assert_not_called()
        self.assertFalse(client.done)
        client.hook_deadline = time.monotonic() - 1
        with self.assertRaisesRegex(Problem, 'codex_session'):
            client.receive()

    def test_agy_accepts_only_the_hook_for_the_current_session_before_output_or_approval(self):
        client = adapters.Protocol('Agy', self.path, session='thread')
        client.events = lambda *_: self.fail('unverified output')
        client.answer = lambda *_: self.fail('unverified permission')
        client.proof.parent.mkdir()
        client.hook_deadline = time.monotonic() + 25

        def record(event, actual=None):
            subprocess.run([sys.executable, str(SOURCE / 'observer.py'), 'record', '--agent', 'Agy',
                            '--tmux', self.mux[0], '--event', event], check=True, stdout=subprocess.DEVNULL,
                           input=json.dumps(dict(hookEventName=actual or event)).encode(),
                           env=dict(os.environ, HOME=str(self.home), DGL_VIBE_CHALLENGE=client.proof.name))

        client.proof.write_text('Agy')
        record('PreInvocation')
        self.assertEqual(client.proof.read_text(), 'Agy')
        client.proof.write_text('Agy:resume')
        record('SessionStart')
        record('PreInvocation', 'PostInvocation')
        self.assertEqual(client.proof.read_text(), 'Agy:resume')
        with patch.object(client, 'send') as send:
            for message in (
                dict(id=1, method='session/request_permission', params=dict(sessionId='thread')),
                dict(id=2, method='elicitation/create', params=dict(sessionId='thread')),
                dict(method='session/update', params=dict(sessionId='thread', update=dict(sessionUpdate='tool_call'))),
                dict(method='session/update', params=dict(sessionId='thread', update=dict(sessionUpdate='agent_message_chunk')))
            ):
                with self.assertRaisesRegex(Problem, 'agy_session'):
                    client.handle(message)
            send.assert_not_called()
        client.hook_deadline = time.monotonic() - 1
        with self.assertRaisesRegex(Problem, 'agy_session'):
            client.receive()
        client.hook_deadline = time.monotonic() + 25
        record('PreInvocation')
        client.check_turn_hook(required=True)
        self.assertFalse(client.proof.exists())
        record('PreInvocation')
        self.assertFalse(client.proof.exists())

    def test_codex_grants_only_the_reviewed_change_and_turn_permissions(self):
        client = adapters.Protocol('Codex', self.path, session='session')
        client.turn = 'turn'
        client.events = lambda *_: None
        cards = []
        client.answer = lambda kind, detail: cards.append((kind, detail)) is None
        scope = dict(threadId='session', turnId='turn')
        changes = [dict(path='new.txt', diff='+line')]
        item = dict(type='fileChange', id='file', changes=changes)
        with patch.object(client, 'send') as send:
            client.handle(dict(method='item/started', params=dict(scope, item=item)))
            client.handle(dict(id=1, method='item/fileChange/requestApproval', params=dict(scope, itemId='file')))
            self.assertEqual(cards[0][1]['changes'], changes)
            send.assert_called_with(id=1, result=dict(decision='accept'))
            permissions = dict(network=dict(enabled=True), fileSystem=None)
            client.handle(dict(id=2, method='item/permissions/requestApproval',
                               params=dict(scope, itemId='network', permissions=permissions)))
            send.assert_called_with(id=2, result=dict(permissions=permissions, scope='turn'))
            files = dict(network=None, fileSystem=dict(read=None, write=None, entries=[
                dict(path=dict(type='path', path='/project/new.txt'), access='write')]))
            client.handle(dict(id=3, method='item/permissions/requestApproval',
                               params=dict(scope, itemId='files', permissions=files)))
            send.assert_called_with(id=3, result=dict(permissions=files, scope='turn'))
            self.assertEqual(len(cards), 3)
        client.messages.put(dict(id=1, method='first'))
        client.messages.put(dict(id=1, method='changed'))
        self.assertEqual(client.receive()['method'], 'first')
        with self.assertRaisesRegex(Problem, 'protocol'):
            client.receive()

    def test_claude_native_bundle_requires_a_matching_version_link(self):
        versions = self.home / '.local/share/claude/versions'
        bundle = versions / 'bundles/2.1.358@abc123.def456/claude.app/Contents/MacOS/claude'
        bundle.parent.mkdir(parents=True)
        bundle.touch()
        entry = versions / '2.1.358'
        launcher = self.home / 'claude'
        launcher.symlink_to(entry)
        entry.symlink_to(bundle)
        with patch.object(Path, 'home', return_value=self.home), patch.object(shutil, 'which', return_value=str(launcher)):
            self.assertEqual(adapters.installation('Claude'), 'native')
            launcher.unlink()
            launcher.symlink_to(bundle)
            entry.unlink()
            self.assertEqual(adapters.installation('Claude'), '')
            previous = versions / '2.1.357'
            previous.touch()
            entry.symlink_to(previous)
            self.assertEqual(adapters.installation('Claude'), '')
            entry.unlink()
            entry.touch()
            self.assertEqual(adapters.installation('Claude'), '')
            launcher.unlink()
            launcher.symlink_to(entry)
            self.assertEqual(adapters.installation('Claude'), 'native')

    def test_probe_and_hook_reuse_one_inspection_but_jobs_recheck_the_cli(self):
        key = self.register()
        config = dict(agent='Grok', version='', unsupported='version_timeout_macos', installed=False, path='grok')
        info = dict(token='checked', configs=[config])
        with patch.object(adapters, 'installation', return_value=''), \
                patch.object(adapters.observer, 'inspect', return_value=info) as inspect, \
                patch.object(adapters.observer, 'configure', return_value=info) as configure, \
                patch.object(adapters.observer, 'cli_version', return_value=('', 'version_timeout')) as version, \
                patch.object(adapters, 'Protocol') as protocol:
            details = adapters.discovery('Grok', self.path, self.mux[0])
            self.assertEqual(details['error'], 'version_timeout_macos')
            self.assertFalse(details['active'])
            request = dict(op='hook', id=store.uid(), agent='Grok', install=False, token='checked', confirmed=True)
            runner.maintain(self.db, key, request, self.mux)
            self.assertTrue(configure.call_args.kwargs['preserve_status'])
            inspect.assert_called_once_with(self.mux[0], agents=['Grok'])
            version.assert_not_called()
            protocol.assert_not_called()
            with self.assertRaisesRegex(Problem, 'version_timeout'):
                adapters.config('Grok', self.mux[0])
            version.assert_called_once_with('Grok')

    def test_discovery_distinguishes_setup_failures_from_invalid_cli_messages(self):
        config = dict(agent='Claude', path='settings.json', installed=False, version='2.1.358', unsupported='')
        with patch.object(adapters, 'installation', return_value=''), \
                patch.object(adapters.observer, 'inspect') as inspect, \
                patch.object(adapters, 'config') as check, patch.object(adapters, 'Protocol') as protocol:
            def probe():
                return adapters.discovery('Claude', self.path, self.mux[0])
            inspect.side_effect = OSError('private')
            self.assertEqual(probe()['error'], 'inspection')
            inspect.side_effect = None
            inspect.return_value = dict(token='checked', configs=[config])
            for error in ('config', 'symlink', 'json'):
                config['error'] = error
                detail = probe()
                self.assertEqual((detail['error'], detail['version']), (error, '2.1.358'))
                self.assertNotIn('token', detail)
            check.assert_not_called()
            protocol.assert_not_called()
            config['error'] = ''
            protocol.return_value.__enter__.return_value.start.side_effect = KeyError('private')
            self.assertEqual(probe()['error'], 'protocol')

    def test_every_provider_distinguishes_absent_incomplete_and_disabled_hooks_from_an_old_helper(self):
        observer = adapters.observer
        helper = self.home / 'observer.py'
        config = self.home / 'settings.json'
        versions = {'Codex': '0.180.0', 'Claude': '2.1.358', 'Agy': '1.6.0', 'Grok': '2.0.25'}
        for agent, version in versions.items():
            with self.subTest(agent=agent), patch.object(observer, 'HELPER', helper), \
                    patch.object(observer, 'config_paths', return_value={agent: config}), \
                    patch.object(observer, 'cli_version', return_value=(version, '')):
                events = observer.hook_events(agent, version)
                full = observer.transformed({}, agent, self.mux[0], True, events)
                partial = observer.transformed({}, agent, self.mux[0], True, events[1:])
                disabled = json.loads(json.dumps(full))
                if agent == 'Agy':
                    disabled['dgl-observer-v1']['enabled'] = False
                else:
                    disabled['disableAllHooks'] = True
                helper.write_text('# old helper')
                for data, code in [({}, 'hook'), (partial, 'repair'), (disabled, 'hooks_disabled'), (full, 'helper')]:
                    config.write_text(json.dumps(data))
                    with self.assertRaisesRegex(Problem, '^' + code + '$'):
                        adapters.config(agent, self.mux[0])
                helper.write_bytes((SOURCE / 'observer.py').read_bytes())
                adapters.config(agent, self.mux[0])

    def test_known_recorders_are_scoped_and_cached_repair_never_grants_readiness(self):
        helper = self.home / 'observer.py'
        helper.write_text('# fixture with SessionStart only')
        digest = hashlib.sha256(helper.read_bytes()).hexdigest()
        key = self.register()
        with patch.object(adapters.observer, 'HELPER', helper), \
                patch.dict(adapters.COMPATIBLE_RECORDERS, {digest: ('Codex', 'Claude', 'Grok')}):
            for name in adapters.AGENTS:
                with self.db:
                    self.db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, name, store.encode(
                        dict(agent=name, installed=True, active=False, models={}, error='helper'))))
            with patch.object(adapters, 'Protocol') as client:
                checks = runner.checked_agents(self.db, key)
                client.assert_not_called()
            self.assertEqual({p['agent']: p['error'] for p in checks},
                             dict(Codex='unchecked', Claude='unchecked', Agy='helper', Grok='unchecked'))
            self.assertFalse(any(p['active'] or p['models'] for p in checks))
            helper.write_text('# modified')
            self.assertFalse(adapters.recorder_agents())
            helper.unlink()
            helper.symlink_to(SOURCE / 'observer.py')
            self.assertFalse(adapters.recorder_agents())

    def test_automatic_checks_never_launch_quarantined_binaries_or_supersede_manual_results(self):
        with patch.object(adapters.shutil, 'which', return_value='/bin/fixture'), \
                patch.object(adapters.observer, 'quarantined', return_value=True), \
                patch.object(adapters, 'installation') as launch:
            check = adapters.discovery('Grok', self.path, self.mux[0], automatic=True)
            self.assertEqual(check['error'], 'first_launch')
            launch.assert_not_called()

        key = self.register()
        checks = runner.ProjectDiscovery()
        state = runner.snapshot(self.db, dict(project=key))
        with patch.object(adapters.shutil, 'which', return_value='/bin/fixture'), \
                patch.object(adapters, 'discovery', return_value=dict(active=False, error='missing')) as inspect:
            checks.start(self.db, state, self.mux)
            checks.start(self.db, state, self.mux)
            checks.pool.shutdown()
            self.assertEqual(inspect.call_count, len(adapters.AGENTS))
        with self.db:
            self.db.execute("INSERT INTO agent_profile VALUES(?, 'Claude', ?)",
                            (key, store.encode(dict(active=True, login=True, models={'sonnet': []}))))
        checks.collect(self.db, dict(op='probe', project=key, agent='Codex'))
        done = jobs.project_checks(self.db, key)
        self.assertNotIn('Codex', done)
        self.assertTrue(done['Claude']['active'])
        self.assertEqual(done['Grok']['error'], 'missing')

    def test_native_update_requires_confirmation_and_no_active_cli_before_reprobe(self):
        key = self.register()
        request = dict(op='update', id=store.uid(), agent='Claude')
        with patch.object(adapters, 'installation', return_value='native'), \
                patch.object(subprocess, 'run') as command, \
                patch.object(adapters.observer, 'processes', return_value={}) as processes, \
                patch.object(adapters, 'discovery', return_value={}) as probe:
            with self.assertRaisesRegex(Problem, 'approval'):
                runner.maintain(self.db, key, request, self.mux)
            command.assert_not_called()
            probe.assert_not_called()
            processes.return_value = {1: dict(agent='Claude', daemon=None)}
            with self.assertRaisesRegex(Problem, 'busy'):
                runner.maintain(self.db, key, dict(request, confirmed=True), self.mux)
            command.assert_not_called()
            processes.return_value = {}
            runner.maintain(self.db, key, dict(request, confirmed=True), self.mux)
            command.assert_called_once()
            self.assertEqual(command.call_args.args[0], ['claude', 'update'])
            probe.assert_called_once()
            for error in [subprocess.TimeoutExpired('update', 100), subprocess.CalledProcessError(1, 'update')]:
                command.side_effect = error
                with self.assertRaisesRegex(Problem, 'update_failed'):
                    runner.maintain(self.db, key, dict(request, confirmed=True), self.mux)
            probe.assert_called_once()

    def test_codex_nullable_file_fields_still_require_the_exact_card_and_one_turn(self):
        # Codex 0.180.0 AdditionalFileSystemPermissions permits explicit nulls.
        client = adapters.Protocol('Codex', self.path, session='thread')
        client.turn = 'turn'
        client.events = lambda *_: None
        cards = []
        client.answer = lambda kind, detail: cards.append((kind, detail)) is None
        entry = dict(path=dict(type='path', path='/project/new.txt'), access='write')
        for index, files in enumerate([
                dict(read=None, write=['/project/new.txt'], entries=None),
                dict(read=None, write=None, entries=[entry], globScanMaxDepth=None)]):
            with self.subTest(index=index), patch.object(client, 'send') as send:
                profile = dict(network=None, fileSystem=files)
                params = dict(threadId='thread', turnId='turn', itemId=str(index), cwd='/project',
                              startedAtMs=1, permissions=profile)
                request = dict(id=index, method='item/permissions/requestApproval', params=params)
                client.handle(request)
                self.assertEqual(len(cards), index + 1)
                self.assertEqual(cards[-1], ('permission', params))
                send.assert_called_once_with(id=index, result=dict(permissions=profile, scope='turn'))
                client.handle(dict(request, id=index + 10))
                send.assert_called_with(id=index + 10, result=dict(permissions={}, scope='turn'))
                self.assertEqual(len(cards), index + 1)

    def test_checkout_nested_modules_and_clean_changes(self):
        root, child, leaf = self.path, self.home / 'child', self.home / 'leaf'
        for folder in [root, child, leaf]:
            folder.mkdir(exist_ok=True)
            initialize(folder)
        for base, module in [(child, leaf), (root, child)]:
            git(base, '-c', 'protocol.file.allow=always', 'submodule', 'add', '-q', str(module), 'sub')
            git(base, '-c', 'user.name=fixture', '-c', 'user.email=test@example.org', 'commit', '-qm', 'module')
        self.assertFalse(workspace.isolatable(root))
        self.assertFalse(workspace.modules(root)[1]['initialized'])
        git(root, '-c', 'protocol.file.allow=always', 'submodule', 'update', '--init', '--recursive')
        self.assertTrue(workspace.isolatable(root / 'sub/sub'))
        # The confirmed parent gitlink can change while enumerating nested modules.
        previous = workspace.modules(root)
        git(root, 'update-index', '--cacheinfo', '160000', workspace.head(leaf), 'sub')
        with patch.object(workspace, 'modules', return_value=previous), self.assertRaisesRegex(Problem, 'conflict'):
            workspace.submodule(root, 'sub', previous[0]['commit'], previous[0]['current'])
        self.assertEqual(workspace.head(root / 'sub'), previous[0]['current'])
        git(root, 'restore', '--staged', 'sub')
        (root / 'sub/sub/base').write_text('changed')
        nested = workspace.modules(root)
        self.assertTrue(nested[1]['dirty'])
        with self.assertRaises(Problem):
            workspace.submodule(root, 'sub/sub', nested[1]['commit'])
        self.assertEqual((root / 'sub/sub/base').read_text(), 'changed')

    def test_limit_review_reassign_and_stop_do_not_grant_tool_permissions(self):
        db = self.db
        key = self.register()
        cid = runner.mutation(db, dict(id=store.uid(), op='new', project=key, projectRevision=0, text='test'), self.mux)['conversation']
        settings = dict(SETTINGS, autoPlan=True, isolate=False)
        spec = dict(goal='goal', role='implementation', access='write', done='done', paths=['src'], depends=[])
        tasks = [dict(spec, id=str(n)) for n in range(17)]
        with db:
            db.execute("INSERT INTO run(id,conversation,settings,status) VALUES('r',?,?,'running')",
                       (cid, store.encode(settings)))
            db.execute("INSERT INTO agent_profile VALUES(?,?,?)",
                       (key,'Codex',store.encode(dict(active=True,login=True,models={'gpt-test':['high']}))))
            jobs.finish_main(db, dict(run='r', conversation=cid, id='a', kind='plan', path=str(self.path),
                                      settings=store.encode(settings), round=0), store.encode(dict(tasks=tasks, parallel=5)))
            ticket = store.one(db, "SELECT * FROM approval WHERE kind='limit'")
            task = store.one(db, "SELECT * FROM task WHERE status='proposed'")
            req = dict(approval=ticket['id'], task=task['id'], revision=0, profile=CODEX)
            jobs.assign(db, req, key)
            with self.assertRaisesRegex(Problem, 'stale'):
                jobs.decide(db, dict(req, answer=True))
            jobs.decide(db, dict(req, revision=1, answer=True))
            self.assertEqual(db.execute("SELECT count(*) FROM task WHERE status='queued'").fetchone()[0], 17)
            key = store.approval(db, 'r', task['id'], 'permission', dict(tool='Write'))
            self.assertIsNone(store.one(db, 'SELECT answer FROM approval WHERE id=?', key)['answer'])
            jobs.stop(db, 'r')
            self.assertEqual(store.one(db, 'SELECT answer FROM approval WHERE id=?', key)['answer'], 'false')
            self.assertFalse(db.execute("SELECT 1 FROM task WHERE status='queued'").fetchone())

    def reviewed_work(self):
        initialize(self.path)
        scope = self.start_plan()
        task = runner.snapshot(self.db, scope)['tasks'][0]['id']
        with self.db:
            self.db.execute("UPDATE run SET status='done'")
            self.db.execute("UPDATE task SET status='done'")
            folder = workspace.allocate(self.db, task, self.path)
            work = store.one(self.db, 'SELECT * FROM workspace WHERE task=?', task)
            work['admin'] = workspace.create(work)
            self.db.execute('UPDATE workspace SET admin=? WHERE task=?', (work['admin'], task))
            (folder / 'base').write_text('reviewed\n')
            workspace.review(self.db, work)
        item = runner.snapshot(self.db, scope)['workspaces'][0]
        return folder, dict(scope, op='apply', id=store.uid(), confirmed=True,
                            workspace=item['id'], digest=item['digest'])

    def test_two_clients_apply_once_and_recover_the_receipt_after_response_loss(self):
        folder, request = self.reviewed_work()
        other = dict(request, id=store.uid())
        results = self.race(request, other)
        self.assertEqual(results.count('stale'), 1)
        winner = 1 - results.index('stale')
        with patch.object(workspace, 'apply', side_effect=AssertionError):
            self.assertEqual(runner.mutation(self.db, (request, other)[winner], self.mux), results[winner])
        self.assertEqual(store.one(self.db, 'SELECT status FROM workspace')['status'], 'applied')
        for path in (self.path, folder):
            self.assertEqual((path / 'base').read_text(), 'reviewed\n')

    def test_interruption_after_git_write_does_not_reapply_an_unconfirmed_request(self):
        folder, request = self.reviewed_work()
        apply = workspace.apply

        def interrupted(*args):
            apply(*args)
            raise OSError('lost before commit')

        with patch.object(workspace, 'apply', interrupted), self.assertRaises(OSError):
            runner.mutation(self.db, request, self.mux)
        with patch.object(workspace, 'apply', side_effect=AssertionError), self.assertRaisesRegex(Problem, 'uncertain'):
            runner.mutation(self.db, request, self.mux)
        self.assertEqual(store.one(self.db, 'SELECT status FROM workspace')['status'], 'review')
        for path in (self.path, folder):
            self.assertEqual((path / 'base').read_text(), 'reviewed\n')

    def test_moved_worktree_cannot_be_replaced_by_a_copy_at_its_old_path(self):
        folder, request = self.reviewed_work()
        moved = self.home / 'moved'
        git(self.path, 'worktree', 'move', str(folder), str(moved))
        shutil.copytree(moved, folder)
        with self.assertRaisesRegex(Problem, 'conflict'):
            runner.mutation(self.db, request, self.mux)
        self.assertEqual((self.path / 'base').read_text(), 'old\n')
        for path in (moved, folder):
            self.assertEqual((path / 'base').read_text(), 'reviewed\n')

    def test_worktree_gitlink_change_after_check_preserves_both_trees(self):
        folder, request = self.reviewed_work()
        run = workspace.git

        def change_index(path, *args, **kwargs):
            result = run(path, *args, **kwargs)
            if args[:2] == ('apply', '--check'):
                git(folder, 'update-index', '--add', '--cacheinfo', '160000', workspace.head(folder), 'sub')
            return result

        with patch.object(workspace, 'git', change_index), self.assertRaisesRegex(Problem, 'conflict'):
            runner.mutation(self.db, request, self.mux)
        self.assertEqual((self.path / 'base').read_text(), 'old\n')
        self.assertEqual((folder / 'base').read_text(), 'reviewed\n')
        self.assertTrue(workspace.has_modules(folder))
        self.assertEqual(store.one(self.db, 'SELECT status FROM workspace')['status'], 'review')

    def test_separate_patches_apply_in_sequence_but_external_edit_blocks_next(self):
        initialize(self.path)
        items = []
        for name in ['a', 'b', 'c']:
            item = dict(id=store.uid(), source=str(self.path), base=workspace.head(self.path), status='review')
            item['path'] = str(self.root / 'trees' / item['id'])
            item['admin'] = workspace.create(item)
            (Path(item['path']) / name).write_text(name)
            item['digest'] = workspace.digest(workspace.patch(item['path'], item['base']))
            items.append(item)
        for item in items[:2]:
            workspace.apply(self.db, item, item['digest'])
        self.assertEqual((self.path / 'b').read_text(), 'b')
        (self.path / 'a').write_text('outside')
        with self.assertRaisesRegex(Problem, 'conflict'):
            workspace.apply(self.db, items[-1], items[-1]['digest'])
        self.assertFalse((self.path / 'c').exists())

    def test_external_worktree_and_replaced_patch_preserved(self):
        initialize(self.path)
        (self.path / 'untracked').write_text('value')
        self.assertFalse(workspace.isolatable(self.path))
        (self.path / 'untracked').unlink()
        ext = self.home / 'external'
        git(self.path, 'worktree', 'add', '--detach', str(ext), 'HEAD')
        with self.assertRaises(Problem):
            workspace.check_tree(dict(id=store.uid(), path=str(ext)))
        self.assertTrue((ext / 'base').exists())
        item = dict(id=store.uid(), source=str(self.path), base=workspace.head(self.path), status='review')
        item['path'] = str(self.root / 'trees' / item['id'])
        item['admin'] = workspace.create(item)
        changed = Path(item['path']) / 'base'
        changed.write_text('reviewed')
        item['digest'] = workspace.digest(workspace.patch(item['path'], item['base']))
        changed.write_text('replaced')
        with self.assertRaises(Problem):
            workspace.apply(self.db, item, item['digest'])
        changed.write_text('reviewed')
        (self.path / 'base').write_text('external')
        with self.assertRaises(Problem):
            workspace.apply(self.db, item, item['digest'])
        self.assertEqual((self.path / 'base').read_text(), 'external')
        self.assertTrue(changed.exists())

    def test_session_lookup_uses_the_user_mux_and_supports_plain_folders_and_psmux(self):
        # User and manager sockets can have the same numeric session id.
        name = 'work | dev'
        user_mux = ['tmux', '-S', '/fixture/user']
        lookup = dict(op='sessionFolder', id=store.uid(), session='$3', name=name)
        for windows in (False, True):
            args = ['psmux.exe'] if windows else user_mux
            line = f'$3\t{name}\t123:45:%6\t{self.path}' + ('\r\n' if windows else '\n')
            with patch.object(runner.observer, 'WINDOWS', windows), \
                    patch.object(runner.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, line.encode())) as cmd, \
                    patch.object(workspace, 'text', side_effect=Problem('git')):
                page = runner.handle(self.db, lookup, self.mux, session_mux=args)
                self.assertEqual(page['tmux']['root'], '')
                self.assertEqual(page['path'], str(self.path))
                self.assertEqual(cmd.call_args.args[0][:-1],
                                 [*args, *([] if windows else ['-u']), 'display-message', '-p', '-t', '$3' if windows else '$3:'])
                with self.assertRaisesRegex(Problem, 'stale'):
                    runner.handle(self.db, dict(lookup, name='renamed'), self.mux, session_mux=args)
                with self.assertRaisesRegex(Problem, 'stale'):
                    runner.handle(self.db, dict(lookup, session='-a'), self.mux, session_mux=args)
                with patch.object(runner, 'ensure') as ensure:
                    result = runner.handle(self.db, dict(op='importSession', id=store.uid(), tmux=page['tmux'],
                        path=page['path'], cwd=page['path'], confirmed=True), self.mux, session_mux=args)
                    self.assertEqual(len(result['projects']), 1)
                    ensure.assert_called_once_with(self.db, result['project'], self.mux)

    def test_psmux_fixture_preserves_unknown_session(self):
        key = self.register()
        existing = '$17|' + runner.session_name(key) + '|0\r\n'
        with patch.object(runner.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, existing.encode())) as cmd:
            with self.assertRaisesRegex(Problem, 'owner'):
                runner.ensure(self.db, key, ['psmux.exe'])
            self.assertEqual(cmd.call_count, 1)
            self.assertIn('list-sessions', cmd.call_args.args[0])

    def test_psmux_creation_generation_and_idle_exit_only_own_pane(self):
        key = self.register()
        mux = ['psmux.exe']
        with self.db:
            self.db.execute('UPDATE project SET mux=?', (json.dumps(mux),))
        calls = []
        name = runner.session_name(key)

        def psmux(args, **kwargs):
            calls.append(args)
            self.assertEqual(args[0], mux[0])
            if args[1] == 'new-session':
                self.assertEqual(args[args.index('-s') + 1], name)
                self.assertTrue(args[-1].startswith(runner.observer.PS_PREFIX))
                return subprocess.CompletedProcess(args, 0, b'')
            self.assertEqual(args[1], 'list-sessions')
            if len(calls) == 1:
                return subprocess.CompletedProcess(args, 1, b'', b'psmux: no server running on fixture')
            return subprocess.CompletedProcess(args, 0, ('$12|' + name + '|1\r\n').encode())

        with patch.object(runner.observer, 'WINDOWS', True), patch.object(runner.subprocess, 'run', psmux):
            runner.ensure(self.db, key, mux)
            runner.ensure(self.db, key, mux)
            self.assertEqual(sum(cmd[1] == 'new-session' for cmd in calls), 1)
            generation = store.one(self.db, 'SELECT generation FROM project')['generation']
            with self.assertRaises(Problem):
                runner.manage(key, 'previous-generation')
            self.assertEqual(runner.IDLE, 900)
            with patch.object(runner.time, 'monotonic', side_effect=[0, 901]):
                runner.manage(key, generation)
            self.assertEqual(store.one(self.db, 'SELECT generation FROM project')['generation'], '')
            self.assertNotIn('kill-session', [cmd[1] for cmd in calls])


    def test_quota_windows_follow_their_length_and_each_provider_format(self):
        week = dict(usedPercent=8, windowDurationMins=10080, resetsAt=2_000_000_000)
        # The only window of some plans is the weekly one, although it is called primary.
        self.assertEqual(adapters.codex_quota(dict(codex=dict(primary=week, secondary=None))),
                         [dict(window='seven_day', used=8, resetsAt=2e9, scope='')])
        named = adapters.codex_quota({'codex': dict(primary=dict(usedPercent=1, windowDurationMins=300), secondary=week),
                                      'spark': dict(limitName='GPT-5.3-Spark', primary=dict(usedPercent=2, windowDurationMins=43200))})
        self.assertEqual([(q['window'], q['scope']) for q in named],
                         [('five_hour', ''), ('seven_day', ''), ('30d', 'GPT-5.3-Spark')])
        claude = adapters.claude_quota(dict(rate_limits=dict(limits=[
            dict(group='session', percent=39, percent_precise=39.1, resets_at='2026-12-28T06:20:00+00:00', scope=None),
            dict(group='weekly', percent=15, scope=dict(model=dict(display_name='Opus'))), dict(group='other', percent=1),
            dict(group='weekly', percent='15')])))
        self.assertEqual([(q['window'], q['used'], q['scope']) for q in claude],
                         [('five_hour', 39.1, ''), ('seven_day', 15, 'Opus')])
        self.assertEqual(claude[0]['resetsAt'], 1798438800)
        report = """### Session
- Context: 0 / 1048576 tokens (0%)

### Quota
- **Gemini Models**
  - Weekly Limit Remaining: 96% (resets 2027-01-04 03:38 KST)
  - Five Hour Limit Remaining: 0% (resets 2026-12-28 15:33 KST)
- **Claude and GPT models**
  - Weekly Limit Remaining: 100%
"""
        agy = adapters.agy_quota(report)
        self.assertEqual([(q['window'], q['used'], q['scope'], bool(q['resetsAt'])) for q in agy],
                         [('seven_day', 4, 'Gemini Models', True), ('five_hour', 100, 'Gemini Models', True),
                          ('seven_day', 0, 'Claude and GPT models', False)])
        self.assertEqual(agy[1]['resetsAt'], time.mktime((2026, 12, 28, 15, 33, 0, 0, 0, -1)))
        self.assertFalse(adapters.agy_quota('Quota info unavailable'))
        # One family's spent allowance says nothing about the other's.
        self.assertEqual(adapters.exhausted(agy, 'gemini-3-pro'), agy[1]['resetsAt'])
        self.assertIsNone(adapters.exhausted(agy, 'claude-sonnet'))
        spark = [dict(window='seven_day', used=100, resetsAt=None, scope='GPT-5.3-Spark')]
        self.assertIsNone(adapters.exhausted(spark, 'gpt-5.5'))
        self.assertEqual(adapters.exhausted(spark, 'gpt-5.3-spark'), 0)
        grok = dict(config=dict(creditUsagePercent=61, currentPeriod=dict(start='2026-12-21T00:00:00Z', end='2026-12-28T00:00:00Z')))
        self.assertEqual(adapters.grok_quota(grok)[0]['window'], 'seven_day')
        self.assertEqual(adapters.grok_quota(dict(config=dict(creditUsagePercent=61)))[0]['window'], 'credits')
        self.assertFalse(adapters.grok_quota({}))

    def test_only_a_final_refusal_by_the_provider_counts_as_a_usage_limit(self):
        def codex(info, status='failed'):
            client = adapters.Protocol('Codex', self.path, session='thread')
            client.turn, client.events = 'turn', lambda *_: None
            client.handle(dict(method='turn/completed', params=dict(threadId='thread', turn=dict(
                id='turn', status=status, error=dict(codexErrorInfo=info)))))

        for info in ('usageLimitExceeded', dict(responseTooManyFailedAttempts=dict(httpStatusCode=429))):
            with self.assertRaisesRegex(Problem, 'usage_limit'):
                codex(info)
        for info in ('serverOverloaded', 'sessionBudgetExceeded', 'contextWindowExceeded', None,
                     dict(responseStreamDisconnected=dict(httpStatusCode=429)),
                     dict(responseTooManyFailedAttempts=dict(httpStatusCode=503))):
            with self.assertRaisesRegex(Problem, 'provider'):
                codex(info)

        def claude(*messages):
            client = adapters.Protocol('Claude', self.path, session='thread')
            client.events = lambda *_: None
            for message in messages:
                client.handle(message)
            return client

        rejected = dict(type='rate_limit_event', rate_limit_info=dict(status='rejected', resetsAt=2_000_000_000))
        failed = dict(type='result', subtype='success', is_error=True)
        spoken = dict(type='assistant', message=dict(content=[]))
        for sequence in ([rejected, failed], [dict(spoken, error='rate_limit'), failed],
                         [dict(spoken, error='billing_error'), failed], [dict(failed, api_error_status=429)]):
            with self.assertRaisesRegex(Problem, 'usage_limit'):
                claude(*sequence)
        # A retry or extra usage carried the turn on. A later failure has another cause.
        for sequence in ([rejected, spoken, failed], [dict(spoken, error='overloaded'), failed],
                         [dict(failed, api_error_status=529)]):
            with self.assertRaisesRegex(Problem, 'provider'):
                claude(*sequence)
        self.assertTrue(claude(rejected, spoken, dict(type='result', subtype='success', result='done')).done)

        for error, code in [(dict(code=-32603, message='x', data=dict(kind='rate_limited')), 'usage_limit'),
                            (dict(code=-32603, message='Individual quota reached'), 'usage_limit'),
                            (dict(code=429, message='x'), 'usage_limit'), (dict(code=-32603, message='disk full'), 'provider'),
                            (dict(code=-32000, message='x'), 'login')]:
            client = adapters.Protocol('Grok', self.path, session='thread')
            client.model = 'acp-test'
            with patch.object(client, 'send'), patch.object(client, 'receive', return_value=dict(id=1, error=error)):
                with self.assertRaisesRegex(Problem, code):
                    client.rpc('session/prompt')
        # The same words in any other reply never move a task.
        client = adapters.Protocol('Grok', self.path, session='thread')
        with patch.object(client, 'send'), patch.object(
                client, 'receive', return_value=dict(id=1, error=dict(code=-32603, message='quota exceeded'))):
            with self.assertRaisesRegex(Problem, 'provider'):
                client.rpc('session/set_model')

    def test_unreadable_quota_or_token_data_never_reaches_the_task(self):
        client = adapters.Protocol('Codex', self.path, session='thread', meter=lambda *_: self.fail('invalid reading'))
        client.turn, client.events = 'turn', lambda *_: None
        for method, params in [('thread/tokenUsage/updated', {}), ('account/rateLimits/updated', dict(rateLimits=None)),
                               ('thread/tokenUsage/updated', dict(threadId='thread', turnId='old', tokenUsage={})),
                               ('account/rateLimits/updated', dict(rateLimits=dict(primary=dict(usedPercent='all'))))]:
            client.handle(dict(method=method, params=params))
        with patch.object(client, 'send') as send:
            client.start_meter()
            client.request_quota()
            key = send.call_args.kwargs['id']
            self.assertFalse(client.receive_quota(dict(id=1, result={})))
            self.assertFalse(client.receive_quota(dict(id=key, method='item/tool/requestUserInput')))
            self.assertTrue(client.receive_quota(dict(id=key, error=dict(code=-32601))))
            client.request_quota()  # Not offered by this CLI, so it is not asked again.
            self.assertEqual(send.call_count, 1)
        claude = adapters.Protocol('Claude', self.path, meter=lambda *_: self.fail('invalid reading'))
        claude.events = lambda *_: None
        for event in ({}, dict(type='message_start', message=dict(id='a', usage=None)), dict(type='message_delta', usage=None)):
            claude.handle(dict(type='stream_event', event=event))
        claude.handle(dict(type='result', subtype='success', result='ok', usage=dict(input_tokens='many')))
        self.assertTrue(claude.done)

    def test_usage_covers_every_agent_and_an_early_reset_lifts_a_block(self):
        db, key = self.db, self.register()
        now = store.now()
        with db:
            db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, 'Grok', store.encode(dict(active=True))))
            for task, agent, chat, age, amount in [('a', 'Codex', 'one', 60, 100), ('b', 'Codex', 'two', 6 * 3600, 1000),
                                                   ('c', 'Claude', 'one', 8 * 86400, 10)]:
                store.save_tokens(db, task, chat, agent, 'm', dict(input=amount, cached=amount // 2, output=amount // 10))
                db.execute('UPDATE spend SET time=? WHERE task=?', (now - age, task))
        full = [dict(window='seven_day', used=100, resetsAt=now + 9999, scope='')]
        store.save_limits(db, 'Codex', full, adapters.exhausted)
        until = store.block(db, 'Codex', '', now + 9999)
        self.assertEqual(store.blocked(db, 'Codex', 'any'), until)
        rows = {row['agent']: row for row in runner.usage(db, 'one')}
        self.assertEqual(list(rows), ['Codex', 'Claude', 'Grok'])
        self.assertEqual(rows['Codex']['chat'], dict(input=100, cached=50, output=10))
        self.assertEqual(rows['Codex']['hours']['input'], 100)
        self.assertEqual(rows['Codex']['week']['input'], 1100)
        self.assertEqual((rows['Codex']['limits'], rows['Codex']['blocked']), (full, until))
        self.assertNotIn('week', rows['Claude'])
        self.assertEqual(rows['Grok'], dict(agent='Grok', limits=[], sampled=0, blocked=0, blockedModels=[]))
        self.assertNotIn('chat', {row['agent']: row for row in runner.usage(db, '')}['Codex'])
        # The reading that belongs to the refusal cannot lift it. A later one can, before the stated time.
        half = [dict(full[0], used=50)]
        store.save_limits(db, 'Codex', half, adapters.exhausted)
        self.assertTrue(store.blocked(db, 'Codex', 'any'))
        with db:
            db.execute('UPDATE quota SET blocked=?', (store.encode({'': [until, now - 61]}),))
        store.save_limits(db, 'Codex', full, adapters.exhausted)
        self.assertTrue(store.blocked(db, 'Codex', 'any'))
        store.save_limits(db, 'Codex', half, adapters.exhausted)
        self.assertFalse(store.blocked(db, 'Codex', 'any'))
        store.block(db, 'Codex', 'gemini', None)
        self.assertTrue(store.blocked(db, 'Codex', 'gemini'))
        self.assertFalse(store.blocked(db, 'Codex', 'claude'))
        self.assertEqual(runner.usage(db, '')[0]['blockedModels'], ['gemini'])

    def test_quota_readings_are_shared_and_never_launch_unchecked_or_updating_agents(self):
        db, key = self.db, self.register()
        with db:
            for agent, active in (('Codex', True), ('Claude', True), ('Grok', False)):
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, agent, store.encode(dict(active=active))))
            db.execute('INSERT INTO maintenance VALUES(?,?,?)', ('Claude', 'token', store.now()))
        limits = [dict(window='seven_day', used=1, resetsAt=None, scope='')]
        first, second = runner.UsageMonitor(), runner.UsageMonitor()
        for monitor in (first, second):
            self.addCleanup(monitor.pool.shutdown)
        with patch.object(adapters, 'sample', return_value=limits) as sample:
            first.start(db)
            second.start(db)
            self.assertEqual((list(first.pending), list(second.pending)), (['Codex'], []))
            first.collect(db, wait='Codex')
            self.assertEqual(runner.usage(db, '')[0]['limits'], limits)
            second.start(db, force=True)  # Two seconds later there is nothing newer to read.
            self.assertFalse(second.pending)
            with db:
                db.execute('UPDATE quota SET tried=tried-61, sampled=sampled-61')
            second.checked = float('-inf')
            second.start(db)
            self.assertFalse(second.pending)
            with db:
                store.save_tokens(db, 'task', '', 'Codex', 'm', dict(input=1, cached=0, output=1))
                db.execute('UPDATE spend SET time=time-10')
            second.checked = float('-inf')
            second.start(db)  # Finished work changed the quota.
            self.assertEqual(list(second.pending), ['Codex'])
            self.assertEqual(sample.call_count, 2)
        with patch.object(adapters.shutil, 'which', return_value='/bin/codex'), \
                patch.object(adapters.observer, 'quarantined', return_value=True), \
                patch.object(adapters, 'Protocol') as launch:
            self.assertIsNone(adapters.sample('Codex'))
            launch.assert_not_called()

    def test_fallbacks_are_checked_when_chosen_but_never_keep_a_run_from_starting(self):
        db, key = self.db, self.register()

        def save(revision, settings):
            return runner.mutation(db, dict(op='settings', id=store.uid(), project=key,
                                            projectRevision=revision, settings=settings), self.mux)

        with db:
            for agent, model in (('Codex', 'gpt-test'), ('Claude', 'sonnet')):
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, agent, store.encode(
                    dict(active=True, login=True, models={model: ['high']}))))
        base = dict(runner.DEFAULTS, main=CODEX)
        for fallback in ('Claude', [CLAUDE, CLAUDE], [PROFILES[2]], [dict(CLAUDE, model='missing')],
                         [dict(CLAUDE, effort=str(i)) for i in range(9)]):
            with self.assertRaises(Problem):
                save(0, dict(base, fallback=fallback))
        save(0, dict(base, fallback=[CLAUDE]))
        older = {name: value for name, value in base.items() if name != 'fallback'}
        save(1, dict(older, isolate=True))
        settings = runner.snapshot(db, dict(project=key))['projects'][0]['settings']
        self.assertEqual((settings['fallback'], settings['isolate']), ([CLAUDE], True))
        with db:
            db.execute("DELETE FROM agent_profile WHERE agent='Claude'")
        save(2, dict(base, fallback=[CLAUDE], isolate=False))  # An old choice can stay while other settings change.
        sent = runner.mutation(db, dict(op='send', project=key, projectRevision=3, id=store.uid(), text='goal'), self.mux)
        run = store.one(db, 'SELECT * FROM run')
        self.assertEqual(json.loads(run['settings'])['fallback'], [CLAUDE])
        with self.assertRaisesRegex(Problem, 'busy'):  # A CLI that may be needed is not replaced underneath.
            runner.mutation(db, dict(op='update', id=store.uid(), project=key, conversation=sent['conversation'],
                                     agent='Claude', confirmed=True), self.mux)

    def test_a_request_starts_with_whoever_can_work(self):
        db, key = self.db, self.register()
        agy = PROFILES[2]
        settings = dict(runner.DEFAULTS, main=CODEX, roles=dict(ux=CLAUDE, core=agy), discuss=True, fallback=[agy])

        def send(*unchecked, **errors):
            with db:
                db.execute('DELETE FROM agent_profile')
                for p in (CODEX, CLAUDE, agy):
                    code = errors.get(p['agent'], '')
                    if p['agent'] not in unchecked:
                        db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, p['agent'], store.encode(dict(
                            active=not code, login=not code, error=code, models={} if code else {p['model']: ['high']}))))
            revision = store.one(db, 'SELECT revision FROM project WHERE id=?', key)['revision']
            scope = runner.mutation(db, dict(id=store.uid(), op='send', project=key, projectRevision=revision, text='go'), self.mux)
            state = runner.snapshot(db, scope)
            frozen = json.loads(store.one(db, 'SELECT settings FROM run WHERE id=?', state['run'])['settings'])
            # The project keeps every role for the day it works again.
            self.assertEqual(state['projects'][0]['settings']['roles'], settings['roles'])
            self.assertEqual([t['profile'] for t in state['tasks']], [CODEX])
            self.assertEqual(state['events'][0]['kind'], 'user')
            return (state['tasks'][0]['kind'], list(frozen['roles']), jobs.level(frozen),
                    [(e['agent'], json.loads(e['body'])) for e in state['events'][1:]])

        with db:
            db.execute('UPDATE project SET settings=? WHERE id=?', (store.encode(settings), key))
        ux = 'Claude', {'from': 'Claude', 'role': 'ux', 'reason': 'login'}
        core = 'Agy', {'from': 'Agy', 'role': 'core', 'reason': 'hook'}
        self.assertEqual(send(), ('plan', ['ux', 'core'], 2, []))
        self.assertEqual(send(Claude='login'), ('plan', ['core'], 1, [ux]))
        self.assertEqual(send(Claude='login', Agy='hook'), ('main', [], 0, [ux, core]))
        # Nothing is known about an agent whose setup changed. The connection before the plan tells.
        self.assertEqual(send('Claude'), ('plan', ['ux', 'core'], 2, []))
        # A fallback that works may stand in for the main agent, but one that does not may not.
        self.assertEqual(send(Codex='login'), ('plan', ['ux', 'core'], 2, []))
        self.assertEqual(send('Codex')[0], 'plan')
        for unchecked, errors, code in (((), dict(Codex='login', Agy='hook'), 'login'), (('Codex', 'Agy'), {}, 'unchecked')):
            with self.assertRaisesRegex(Problem, code):
                send(*unchecked, **errors)
        # An update is over soon. Neither the main agent nor a role is replaced because of it.
        for agent in ('Codex', 'Claude'):
            with db:
                db.execute('INSERT INTO maintenance VALUES(?,?,?)', (agent, 't', time.time()))
            with self.assertRaisesRegex(Problem, 'busy'):
                send()
            with db:
                db.execute('DELETE FROM maintenance')
        with db:
            db.execute('UPDATE project SET settings=? WHERE id=?', (store.encode(dict(settings, main=None)), key))
        with self.assertRaisesRegex(Problem, 'unchecked'):
            send()

    def test_only_an_agent_that_cannot_work_is_replaced(self):
        db, key = self.db, self.register()
        agy = PROFILES[2]
        with db:
            for p in (CODEX, agy):
                db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, p['agent'], store.encode(
                    dict(active=True, login=True, models={p['model']: ['high']}))))
            db.execute("INSERT INTO conversation(id,project,name,orchestrate) VALUES('chat',?,'chat',0)", (key,))
            db.execute("INSERT INTO run(id,conversation,goal,settings,status) VALUES('run','chat','goal',?,'running')",
                       (store.encode(dict(SETTINGS, fallback=[agy])),))

        def attempts(*outcomes):
            with db:
                task = jobs.add(db, 'run', 0, 'main', {}, CODEX, 'running')
                db.execute("UPDATE task SET cwd=?,token='t' WHERE id=?", (str(self.path), task))
            job = store.one(db, "SELECT t.*,r.conversation,r.settings,c.project FROM task t JOIN run r ON r.id=t.run "
                                'JOIN conversation c ON c.id=r.conversation WHERE t.id=?', task)
            owner, tried, left = jobs.Worker(db, job), [], list(outcomes)
            owner.profile = CODEX

            def attempt(settings, sessions):
                owner.agent = owner.profile['agent']
                tried.append(owner.agent)
                owner.connecting, code = left.pop(0)
                if code:
                    raise Problem(code)
                return 'done'

            owner.attempt = attempt
            try:
                result = owner.answer(json.loads(job['settings']), {})
            except Problem as exc:
                result = str(exc)
            with db:
                db.execute("UPDATE task SET status='done' WHERE id=?", (task,))
            return result, tried, owner.agent

        # It did not start, or its provider turned it away.
        for failure in ((True, 'timeout'), (True, 'interrupted'), (False, 'login'), (False, 'usage_limit')):
            with db:
                db.execute("UPDATE agent_profile SET details=json_set(details,'$.active',json('true'),'$.login',json('true'))")
            self.assertEqual(attempts(failure, (False, '')), ('done', ['Codex', 'Agy'], 'Agy'), failure)
        # Nobody knows how far a running turn got, and a folder in conflict stops every agent.
        for code in ('interrupted', 'provider', 'protocol', 'conflict'):
            self.assertEqual(attempts((False, code)), (code, ['Codex'], 'Codex'))
        self.assertEqual(attempts((True, 'stale')), ('stale', ['Codex'], 'Codex'))
        # Without another agent the failure is about the chosen one, and so is the check it invalidates.
        self.assertEqual(attempts((True, 'login'), (True, 'timeout')), ('login', ['Codex', 'Agy'], 'Codex'))
        self.assertTrue(jobs.project_checks(db, key)['Agy']['active'])

    def test_a_reader_waits_for_the_writer_before_moving_to_a_cli_without_a_read_only_mode(self):
        db, key = self.db, self.register()
        agy = PROFILES[2]
        with db:
            db.execute('INSERT INTO agent_profile VALUES(?,?,?)', (key, 'Agy', store.encode(
                dict(active=True, login=True, models={'acp-test': []}))))
            db.execute("INSERT INTO conversation(id,project,name,orchestrate) VALUES('chat',?,'chat',1)", (key,))
            db.execute("INSERT INTO run(id,conversation,goal,settings,status) VALUES('run','chat','goal',?,'running')",
                       (store.encode(dict(SETTINGS, fallback=[CLAUDE, agy])),))
            reader = jobs.add(db, 'run', 0, 'plan', {}, CODEX, 'running')
            writer = jobs.add(db, 'run', 0, 'main', {}, CODEX, 'running')
            db.execute("UPDATE task SET cwd=?,token='t',writer=(id=?)", (str(self.path), writer))
            store.event(db, 'chat', reader, 'tool', 'Read')
            db.execute('INSERT INTO quota(agent) VALUES(?)', ('Codex',))
        job = store.one(db, """SELECT t.*,r.conversation,r.goal,r.settings,c.sessions,c.project,p.path,p.mux
            FROM task t JOIN run r ON r.id=t.run JOIN conversation c ON c.id=r.conversation
            JOIN project p ON p.id=c.project WHERE t.id=?""", reader)
        owner = jobs.Worker(db, job)
        with db:
            store.block(db, 'Codex', '', None)
        target = owner.next_profile(json.loads(job['settings']))
        self.assertEqual(target, agy)  # Claude was never checked in this project.
        waits = []

        def release(_):
            waits.append(store.one(db, 'SELECT writer FROM task WHERE id=?', reader)['writer'])
            with db:
                db.execute("UPDATE task SET status='done' WHERE id=?", (writer,))

        with patch.object(jobs.time, 'sleep', side_effect=release):
            owner.move(CODEX, target, 'usage_limit')
        self.assertEqual(waits, [0])
        row = store.one(db, 'SELECT * FROM task WHERE id=?', reader)
        self.assertEqual((row['writer'], json.loads(row['profile']), json.loads(row['origin'])), (1, agy, CODEX))
        events = runner.snapshot(db, dict(project=key, conversation='chat'))['events']
        # The log keeps who really ran the tool, not who has the task now.
        self.assertEqual([(e['kind'], e['agent'], e['model']) for e in events],
                         [('tool', 'Codex', CODEX['model']), ('fallback', 'Agy', agy['model'])])
        with db:
            # An older runner stored the agent alone. Never guess its model from the task.
            db.execute("UPDATE event SET model=NULL WHERE kind='tool'")
        events = runner.snapshot(db, dict(project=key, conversation='chat'))['events']
        self.assertEqual((events[0]['agent'], events[0]['model']), ('Codex', ''))
        self.assertEqual({e['agent'] for e in runner.home_page(db, 99)['events']}, {'Codex', 'Agy'})
        with db:
            db.execute("UPDATE run SET status='stopping'")
        with self.assertRaisesRegex(Problem, 'stale'):
            owner.move(agy, CODEX, 'usage_limit')


@unittest.skipUnless(shutil.which('tmux'), 'requires an isolated tmux executable')
class LiveRunner(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.path = self.home / 'fixture project'
        self.path.mkdir()
        self.env = dict(HOME=str(self.home), PATH=str(self.home) + os.pathsep + os.environ['PATH'],
                        LANG='en_US.UTF-8', LC_ALL='C', PYTHONUTF8='1')
        self.mux = [shutil.which('tmux'), '-L', 'vibe-' + secrets.token_hex(12), '-f', '/dev/null']
        self.addCleanup(subprocess.run, self.mux + ['kill-server'], env=self.env, stderr=subprocess.DEVNULL)
        for name in ('codex', 'claude', 'agy', 'grok'):
            script = self.home / name
            script.write_text('#!' + sys.executable + '\n' + (HERE / 'vibe_cli_fixture.py').read_text())
            script.chmod(0o700)
        self.key = self.cid = ''
        self.connect(False)
        self.assertFalse(self.hello['installed'])
        self.connect(True)
        self.assertTrue(self.hello['installed'])

    def connect(self, install=False):
        files = bundle()
        cmd = [sys.executable, '-u', str(SOURCE / 'observer.py'), 'vibe-install' if install else 'vibe',
               '--tmux', self.mux[0], '--tmux-args', json.dumps(self.mux[1:]), '--token', hashlib.sha256(files).hexdigest()]
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.env)
        self.addCleanup(self.close, self.proc)
        if install:
            self.proc.stdin.write(files + b'\n')
            self.proc.stdin.flush()
        self.hello = self.receive()

    def close(self, proc):
        proc.stdin.close()
        proc.wait(timeout=10)
        proc.stdout.close()

    def receive(self):
        line = self.proc.stdout.readline()
        self.assertTrue(line.startswith(b'\x1e'), line[:80])
        return json.loads(line[1:])

    def call(self, op='snapshot', **args):
        scope = {} if op in ('sessionFolder', 'importSession') else dict(project=self.key, conversation=self.cid)
        request = dict(dict(scope, op=op, id=store.uid()), **args)
        self.proc.stdin.write(json.dumps(request).encode() + b'\n')
        self.proc.stdin.flush()
        result = self.receive()
        self.assertEqual(result.get('requestId'), request['id'])
        if result.get('project'):
            self.key, self.cid = result['project'], result['conversation']
        return result

    def wait(self, check):
        end = time.monotonic() + 30
        while True:
            state = self.call()
            if check(state):
                return state
            if time.monotonic() > end or state.get('status') == 'failed':
                self.fail(str(state)[:4500])
            time.sleep(.25)

    def install(self, agent):
        check = self.call('probe', agent=agent)
        info = next(a for a in check['agents'] if a['agent'] == agent)
        self.assertFalse(info['active'])
        self.assertEqual(info['error'], 'hook')
        check = self.call('hook', confirmed=True, agent=agent, install=True, token=info['token'])
        self.assertNotIn('error', check)
        info = next(a for a in check['agents'] if a['agent'] == agent)
        self.assertTrue(info['active'], info)
        return info

    def scenario(self, value):
        (self.home / 'scenario').write_text(value)

    def records(self, name):
        path = self.home / name
        return path.read_text().splitlines() if path.exists() else []

    def test_import_active_pane_reuses_project_and_preserves_processes_and_layout(self):
        initialize(self.path)
        child = self.path / "작업 ' two"
        child.mkdir()

        def mux(*args):
            return subprocess.check_output([*self.mux, *args], env=self.env).decode().rstrip('\n')

        sid = mux('new-session', '-d', '-s', 'work', '-P', '-F', '#{session_id}', '-c', str(self.home), 'sleep 120')
        mux('new-window', '-t', sid, '-c', str(self.path), 'sleep 120')
        mux('split-window', '-t', sid, '-c', str(child), 'sleep 120')
        panes = ('list-panes', '-s', '-t', sid, '-F', '#{window_id} #{window_active} #{window_layout} '
                 '#{pane_id} #{pane_pid} #{pane_active} #{pane_current_path}')
        before = mux(*panes)
        self.assertEqual(len(before.splitlines()), 3)
        preview = self.call('sessionFolder', session=sid, name='work')
        self.assertEqual(preview['path'], str(child))
        self.assertEqual(preview['tmux']['root'], str(self.path))
        self.assertEqual(self.call()['projects'], [])
        request = dict(tmux=preview['tmux'], cwd=preview['path'], path=str(self.path), confirmed=True)
        for changes in [dict(confirmed=False), dict(path=str(self.home)), dict(cwd=str(self.home))]:
            self.assertIn('error', self.call('importSession', **dict(request, **changes)))
        self.assertEqual(self.call()['projects'], [])
        first = self.call('importSession', **request)
        self.assertNotIn('error', first)
        project, = first['projects']
        self.assertEqual(project['path'], str(self.path))
        self.call('renameProject', text='custom', projectRevision=project['revision'])
        chat = self.call('new', text='keep me', projectRevision=project['revision']+1)['conversation']
        self.assertTrue(chat)
        again = self.call('importSession', **request)
        self.assertEqual((again['project'], again['conversation']), (project['id'], chat))
        self.assertEqual([p['name'] for p in again['projects']], ['custom'])
        self.assertEqual(mux(*panes), before)
        mux('select-pane', '-t', sid + ':.0')
        request['path'] = str(child)
        self.assertEqual(self.call('importSession', **request)['error'], 'stale')
        self.assertEqual(len(self.call()['projects']), 1)
        mux('kill-session', '-t', sid)
        self.assertEqual(self.call('importSession', **request)['error'], 'stale')

    def test_each_provider_streams_answers_and_resumes_without_duplicate_effects(self):
        self.call('register', text=str(self.path))
        self.scenario('contract')
        for index, profile in enumerate(PROFILES):
            agent, exe = profile['agent'], profile['agent'].lower()
            with self.subTest(agent=agent):
                info = self.install(agent)
                self.assertTrue(info['installed'] and info['login'])
                self.assertEqual(info['models'], {profile['model']: ['high'] if profile['effort'] else []})
                self.assertEqual(self.records('prompts').count(exe), 0)
                for turn in range(2):
                    if turn:
                        sent = self.call('send', conversationRevision=1, text='continue')
                    else:
                        sent = self.call('send', conversation='', projectRevision=index, text='begin',
                                         initial=dict(profile=profile))
                    self.assertNotIn('error', sent)
                    state = self.wait(lambda s: s['approvals'])
                    question, = state['approvals']
                    task, = state['tasks']
                    self.assertEqual((question['kind'], task['wait']), ('question', 'question'))
                    self.assertIn('Which file?', question['body'])
                    stream = {'codex': 'direct answer', 'claude': 'working'}.get(exe, 'ACP answer')
                    self.assertEqual(task['result'], stream)
                    # Leave the live worker waiting with no connected client.
                    self.close(self.proc)
                    self.connect()
                    resumed = self.call()
                    self.assertEqual(resumed['run'], state['run'])
                    self.assertEqual(resumed['approvals'], [question])
                    self.assertEqual(resumed['tasks'][0]['id'], task['id'])
                    answer = dict(id=store.uid(), approval=question['id'], revision=0, answer='new.txt')
                    self.assertNotIn('error', self.call('decide', **answer))
                    self.assertNotIn('error', self.call('decide', **answer))
                    self.assertEqual(self.call('decide', **dict(answer, id=store.uid()))['error'], 'stale')
                    state = self.wait(lambda s: s['approvals'])
                    permission, = state['approvals']
                    self.assertEqual(permission['kind'], 'permission')
                    self.assertIn('new.txt', permission['body'])
                    self.assertEqual([e['state'] for e in state['events'] if e['kind'] == 'tool'], ['done', 'running'][1 - turn:])
                    self.assertEqual(self.records('writes').count(exe), turn)
                    self.call('decide', approval=permission['id'], revision=0, answer=not turn)
                    state = self.wait(lambda s: s['status'] == 'done')
                    self.assertEqual(state['tasks'][0]['result'], 'implemented, checked' if exe == 'claude' else stream)
                    self.assertFalse(state['approvals'])
                    kinds = [e['kind'] for e in state['events']]
                    for kind in ('user', 'tool', 'question', 'answer', 'permission', 'assistant'):
                        self.assertEqual(kinds.count(kind), turn + 1, kinds)
                    self.assertEqual((kinds.count('approved'), kinds.count('declined')), (1, turn))
                    self.assertEqual([e['state'] for e in state['events'] if e['kind'] == 'tool'], ['done', 'declined'][:turn + 1])
                    self.assertEqual({e['state'] for e in state['events'] if e['kind'] != 'tool'}, {''})
                    self.assertEqual(self.records('writes').count(exe), 1)
                    self.assertEqual(self.records('prompts').count(exe), turn + 1)
                    for label in ('question', 'approval'):
                        self.assertEqual(self.records('answers').count(exe + ' ' + label), turn + 1)
                self.assertEqual(self.records('sessions').count(exe + ' resume'), 1)
                self.assertEqual(self.records('sessions').count(exe + ' new'), 2)  # probe and first turn
                self.assertEqual(self.records('starts').count(exe), 2 if agent in ('Codex', 'Agy') else 3)

    def test_a_tool_without_a_reported_end_never_counts_as_done(self):
        self.call('register', text=str(self.path))
        self.install('Claude')
        self.scenario('unreported')
        revision = self.call()['projects'][0]['revision']
        self.assertNotIn('error', self.call('send', conversation='', projectRevision=revision, text='work',
                                            initial=dict(profile=dict(effort='', **CLAUDE))))
        states = lambda s: [e['state'] for e in s['events'] if e['kind'] == 'tool']
        state = self.wait(lambda s: s['approvals'])
        self.assertEqual(states(state), ['running'])
        self.call('decide', approval=state['approvals'][0]['id'], revision=0, answer=True)
        self.assertEqual(states(self.wait(lambda s: s['status'] == 'done')), [''])

    def test_every_provider_runs_new_and_resumed_turns_in_the_mode_of_each_request(self):
        self.call('register', text=str(self.path))
        for profile in PROFILES:
            exe = profile['agent'].lower()
            with self.subTest(agent=exe):
                self.install(profile['agent'])
                revision = self.call()['projects'][0]['revision']
                # A resumed session must not keep the mode of the previous request.
                for turn, yolo in enumerate((True, False, True)):
                    target = dict(conversationRevision=turn) if turn else dict(
                        conversation='', projectRevision=revision, initial=dict(profile=profile))
                    self.assertNotIn('error', self.call('send', text='work', yolo=yolo, **target))
                    state = self.wait(lambda s: s['status'] == 'done' or s['approvals'])
                    if state['approvals']:
                        self.assertFalse(yolo)
                        self.call('decide', approval=state['approvals'][0]['id'], revision=0, answer=False)
                        state = self.wait(lambda s: s['status'] == 'done')
                    self.assertNotIn('mode', [e['kind'] for e in state['events']])
                self.assertEqual([x for x in self.records('modes') if x.startswith(exe)],
                                 [exe + ' yolo', exe + ' auto', exe + ' yolo'])
                self.assertEqual(self.records('sessions').count(exe + ' resume'), 2)

    def test_refused_modes_step_down_and_leave_a_record(self):
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude', 'Agy'):
            self.install(agent)
        cases = [(CLAUDE, True, 'no-bypass', 'auto', 'auto'), (CLAUDE, True, 'limited', 'ask', 'limited'),
                 (CLAUDE, False, 'no-auto', 'ask', 'limited'),
                 (CODEX, True, 'no-bypass', 'auto', 'auto'), (CODEX, True, 'limited', 'ask', 'limited'),
                 (CODEX, False, 'no-auto', 'ask', 'limited'), (CODEX, True, 'constrained', 'ask', 'limited'),
                 (PROFILES[2], False, 'no-auto', 'edits', 'edits'), (PROFILES[2], False, 'auto-refused', 'edits', 'edits'),
                 (PROFILES[2], False, 'limited', 'ask', 'limited')]
        for profile, yolo, scenario, actual, reported in cases:
            with self.subTest(agent=profile['agent'], yolo=yolo, scenario=scenario):
                self.scenario(scenario)
                revision = self.call()['projects'][0]['revision']
                self.assertNotIn('error', self.call('send', conversation='', projectRevision=revision, text='work', yolo=yolo,
                                                    initial=dict(profile=dict(dict(effort=''), **profile))))
                state = self.wait(lambda s: s['status'] == 'done' or s['approvals'])
                if state['approvals']:
                    self.call('stop', run=state['run'], conversationRevision=1)
                    self.wait(lambda s: s['status'] == 'stopped')
                self.assertEqual(self.records('modes')[-1], profile['agent'].lower() + ' ' + actual)
                self.assertEqual([e['body'] for e in state['events'] if e['kind'] == 'mode'], [reported])
        self.assertFalse(self.records('writes'))

    def test_yolo_plan_runs_without_cards_keeps_reviews_read_only_and_reports_commits(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude'):
            self.install(agent)
        self.call('settings', projectRevision=0, settings=SETTINGS)
        self.call('send', conversation='', projectRevision=1, text='start', yolo=True)
        state = self.wait(lambda s: s['status'] == 'done')
        kinds = [e['kind'] for e in state['events']]
        self.assertFalse({'permission', 'question', 'approved', 'mode'} & set(kinds), kinds)
        self.assertEqual(self.records('modes'), ['codex read', 'claude yolo', 'codex read'])
        self.assertEqual(state['workspaces'][0]['status'], 'review')
        self.assertFalse((self.path / 'new.txt').exists())
        # A direct chat may commit. The clean file is still part of what the agent changed.
        self.scenario('commit')
        revision = state['projects'][0]['revision']
        self.call('send', conversation='', projectRevision=revision, text='commit it', yolo=True,
                  initial=dict(profile=dict(CLAUDE, effort=''), orchestrate=False))
        state = self.wait(lambda s: s['status'] == 'done')
        self.assertEqual(git(self.path, 'log', '-1', '--format=%s').decode().strip(), 'from agent')
        self.assertFalse(git(self.path, 'status', '--porcelain'))
        files = self.call('task', task=state['tasks'][0]['id']) if 'files' not in state['tasks'][0] else state
        self.assertIn('new.txt', json.dumps(files['tasks'][0]))

    def begin(self, profile, text='begin', **options):
        """The first message of a new chat with this agent."""
        revision = self.call(conversation='')['projects'][0]['revision']
        sent = self.call('send', conversation='', projectRevision=revision, text=text, initial=dict(profile=profile), **options)
        self.assertNotIn('error', sent)
        return sent

    def more(self, op, text, **options):
        state = self.call()
        chat = next(c for c in state['conversations'] if c['id'] == self.cid)
        sent = self.call(op, text=text, conversationRevision=chat['revision'], **options)
        self.assertNotIn('error', sent)
        return sent

    def test_a_message_during_a_turn_reaches_every_provider_exactly_once(self):
        self.call('register', text=str(self.path))
        writing = lambda s: s['tasks'] and s['tasks'][0]['result'] == 'working'
        for profile in PROFILES:
            exe = profile['agent'].lower()
            self.install(profile['agent'])
            for scenario in ('steer', 'late'):
                with self.subTest(agent=exe, scenario=scenario):
                    self.scenario(scenario)
                    before = self.records('prompts').count(exe), self.records('added').count(exe + ' more words')
                    run = self.begin(profile)['run']
                    self.wait(writing)
                    sent = self.more('send', 'more words')
                    self.assertEqual(sent['run'], run)
                    self.assertIn([e['state'] for e in sent['events'] if e['kind'] == 'note'], (['queued'], ['sending'], ['sent']))
                    if exe in ('agy', 'grok'):
                        # Nothing goes out before this turn is over.
                        time.sleep(1)
                        self.assertEqual(self.records('prompts').count(exe), before[0] + 1)
                        self.assertEqual([e['state'] for e in self.call()['events'] if e['kind'] == 'note'], ['queued'])
                        (self.home / 'go').touch()
                    state = self.wait(lambda s: s['status'] == 'done')
                    (self.home / 'go').unlink(missing_ok=True)
                    self.assertEqual(state['run'], run)
                    self.assertEqual([(e['body'], e['state']) for e in state['events'] if e['kind'] == 'note'], [('more words', 'sent')])
                    answers = [e['body'] for e in state['events'] if e['kind'] == 'assistant']
                    new = self.records('prompts').count(exe) - before[0], self.records('added').count(exe + ' more words') - before[1]
                    expected = {('claude', 'steer'): (['heard more words'], (1, 1)),
                                ('claude', 'late'): (['working\n\nheard more words'], (1, 1)),
                                ('codex', 'steer'): (['working\n\nheard more words'], (1, 1)),
                                # Codex refused it, so it has read it only once, in the turn after that.
                                ('codex', 'late'): (['working', 'direct answer'], (2, 1))}
                    self.assertEqual((answers, new), expected.get((exe, scenario), (['working', 'ACP answer'], (2, 0))))
                    if new[0] == 2:
                        prompt = (self.home / (exe + '-prompt')).read_text()
                        self.assertTrue(prompt.endswith('more words'))
                        self.assertNotIn('begin', prompt)

    def test_every_provider_answers_a_side_question_while_it_works(self):
        self.call('register', text=str(self.path))
        self.scenario('steer')
        replies = lambda s: [(e['agent'], e['body'], e['state']) for e in s['events'] if e['kind'] == 'reply']
        ways = dict(codex='copy read', claude='copy read', agy='text plan', grok='text ask')
        for profile in PROFILES:
            agent, exe = profile['agent'], profile['agent'].lower()
            with self.subTest(agent=exe):
                self.install(agent)
                run = self.begin(profile)['run']
                self.wait(lambda s: s['tasks'] and s['tasks'][0]['result'] == 'working')
                self.more('aside', 'how far are you?')
                state = self.wait(replies)
                self.assertEqual((state['status'], state['run'], len(state['tasks'])), ('running', run, 1))
                self.assertEqual(replies(state), [(agent, 'beside the work', '')])
                self.assertEqual([e['state'] for e in state['events'] if e['kind'] == 'aside'], ['done'])
                self.assertEqual([r for r in self.records('asides') if r.startswith(exe)], [exe + ' ' + ways[exe]])
                asked = (self.home / (exe + '-aside')).read_text()
                self.assertTrue(asked.endswith('how far are you?'))
                data = json.loads(asked.split('\n')[-3])
                self.assertEqual((data['progress']['status'], data['progress']['request'], data['progress']['writing']),
                                 ('running', 'begin', 'working'))
                self.assertEqual([t['text'] for t in data['turns']], [] if 'copy' in ways[exe] else ['begin'])
                # The work goes on in its own session and never hears of the question.
                (self.home / 'go').touch()
                self.more('send', 'more words')
                state = self.wait(lambda s: s['status'] == 'done')
                (self.home / 'go').unlink()
                self.assertNotIn('how far', (self.home / (exe + '-prompt')).read_text())
                self.more('aside', 'and now?')
                state = self.wait(lambda s: len(replies(s)) == 2)
                self.assertEqual(state['status'], 'done')
        # A copy that cannot be made leaves the chat as text. A limit is named and known from then on.
        self.scenario('no-copy')
        self.begin(PROFILES[0], 'hello')
        self.wait(lambda s: s['status'] == 'done')
        self.more('aside', 'one')
        self.wait(replies)
        self.assertEqual(self.records('asides')[-1], 'codex text read')
        self.limit('codex')
        self.more('aside', 'two')
        state = self.wait(lambda s: len(replies(s)) == 2)
        self.assertEqual(replies(state)[-1], ('Codex', 'usage_limit', 'failed'))
        chat = next(c for c in state['conversations'] if c['id'] == self.cid)
        self.assertEqual(self.call('aside', text='three', conversationRevision=chat['revision'])['error'], 'usage_limit')

    def test_plan_mode_only_reads_until_it_is_approved_even_with_yolo(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        # Each CLI asks to write while it plans. Nobody may see that card, and nothing may be written.
        self.scenario('permission')
        for profile in PROFILES:
            exe = profile['agent'].lower()
            with self.subTest(agent=exe):
                self.install(profile['agent'])
                before = self.records('writes').count(exe)
                self.begin(profile, plan=True, yolo=True)
                state = self.wait(lambda s: s['approvals'])
                ticket, = state['approvals']
                self.assertEqual((ticket['kind'], state['status'], json.loads(ticket['body'])),
                                 ('proposal', 'waiting', dict(files=[])))
                self.assertIn('the plan', [e['body'] for e in state['events'] if e['kind'] == 'assistant'])
                self.assertEqual(self.records('writes').count(exe), before)
                self.assertNotIn('error', self.call('decide', approval=ticket['id'], revision=0, answer=True))
                self.wait(lambda s: s['status'] == 'done')
                self.assertEqual(self.records('writes').count(exe), before + 1)
                planned = dict(codex='read', claude='read', agy='plan', grok='ask')[exe]
                self.assertEqual([r for r in self.records('modes') if r.startswith(exe)], [exe + ' ' + planned, exe + ' yolo'])
                self.assertIn('the plan', (self.home / (exe + '-prompt')).read_text())

    def test_expired_login_and_inactive_hook_prevent_prompts_for_every_provider(self):
        self.call('register', text=str(self.path))
        for index, profile in enumerate(PROFILES):
            agent = profile['agent']
            with self.subTest(agent=agent):
                self.install(agent)
                self.scenario('expired')
                sent = self.call('send', conversation='', projectRevision=index, text='private',
                                 initial=dict(profile=profile))
                self.assertNotIn('error', sent)
                state = self.wait(lambda s: s['status'] == 'failed')
                self.assertEqual(state['tasks'][0]['error'], 'login')
                info = next(a for a in state['agents'] if a['agent'] == agent)
                self.assertFalse(info['login'] or info['active'] or info['models'])
                self.assertEqual(self.call('send', text='again', conversationRevision=1)['error'], 'login')
                self.scenario('disabled')
                if agent == 'Agy':
                    path = self.home / '.gemini/config/hooks.json'
                    data = json.loads(path.read_text())
                    data['dgl-observer-v1']['enabled'] = False
                    path.write_text(json.dumps(data))
                check = self.call('probe', agent=agent)
                self.scenario('')
                info = next(a for a in check['agents'] if a['agent'] == agent)
                self.assertEqual(info['error'], {'Codex': 'codex_hooks', 'Agy': 'hooks_disabled'}.get(agent, 'startup_hook'))
                self.assertFalse(info['active'])
                self.assertFalse(self.records('prompts'))

    def test_stop_at_first_question_then_expiry_on_explicit_resume_does_not_replay(self):
        self.call('register', text=str(self.path))
        for index, profile in enumerate(PROFILES):
            with self.subTest(agent=profile['agent']):
                self.install(profile['agent'])
                self.scenario('contract')
                self.call('send', conversation='', projectRevision=index, text='private', initial=dict(profile=profile))
                state = self.wait(lambda s: s['approvals'])
                ticket, = state['approvals']
                self.assertEqual(ticket['kind'], 'question')
                self.call('stop', run=state['run'], conversationRevision=1)
                state = self.wait(lambda s: s['status'] == 'stopped')
                self.assertFalse(state['approvals'])
                self.scenario('expired-turn')
                self.call('restart', run=state['run'], conversationRevision=2, confirmed=True)
                state = self.wait(lambda s: s['status'] == 'failed')
                self.assertEqual(state['tasks'][0]['error'], 'login')
                self.assertEqual([e['kind'] for e in state['events']], ['user', 'question', 'user', 'failed'])
                exe = profile['agent'].lower()
                self.assertEqual(self.records('prompts').count(exe), 2)
                self.assertEqual(self.records('sessions').count(exe + ' resume'), 1)
                self.assertFalse(self.records('answers') or self.records('writes'))

    def test_malformed_message_exit_and_failed_resume_require_a_new_decision(self):
        self.call('register', text=str(self.path))
        self.install('Agy')
        self.scenario('damaged')
        self.call('send', projectRevision=0, initial=dict(profile=PROFILES[2]), text='run once')
        state = self.wait(lambda s: s['status'] == 'failed')
        self.assertEqual(state['tasks'][0]['error'], 'protocol')
        self.assertEqual(self.records('prompts'), ['agy'])
        self.assertEqual(self.call('restart', run='wrong', conversationRevision=1, confirmed=True)['error'], 'stale')
        for revision, (scenario, error) in enumerate([('resume-error', 'resume'), ('exit', 'interrupted')], 1):
            self.scenario(scenario)
            restart = dict(id=store.uid(), run=state['run'], conversationRevision=revision, confirmed=True)
            self.assertNotIn('error', self.call('restart', **restart))
            self.close(self.proc)
            self.connect()
            self.assertNotIn('error', self.call('restart', **restart))
            state = self.wait(lambda s: s['status'] == 'failed')
            self.assertEqual(state['tasks'][0]['error'], error)
            self.assertEqual(self.records('prompts'), ['agy'] * revision)
            self.assertFalse(state['approvals'])
        self.assertEqual(self.records('sessions').count('agy new'), 2)
        self.assertFalse(self.records('writes'))

    def test_provider_exit_dismisses_permission_and_stop_never_answers_a_question(self):
        self.call('register', text=str(self.path))
        self.install('Grok')
        self.scenario('exit-waiting')
        self.call('send', projectRevision=0, initial=dict(profile=PROFILES[3]), text='write')
        state = self.wait(lambda s: s['approvals'] and (self.home / 'waiting').exists())
        ticket, = state['approvals']
        os.kill(int((self.home / 'waiting').read_text()), signal.SIGTERM)
        state = self.wait(lambda s: s['status'] == 'failed')
        self.assertFalse(state['approvals'])
        self.assertEqual(state['tasks'][0]['error'], 'interrupted')
        self.assertEqual(self.call('decide', approval=ticket['id'], revision=0, answer=True)['error'], 'stale')
        self.scenario('contract')
        self.call('restart', run=state['run'], conversationRevision=1, confirmed=True)
        state = self.wait(lambda s: s['approvals'])
        question, = state['approvals']
        self.assertEqual(question['kind'], 'question')
        self.call('stop', run=state['run'], conversationRevision=2)
        state = self.wait(lambda s: s['status'] == 'stopped')
        self.assertFalse(state['approvals'])
        self.assertEqual(self.call('decide', approval=question['id'], revision=0, answer='new.txt')['error'], 'stale')
        self.assertEqual(self.records('prompts'), ['grok', 'grok'])
        self.assertFalse(self.records('answers') or self.records('writes'))
        self.scenario('ambiguous')
        self.call('restart', run=state['run'], conversationRevision=3, confirmed=True)
        state = self.wait(lambda s: s['status'] == 'done' or s['approvals'])
        self.assertFalse(state['approvals'])
        self.assertEqual(self.records('answers'), ['grok approval'])
        self.assertFalse(self.records('writes'))
        self.assertEqual(self.call('restart', run=state['run'], conversationRevision=4, confirmed=True)['error'], 'stale')

    def test_two_clients_plan_permission_disconnect_recover_review_apply(self):
        initialize(self.path)
        self.assertNotIn('error', self.call('register', text=str(self.path)))
        for agent in ('Codex', 'Claude'):
            self.install(agent)
        self.call('settings', projectRevision=0, settings=SETTINGS)
        self.call('new', text='test', projectRevision=1)
        reqid = store.uid()
        for _ in range(2):
            self.assertNotIn('error', self.call('send', text='start', id=reqid, conversationRevision=0))
        state = self.wait(lambda s: s['approvals'])
        ticket = state['approvals'][0]
        self.assertEqual(ticket['kind'], 'plan')
        asked, = self.call('questions')['summaries'][0]['asks']
        self.assertEqual((asked['id'], asked['kind']), (ticket['id'], 'plan'))
        # A durable plan has no running CLI. Its new manager must keep the
        # original ticket and launch only the newly approved job.
        subprocess.run([*self.mux, 'kill-session', '-t', runner.session_name(self.key)], check=True, env=self.env)
        restored = self.call()
        self.assertEqual(restored['approvals'], [ticket])
        self.assertEqual(self.records('prompts'), ['codex'])
        self.assertIn(runner.session_name(self.key), runner.inventory(self.mux))
        self.call('decide', approval=ticket['id'], revision=0, answer=True)
        self.close(self.proc)
        time.sleep(2)
        self.connect()
        state = self.wait(lambda s: s['approvals'])
        ticket = state['approvals'][0]
        self.assertEqual(ticket['kind'], 'permission')
        self.assertEqual(next(t['wait'] for t in state['tasks'] if t['id'] == ticket['task']), 'permission')
        self.assertFalse((self.path / 'new.txt').exists())
        self.call('decide', approval=ticket['id'], revision=0, answer=True)
        self.assertEqual(self.call('decide', approval=ticket['id'], revision=0, answer=True)['error'], 'stale')
        state = self.wait(lambda s: s.get('status') == 'done')
        self.assertEqual(state['events'][-1]['body'], 'reviewed')
        # The chat can show who asked whom, and what came back.
        told, answered = (next(e for e in state['events'] if e['kind'] == kind) for kind in ('delegate', 'report'))
        spec, result = next((t['spec'], t['result']) for t in state['tasks'] if t['kind'] == 'work')
        self.assertEqual((told['agent'], told['model'], told['body']), ('Codex', CODEX['model'], spec['goal']))
        self.assertEqual(told['exchange'], dict(peer='Claude', name=spec['id'], role=spec['role'], done=spec['done'],
                                                depends=spec['depends']))
        self.assertEqual((answered['agent'], answered['model'], answered['body']), ('Claude', CLAUDE['model'], result))
        self.assertEqual(answered['exchange'], dict(peer='Codex', name=spec['id'], role=spec['role']))
        self.assertEqual((self.home / 'prompts').read_text().splitlines(), ['codex', 'claude', 'codex'])
        work = state['workspaces'][0]
        patch = self.call('diff', workspace=work['id'], name='new.txt')
        self.assertIn('from worker', patch['detail']['text'])
        self.call('apply', workspace=work['id'], digest=work['digest'], confirmed=True)
        self.assertEqual((self.path / 'new.txt').read_text(), 'from worker\n')
        self.assertTrue(Path(work['path']).is_dir())

    def test_agents_discuss_a_question_and_the_main_agent_decides(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude'):
            self.install(agent)
        self.scenario('discuss')
        self.call('settings', projectRevision=0,
                  settings=dict(SETTINGS, roles={'ux': CLAUDE, 'core': CODEX}, discuss=True, autoPlan=True))
        self.call('send', projectRevision=1, text='choose a layout')
        state = self.wait(lambda s: s.get('status') in ('done', 'failed') or s['approvals'])
        self.assertEqual((state['status'], state['approvals']), ('done', []), state['events'])
        self.assertEqual([t['kind'] for t in state['tasks']], ['plan'] + ['work'] * 4 + ['review', 'main'])
        self.assertEqual([(e['kind'], e['agent']) for e in state['events'] if e['kind'] in ('discuss', 'plan', 'assistant')],
                         [('discuss', 'Codex'), ('plan', 'Codex'), ('assistant', 'Codex')])
        said = [(e['exchange']['turn'], e['exchange']['role'], e['agent'], e['body'])
                for e in state['events'] if e['kind'] == 'statement']
        self.assertEqual(sorted(said), [(1, 'core', 'Codex', 'panes'), (1, 'ux', 'Claude', 'implemented, checked'),
                                        (2, 'core', 'Codex', 'panes'), (2, 'ux', 'Claude', 'implemented, checked')])
        self.assertEqual([turn for turn, *_ in said], [1, 1, 2, 2])
        self.assertEqual(state['events'][-1]['body'], 'decided')
        # Nobody edits during a discussion, and it needs no worktree.
        self.assertFalse(self.records('writes') or state['workspaces'])
        # The decision starts from what was said.
        self.assertIn('"statement":"panes"', (self.home / 'codex-prompt').read_text())

    def test_trust_and_disabled_hooks_gate_execution(self):
        self.call('register', text=str(self.path))
        self.install('Codex')
        for case in ('untrusted', 'modified', 'disabled', 'missing-route', 'wrong-agent'):
            with self.subTest(case=case):
                self.scenario(case)
                info = self.call('probe', agent='Codex')['agents'][0]
                self.assertTrue(info['installed'])
                self.assertEqual(info['error'], 'codex_hooks')
                self.assertFalse(info['active'] or info['models'])
        self.assertEqual(self.records('sessions'), ['codex new'])
        self.assertFalse(self.records('prompts'))

    def test_codex_checks_trust_before_sending_and_waits_for_session_start_only_on_a_turn(self):
        self.call('register', text=str(self.path))
        info = self.install('Codex')
        self.assertEqual(info['models'], {'gpt-test': ['high']})
        self.assertFalse(self.records('starts') or self.records('prompts'))
        self.assertFalse(list((self.home / '.local/share/dgl-vibe/v1/probes').iterdir()))
        self.scenario('untrusted')
        self.call('send', conversation='', projectRevision=0, text='private', initial=dict(profile=CODEX))
        state = self.wait(lambda s: s['status'] == 'failed')
        self.assertEqual(state['tasks'][0]['error'], 'codex_hooks')
        self.assertFalse(state['agents'][0]['active'] or self.records('prompts'))
        self.scenario('')
        self.assertTrue(self.call('probe', agent='Codex')['agents'][0]['active'])
        self.scenario('silent-start')
        self.call('send', conversationRevision=1, text='once')
        state = self.wait(lambda s: s['status'] == 'failed')
        self.assertEqual(state['tasks'][0]['error'], 'codex_session')
        self.assertFalse(state['agents'][0]['active'] or state['tasks'][0]['result'] or state['approvals'])
        self.assertEqual(self.records('prompts'), ['codex'])
        self.assertFalse(list((self.home / '.local/share/dgl-vibe/v1/probes').iterdir()))

    def test_agy_probe_never_prompts_and_missing_receipt_stops_the_first_turn(self):
        self.call('register', text=str(self.path))
        info = self.install('Agy')
        self.assertEqual(info['models'], {'acp-test': []})
        self.assertFalse(self.records('starts') or self.records('prompts'))
        self.scenario('silent-start')
        sent = self.call('send', conversation='', projectRevision=0, text='once',
                         initial=dict(profile=dict(agent='Agy', model='acp-test', effort='')))
        self.assertNotIn('error', sent)
        state = self.wait(lambda s: s['status'] == 'failed')
        self.assertEqual(state['tasks'][0]['error'], 'agy_session')
        self.assertFalse(state['agents'][0]['active'] or state['tasks'][0]['result'] or state['approvals'])
        self.assertEqual(self.records('prompts'), ['agy'])
        self.assertFalse(list((self.home / '.local/share/dgl-vibe/v1/probes').iterdir()))

    def test_hook_repair_removal_and_changed_settings_have_distinct_outcomes(self):
        self.call('register', text=str(self.path))
        self.install('Claude')
        info = self.install('Agy')
        helper = self.home / '.local/share/dgl-agent/v1/observer.py'
        helper.write_text('# old helper')
        stale = self.call('hook', confirmed=True, agent='Agy', install=True, token=info['token'])
        self.assertEqual(stale['error'], 'setup_changed')
        self.assertEqual(helper.read_text(), '# old helper')
        self.call('probe', agent='Claude')
        blocked = self.call('probe', agent='Agy')['agents']
        self.assertEqual({a['agent']: a['error'] for a in blocked}, {'Claude': 'helper', 'Agy': 'helper'})
        repair = next(a for a in blocked if a['agent'] == 'Agy')
        self.assertTrue(repair['installed'])
        agents = self.call('hook', confirmed=True, agent='Agy', install=True, token=repair['token'])['agents']
        self.assertEqual([a['agent'] for a in agents], ['Agy'])
        fixed = agents[0]
        self.assertTrue(fixed['active'])
        removed = self.call('hook', confirmed=True, agent='Agy', install=False, token=fixed['token'])['agents'][0]
        self.assertFalse(removed['active'] or removed['installed'] or removed['error'])
        self.assertEqual(self.call('probe', agent='Agy')['agents'][0]['error'], 'hook')
        self.assertTrue(next(a for a in self.call('probe', agent='Claude')['agents'] if a['agent'] == 'Claude')['active'])

    def test_host_and_project_share_hooks_and_explicit_plugin_consent(self):
        self.call('register', text=str(self.path))
        self.install('Agy')
        def claude(state):
            return next(a for a in state['agents'] if a['agent'] == 'Claude')
        def host(action, *args):
            return json.loads(subprocess.check_output(
                [sys.executable, str(SOURCE / 'observer.py'), action, '--tmux', self.mux[0], *args],
                env=self.env, timeout=20))

        before = claude(self.call('probe', agent='Claude'))
        self.assertEqual(before['error'], 'hook')
        self.assertFalse(before['config']['status_collection']['installed'])
        manual = host('inspect')
        host('install', '--token', manual['token'], '--change-agent', 'Claude', '--status-agent', 'Claude')
        # No duplicate install or stale "missing" card. Only this profile expires.
        self.assertEqual([a['agent'] for a in self.call()['agents']], ['Agy'])
        linked = claude(self.call('probe', agent='Claude'))
        self.assertTrue(linked['active'] and linked['config']['status_collection']['installed'])
        settings = self.home / '.claude/settings.json'
        self.assertIn('CLAUDE_CODE_PLUGIN_DIRS', settings.read_text())
        change = dict(agent='Claude', confirmed=True, install=True, token=linked['token'])
        self.assertIn('error', self.call('hook', **change, detailed='true'))
        self.assertIn('CLAUDE_CODE_PLUGIN_DIRS', settings.read_text())
        basic = claude(self.call('hook', **change, detailed=False))
        self.assertTrue(basic['active'] and basic['installed'])
        self.assertNotIn('CLAUDE_CODE_PLUGIN_DIRS', settings.read_text())
        detailed = claude(self.call('hook', agent='Claude', confirmed=True, install=True,
                                    token=basic['token'], detailed=True))
        self.assertTrue(detailed['active'] and detailed['config']['status_collection']['installed'])
        check = host('inspect')
        self.assertEqual({c['agent'] for c in check['configs'] if c['status_collection']['installed']}, {'Claude'})
        host('remove', '--token', check['token'], '--change-agent', 'Claude')
        self.assertEqual([a['agent'] for a in self.call()['agents']], ['Agy'])
        # A picker opened on another device must not be able to submit a
        # now-invisible cached profile, even before that device refreshes.
        stale = self.call('settings', projectRevision=0, settings=dict(runner.DEFAULTS, main=CLAUDE))
        self.assertEqual(stale['error'], 'unchecked')
        self.assertEqual(claude(self.call('probe', agent='Claude'))['error'], 'hook')
        self.assertEqual(self.records('prompts'), [])

    def test_open_project_discovers_existing_connections_and_model_choices_without_prompts(self):
        self.call('register', text=str(self.path))
        self.install('Codex')
        self.install('Claude')
        other = self.home / 'new project'
        other.mkdir()
        first = self.call('register', text=str(other), discover=True)
        self.assertEqual(set(first['checkingAgents']), set(adapters.AGENTS))
        self.assertFalse(first['agents'])
        state = self.wait(lambda s: not s['checkingAgents'])
        agents = {a['agent']: a for a in state['agents']}
        self.assertEqual(agents['Codex']['models'], {'gpt-test': ['high']})
        self.assertEqual(agents['Claude']['models'], {'sonnet': ['high']})
        self.assertEqual(agents['Agy']['error'], 'hook')
        self.assertFalse((self.home / '.gemini/config/hooks.json').exists())
        self.assertEqual(self.call(discover=True)['checkingAgents'], [])
        self.assertEqual(self.call(summary=True)['agents'], [])
        self.assertCountEqual(self.records('sessions'), ['codex new', 'claude new'] * 2)
        self.assertNotIn('error', self.call('settings', projectRevision=0, settings=SETTINGS))
        self.assertFalse(self.records('prompts'))
        with closing(sqlite3.connect(self.home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db, db:
            db.execute("DELETE FROM agent_profile WHERE project=? AND agent='Claude'", (self.key,))
        self.assertEqual(self.call(discover=True)['checkingAgents'], ['Claude'])
        self.wait(lambda s: not s['checkingAgents'])
        self.assertCountEqual(self.records('sessions'), ['codex new', 'claude new'] * 2 + ['claude new'])

    def test_first_send_with_only_a_draft_model_survives_reconnection(self):
        self.call('register', text=str(self.path))
        self.install('Agy')
        profile = dict(agent='Agy', model='acp-test', effort='')
        sent = self.call('send', text='first request', projectRevision=0, initial=dict(profile=profile))
        self.assertNotIn('error', sent)
        self.assertTrue(sent['conversation'])
        self.close(self.proc)
        self.connect()
        state = self.wait(lambda s: s.get('status') == 'done')
        self.assertEqual(state['events'][-1]['body'], 'ACP answer')
        events = self.call(summary=True)['events']
        self.assertEqual([e['seq'] for e in events], [e['seq'] for e in state['events']])
        self.assertEqual({(e['project'], e['conversation'], e['conversationName']) for e in events},
                         {(sent['project'], sent['conversation'], 'first request')})
        self.assertEqual(events[-1]['agent'], 'Agy')
        self.assertEqual(self.call(summary=True)['events'], events)
        self.assertEqual(state['tasks'][0]['profile'], profile)
        self.assertEqual(state['conversations'][0]['profile'], profile)
        self.assertEqual(state['projects'][0]['settings'], runner.DEFAULTS)
        self.assertEqual((self.home / 'prompts').read_text().splitlines(), ['agy'])

    def test_acp_and_ordinary_folder(self):
        self.call('register', text=str(self.path))
        for agent in ('Agy', 'Grok'):
            self.install(agent)
        settings = dict(runner.DEFAULTS, main=dict(agent='Agy', model='acp-test'))
        self.call('settings', projectRevision=0, settings=settings)
        self.call('new', text='test', projectRevision=1)
        self.call('send', text='chat', conversationRevision=0)
        state = self.wait(lambda s: s.get('status') == 'done')
        self.assertEqual(state['events'][-1]['body'], 'ACP answer')

    def test_lost_manager_restores_from_pending_approval_without_replay(self):
        self.call('register', text=str(self.path))
        self.install('Claude')
        self.call('settings', projectRevision=0, settings=dict(runner.DEFAULTS, main=CLAUDE))
        self.call('new', text='test', projectRevision=1)
        self.call('send', text='chat', conversationRevision=0)
        state = self.wait(lambda s: s['approvals'])
        ticket = state['approvals'][0]
        subprocess.run([*self.mux, 'kill-session', '-t', runner.session_name(self.key)], check=True)
        self.assertNotIn('error', self.call())
        self.assertIn(runner.session_name(self.key), runner.inventory(self.mux))
        self.assertEqual((self.home / 'prompts').read_text().splitlines(), ['claude'])
        self.call('stop', run=state['run'], conversationRevision=1)
        self.assertEqual(self.call('decide', approval=ticket['id'], revision=0, answer=True)['error'], 'stale')
        self.assertFalse((self.path / 'new.txt').exists())

    def limit(self, *names):
        (self.home / 'limited').write_text(' '.join(names))
        (self.home / 'used').write_text(json.dumps({name: 100 for name in names}))

    def turn(self, text, **options):
        state = self.call()
        chat = next((c for c in state['conversations'] if c['id'] == self.cid), None)
        revision = dict(conversationRevision=chat['revision']) if chat else dict(projectRevision=state['projects'][0]['revision'])
        self.assertNotIn('error', self.call('send', text=text, yolo=True, **revision, **options))
        return self.wait(lambda s: s['status'] == 'done')

    def test_a_usage_limit_moves_each_provider_to_the_next_agent_with_its_unfinished_work(self):
        self.call('register', text=str(self.path))
        for profile in PROFILES:
            self.install(profile['agent'])
        for index, main in enumerate(PROFILES):
            # Codex and Claude replace each other, and so do AGY and Grok.
            other, exe = PROFILES[index ^ 1], main['agent'].lower()
            with self.subTest(limited=exe):
                self.cid = ''
                revision = self.call()['projects'][0]['revision']
                saved = self.call('settings', projectRevision=revision, settings=dict(
                    runner.DEFAULTS, main=main, fallback=[other]))
                self.assertNotIn('error', saved)
                self.turn('first question')
                self.limit(exe)
                state = self.turn('second question')
                task, = state['tasks']
                self.assertEqual((task['profile'], task['origin']), (other, main))
                moved = [e for e in state['events'] if e['kind'] == 'fallback']
                body = json.loads(moved[-1]['body'])
                self.assertEqual((body['from'], body['to'], body['reason']), (main['agent'], other, 'usage_limit'))
                self.assertAlmostEqual(body['until'], time.time() + 7200, delta=120)
                last = state['events'][-1]
                self.assertEqual((last['agent'], last['model']), (other['agent'], other['model']))
                self.assertNotIn('failed', [e['kind'] for e in state['events']])
                # The new agent learns what the conversation was about and where the work stopped.
                query = (self.home / (other['agent'].lower() + '-prompt')).read_text()
                context = json.loads(query[len(jobs.HANDOFF):].split('\n\n', 1)[0])
                self.assertEqual(context['turns'][0], dict(role='user', text='first question'))
                self.assertEqual(context['turns'][1]['role'], 'agent')
                self.assertTrue(context['unfinished'])
                self.assertTrue(query.endswith('second question'))
                # While the account is refused, the next request goes straight to the fallback.
                before = self.records('prompts').count(exe)
                state = self.turn('third question')
                self.assertEqual(self.records('prompts').count(exe), before)
                self.assertNotIn(jobs.HANDOFF, (self.home / (other['agent'].lower() + '-prompt')).read_text())
                usage = {row['agent']: row for row in state['usage']}
                self.assertGreater(usage[main['agent']]['blocked'], time.time())
                self.assertEqual(usage[other['agent']]['blocked'], 0)
                # Once it is available again, the chosen agent hears about both turns it missed.
                self.limit()
                with closing(sqlite3.connect(self.home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db, db:
                    db.execute("UPDATE quota SET blocked='{}'")
                state = self.turn('fourth question')
                self.assertEqual((state['tasks'][0]['profile'], state['tasks'][0]['origin']), (main, None))
                query = (self.home / (exe + '-prompt')).read_text()
                turns = json.loads(query[len(jobs.HANDOFF):].split('\n\n', 1)[0])['turns']
                self.assertEqual([t['text'] for t in turns if t['role'] == 'user'], ['second question', 'third question'])

    def test_an_agent_without_a_login_hands_its_work_to_the_next_one(self):
        self.call('register', text=str(self.path))
        for profile in PROFILES:
            self.install(profile['agent'])
        # The login is missing before the start, or the provider refuses it during the turn.
        for index, scenario in enumerate(('expired', 'expired-turn', 'expired', 'expired-turn')):
            main, other = PROFILES[index], PROFILES[index ^ 1]
            exe = main['agent'].lower()
            with self.subTest(agent=exe, scenario=scenario):
                self.cid = ''
                revision = self.call()['projects'][0]['revision']
                self.assertNotIn('error', self.call('settings', projectRevision=revision, settings=dict(
                    runner.DEFAULTS, main=main, fallback=[other])))
                self.turn('first question')
                self.scenario(exe + ':' + scenario)
                before = self.records('prompts').count(exe)
                state = self.turn('second question')
                self.assertEqual(self.records('prompts').count(exe) - before, scenario == 'expired-turn')
                task, = state['tasks']
                self.assertEqual((task['profile'], task['origin']), (other, main))
                moved, = [json.loads(e['body']) for e in state['events'] if e['kind'] == 'fallback']
                self.assertEqual(moved, {'from': main['agent'], 'to': other, 'reason': 'login', 'until': 0})
                self.assertNotIn('failed', [e['kind'] for e in state['events']])
                self.assertFalse(next(a for a in state['agents'] if a['agent'] == main['agent'])['login'])
                query = (self.home / (other['agent'].lower() + '-prompt')).read_text()
                context = json.loads(query[len(jobs.HANDOFF):].split('\n\n', 1)[0])
                self.assertEqual(context['turns'][0], dict(role='user', text='first question'))
                self.assertTrue(query.endswith('second question'))
                # Until the connection is checked again, the agent is not even started.
                sessions = self.records('sessions').count(exe + ' resume')
                state = self.turn('third question')
                self.assertEqual((state['tasks'][0]['profile'], self.records('sessions').count(exe + ' resume')),
                                 (other, sessions))
                self.scenario('')
                self.call('probe', agent=main['agent'])
                state = self.turn('fourth question')
                self.assertEqual((state['tasks'][0]['profile'], state['tasks'][0]['origin']), (main, None))
                query = (self.home / (exe + '-prompt')).read_text()
                turns = json.loads(query[len(jobs.HANDOFF):].split('\n\n', 1)[0])['turns']
                self.assertEqual([t['text'] for t in turns if t['role'] == 'user'], ['second question', 'third question'])

    def test_broken_roles_sit_out_a_request_and_the_main_agent_goes_on(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude', 'Grok'):
            self.install(agent)
        roles = {'implementation': CLAUDE, 'ux': PROFILES[3]}
        self.call('settings', projectRevision=0, settings=dict(runner.DEFAULTS, main=CODEX, roles=roles))

        def request(scenario):
            self.scenario(scenario)
            before = self.records('prompts').count('codex')
            state = self.turn(scenario or 'all')
            start = max(i for i, e in enumerate(state['events']) if e['kind'] == 'user')
            left = [json.loads(e['body']) for e in state['events'][start:] if e['kind'] == 'fallback']
            self.assertEqual(state['projects'][0]['settings']['roles'], roles)
            return ([t['kind'] for t in state['tasks']], [(e['from'], e['role'], e['reason']) for e in left],
                    self.records('prompts').count('codex') - before)

        grok, claude = ('Grok', 'ux', 'login'), ('Claude', 'implementation', 'login')
        # Found out while planning. The others still get their work, and the main agent only hears about them.
        self.assertEqual(request('grok:expired'), (['plan', 'work', 'review'], [grok], 2))
        query = (self.home / 'codex-prompt').read_text()
        self.assertEqual(list(json.loads(query.split('\n')[-1])['roles']), ['implementation'])
        # Nobody is left to plan for, so no prompt is spent on a plan.
        self.assertEqual(request('grok:expired claude:expired'), (['plan', 'main'], [grok, claude], 1))
        self.assertEqual(request('grok:expired claude:expired'), (['main'], [claude, grok], 1))
        for agent in ('Claude', 'Grok'):
            self.scenario('')
            self.call('probe', agent=agent)
        self.assertEqual(request(''), (['plan', 'work', 'review'], [], 2))

    def test_without_a_fallback_the_limit_is_named_and_another_agent_can_be_chosen(self):
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude', 'Grok'):
            self.install(agent)
        self.call('settings', projectRevision=0, settings=dict(runner.DEFAULTS, main=CODEX))
        self.limit('codex')
        self.call('send', conversation='', projectRevision=1, text='question', yolo=True)
        end = time.monotonic() + 30
        while (state := self.call())['status'] != 'failed' and time.monotonic() < end:
            time.sleep(.2)
        self.assertEqual(state['tasks'][0]['error'], 'usage_limit')
        self.assertEqual((state['events'][-1]['kind'], state['events'][-1]['body']), ('failed', 'usage_limit'))
        # The connection is fine. Only its quota is spent.
        self.assertTrue(next(a for a in state['agents'] if a['agent'] == 'Codex')['active'])
        self.call('profile', conversationRevision=1, profile=dict(CLAUDE, effort=''))
        self.call('restart', conversationRevision=2, run=state['run'], confirmed=True, yolo=True)
        state = self.wait(lambda s: s['status'] == 'done')
        query = (self.home / 'claude-prompt').read_text()
        self.assertTrue(query.startswith(jobs.HANDOFF))
        self.assertIn('direct answer', query)
        self.assertEqual(state['tasks'][0]['profile']['agent'], 'Claude')
        # An ordinary change of model still starts from that agent's own session.
        self.call('profile', conversationRevision=3, profile=PROFILES[3])
        self.limit()
        self.call('new', text='other', projectRevision=2)
        self.call('profile', conversationRevision=0, profile=dict(CLAUDE, effort=''))
        self.turn('one')
        self.call('profile', conversationRevision=2, profile=PROFILES[3])
        self.turn('two')
        self.assertFalse((self.home / 'grok-prompt').read_text().startswith(jobs.HANDOFF))

    def test_an_unusable_or_limited_fallback_is_passed_over_in_a_plan(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        for profile in PROFILES:
            self.install(profile['agent'])
        grok, agy = PROFILES[3], PROFILES[2]
        self.call('settings', projectRevision=0, settings=dict(
            SETTINGS, isolate=True, autoApply=True, fallback=[grok, agy, CODEX]))
        self.limit('claude', 'agy')
        # Broken after its connection was checked. Never unlink it: PATH could then reach a real CLI.
        (self.home / 'grok').write_text('#!/bin/sh\nexit 1\n')
        self.call('send', conversation='', projectRevision=1, text='start', yolo=True)
        state = self.wait(lambda s: s['status'] == 'done')
        plan, work, review = state['tasks']
        self.assertEqual((plan['origin'], review['origin']), (None, None))
        self.assertEqual((work['profile'], work['origin']), (CODEX, CLAUDE))
        reasons = [(json.loads(e['body'])['from'], json.loads(e['body'])['reason'])
                   for e in state['events'] if e['kind'] == 'fallback']
        self.assertEqual(reasons, [('Claude', 'usage_limit'), ('Grok', 'version_failed'), ('Agy', 'usage_limit')])
        # One worktree holds what every agent did, and it is applied once.
        self.assertEqual(work['files'], ['new.txt'])
        self.assertEqual([w['status'] for w in state['workspaces']], ['applied'])
        self.assertEqual((self.path / 'new.txt').read_text(), 'from worker\n')
        self.assertFalse(any(a['active'] for a in state['agents'] if a['agent'] == 'Grok'))

    def test_the_native_level_waits_for_the_agents_of_the_cli_and_shows_them(self):
        initialize(self.path)
        self.call('register', text=str(self.path))
        for agent in ('Codex', 'Claude'):
            self.install(agent)
        self.scenario('crew')
        self.call('probe', agent='Codex')
        self.call('settings', projectRevision=0, settings=dict(SETTINGS, orchestrate=False, native=True, roles={}))
        for number, profile in enumerate((CODEX, dict(CLAUDE, effort='high')), 1):
            with self.subTest(agent=profile['agent']):
                (self.home / 'go').unlink(missing_ok=True)
                self.cid = ''
                self.call('send', projectRevision=number, text='build it', initial=dict(profile=profile), yolo=True)
                state = self.wait(lambda s: s['tasks'] and s['tasks'][0]['crew'] == 1 and s['tasks'][0]['result'])
                self.assertEqual((state['status'], state['conversations'][0]['orchestrate']), ('running', 3))
                self.assertIn('Work in parallel with your own agents', (self.home / f'{profile["agent"].lower()}-prompt').read_text())
                (self.home / 'go').touch()
                state = self.wait(lambda s: s['status'] == 'done')
                task, = state['tasks']
                self.assertEqual((task['crew'], task['files']), (0, ['new.txt']))
                self.assertIn('agent checked', ''.join(e['body'] for e in state['events'] if e['kind'] == 'assistant'))
                self.assertNotIn('not for the chat', task['result'])
                name = 'docs' if profile['agent'] == 'Codex' else 'Check docs'
                self.assertEqual([(e['body'], e['state']) for e in state['events'] if e['kind'] == 'tool'], [('Agent: ' + name, 'done')])
                with closing(sqlite3.connect(self.home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db:
                    self.assertEqual(db.execute('SELECT input,cached,output FROM spend WHERE task=?', (task['id'],)).fetchone(),
                                     (1000, 600, 70))
        # The same chat without the level keeps the CLI from it again.
        self.scenario('')
        chat = next(c for c in state['conversations'] if c['id'] == self.cid)
        self.call('orchestrate', conversationRevision=chat['revision'], level=0)
        self.call('send', conversationRevision=chat['revision'] + 1, text='alone', yolo=True)
        state = self.wait(lambda s: s['status'] == 'done')
        self.assertNotIn('your own agents', (self.home / 'claude-prompt').read_text())

    def test_every_agent_reports_tokens_and_quota_without_extra_prompts(self):
        self.call('register', text=str(self.path))
        for profile in PROFILES:
            self.install(profile['agent'])
        state = self.wait(lambda s: len([u for u in s['usage'] if u['limits']]) == 4)
        self.assertFalse(self.records('prompts'))
        for row in state['usage']:
            week = next(q for q in row['limits'] if q['window'] == 'seven_day' and q['scope'] in ('', 'ACP models'))
            self.assertEqual(int(week['used']), 25, row)
            self.assertAlmostEqual(week['resetsAt'], time.time() + 7200, delta=120)
        for index, profile in enumerate(PROFILES):
            self.cid = ''
            self.call('send', projectRevision=index, text='go', yolo=True, initial=dict(profile=profile))
            state = self.wait(lambda s: s['status'] == 'done')
            row = next(u for u in state['usage'] if u['agent'] == profile['agent'])
            self.assertEqual(row['chat'], dict(input=100, cached=60, output=7), row)
        home = self.call(summary=True)['usage']
        self.assertEqual([(u['agent'], u['week']['output']) for u in home], [(a, 7) for a in adapters.AGENTS])
        count = len(self.records('readings'))
        (self.home / 'used').write_text(json.dumps(dict(grok=80)))
        with closing(sqlite3.connect(self.home / '.local/share/dgl-vibe/v1/vibe.sqlite')) as db, db:
            db.execute('UPDATE quota SET tried=tried-20')
        asked = self.call('usage', summary=True)
        self.assertEqual(asked['checkingUsage'], sorted(adapters.AGENTS))
        self.wait(lambda s: not s['checkingUsage'])
        self.assertEqual(len(self.records('readings')), count + 4)
        self.assertEqual(self.call()['usage'][-1]['limits'][0]['used'], 80)
