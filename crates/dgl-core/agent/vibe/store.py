"""Vibe host data. The observer and the clients never open this database."""
import json
import os
from pathlib import Path
import secrets
import sqlite3
import time

ROOT = Path.home() / '.local/share/dgl-vibe/v1'


class Problem(Exception):
    """Only these fixed codes may leave the runner."""


def require(ok, code='invalid'):
    if not ok:
        raise Problem(code)


def uid():
    return secrets.token_hex(16)


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(',', ':'))


def label(value, limit=120):
    require(isinstance(value, str) and 0 < len(value.strip()) <= limit and '\0' not in value)
    return value.strip()


def open_store():
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = ROOT / 'vibe.sqlite'
    require(not ROOT.is_symlink() and not path.is_symlink(), 'storage')
    db = sqlite3.connect(path, timeout=8)
    db.row_factory = sqlite3.Row
    db.execute('PRAGMA foreign_keys=ON')
    db.execute('PRAGMA journal_mode=WAL')
    db.executescript("""
    CREATE TABLE IF NOT EXISTS project(
      id TEXT PRIMARY KEY, name TEXT, path TEXT UNIQUE, settings TEXT,
      revision INTEGER DEFAULT 0, generation TEXT DEFAULT '', server TEXT DEFAULT '',
      heartbeat REAL DEFAULT 0, mux TEXT);
    CREATE TABLE IF NOT EXISTS conversation(
      id TEXT PRIMARY KEY, project TEXT REFERENCES project, name TEXT, orchestrate INTEGER,
      archived INTEGER DEFAULT 0, revision INTEGER DEFAULT 0, sessions TEXT DEFAULT '{}');
    CREATE TABLE IF NOT EXISTS run(
      id TEXT PRIMARY KEY, conversation TEXT REFERENCES conversation ON DELETE CASCADE,
      goal TEXT, settings TEXT, status TEXT, parallel INTEGER DEFAULT 3, round INTEGER DEFAULT 0);
    CREATE UNIQUE INDEX IF NOT EXISTS single_turn ON run(conversation)
      WHERE status IN ('running','waiting','stopping');
    CREATE TABLE IF NOT EXISTS task(
      id TEXT PRIMARY KEY, run TEXT REFERENCES run ON DELETE CASCADE, round INTEGER, kind TEXT,
      spec TEXT, profile TEXT, status TEXT, result TEXT DEFAULT '', provider TEXT DEFAULT '',
      cwd TEXT DEFAULT '', writer INTEGER DEFAULT 1, token TEXT DEFAULT '', heartbeat REAL DEFAULT 0,
      files TEXT DEFAULT '[]', error TEXT DEFAULT '');
    CREATE TABLE IF NOT EXISTS agent_profile(
      project TEXT REFERENCES project, agent TEXT, details TEXT, PRIMARY KEY(project,agent));
    CREATE TABLE IF NOT EXISTS approval(
      id TEXT PRIMARY KEY, run TEXT REFERENCES run ON DELETE CASCADE, task TEXT,
      kind TEXT, body TEXT, answer TEXT, revision INTEGER DEFAULT 0);
    CREATE TABLE IF NOT EXISTS workspace(
      id TEXT PRIMARY KEY, task TEXT UNIQUE REFERENCES task ON DELETE CASCADE,
      source TEXT, path TEXT UNIQUE, base TEXT, digest TEXT DEFAULT '', status TEXT, admin TEXT DEFAULT '');
    CREATE TABLE IF NOT EXISTS event(
      seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation TEXT REFERENCES conversation ON DELETE CASCADE,
      task TEXT, kind TEXT, body TEXT);
    CREATE TABLE IF NOT EXISTS request(id TEXT PRIMARY KEY, fingerprint TEXT, result TEXT);
    CREATE TABLE IF NOT EXISTS maintenance(agent TEXT PRIMARY KEY, token TEXT, started REAL);
    CREATE TABLE IF NOT EXISTS applied(source TEXT PRIMARY KEY, base TEXT, digest TEXT);
    -- One account per CLI on this host. Only percentages, reset times and counts, never who it is.
    CREATE TABLE IF NOT EXISTS quota(
      agent TEXT PRIMARY KEY, limits TEXT DEFAULT '[]', sampled REAL DEFAULT 0, tried REAL DEFAULT 0,
      blocked TEXT DEFAULT '{}');
    CREATE TABLE IF NOT EXISTS spend(
      task TEXT, agent TEXT, model TEXT, conversation TEXT, time REAL,
      input INTEGER, cached INTEGER, output INTEGER, PRIMARY KEY(task,agent,model));
    -- A side question runs beside the work, never in a run of its own. The question is an event.
    CREATE TABLE IF NOT EXISTS aside(
      id TEXT PRIMARY KEY, conversation TEXT REFERENCES conversation ON DELETE CASCADE, question INTEGER,
      profile TEXT, status TEXT DEFAULT 'queued', token TEXT DEFAULT '', heartbeat REAL DEFAULT 0);
    """)
    # All clients may reconnect together after installing a new bundle. The
    # migration runs under the same SQLite writer lock as admission and saves.
    with db:
        db.execute('BEGIN IMMEDIATE')
        for table, column, definition in (('conversation','profile','TEXT'), ('event','time','REAL'),
                                          # Set once a task moved to a fallback agent.
                                          ('event','agent','TEXT'), ('task','origin','TEXT'),
                                          # Agents that the CLI itself runs inside this task right now.
                                          ('task','crew','INTEGER DEFAULT 0'),
                                          # Who takes part in an instruction, report or discussion.
                                          ('event','exchange','TEXT'),
                                          # Known wherever the agent is. Otherwise both follow the task.
                                          ('event','model','TEXT'),
                                          # How a tool ended, 'running' until then. NULL if nobody reported it.
                                          # Whether an added message or a side question has arrived.
                                          ('event','state','TEXT')):
            if column not in {r[1] for r in db.execute('PRAGMA table_info(' + table + ')')}:
                db.execute(f'ALTER TABLE {table} ADD COLUMN {column} {definition}')
        db.execute('CREATE INDEX IF NOT EXISTS event_conversation ON event(conversation, seq)')
        db.execute('CREATE INDEX IF NOT EXISTS task_run ON task(run)')
        db.execute('CREATE INDEX IF NOT EXISTS run_conversation ON run(conversation)')
        db.execute('CREATE INDEX IF NOT EXISTS aside_conversation ON aside(conversation)')
        # A running agent looks for these twice a second, next to thousands of stream marks.
        db.execute("CREATE INDEX IF NOT EXISTS note_queue ON event(conversation) WHERE kind='note' AND state='queued'")
        db.execute('CREATE INDEX IF NOT EXISTS spend_time ON spend(time)')
        db.execute('CREATE INDEX IF NOT EXISTS spend_conversation ON spend(conversation)')
    return db


