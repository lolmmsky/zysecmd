use crate::error::{AppError, AppResult};
use crate::store::Db;
use rusqlite::OptionalExtension;
use serde::Serialize;

pub const LAST_SESSION_KEY: &str = "__last_session__";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSummary {
    pub name: String,
    pub updated_at: i64,
}

#[derive(Clone)]
pub struct LayoutsStore {
    db: Db,
}

impl LayoutsStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn save(&self, name: &str, json: &str, now_ms: i64) -> AppResult<()> {
        if name.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(AppError::InvalidInput(
                "layout name contains illegal control characters".to_string(),
            ));
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::InvalidInput(
                "layout name cannot be empty".to_string(),
            ));
        }
        serde_json::from_str::<serde_json::Value>(json)
            .map_err(|e| AppError::InvalidInput(format!("invalid layout json: {e}")))?;

        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO layouts (name, json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET
                   json = excluded.json,
                   updated_at = excluded.updated_at",
                rusqlite::params![name, json, now_ms],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }

    pub fn load(&self, name: &str) -> AppResult<Option<String>> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(None);
        }
        self.db.with_conn(|conn| {
            conn.query_row("SELECT json FROM layouts WHERE name = ?1", [name], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| AppError::Db(e.to_string()))
        })
    }

    pub fn list(&self) -> AppResult<Vec<LayoutSummary>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT name, updated_at
                     FROM layouts
                     WHERE name != ?1
                     ORDER BY updated_at DESC, name ASC",
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            let rows = stmt
                .query_map([LAST_SESSION_KEY], |row| {
                    Ok(LayoutSummary {
                        name: row.get::<_, String>(0)?,
                        updated_at: row.get::<_, i64>(1)?,
                    })
                })
                .map_err(|e| AppError::Db(e.to_string()))?;

            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| AppError::Db(e.to_string()))?);
            }
            Ok(out)
        })
    }

    pub fn delete(&self, name: &str) -> AppResult<()> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(());
        }
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM layouts WHERE name = ?1", [name])
                .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_list_excludes_last_session_and_orders_correctly() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = LayoutsStore::new(db);

        assert!(store.list().expect("initial list").is_empty());
        assert_eq!(store.load("missing").expect("load missing"), None);

        store
            .save(LAST_SESSION_KEY, r#"{"version":1,"tabs":[],"activeTabIndex":0}"#, 9999)
            .expect("save last session");
        store
            .save("beta", r#"{"version":1,"tabs":[]}"#, 2000)
            .expect("save beta");
        store
            .save("alpha", r#"{"version":1,"tabs":[]}"#, 2000)
            .expect("save alpha");
        store
            .save("  newest  ", r#"{"version":1,"tabs":[1]}"#, 3000)
            .expect("save newest");

        assert_eq!(
            store.load(LAST_SESSION_KEY).expect("load last session").as_deref(),
            Some(r#"{"version":1,"tabs":[],"activeTabIndex":0}"#)
        );
        assert_eq!(
            store.load("newest").expect("load newest").as_deref(),
            Some(r#"{"version":1,"tabs":[1]}"#)
        );

        let listed = store.list().expect("list layouts");
        assert_eq!(
            listed,
            vec![
                LayoutSummary {
                    name: "newest".to_string(),
                    updated_at: 3000,
                },
                LayoutSummary {
                    name: "alpha".to_string(),
                    updated_at: 2000,
                },
                LayoutSummary {
                    name: "beta".to_string(),
                    updated_at: 2000,
                },
            ]
        );
    }

    #[test]
    fn save_overwrites_existing_layout_and_delete_removes_it() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = LayoutsStore::new(db);

        store
            .save("dev", r#"{"version":1,"tabs":["old"]}"#, 1000)
            .expect("save initial");
        store
            .save("dev", r#"{"version":1,"tabs":["new"]}"#, 5000)
            .expect("overwrite");

        assert_eq!(
            store.load("dev").expect("load overwritten").as_deref(),
            Some(r#"{"version":1,"tabs":["new"]}"#)
        );
        let listed = store.list().expect("list after overwrite");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].updated_at, 5000);

        store.delete("dev").expect("delete dev");
        assert_eq!(store.load("dev").expect("load deleted"), None);
        assert!(store.list().expect("list after delete").is_empty());

        // Deleting a non-existent entry is a no-op.
        store.delete("nonexistent").expect("delete missing");
    }

    #[test]
    fn save_rejects_blank_name_and_invalid_json_with_invalid_input() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = LayoutsStore::new(db);

        let err_empty = store.save("", r#"{}"#, 1).expect_err("empty name");
        assert!(matches!(err_empty, AppError::InvalidInput(_)));

        let err_ws = store.save("   \t\n ", r#"{}"#, 1).expect_err("whitespace name");
        assert!(matches!(err_ws, AppError::InvalidInput(_)));

        let err_json = store.save("bad", "{not json", 1).expect_err("invalid json");
        assert!(matches!(err_json, AppError::InvalidInput(_)));

        let err_blank_json = store.save("bad2", "   ", 1).expect_err("blank json");
        assert!(matches!(err_blank_json, AppError::InvalidInput(_)));
    }
}
