use crate::error::{AppError, AppResult};
use parking_lot::Mutex;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS command_runs (
  id          INTEGER PRIMARY KEY,
  command     TEXT    NOT NULL,
  cwd         TEXT,
  shell       TEXT    NOT NULL,
  exit_code   INTEGER,
  started_at  INTEGER NOT NULL,
  duration_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_runs_started ON command_runs(started_at);

CREATE TABLE IF NOT EXISTS commands (
  command     TEXT    PRIMARY KEY,
  run_count   INTEGER NOT NULL,
  fail_count  INTEGER NOT NULL,
  last_used   INTEGER NOT NULL,
  last_cwd    TEXT
);

CREATE TABLE IF NOT EXISTS dirs (
  path        TEXT    PRIMARY KEY,
  visit_count INTEGER NOT NULL,
  last_visit  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS favorites (
  id          INTEGER PRIMARY KEY,
  name        TEXT    NOT NULL,
  template    TEXT    NOT NULL,
  description TEXT,
  tags        TEXT,
  shell       TEXT,
  sort_order  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS dir_favorites (
  id         INTEGER PRIMARY KEY,
  name       TEXT    NOT NULL,
  path       TEXT    NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS layouts (
  name        TEXT    PRIMARY KEY,
  json        TEXT    NOT NULL,
  updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ssh_hosts (
  id                INTEGER PRIMARY KEY,
  name              TEXT    NOT NULL,
  host              TEXT    NOT NULL,
  port              INTEGER NOT NULL DEFAULT 22,
  user              TEXT,
  identity_file     TEXT,
  proxy_jump        TEXT,
  extra_args        TEXT,
  group_name        TEXT,
  tags              TEXT,
  notes             TEXT,
  last_connected_at INTEGER,
  sort_order        INTEGER NOT NULL DEFAULT 0,
  has_password      INTEGER NOT NULL DEFAULT 0
);
"#;

#[derive(Clone)]
pub struct Db {
    inner: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path).map_err(|e| AppError::Db(e.to_string()))?;
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| AppError::Db(e.to_string()))?;
        migrate(&conn)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory().map_err(|e| AppError::Db(e.to_string()))?;
        conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")
            .map_err(|e| AppError::Db(e.to_string()))?;
        migrate(&conn)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> AppResult<T>) -> AppResult<T> {
        let mut conn = self.inner.lock();
        f(&mut conn)
    }
}

pub fn immediate_transaction(conn: &mut Connection) -> AppResult<Transaction<'_>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| AppError::Db(e.to_string()))
}

fn migrate(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|e| AppError::Db(e.to_string()))?;
    ensure_column(
        conn,
        "ssh_hosts",
        "has_password",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> AppResult<()> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| AppError::Db(e.to_string()))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| AppError::Db(e.to_string()))?;
    let mut exists = false;
    for col in cols {
        if col.map_err(|e| AppError::Db(e.to_string()))? == column {
            exists = true;
            break;
        }
    }
    if !exists {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )
        .map_err(|e| AppError::Db(e.to_string()))?;
    }
    Ok(())
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn normalize_path_key(path: &str) -> String {
    let raw = path.trim().replace('\\', "/");
    let mut s = String::with_capacity(raw.len());
    let mut prev_slash = false;
    for ch in raw.chars() {
        if ch == '/' {
            if !prev_slash {
                s.push('/');
                prev_slash = true;
            }
        } else {
            s.push(ch);
            prev_slash = false;
        }
    }
    while s.ends_with('/') {
        let is_posix_root = s.len() == 1;
        let bytes = s.as_bytes();
        let is_win_drive_root =
            s.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if is_posix_root || is_win_drive_root {
            break;
        }
        s.pop();
    }
    let bytes = s.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s.push('/');
    }
    let is_win_drive = s.len() >= 3
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.as_bytes()[1] == b':'
        && s.as_bytes()[2] == b'/';
    if is_win_drive || cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_path_key_handles_slashes_case_and_roots() {
        assert_eq!(normalize_path_key(r"L:\aisoft\rustcmd"), "l:/aisoft/rustcmd");
        assert_eq!(normalize_path_key("l:/aisoft/rustcmd/"), "l:/aisoft/rustcmd");
        assert_eq!(normalize_path_key("l:/aisoft/rustcmd///"), "l:/aisoft/rustcmd");
        assert_eq!(normalize_path_key(r"L:\aisoft\\rustcmd"), "l:/aisoft/rustcmd");
        assert_eq!(normalize_path_key(r"C:\"), "c:/");
        assert_eq!(normalize_path_key("C:"), "c:/");
        assert_eq!(normalize_path_key("C:///"), "c:/");
        assert_eq!(normalize_path_key("/"), "/");
        assert_eq!(normalize_path_key("///"), "/");
        #[cfg(not(windows))]
        assert_ne!(normalize_path_key("/Home/User"), normalize_path_key("/home/user"));
    }

    #[test]
    fn open_in_memory_creates_all_tables_and_index() {
        let db = Db::open_in_memory().expect("in-memory db should open");
        let names: Vec<String> = db
            .with_conn(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT name FROM sqlite_master WHERE type IN ('table', 'index') ORDER BY name",
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|e| AppError::Db(e.to_string()))?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r.map_err(|e| AppError::Db(e.to_string()))?);
                }
                Ok(out)
            })
            .expect("query sqlite_master");

        for expected in [
            "command_runs",
            "idx_runs_started",
            "commands",
            "dirs",
            "dir_favorites",
            "favorites",
            "layouts",
            "ssh_hosts",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "missing schema object {expected} in {names:?}"
            );
        }
    }

    #[test]
    fn open_creates_parent_dirs_and_enables_wal() {
        let base_dir = std::env::temp_dir().join(format!(
            "zysecmd-db-test-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        let db_path = base_dir.join("nested").join("data.db");

        {
            let db = Db::open(&db_path).expect("file db should open");
            assert!(db_path.exists());
            let journal_mode: String = db
                .with_conn(|conn| {
                    conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))
                        .map_err(|e| AppError::Db(e.to_string()))
                })
                .expect("query journal_mode");
            assert_eq!(journal_mode.to_lowercase(), "wal");
        }

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn migrate_adds_has_password_column_to_legacy_ssh_hosts_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE ssh_hosts (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                host TEXT NOT NULL,
                port INTEGER NOT NULL DEFAULT 22,
                user TEXT,
                identity_file TEXT,
                proxy_jump TEXT,
                extra_args TEXT,
                group_name TEXT,
                tags TEXT,
                notes TEXT,
                last_connected_at INTEGER,
                sort_order INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO ssh_hosts (name, host, port) VALUES ('Legacy', '10.0.0.1', 22);",
        )
        .unwrap();

        migrate(&conn).unwrap();
        // Running migrate twice must be idempotent.
        migrate(&conn).unwrap();

        let has_pw: i64 = conn
            .query_row(
                "SELECT has_password FROM ssh_hosts WHERE name = 'Legacy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(has_pw, 0);
    }
}
