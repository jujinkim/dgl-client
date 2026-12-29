-- Compatible with the original v1 store. New columns are added under a writer lock.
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
-- Optional v1 timing data. Older runners may still insert tasks without these rows.
CREATE TABLE IF NOT EXISTS run_timing(
  run TEXT PRIMARY KEY REFERENCES run ON DELETE CASCADE, userSeq INTEGER, ended REAL);
CREATE TABLE IF NOT EXISTS task_timing(
  task TEXT PRIMARY KEY REFERENCES task ON DELETE CASCADE, created REAL, started REAL,
  finished REAL, reason TEXT, since REAL, waits TEXT DEFAULT '{}', admitMs REAL, spans TEXT);
