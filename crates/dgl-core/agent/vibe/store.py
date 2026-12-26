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
    """)
    # All clients may reconnect together after installing a new bundle. The
    # migration runs under the same SQLite writer lock as admission and saves.
    with db:
        db.execute('BEGIN IMMEDIATE')
        for table, column, definition in (('conversation','profile','TEXT'), ('event','time','REAL')):
            if column not in {r[1] for r in db.execute('PRAGMA table_info(' + table + ')')}:
                db.execute(f'ALTER TABLE {table} ADD COLUMN {column} {definition}')
        db.execute('CREATE INDEX IF NOT EXISTS event_conversation ON event(conversation, seq)')
        db.execute('CREATE INDEX IF NOT EXISTS task_run ON task(run)')
        db.execute('CREATE INDEX IF NOT EXISTS run_conversation ON run(conversation)')
    return db


def one(db, sql, *args):
    row = db.execute(sql, args).fetchone()
    require(row is not None, 'stale')
    return dict(row)


def rows(db, sql, *args):
    return [dict(row) for row in db.execute(sql, args)]


def event(db, conversation, task, kind, body):
    db.execute('INSERT INTO event(conversation, task, kind, body, time) VALUES(?,?,?,?,?)',
               (conversation, task, kind, body[:131072], now()))


def approval(db, run, task, kind, body):
    ticket = uid()
    db.execute('INSERT INTO approval(id, run, task, kind, body) VALUES(?,?,?,?,?)',
               (ticket, run, task, kind, encode(body)))
    return ticket


def overlaps(a, b):
    a, b = Path(a).resolve(), Path(b).resolve()
    return a == b or a in b.parents or b in a.parents


def busy(db, path):
    return any(overlaps(path, row[0]) for row in db.execute(
        "SELECT cwd FROM task WHERE writer=1 AND status='running'"))


def now():
    return time.time()