def one(db, sql, *args):
    row = db.execute(sql, args).fetchone()
    require(row is not None, 'stale')
    return dict(row)


def rows(db, sql, *args):
    return [dict(row) for row in db.execute(sql, args)]


def event(db, conversation, task, kind, body, profile=None, exchange=None, state=None):
    """Without a profile the entry belongs to whoever has the task."""
    profile = profile or {}
    return db.execute('INSERT INTO event(conversation, task, kind, body, time, agent, model, exchange, state) '
                      'VALUES(?,?,?,?,?,?,?,?,?)',
                      (conversation, task, kind, body[:131072], now(), profile.get('agent'), profile.get('model'),
                       encode(exchange) if exchange else None, state)).lastrowid


def close_tools(db, conversation, task, state=None):
    """No tool outlives its agent's turn. Without a report from the CLI nobody knows how it ended."""
    db.execute("UPDATE event SET state=? WHERE conversation=? AND task=? AND state='running'",
               (state, conversation, task))


def notes(db, conversation):
    """What the user added to the latest request, in order. Every request starts with one 'user' event."""
    return rows(db, """SELECT seq,body,state FROM event WHERE conversation=? AND kind='note' AND seq>
                       (SELECT coalesce(max(seq),0) FROM event WHERE conversation=? AND kind='user') ORDER BY seq""",
                conversation, conversation)


def mark_notes(db, conversation, state, *before):
    for note in notes(db, conversation):
        if note['state'] in before:
            db.execute('UPDATE event SET state=? WHERE seq=?', (state, note['seq']))


def approval(db, run, task, kind, body):
    ticket = uid()
    db.execute('INSERT INTO approval(id, run, task, kind, body) VALUES(?,?,?,?,?)',
               (ticket, run, task, kind, encode(body)))
    return ticket


def blocked(db, agent, model):
    """When this account can be tried again, after the provider itself refused it. 0 if it did not."""
    row = db.execute('SELECT blocked FROM quota WHERE agent=?', (agent,)).fetchone()
    until = max((json.loads(row[0]).get(key, [0])[0] for key in ('', model)), default=0) if row else 0
    return until if until > now() else 0


def block(db, agent, model, resets):
    # Never trust a reset that is already over or further away than the longest window.
    until = min(max(resets, now() + 60), now() + 8 * 86400) if resets else now() + 900
    held = json.loads(one(db, 'SELECT blocked FROM quota WHERE agent=?', agent)['blocked'])
    db.execute('UPDATE quota SET blocked=? WHERE agent=?', (encode(dict(held, **{model: [until, now()]})), agent))
    return until


def save_limits(db, agent, limits, spent):
    """A later reading without a spent allowance lifts a block, since providers also reset early."""
    db.execute('INSERT OR IGNORE INTO quota(agent) VALUES(?)', (agent,))
    held = json.loads(one(db, 'SELECT blocked FROM quota WHERE agent=?', agent)['blocked'])
    held = {model: entry for model, entry in held.items() if entry[0] > now() and
            (now() - entry[1] < 60 or spent(limits, model) is not None)}
    db.execute('UPDATE quota SET limits=?,sampled=?,tried=?,blocked=? WHERE agent=?',
               (encode(limits), now(), now(), encode(held), agent))


def save_tokens(db, task, conversation, agent, model, spent):
    db.execute('INSERT OR REPLACE INTO spend VALUES(?,?,?,?,?,?,?,?)',
               (task, agent, model, conversation, now(), spent['input'], spent['cached'], spent['output']))


def overlaps(a, b):
    a, b = Path(a).resolve(), Path(b).resolve()
    return a == b or a in b.parents or b in a.parents


def busy(db, path):
    return any(overlaps(path, row[0]) for row in db.execute(
        "SELECT cwd FROM task WHERE writer=1 AND status='running'"))


def now():
    return time.time()
