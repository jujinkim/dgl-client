"""Installed Vibe entry point. The client pipe is expendable, the project manager is not."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

# Installed through python -I. Only load siblings from this private, versioned bundle.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import adapters
import jobs
import observer
import workspace as git
from store import (ROOT, Problem, busy, encode, label, now, one, open_store, require, rows, save_limits, uid)

IDLE = 15 * 60
# Collaboration is on, but only works once the project has roles.
DEFAULTS = dict(main=None, roles={}, orchestrate=True, discuss=False, native=False, isolate=False, autoPlan=False,
                autoApply=False, fallback=[])
WINDOWS = dict(hours=5 * 3600, week=7 * 86400)
PYTHON = [sys.executable, '-I', '-X', 'utf8', '-u', str(Path(__file__).resolve())]


def inventory(mux):
    result = subprocess.run([*mux, 'list-sessions', '-F', '#{session_id}|#{session_name}|#{session_created}'],
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5)
    if result.returncode:
        why = result.stderr.decode('utf8', 'replace')
        require(result.returncode == 1 and any(s in why for s in
                ('no server running', 'no sessions', 'No such file or directory', 'no current target')), 'mux')
        return {}
    sessions = {}
    for line in result.stdout.decode('utf8', 'replace').splitlines():
        fields = line.split('|')
        if len(fields) == 3 and re.fullmatch(r'\$\d+', fields[0]):
            sessions[fields[1]] = fields[0] + ':' + fields[2]
    return sessions


def session_name(key):
    return 'dgl-vibe-' + key


def ensure(db, key, mux):
    """Only create an absent session, never kill or rename an existing one."""
    name = session_name(key)
    with db:
        db.execute('BEGIN IMMEDIATE')
        project = one(db, 'SELECT * FROM project WHERE id=?', key)
        old = json.loads(project['mux'])
        current = inventory(old).get(name)
        if current:
            require(project['generation'] and current == project['server'] and
                    now() - project['heartbeat'] < 90, 'owner')
            return
        if old != mux:
            require(name not in inventory(mux), 'owner')
        generation = uid()
        command = observer.config_command([*PYTHON, 'manage', key, generation])
        subprocess.run([*mux, 'new-session', '-d', '-s', name, '-c', str(ROOT), command],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
        server = inventory(mux).get(name)
        require(server, 'mux')
        db.execute('UPDATE project SET generation=?,server=?,heartbeat=?,mux=? WHERE id=?',
                   (generation, server, now(), encode(mux), key))


def manage(key, generation):
    db = open_store()
    idle = time.monotonic()
    children = {}
    try:
        # new-session can start the child before the creating transaction commits.
        with db:
            db.execute('BEGIN IMMEDIATE')
            project = one(db, 'SELECT * FROM project WHERE id=? AND generation=?', key, generation)
        mux = json.loads(project['mux'])
        require(inventory(mux).get(session_name(key)) == project['server'], 'owner')
        while True:
            for task, child in list(children.items()):
                if child.poll() is not None:
                    del children[task]
                    with db:
                        db.execute('BEGIN IMMEDIATE')
                        jobs.interrupted(db, task)
            active, claim = jobs.schedule(db, key, generation)
            if active or children:
                idle = time.monotonic()
            if claim:
                try:
                    children[claim[0]] = subprocess.Popen([*PYTHON, 'worker', *claim],
                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                except OSError:
                    with db:
                        jobs.interrupted(db, claim[0])
                continue
            if time.monotonic() - idle >= IDLE:
                with db:
                    db.execute('BEGIN IMMEDIATE')
                    if not pending(db, key):
                        # Exiting our own process closes only its pane. No kill-session, even at idle.
                        db.execute("UPDATE project SET generation='',server='' WHERE id=? AND generation=?",
                                   (key, generation))
                        return
            time.sleep(.3 if active else 1)
    finally:
        db.close()


def pending(db, key):
    return any(row['project'] == key for row in active_projects(db))


def active_projects(db):
    return rows(db, """SELECT c.project FROM conversation c JOIN run r ON c.id=r.conversation
                       WHERE r.status IN ('running','waiting','stopping') UNION
                       SELECT c.project FROM conversation c JOIN aside a ON c.id=a.conversation
                       WHERE a.status IN ('queued','running')""")


def maintain(db, key, q, mux):
    agent = q['agent']
    require(agent in adapters.AGENTS)
    project = one(db, 'SELECT * FROM project WHERE id=?', key)
    op = q['op']
    if op == 'hook':
        require(isinstance(q.get('install'), bool))
        if 'detailed' in q:
            require(q['install'] and isinstance(q['detailed'], bool))
    if op != 'probe':
        with db:
            db.execute('BEGIN IMMEDIATE')
            require(q.get('confirmed') is True, 'approval')
            for item in rows(db, """SELECT DISTINCT r.settings FROM run r
                WHERE r.status IN ('running','waiting','stopping')"""):
                settings = json.loads(item['settings'])
                require(all(p['agent'] != agent for p in [settings['main'], *settings['roles'].values(),
                                                          *settings.get('fallback', [])]), 'busy')
            for item in rows(db, "SELECT profile FROM aside WHERE status IN ('queued','running')"):
                require(json.loads(item['profile'])['agent'] != agent, 'busy')
            db.execute('DELETE FROM maintenance WHERE started<?', (now() - 300,))
            db.execute('INSERT INTO maintenance VALUES(?,?,?)', (agent, q['id'], now()))
            db.execute('DELETE FROM agent_profile WHERE agent=?', (agent,))
    try:
        inspection = None
        if op == 'hook':
            try:
                inspection = observer.configure(mux[0], q['token'], q['install'] is True,
                                                Path(observer.__file__).read_text(encoding='utf8'),
                                                change_agents=[agent], scoped=True,
                                                status_agents=[agent] if q.get('detailed') else [],
                                                preserve_status='detailed' not in q)
            except observer.Problem as exc:
                raise Problem('setup_' + exc.code) from None
            except (OSError, ValueError):
                raise Problem('setup_failed') from None
        elif op == 'update':
            adapters.update(agent)
        details = adapters.discovery(agent, project['path'], mux[0], inspection=inspection)
        if op == 'hook' and not q['install'] and not details['installed'] and details['error'] == 'hook':
            # Intentional removal is a successful action, not a request to reinstall.
            details['error'] = ''
        with db:
            db.execute('INSERT OR REPLACE INTO agent_profile VALUES(?,?,?)', (key, agent, encode(details)))
            if op == 'hook' and q['install'] and details.get('error') != 'helper':
                # All CLIs use the same helper. Discard obsolete repair prompts
                # without running any other CLI or claiming it is ready.
                for cached in rows(db, 'SELECT project,agent,details FROM agent_profile WHERE agent<>?', agent):
                    if json.loads(cached['details']).get('error') == 'helper':
                        db.execute('DELETE FROM agent_profile WHERE project=? AND agent=?',
                                   (cached['project'], cached['agent']))
    finally:
        with db:
            db.execute('DELETE FROM maintenance WHERE token=?', (q['id'],))


def context(db, q):
    project = one(db, 'SELECT * FROM project WHERE id=?', q['project'])
    conversation = None
    if q.get('conversation'):
        conversation = one(db, 'SELECT * FROM conversation WHERE project=? AND id=?',
                           project['id'], q['conversation'])
    return project, conversation


def project_folder(text):
    try:
        folder = Path(label(text, 4096)).expanduser()
        require(folder.is_absolute() and folder.is_dir(), 'path')
        return folder.resolve(strict=True)
    except (OSError, RuntimeError, ValueError):
        raise Problem('path') from None


def session_folder(mux, session, name):
    """Read the active pane in this session without selecting it or reading its screen."""
    require(isinstance(session, str) and re.fullmatch(r'\$[0-9]+', session), 'stale')
    require(isinstance(name, str) and name.isprintable() and
            not re.fullmatch('dgl-vibe-[a-f0-9]{32}', name), 'stale')
    fmt = '#{session_id}\t#{session_name}\t#{pane_pid}:#{session_created}:#{pane_id}\t#{pane_current_path}'
    target = session if observer.WINDOWS else session + ':'
    # A non-UTF-8 login locale otherwise replaces path characters with underscores.
    args = mux if observer.WINDOWS else [*mux, '-u']
    try:
        data = subprocess.run([*args, 'display-message', '-p', '-t', target, fmt],
                              check=True, timeout=5, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        line = data.stdout.decode('utf8').removesuffix('\n')
        sid, actual, token, path = (line.removesuffix('\r') if observer.WINDOWS else line).split('\t', 3)
    except (OSError, ValueError, subprocess.SubprocessError):
        raise Problem('stale') from None
    require(sid == session and actual == name and re.fullmatch(r'[0-9]+:[0-9]+:%[0-9]+', token), 'stale')
    require(Path(path).is_absolute() and path.isprintable() and path == path.rstrip(), 'path')
    cwd = project_folder(path)
    root = ''
    try:
        top = project_folder(git.text(cwd, 'rev-parse', '--show-toplevel'))
        if top == cwd or top in cwd.parents:
            root = str(top)
    except (Problem, UnicodeError):
        pass  # A non-repository (or a host without Git) can still use the pane directory.
    return dict(path=str(cwd), tmux=dict(session=sid, name=name, token=token, root=root))


def project_folders(q):
    """List one host directory before a project exists. Never open files or start a manager."""
    require(set(q) <= {'op', 'id', 'path', 'page'})
    page = q.get('page', 0)
    require(type(page) is int and 0 <= page <= 2**32 - 1)
    folder = project_folder(q.get('path') or '~')
    names = []
    try:
        with os.scandir(folder) as entries:
            for entry in entries:
                name = entry.name
                # Only offer paths that can round-trip through JSON and the registration field.
                if name != name.rstrip() or not name.isprintable() or len(entry.path) > 4096:
                    continue
                try:
                    if entry.is_dir():
                        names.append(name)
                except OSError:
                    continue
    except OSError:
        raise Problem('path') from None
    names.sort(key=lambda name: (name.startswith('.'), name.casefold(), name))
    start = page * 100
    return dict(installed=True, path=str(folder), parent=str(folder.parent) if folder.parent != folder else '',
                page=page, more=len(names) > start + 100,
                entries=[dict(name=name, path=str(folder / name)) for name in names[start:start+100]])


def collaboration(level):
    """0 is off, 1 delegates to the roles, 2 also lets them discuss and 3 leaves it to the CLI's own agents.
    Older clients send a boolean."""
    return type(level) in (bool, int) and 0 <= level <= 3


def change(db, q, mux):
    op, key, cid = q['op'], q.get('project', ''), q.get('conversation', '')
    first_send = op == 'send' and not cid
    if 'initial' in q:
        initial = q['initial']
        require(first_send and isinstance(initial, dict) and
                bool(initial) and set(initial) <= {'profile', 'orchestrate'})
        if 'profile' in initial:
            profile = initial['profile']
            require(isinstance(profile, dict) and set(profile) == {'agent', 'model', 'effort'}
                    and all(isinstance(v, str) for v in profile.values()), 'model')
        if 'orchestrate' in initial:
            require(collaboration(initial['orchestrate']))
    # Older clients do not send it. Their requests keep a reviewer or the user in the loop.
    yolo = q.get('yolo', False)
    require(type(yolo) is bool and ('yolo' not in q or op in ('send', 'restart')))
    # The agent first writes a plan and waits, whatever the mode is.
    propose = q.get('plan', False)
    require(type(propose) is bool and ('plan' not in q or op == 'send'))
    if op in ('register', 'importSession'):
        importing = op == 'importSession'
        folder = project_folder(q['path'] if importing else q['text'])
        if importing:
            require(str(folder) == q['path'], 'stale')
            existing = db.execute('SELECT id FROM project WHERE path=?', (str(folder),)).fetchone()
            if existing:
                return dict(project=existing['id'], conversation='', latest=True)
        key, cid = uid(), ''
        db.execute('INSERT INTO project(id,name,path,settings,mux) VALUES(?,?,?,?,?)',
                   (key, label(q.get('name') or folder.name or str(folder)), str(folder),
                    encode(DEFAULTS), encode(mux)))
        return dict(project=key, conversation=cid)
    project, conv = context(db, q)
    path = project['path']
    if op == 'save':
        require(not q.get('workspace') and not q.get('target'), 'path')
        require(not busy(db, path), 'busy')
        revision = git.save_document(path, q['name'], q['revision'], q['text'])
        return dict(project=key, conversation=cid, saved=revision)
    if first_send or op in ('settings', 'renameProject', 'new', 'module'):
        require(q['projectRevision'] == project['revision'], 'stale')
        db.execute('UPDATE project SET revision=revision+1 WHERE id=?', (key,))
        if op == 'settings':
            settings, previous = q['settings'], json.loads(project['settings'])
            # A client from before these settings existed must not clear them either.
            settings.setdefault('fallback', previous.get('fallback', []))
            settings.setdefault('discuss', previous.get('discuss', False))
            settings.setdefault('native', previous.get('native', False))
            require(set(settings) == set(DEFAULTS))
            jobs.validate_settings(db, key, settings, previous)
            db.execute('UPDATE project SET settings=? WHERE id=?', (encode(settings), key))
        if op == 'renameProject':
            db.execute('UPDATE project SET name=? WHERE id=?', (label(q['text']), key))
        if op == 'new' or first_send:
            # The first message, its settings and the run share mutation()'s transaction.
            # jobs.submit rechecks the selected CLI, model and effort, and leaves out broken roles.
            initial = q.get('initial', {})
            title = ' '.join(label(q['text'], 32768).split())[:80] if first_send else label(q['text'])
            orchestrate = int(initial.get('orchestrate', jobs.level(json.loads(project['settings']))))
            profile = encode(initial['profile']) if 'profile' in initial else None
            cid = uid()
            db.execute('INSERT INTO conversation(id,project,name,orchestrate,profile,revision) VALUES(?,?,?,?,?,?)',
                       (cid, key, title, orchestrate, profile, int(first_send)))
            if first_send:
                conversation = one(db, 'SELECT * FROM conversation WHERE id=?', cid)
                jobs.submit(db, project, conversation, q['text'], q.get('target', '.'), yolo=yolo, propose=propose)
        if op == 'module':
            require(q.get('confirmed') is True and not busy(db, path), 'busy')
            git.submodule(path, q['target'], q['commit'], q['current'])
    elif op == 'apply':
        require(q.get('confirmed') is True, 'approval')
        work = one(db, """SELECT w.* FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
                          WHERE w.id=? AND r.conversation=?""", q['workspace'], cid)
        git.apply(db, work, q['digest'])
    elif op in ('decide', 'assign', 'revise'):
        one(db, """SELECT a.id FROM approval a JOIN run r ON r.id=a.run
                  WHERE a.id=? AND r.conversation=? AND r.status IN ('running','waiting')""", q['approval'], cid)
        if op == 'revise':
            ticket = one(db, """SELECT r.id,r.goal,r.settings,a.kind FROM approval a JOIN run r ON r.id=a.run
                    WHERE a.id=? AND a.revision=? AND a.answer IS NULL AND a.kind IN ('plan','limit','proposal')
                    AND r.status='waiting'""", q['approval'], q['revision'])
            if ticket['kind'] == 'proposal':
                jobs.add_note(db, ticket['id'], cid, label(q['text'], 8192))
            else:
                goal = jobs.carry(db, cid, ticket['goal'])
                jobs.decide(db, dict(q, answer=False))
                goal += '\nPlan revision requested: ' + label(q['text'], 8192)
                jobs.submit(db, project, conv, goal, revision_of=ticket)
        elif op == 'decide':
            jobs.decide(db, q)
        else:
            jobs.assign(db, q, key)
    else:
        require(conv and q['conversationRevision'] == conv['revision'], 'stale')
        db.execute('UPDATE conversation SET revision=revision+1 WHERE id=?', (cid,))
        active = db.execute("""SELECT id FROM run WHERE conversation=?
                               AND status IN ('running','waiting','stopping')""", (cid,)).fetchone()
        if op == 'rename':
            db.execute('UPDATE conversation SET name=? WHERE id=?', (label(q['text']), cid))
        elif op == 'profile':
            jobs.validate_profile(db, key, q['profile'])
            db.execute('UPDATE conversation SET profile=? WHERE id=?', (encode(q['profile']), cid))
        elif op == 'orchestrate':
            choice = q.get('level', not conv['orchestrate'])
            require(collaboration(choice))
            db.execute('UPDATE conversation SET orchestrate=? WHERE id=?', (int(choice), cid))
        elif op == 'archive':
            require(not active, 'busy')
            db.execute('UPDATE conversation SET archived=1-archived WHERE id=?', (cid,))
        elif op == 'delete':
            require(q.get('confirmed') is True and not active, 'busy')
            require(not db.execute("""SELECT 1 FROM workspace w JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run
                WHERE r.conversation=? AND w.status NOT IN ('clean','applied')""", (cid,)).fetchone(), 'conflict')
            db.execute('DELETE FROM conversation WHERE id=?', (cid,))
            cid = ''
        elif op == 'aside':
            jobs.ask_aside(db, project, conv, q['text'])
        elif op == 'send' and active:
            # The request may have ended while this was on its way. Then it is simply the next one.
            require(not propose and not q.get('target'), 'busy')
            jobs.add_note(db, active[0], cid, q['text'])
        elif op in ('send', 'restart'):
            require(not active, 'busy')
            goal, target = q.get('text'), q.get('target', '.')
            if op == 'restart':
                require(q.get('confirmed') is True, 'approval')
                previous = one(db, 'SELECT id,goal,settings,status FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1', cid)
                require(previous['status'] in ('failed', 'stopped') and q.get('run') == previous['id'], 'stale')
                settings = json.loads(previous['settings'])
                goal, target = jobs.carry(db, cid, previous['goal']), settings.get('target', '.')
                propose = 'proposal' in settings
            jobs.submit(db, project, conv, goal, target, yolo=yolo, propose=propose)
        elif op == 'stop':
            require(active and active[0] == q['run'], 'stale')
            jobs.stop(db, active[0])
        else:
            raise Problem('invalid')
    return dict(project=key, conversation=cid)


def mutation(db, q, mux):
    reqid = q['id']
    require(re.fullmatch('[a-f0-9]{32}', reqid))
    fingerprint = hashlib.sha256(json.dumps(q, sort_keys=True).encode()).hexdigest()
    external = q['op'] in ('probe', 'hook', 'update')
    with db:
        db.execute('BEGIN IMMEDIATE')
        seen = db.execute('SELECT * FROM request WHERE id=?', (reqid,)).fetchone()
        if seen:
            require(seen['fingerprint'] == fingerprint, 'stale')
            require(seen['result'], 'uncertain')
            return json.loads(seen['result'])
        db.execute('INSERT INTO request(id,fingerprint) VALUES(?,?)', (reqid, fingerprint))
        if not external:
            if q['op'] in ('save', 'apply', 'module'):
                # A filesystem change cannot roll back with SQLite. Reserve the
                # ID durably before touching files, then acquire the writer lock
                # again before reading revisions, task state or the worktree.
                db.commit()
                db.execute('BEGIN IMMEDIATE')
            result = change(db, q, mux)
            db.execute('UPDATE request SET result=? WHERE id=?', (encode(result), reqid))
    if external:
        maintain(db, q['project'], q, mux)
        result = dict(project=q['project'], conversation=q.get('conversation', ''))
        with db:
            db.execute('UPDATE request SET result=? WHERE id=?', (encode(result), reqid))
    return result


def summaries(db):
    result = rows(db, """SELECT c.project, c.id AS conversation, c.name, r.id AS run, r.status, r.settings,
        (SELECT count(*) FROM approval WHERE run=r.id AND answer IS NULL) approvals,
        (SELECT count(*) FROM workspace w JOIN task t ON t.id=w.task JOIN run u ON u.id=t.run
            WHERE u.conversation=c.id AND w.status='review') reviews,
        (SELECT count(*) FROM task WHERE run=r.id) total,
        (SELECT count(*) FROM task WHERE run=r.id AND status='done') done,
        (SELECT time FROM event WHERE conversation=c.id AND kind!='stream' ORDER BY seq DESC LIMIT 1) time,
        (SELECT time FROM event WHERE conversation=c.id AND kind='user' ORDER BY seq DESC LIMIT 1) started
        FROM conversation c LEFT JOIN run r ON r.rowid=(SELECT rowid FROM run WHERE conversation=c.id ORDER BY rowid DESC LIMIT 1)
        WHERE c.archived=0 ORDER BY approvals DESC, reviews DESC, r.status IN ('running','waiting','stopping') DESC,
        time DESC LIMIT 500""")
    for item in result:
        item['status'] = item['status'] or ''
        item['agent'] = (json.loads(item.pop('settings') or '{}').get('main') or {}).get('agent', '')
        run = item.pop('run')
        # Which questions are open, never what they say. A client tells a new one from one it knows by its ID.
        item['asks'] = [dict(id=a['id'], kind=a['kind'],
                             agent=json.loads(a['profile'] or '{}').get('agent') or item['agent'])
                        for a in rows(db, """SELECT a.id,a.kind,t.profile FROM approval a LEFT JOIN task t ON t.id=a.task
                            WHERE a.run=? AND a.answer IS NULL ORDER BY a.rowid""", run)] if item['approvals'] else []
    return result


def home_page(db, before):
    # Includes archived conversations even when they have no overview card.
    events = rows(db, """SELECT e.seq,e.time,e.kind,e.task,e.agent,coalesce(e.state,'') AS state,substr(e.body,1,240) body,
        length(e.body)>240 AS truncated,t.profile,c.project,e.conversation,c.name AS conversationName
        FROM event e JOIN conversation c ON c.id=e.conversation LEFT JOIN task t ON e.task=t.id
        WHERE e.kind!='stream' AND e.seq<? ORDER BY e.seq DESC LIMIT 121""", before)
    page = events[:120]
    for e in page:
        e['agent'] = e['agent'] or json.loads(e.pop('profile') or '{}').get('agent', '')
        e.pop('profile', None)
        e['truncated'] = bool(e['truncated'])
    page.reverse()
    return dict(events=page, homeOlder=len(events) > len(page))


def home_bodies(db, seqs):
    require(isinstance(seqs, list) and 0 < len(seqs) <= 120)
    require(all(type(seq) is int and 0 < seq < 2**63 for seq in seqs))
    events, missing, size = [], [], 0
    with db:
        db.execute('BEGIN')
        for seq in seqs:
            row = db.execute("""SELECT e.seq,e.body,c.project,e.conversation FROM event e
                JOIN conversation c ON c.id=e.conversation WHERE e.seq=? AND e.kind!='stream'""",
                (seq,)).fetchone()
            if not row:
                missing.append(seq)
                continue
            size += len(row['body'].encode())
            if events and size > 512000:
                break
            events.append(dict(row))
    return dict(installed=True, events=events, missing=missing)


def checked_agents(db, key):
    profiles = list(jobs.project_checks(db, key).values())
    # A prior runner may have rejected a compatible recorder. Offer a new
    # connection check, never a needless hook rewrite or unverified models.
    if any(p.get('error') == 'helper' for p in profiles):
        supported = adapters.recorder_agents()
        for p in profiles:
            if p.get('error') == 'helper' and p['agent'] in supported:
                p.update(error='unchecked', active=False, models={})
                p.pop('token', None)
    return profiles


class ProjectDiscovery:
    """Only an explicit project visit starts checks. Polls just collect finished work."""
    def __init__(self):
        self.pool = ThreadPoolExecutor(max_workers=len(adapters.AGENTS))
        self.pending = {}
        self.visited = set()

    def start(self, db, state, mux, *, after_install=None):
        key = state['project']
        if not key:
            return
        first_visit = key not in self.visited
        self.visited.add(key)
        path = next(p['path'] for p in state['projects'] if p['id'] == key)
        checked = {p['agent']: p for p in state['agents']}
        previous = dict(db.execute('SELECT agent,details FROM agent_profile WHERE project=?', (key,)))
        for agent in adapters.AGENTS:
            profile = checked.get(agent, {})
            if agent == after_install or profile.get('active') or (key, agent) in self.pending:
                continue
            # An account-wide hook change invalidates the old profile. Pick
            # that CLI up on the next visit without polling failed checks.
            if profile and not first_visit and not after_install:
                continue
            if after_install and profile and profile.get('error') not in ('hook', 'helper', 'repair', 'unchecked'):
                continue
            if not shutil.which(agent.lower()):
                continue
            # A slow or unavailable CLI must not block the editor or the other agents.
            future = self.pool.submit(adapters.discovery, agent, path, mux[0], automatic=True)
            self.pending[key, agent] = future, previous.get(agent)

    def collect(self, db, q):
        for scope, (future, before) in list(self.pending.items()):
            key, agent = scope
            if q.get('agent') == agent and (q['op'] in ('hook', 'update') or
                                            (q['op'] == 'probe' and q.get('project') == key)):
                # The user's explicit check supersedes this result even if both are identical.
                future.cancel()
                del self.pending[scope]
                continue
            if not future.done():
                continue
            del self.pending[scope]
            details = future.result()
            with db:
                db.execute('BEGIN IMMEDIATE')
                current = db.execute('SELECT details FROM agent_profile WHERE project=? AND agent=?', scope).fetchone()
                if (current[0] if current else None) != before or not adapters.current_checks([details]):
                    continue
                if db.execute('SELECT 1 FROM maintenance WHERE agent=?', (agent,)).fetchone():
                    continue
                db.execute('INSERT OR REPLACE INTO agent_profile VALUES(?,?,?)', (*scope, encode(details)))


def in_use(db):
    return [agent for agent in adapters.AGENTS if db.execute(
        "SELECT 1 FROM agent_profile WHERE agent=? AND instr(details,'\"active\":true')", (agent,)).fetchone()]


def usage(db, conversation):
    """Every agent of this account at once, whichever project or chat spent it."""
    known = {row['agent']: row for row in rows(db, 'SELECT * FROM quota')}
    spent = {}
    scopes = [(name, 'time>=?', now() - length) for name, length in WINDOWS.items()]
    for name, where, value in [('chat', 'conversation=?', conversation), *scopes]:
        for row in db.execute("""SELECT agent,sum(input) AS input,sum(cached) AS cached,sum(output) AS output
                                 FROM spend WHERE """ + where + ' GROUP BY agent', (value,)):
            row = dict(row)
            spent.setdefault(row.pop('agent'), {})[name] = row
    active = in_use(db)
    result = []
    for agent in adapters.AGENTS:
        row = known.get(agent, dict(limits='[]', sampled=0, blocked='{}'))
        if agent in active or agent in spent or row['sampled'] >= now() - WINDOWS['week']:
            held = {model: entry[0] for model, entry in json.loads(row['blocked']).items() if entry[0] > now()}
            result.append(dict(spent.get(agent, {}), agent=agent, limits=json.loads(row['limits']), sampled=row['sampled'],
                               blocked=max(held.values(), default=0), blockedModels=[] if '' in held else sorted(held)))
    return result


class UsageMonitor:
    """Reads the quota of the agents in use while a client is watching. It never sends a prompt."""
    AGE, SETTLED, FORCED = 300, 60, 10

    def __init__(self):
        self.pool = ThreadPoolExecutor(max_workers=len(adapters.AGENTS))
        self.pending = {}
        self.checked = float('-inf')

    def start(self, db, force=False):
        if not force and time.monotonic() - self.checked < 5:
            return
        self.checked = time.monotonic()
        for agent in in_use(db):
            if agent in self.pending or db.execute('SELECT 1 FROM maintenance WHERE agent=?', (agent,)).fetchone():
                continue
            with db:
                db.execute('INSERT OR IGNORE INTO quota(agent) VALUES(?)', (agent,))
                last = db.execute('SELECT max(time) FROM spend WHERE agent=?', (agent,)).fetchone()[0] or 0
                # Look again soon after work has ended, but share one reading between all clients.
                age = self.FORCED if force else self.SETTLED if now() - last >= 5 else self.AGE
                claimed = db.execute('UPDATE quota SET tried=? WHERE agent=? AND (tried<? OR (tried<? AND ?>sampled))',
                                     (now(), agent, now() - (self.FORCED if force else self.AGE), now() - age, last))
            if claimed.rowcount:
                self.pending[agent] = self.pool.submit(adapters.sample, agent)

    def collect(self, db, wait=''):
        """An update needs the CLI to itself, so it waits for a reading of that agent."""
        for agent, future in list(self.pending.items()):
            if future.done() or agent == wait:
                limits = future.result()
                del self.pending[agent]
                if limits:
                    with db:
                        save_limits(db, agent, limits, adapters.exhausted)


def snapshot(db, q):
    key, cid = q.get('project', ''), q.get('conversation', '')
    projects = rows(db, 'SELECT id,name,path,settings,revision FROM project ORDER BY name')
    for p in projects:
        p['settings'] = dict(DEFAULTS, **json.loads(p['settings']))
    selected = next((p for p in projects if p['id'] == key), None)
    if not selected:
        key, cid = '', ''
    state = dict(installed=True, projects=projects, project=key, conversation=cid, summaries=summaries(db),
                 conversations=[], agents=[], tasks=[], approvals=[], events=[], workspaces=[], usage=usage(db, cid),
                 seq=one(db, "SELECT coalesce(max(seq),0) AS seq FROM sqlite_sequence WHERE name='event'")['seq'])
    if q.get('summary'):
        state.update(home_page(db, state['seq'] + 1))
        return state
    if not key:
        return state
    state['agents'] = checked_agents(db, key)
    state['conversations'] = rows(db, """SELECT c.id,c.name,c.archived,c.revision,c.orchestrate,c.profile,
        (SELECT status FROM run WHERE conversation=c.id ORDER BY rowid DESC LIMIT 1) AS status
        FROM conversation c WHERE c.project=? ORDER BY c.archived,
        (SELECT max(seq) FROM event WHERE conversation=c.id) DESC,c.rowid DESC""", key)
    for c in state['conversations']:
        c['profile'] = json.loads(c['profile'] or 'null')
    if q.get('latest'):
        cid = next((c['id'] for c in state['conversations'] if not c['archived']), '')
        state.update(conversation=cid, usage=usage(db, cid))
    if not any(c['id'] == cid for c in state['conversations']):
        state['conversation'] = ''
        return state
    run = db.execute('SELECT id,status,settings,parallel FROM run WHERE conversation=? ORDER BY rowid DESC LIMIT 1', (cid,)).fetchone()
    if not run:
        return state
    state.update(run=run['id'], status=run['status'], target=json.loads(run['settings']).get('target', '.'))
    # A suffix can start halfway through a code block. Send the complete main
    # stream and selected result, and defer other large reports until selected.
    state['tasks'] = rows(db, """SELECT id,coalesce(round,0) AS round,kind,spec,profile,origin,status,error,files,cwd,
                            CASE WHEN status='running' THEN coalesce(crew,0) ELSE 0 END AS crew,
                            CASE WHEN id=? OR (kind IN ('main','propose') AND status='running') OR length(result)<=8192
                                 THEN result ELSE '' END AS result
                            FROM task WHERE run=? ORDER BY rowid""", q.get('task', q.get('resultTask')), run['id'])
    plans = {}
    for t in state['tasks']:
        for field in ('spec', 'profile', 'files', 'origin'):
            t[field] = json.loads(t[field] or 'null')
        if t['kind'] == 'work':
            spec = t['spec']
            plans.setdefault(t['round'], {})[spec['id']] = set(spec['depends'])
            t['access'] = 'read' if jobs.readonly(t['kind'], spec, t['profile']) else 'write'
    state['approvals'] = rows(db, """SELECT id,task,kind,body,revision FROM approval
        WHERE run=? AND answer IS NULL""", run['id'])
    state['workspaces'] = rows(db, """SELECT w.id,w.task,w.path,w.status,w.digest,w.source,w.base FROM workspace w
        JOIN task t ON t.id=w.task JOIN run r ON r.id=t.run WHERE r.conversation=?
        AND (r.id=? OR w.status IN ('review','working','creating'))""", cid, run['id'])
    stages = {step: jobs.plan_stages(plan) for step, plan in plans.items()}
    finished = {(t['round'], t['spec']['id']): t['id'] for t in state['tasks']
                if t['kind'] == 'work' and t['status'] == 'done'}
    waiting = {w['task'] for w in state['workspaces'] if w['status']=='review'}
    approvals = {a['task']: a['kind'] for a in state['approvals']}
    full = run['status'] == 'running' and jobs.at_capacity(db, key, run['parallel'])
    for t in state['tasks']:
        if t['kind'] == 'work':
            t['stage'] = stages[t['round']][t['spec']['id']]
        if t['status'] == 'proposed':
            t['wait'] = 'approval'
        elif t['status'] == 'running' and t['id'] in approvals:
            t['wait'] = approvals[t['id']]
        elif t['status'] == 'queued':
            deps = [(t['round'], dep) for dep in t['spec'].get('depends', [])]
            source = Path(selected['path']) / state['target'] / t['spec'].get('target', '.')
            if any(dep not in finished for dep in deps):
                t['wait'] = 'depends'
            elif any(finished[dep] in waiting for dep in deps):
                t['wait'] = 'review'
            elif full:
                t['wait'] = 'slots'
            elif not jobs.readonly(t['kind'], t['spec'], t['profile']) and busy(db, source):
                t['wait'] = 'writer'
    limit = 0
    before = q.get('before') or state['seq'] + 1
    for e in db.execute("""SELECT e.seq,e.task,e.kind,e.body,e.time,e.agent,e.model,e.state,e.exchange,t.profile FROM event e
                         LEFT JOIN task t ON t.id=e.task WHERE e.conversation=? AND e.kind!='stream'
                         AND e.seq<? ORDER BY e.seq DESC LIMIT 301""", (cid,before)):
        limit += len(e['body'].encode()) + len((e['exchange'] or '').encode())
        if (limit > 512000 and state['events']) or len(state['events']) == 300:
            state['older'] = True
            break
        entry = dict(e)
        profile = json.loads(entry.pop('profile') or '{}')
        # An older entry can name an agent without its model. The task may have moved since.
        source = entry if entry['agent'] else profile
        entry.update(agent=source.get('agent') or '', model=source.get('model') or '')
        entry['state'] = entry['state'] or ''
        entry['exchange'] = json.loads(entry['exchange'] or 'null')
        state['events'].append(entry)
    state['events'].reverse()
    return state


def detail(db, q):
    project, conv = context(db, q)
    path = project['path']
    work = None
    if q.get('workspace'):
        work = one(db, """SELECT w.* FROM workspace w JOIN task t ON w.task=t.id JOIN run r ON t.run=r.id
                          WHERE w.id=? AND r.conversation=?""", q['workspace'], conv['id'])
        git.check_tree(work)
        path = work['path']
    elif q.get('target'):
        path = git.target(path, q['target'])
    if q['op'] == 'file':
        require(not work and not q.get('target'), 'path')
        return git.browse(path, q['name'])
    scope = dict(workspace=q.get('workspace') or '', target=q.get('target') or '')
    if q['op'] == 'diff':
        name = q['name']
        git.inside(path, name, False)
        require(name in git.names(git.status(path)), 'stale')
        if work:
            require(git.digest(git.patch(path, work['base'])) == work['digest'], 'conflict')
        data = git.patch(path, git.head(path), name)
        require(len(data) <= 262144, 'large')
        return dict(file=name, text=data.decode('utf8','replace'), digest=git.digest(data), **scope)
    return dict(git.inspect(path), **scope)


def handle(db, q, mux, cache=None, session_mux=None):
    op = q['op']
    if op == 'folders':
        return project_folders(q)
    if op in ('sessionFolder', 'importSession'):
        require(session_mux, 'mux')
    if op == 'sessionFolder':
        require(set(q) <= {'op', 'id', 'session', 'name'})
        return dict(installed=True, page=0, entries=[], **session_folder(session_mux, q['session'], q['name']))
    if op == 'importSession':
        require(set(q) == {'op', 'id', 'tmux', 'cwd', 'path', 'confirmed'} and q['confirmed'] is True)
        # Recheck the server, session, active pane and both directories before taking the DB lock.
        target = q['tmux']
        live = session_folder(session_mux, target['session'], target['name'])
        require(target == live['tmux'] and q['cwd'] == live['path'] and q['path'] and
                q['path'] in (live['path'], target['root']), 'stale')
    if op == 'references':
        require(set(q) <= {'op', 'project', 'id'})
        project, _ = context(db, q)
        return dict(installed=True, project=project['id'], **git.references(project['path']))
    if op == 'homeOlder':
        before = q.get('before')
        require(type(before) is int and 0 < before < 2**63)
        return dict(installed=True, **home_page(db, before))
    if op == 'homeBody':
        return home_bodies(db, q.get('seqs'))
    if op == 'questions':
        # Nobody is looking at Vibe. This only reads, and leaves the quota and the managers alone.
        with db:
            db.execute('BEGIN')
            return dict(installed=True, projects=rows(db, 'SELECT id,name FROM project'), summaries=summaries(db))
    extra = {}
    if op in ('file', 'diff', 'git'):
        extra = dict(detail=detail(db, q))
    elif op not in ('snapshot', 'usage'):
        try:
            q = dict(q, **mutation(db, q, mux))
        except Problem as exc:
            if op != 'save' or str(exc) != 'changed':
                raise
            extra.update(error='changed')
        if op in ('apply', 'module'):
            # The inspected tree may have changed. Drop the old diff and inspect
            # the original project instead of presenting a now-applied patch.
            project, _ = context(db, q)
            extra['detail'] = git.inspect(project['path'])
        if op == 'save':
            project, _ = context(db, q)
            latest = git.document(project['path'], q['name'])
            if q.get('saved') != latest['revision']:
                extra.update(error='changed')
            extra['detail'] = dict(git.browse(project['path'], Path(q['name']).parent.as_posix()), document=latest)
    recover = {r['project'] for r in active_projects(db)}
    if op in ('register', 'importSession'):
        recover.add(q['project'])
    for key in recover:
        try:
            ensure(db, key, mux)
        except (Problem, subprocess.SubprocessError, OSError):
            if key == q.get('project'):
                extra.update(error='owner')
    with db:
        db.execute('BEGIN')
        state = dict(snapshot(db, q), **extra)
    project = next((p for p in state['projects'] if p['id'] == state['project']), None)
    if project and not q.get('summary'):
        cache = cache if cache is not None else {}
        if cache.get('path') != project['path'] or cache.get('expires', 0) < now() or op in ('module','apply','git','save'):
            path = project['path']
            info = dict(repo=git.repo(path))
            if info['repo']:
                try:
                    info.update(count=len(git.names(git.status(path))), branch=git.text(path, 'branch', '--show-current'))
                except Problem:
                    pass
            cache.update(path=path, expires=now()+5, info=info)
        state['git'] = cache['info']
    return state


def serve(mux, session_mux):
    db = open_store()
    cache = {}
    checks = ProjectDiscovery()
    monitor = UsageMonitor()
    with db:
        # Deleted chats still count towards the last week, but not for longer.
        db.execute('DELETE FROM spend WHERE time<? AND conversation NOT IN (SELECT id FROM conversation)',
                   (now() - WINDOWS['week'],))
    print('\x1e' + encode(dict(installed=True)), flush=True)
    for raw in sys.stdin.buffer:
        receipt = {}
        try:
            require(len(raw) <= 1024 * 1024, 'large')
            q = json.loads(raw)
            if 'id' in q:
                require(isinstance(q['id'], str) and re.fullmatch('[a-f0-9]{32}', q['id']))
                receipt['requestId'] = q['id']
            discover = q.pop('discover', False) is True and 'id' in q
            checks.collect(db, q)
            monitor.collect(db, q.get('agent') if q['op'] == 'update' else '')
            state = handle(db, q, mux, cache, session_mux)
            if state.get('project') and 'agents' in state and not q.get('summary'):
                if discover and q['op'] in ('register', 'importSession', 'snapshot'):
                    checks.start(db, state, mux)
                if q['op'] == 'hook' and q['install'] and state['project'] in checks.visited:
                    checks.start(db, state, mux, after_install=q['agent'])
                state['checkingAgents'] = [agent for key, agent in checks.pending if key == state['project']]
            if 'usage' in state:
                monitor.start(db, q['op'] == 'usage')
                state['checkingUsage'] = sorted(monitor.pending)
            out = encode(dict(state, **receipt))
            require(len(out.encode()) < 4 * 1024 * 1024 - 32, 'large')
        except Exception as error:
            db.rollback()
            code = str(error) if isinstance(error, Problem) else 'invalid'
            if isinstance(error, observer.Problem):
                code = 'stale'
            if isinstance(error, sqlite3.IntegrityError):
                code = 'duplicate'
            out = encode(dict(installed=True, error=code, **receipt))
        print('\x1e' + out, flush=True)
    checks.pool.shutdown(cancel_futures=True)
    monitor.pool.shutdown(cancel_futures=True)


if __name__ == '__main__':
    os.umask(0o077)
    observer.extend_path()
    try:
        if sys.argv[1] == 'manage':
            manage(*sys.argv[2:])
        elif sys.argv[1] == 'worker':
            jobs.worker(*sys.argv[2:])
        elif sys.argv[1] == 'serve':
            serve(json.loads(sys.argv[2]), json.loads(sys.argv[3]))
    except Exception:
        # No tracebacks containing paths, tool parameters or chat in pane history.
        sys.exit(1)
