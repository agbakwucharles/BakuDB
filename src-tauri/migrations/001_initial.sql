CREATE TABLE groups (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 100)
) STRICT;

-- `data` holds the profile as JSON. It never contains passwords or key material.
CREATE TABLE profiles (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) > 0),
  engine TEXT NOT NULL,
  group_id TEXT REFERENCES groups (id) ON DELETE SET NULL,
  favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1)),
  data TEXT NOT NULL CHECK (json_valid(data)),
  has_password INTEGER NOT NULL DEFAULT 0,
  has_ssh_secret INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER
) STRICT;
CREATE INDEX profiles_group ON profiles (group_id);

CREATE TABLE favorites (
  profile_id TEXT NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  schema TEXT NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (profile_id, database, schema, kind, name)
) STRICT, WITHOUT ROWID;

CREATE TABLE saved_queries (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) > 0),
  folder TEXT NOT NULL DEFAULT '',
  engine TEXT,
  profile_id TEXT REFERENCES profiles (id) ON DELETE SET NULL,
  sql TEXT NOT NULL,
  updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX saved_queries_profile ON saved_queries (profile_id);

CREATE TABLE history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profile_id TEXT REFERENCES profiles (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  sql TEXT NOT NULL,
  ran_at INTEGER NOT NULL,
  duration_ms REAL NOT NULL,
  rows INTEGER,
  affected INTEGER,
  error TEXT
) STRICT;
CREATE INDEX history_time ON history (ran_at);
CREATE INDEX history_profile ON history (profile_id, ran_at);

CREATE TABLE diagrams (
  profile_id TEXT NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  schema TEXT NOT NULL,
  data TEXT NOT NULL CHECK (json_valid(data)),
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (profile_id, database, schema)
) STRICT, WITHOUT ROWID;

CREATE TABLE backups (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profile_id TEXT REFERENCES profiles (id) ON DELETE SET NULL,
  profile_name TEXT NOT NULL,
  database TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('backup', 'restore')),
  format TEXT NOT NULL,
  content TEXT NOT NULL,
  path TEXT NOT NULL,
  bytes INTEGER,
  tool TEXT,
  started_at INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('done', 'partial', 'failed', 'cancelled')),
  message TEXT
) STRICT;
CREATE INDEX backups_profile ON backups (profile_id);

CREATE TABLE samples (
  profile_id TEXT NOT NULL REFERENCES profiles (id) ON DELETE CASCADE,
  at INTEGER NOT NULL,
  key TEXT NOT NULL,
  value REAL NOT NULL,
  PRIMARY KEY (profile_id, key, at)
) STRICT, WITHOUT ROWID;
CREATE INDEX samples_time ON samples (at);

-- Settings, window layout, and the last import and export options
CREATE TABLE state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL CHECK (json_valid(value))
) STRICT, WITHOUT ROWID;
