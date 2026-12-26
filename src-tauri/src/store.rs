//! What BakuDB remembers on this computer. It is separate from every database the user works with.

use bakudb_core::{
    config::Profile,
    error::{Error, Kind, Result},
    manager::now_ms,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

const MIGRATIONS: &[&str] = &[include_str!("../migrations/001_initial.sql")];

pub struct Store(Mutex<Connection>);

fn sql(e: rusqlite::Error) -> Error {
    Error::new(Kind::Internal, format!("BakuDB's own storage reported a problem: {e}"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub profile: Profile,
    pub has_password: bool,
    pub has_ssh_secret: bool,
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub profile_id: String,
    pub database: String,
    pub schema: String,
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedQuery {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub folder: String,
    pub engine: Option<String>,
    pub profile_id: Option<String>,
    pub sql: String,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: i64,
    pub profile_id: Option<String>,
    pub database: String,
    pub sql: String,
    pub ran_at: i64,
    pub duration_ms: f64,
    pub rows: Option<i64>,
    pub affected: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupItem {
    pub id: i64,
    pub profile_id: Option<String>,
    pub profile_name: String,
    pub database: String,
    pub kind: String,
    pub format: String,
    pub content: String,
    pub path: String,
    pub bytes: Option<i64>,
    pub tool: Option<String>,
    pub started_at: i64,
    pub duration_ms: i64,
    pub status: String,
    pub message: Option<String>,
    /// The file is still where it was written.
    pub exists: bool,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path).map_err(sql)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Query texts can contain personal data.
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Self::prepare(c)
    }
    pub fn memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory().map_err(sql)?)
    }

    fn prepare(mut c: Connection) -> Result<Self> {
        c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA secure_delete = ON;")
            .map_err(sql)?;
        let version = c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).map_err(sql)?;
        let version = usize::try_from(version).unwrap_or(usize::MAX);
        if version > MIGRATIONS.len() {
            return Err(Error::unsupported("The local data was written by a newer version of BakuDB. Update BakuDB to open it."));
        }
        for (n, m) in MIGRATIONS.iter().enumerate().skip(version) {
            let t = c.transaction().map_err(sql)?;
            t.execute_batch(m).map_err(sql)?;
            t.pragma_update(None, "user_version", n as i64 + 1).map_err(sql)?;
            t.commit().map_err(sql)?;
        }
        Ok(Self(Mutex::new(c)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn list<T>(&self, q: &str, p: impl rusqlite::Params, f: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>> {
        let c = self.db();
        let mut st = c.prepare_cached(q).map_err(sql)?;
        st.query_map(p, f).and_then(Iterator::collect).map_err(sql)
    }
    fn run(&self, q: &str, p: impl rusqlite::Params) -> Result<usize> {
        self.db().execute(q, p).map_err(sql)
    }

    // ---- state ----

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let text: Option<String> =
            self.db().query_row("SELECT value FROM state WHERE key = ?1", [key], |r| r.get(0)).optional().map_err(sql)?;
        // Something unreadable from an older version is treated as missing.
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }
    pub fn set<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.run(
            "INSERT INTO state (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )
        .map(drop)
    }

    // ---- profiles ----

    pub fn groups(&self) -> Result<Vec<Group>> {
        self.list("SELECT id, name FROM groups ORDER BY name COLLATE NOCASE", [], |r| Ok(Group { id: r.get(0)?, name: r.get(1)? }))
    }
    pub fn save_group(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("Enter a name for the group."));
        }
        let taken = self.list("SELECT id FROM groups WHERE name = ?1 AND id <> ?2", params![name, id], |r| r.get::<_, String>(0))?;
        if !taken.is_empty() {
            return Err(Error::invalid("A group with this name already exists."));
        }
        self.run("INSERT INTO groups (id, name) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET name = excluded.name", params![id, name])
            .map(drop)
    }
    pub fn delete_group(&self, id: &str) -> Result<()> {
        self.run("DELETE FROM groups WHERE id = ?1", [id]).map(drop)
    }

    pub fn profiles(&self) -> Result<Vec<Saved>> {
        self.list(
            "SELECT data, group_id, favorite, has_password, has_ssh_secret, last_used_at FROM profiles ORDER BY name COLLATE NOCASE",
            [],
            |r| {
                let text: String = r.get(0)?;
                let mut p: Profile = serde_json::from_str(&text).unwrap_or_default();
                p.group_id = r.get(1)?;
                p.favorite = r.get(2)?;
                Ok(Saved { profile: p, has_password: r.get(3)?, has_ssh_secret: r.get(4)?, last_used_at: r.get(5)? })
            },
        )
    }
    pub fn profile(&self, id: &str) -> Result<Saved> {
        self.profiles()?
            .into_iter()
            .find(|p| p.profile.id == id)
            .ok_or_else(|| Error::new(Kind::NotFound, "This connection profile does not exist any more."))
    }
    pub fn save_profile(&self, p: &Profile) -> Result<()> {
        let engine = serde_json::to_value(p.engine)?;
        self.run(
            "INSERT INTO profiles (id, name, engine, group_id, favorite, data, created_at) VALUES (?1, ?2, ?3, (SELECT id FROM groups WHERE id = ?4), ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, engine = excluded.engine, group_id = excluded.group_id, favorite = excluded.favorite, data = excluded.data",
            params![p.id, p.name, engine.as_str(), p.group_id, p.favorite, serde_json::to_string(p)?, now_ms() as i64],
        )
        .map(drop)
    }
    pub fn set_secrets(&self, id: &str, password: Option<bool>, ssh: Option<bool>) -> Result<()> {
        self.run(
            "UPDATE profiles SET has_password = coalesce(?2, has_password), has_ssh_secret = coalesce(?3, has_ssh_secret) WHERE id = ?1",
            params![id, password, ssh],
        )
        .map(drop)
    }
    pub fn touch(&self, id: &str) -> Result<()> {
        self.run("UPDATE profiles SET last_used_at = ?2 WHERE id = ?1", params![id, now_ms() as i64]).map(drop)
    }
    pub fn delete_profile(&self, id: &str) -> Result<()> {
        self.run("DELETE FROM profiles WHERE id = ?1", [id]).map(drop)
    }

    pub fn favorites(&self) -> Result<Vec<Favorite>> {
        self.list("SELECT profile_id, database, schema, kind, name FROM favorites ORDER BY name", [], |r| {
            Ok(Favorite { profile_id: r.get(0)?, database: r.get(1)?, schema: r.get(2)?, kind: r.get(3)?, name: r.get(4)? })
        })
    }
    pub fn set_favorite(&self, f: &Favorite, on: bool) -> Result<()> {
        let q = if on {
            "INSERT OR IGNORE INTO favorites (profile_id, database, schema, kind, name) SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM profiles WHERE id = ?1)"
        } else {
            "DELETE FROM favorites WHERE profile_id = ?1 AND database = ?2 AND schema = ?3 AND kind = ?4 AND name = ?5"
        };
        self.run(q, params![f.profile_id, f.database, f.schema, f.kind, f.name]).map(drop)
    }

    // ---- queries ----

    pub fn saved_queries(&self) -> Result<Vec<SavedQuery>> {
        self.list("SELECT id, name, folder, engine, profile_id, sql, updated_at FROM saved_queries ORDER BY folder COLLATE NOCASE, name COLLATE NOCASE", [], |r| {
            Ok(SavedQuery { id: r.get(0)?, name: r.get(1)?, folder: r.get(2)?, engine: r.get(3)?, profile_id: r.get(4)?, sql: r.get(5)?, updated_at: r.get(6)? })
        })
    }
    pub fn save_query(&self, q: &SavedQuery) -> Result<()> {
        if q.name.trim().is_empty() {
            return Err(Error::invalid("Enter a name for the query."));
        }
        self.run(
            "INSERT INTO saved_queries (id, name, folder, engine, profile_id, sql, updated_at) VALUES (?1, ?2, ?3, ?4, (SELECT id FROM profiles WHERE id = ?5), ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, folder = excluded.folder, engine = excluded.engine, profile_id = excluded.profile_id, sql = excluded.sql, updated_at = excluded.updated_at",
            params![q.id, q.name.trim(), q.folder.trim(), q.engine, q.profile_id, q.sql, now_ms() as i64],
        )
        .map(drop)
    }
    pub fn delete_query(&self, id: &str) -> Result<()> {
        self.run("DELETE FROM saved_queries WHERE id = ?1", [id]).map(drop)
    }

    pub fn add_history(&self, h: &HistoryItem) -> Result<()> {
        self.run(
            "INSERT INTO history (profile_id, database, sql, ran_at, duration_ms, rows, affected, error) VALUES ((SELECT id FROM profiles WHERE id = ?1), ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![h.profile_id, h.database, h.sql, h.ran_at, h.duration_ms, h.rows, h.affected, h.error],
        )
        .map(drop)
    }
    pub fn history(&self, profile: Option<&str>, text: &str, before: Option<i64>, limit: usize) -> Result<Vec<HistoryItem>> {
        self.list(
            "SELECT id, profile_id, database, sql, ran_at, duration_ms, rows, affected, error FROM history
             WHERE (?1 IS NULL OR profile_id = ?1) AND (?2 = '' OR instr(lower(sql), lower(?2)) > 0) AND (?3 IS NULL OR id < ?3) ORDER BY id DESC LIMIT ?4",
            params![profile, text, before, limit.min(500) as i64],
            |r| {
                Ok(HistoryItem {
                    id: r.get(0)?,
                    profile_id: r.get(1)?,
                    database: r.get(2)?,
                    sql: r.get(3)?,
                    ran_at: r.get(4)?,
                    duration_ms: r.get(5)?,
                    rows: r.get(6)?,
                    affected: r.get(7)?,
                    error: r.get(8)?,
                })
            },
        )
    }
    pub fn delete_history(&self, id: Option<i64>) -> Result<()> {
        self.run("DELETE FROM history WHERE ?1 IS NULL OR id = ?1", [id]).map(drop)
    }
    /// Applies the limits of the settings.
    pub fn trim(&self, history_days: u32, history_max: u32, sample_days: u32) -> Result<()> {
        let day = 86_400_000i64;
        let now = now_ms() as i64;
        self.run(
            "DELETE FROM history WHERE ran_at < ?1 OR id <= (SELECT id FROM history ORDER BY id DESC LIMIT 1 OFFSET ?2)",
            params![now - i64::from(history_days) * day, history_max],
        )?;
        self.run("DELETE FROM samples WHERE at < ?1", [now - i64::from(sample_days) * day]).map(drop)
    }

    // ---- diagrams, backups, samples ----

    pub fn diagram(&self, profile: &str, database: &str, schema: &str) -> Result<Option<serde_json::Value>> {
        let r = self.list(
            "SELECT data FROM diagrams WHERE profile_id = ?1 AND database = ?2 AND schema = ?3",
            [profile, database, schema],
            |r| r.get::<_, String>(0),
        )?;
        Ok(r.first().and_then(|t| serde_json::from_str(t).ok()))
    }
    pub fn diagrams(&self) -> Result<Vec<(String, String, String)>> {
        self.list("SELECT profile_id, database, schema FROM diagrams ORDER BY updated_at DESC", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
    }
    pub fn save_diagram(&self, profile: &str, database: &str, schema: &str, data: &serde_json::Value) -> Result<()> {
        self.run(
            "INSERT INTO diagrams (profile_id, database, schema, data, updated_at) SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM profiles WHERE id = ?1)
             ON CONFLICT DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at",
            params![profile, database, schema, data.to_string(), now_ms() as i64],
        )
        .map(drop)
    }

    pub fn add_backup(&self, b: &BackupItem) -> Result<()> {
        self.run(
            "INSERT INTO backups (profile_id, profile_name, database, kind, format, content, path, bytes, tool, started_at, duration_ms, status, message)
             VALUES ((SELECT id FROM profiles WHERE id = ?1), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![b.profile_id, b.profile_name, b.database, b.kind, b.format, b.content, b.path, b.bytes, b.tool, b.started_at, b.duration_ms, b.status, b.message],
        )
        .map(drop)
    }
    pub fn backups(&self) -> Result<Vec<BackupItem>> {
        self.list(
            "SELECT id, profile_id, profile_name, database, kind, format, content, path, bytes, tool, started_at, duration_ms, status, message FROM backups ORDER BY id DESC LIMIT 500",
            [],
            |r| {
                let path: String = r.get(7)?;
                Ok(BackupItem {
                    id: r.get(0)?,
                    profile_id: r.get(1)?,
                    profile_name: r.get(2)?,
                    database: r.get(3)?,
                    kind: r.get(4)?,
                    format: r.get(5)?,
                    content: r.get(6)?,
                    exists: Path::new(&path).exists(),
                    path,
                    bytes: r.get(8)?,
                    tool: r.get(9)?,
                    started_at: r.get(10)?,
                    duration_ms: r.get(11)?,
                    status: r.get(12)?,
                    message: r.get(13)?,
                })
            },
        )
    }
    pub fn delete_backup_entry(&self, id: i64) -> Result<()> {
        self.run("DELETE FROM backups WHERE id = ?1", [id]).map(drop)
    }

    pub fn add_samples(&self, profile: &str, at: i64, values: &[(&str, f64)]) -> Result<()> {
        let mut c = self.db();
        let t = c.transaction().map_err(sql)?;
        for (k, v) in values {
            t.execute("INSERT OR IGNORE INTO samples (profile_id, at, key, value) SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM profiles WHERE id = ?1)", params![profile, at, k, v])
                .map_err(sql)?;
        }
        t.commit().map_err(sql)
    }
    /// At most about 500 points per value. Longer periods are averaged.
    pub fn samples(&self, profile: &str, since: i64) -> Result<Vec<(i64, String, f64)>> {
        let step = ((now_ms() as i64 - since) / 500).max(1);
        self.list(
            "SELECT at / ?3 * ?3, key, avg(value) FROM samples WHERE profile_id = ?1 AND at >= ?2 GROUP BY key, at / ?3 ORDER BY 1",
            params![profile, since, step],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_profile() -> Store {
        let s = Store::memory().unwrap();
        s.save_profile(&Profile { id: "p".into(), name: "Shop".into(), ..Default::default() }).unwrap();
        s
    }

    #[test]
    fn migrations_run_once_and_refuse_newer_files() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.sqlite");
        Store::open(&f).unwrap().save_group("g", "Work").unwrap();
        let s = Store::open(&f).unwrap();
        assert_eq!(s.groups().unwrap().len(), 1);
        drop(s);
        Connection::open(&f).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(Store::open(&f).is_err());
    }

    #[test]
    fn deleting_a_profile_removes_what_belongs_to_it() {
        let s = with_profile();
        s.save_group("g", "Work").unwrap();
        assert!(s.save_group("h", "work").is_err());
        s.save_profile(&Profile { group_id: Some("g".into()), ..s.profile("p").unwrap().profile }).unwrap();
        let fav = Favorite { profile_id: "p".into(), database: "d".into(), schema: "s".into(), kind: "table".into(), name: "t".into() };
        s.set_favorite(&fav, true).unwrap();
        s.set_favorite(&fav, true).unwrap();
        s.add_history(&HistoryItem { profile_id: Some("p".into()), sql: "select 1".into(), ran_at: now_ms() as i64, ..Default::default() })
            .unwrap();
        s.save_diagram("p", "d", "s", &serde_json::json!({ "x": 1 })).unwrap();
        s.save_query(&SavedQuery {
            id: "q".into(),
            name: "All".into(),
            folder: "".into(),
            engine: None,
            profile_id: Some("p".into()),
            sql: "x".into(),
            updated_at: 0,
        })
        .unwrap();
        s.delete_group("g").unwrap();
        assert_eq!(s.profile("p").unwrap().profile.group_id, None);
        assert_eq!(s.favorites().unwrap(), [fav]);
        s.delete_profile("p").unwrap();
        assert!(s.favorites().unwrap().is_empty() && s.history(None, "", None, 10).unwrap().is_empty() && s.diagrams().unwrap().is_empty());
        assert_eq!(s.saved_queries().unwrap()[0].profile_id, None, "saved queries stay");
    }

    #[test]
    fn history_is_searched_and_trimmed() {
        let s = with_profile();
        for n in 0..10 {
            s.add_history(&HistoryItem { sql: format!("SELECT {n}"), ran_at: now_ms() as i64, ..Default::default() }).unwrap();
        }
        s.add_history(&HistoryItem { sql: "old".into(), ran_at: 5, ..Default::default() }).unwrap();
        assert_eq!(s.history(None, "select 7", None, 10).unwrap().len(), 1);
        s.trim(30, 4, 1).unwrap();
        let left = s.history(None, "", None, 10).unwrap();
        assert_eq!(left.len(), 3, "the newest four, of which one was too old");
        assert_eq!(s.history(None, "", Some(left[0].id), 10).unwrap().len(), 2);
        s.delete_history(None).unwrap();
        assert!(s.history(None, "", None, 10).unwrap().is_empty());
    }

    #[test]
    fn samples_are_averaged() {
        let s = with_profile();
        let now = now_ms() as i64;
        for n in 0..2000 {
            s.add_samples("p", now - n * 1000, &[("c", 2.0)]).unwrap();
        }
        let l = s.samples("p", now - 2_000_000).unwrap();
        assert!(l.len() <= 502 && l.iter().all(|x| x.2 == 2.0), "{}", l.len());
    }
}
