use crate::error::{AppError, AppResult};
use crate::store::db::{normalize_path_key, Db};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirFavorite {
    pub id: Option<i64>,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone)]
pub struct DirFavoritesStore {
    db: Db,
}

pub(crate) fn clean_favorite_path(raw: &str) -> AppResult<String> {
    let safe = crate::fs_browse::validate_safe_local_path(raw)?;
    let mut s = safe.to_string();
    while s.ends_with('/') || s.ends_with('\\') {
        let is_single_root = s.len() == 1;
        let bytes = s.as_bytes();
        let is_win_drive_root =
            s.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if is_single_root || is_win_drive_root {
            break;
        }
        s.pop();
    }
    let bytes = s.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s.push('\\');
    }
    crate::fs_browse::validate_safe_local_path(&s)?;
    Ok(s)
}

pub(crate) fn derive_dir_name(cleaned_path: &str) -> String {
    let trimmed = cleaned_path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return cleaned_path.to_string();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{trimmed}\\");
    }
    trimmed
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(cleaned_path)
        .to_string()
}

pub(crate) fn resolve_dir_favorite_name(
    raw_name: Option<&str>,
    cleaned_path: &str,
) -> AppResult<String> {
    if let Some(raw) = raw_name {
        if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(AppError::InvalidInput("收藏目录名称包含非法控制字符".to_string()));
        }
    }
    Ok(match raw_name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => name.to_string(),
        None => derive_dir_name(cleaned_path),
    })
}

fn find_by_normalized_key(
    conn: &rusqlite::Connection,
    target_key: &str,
) -> AppResult<Option<(i64, String, i64)>> {
    let mut stmt = conn
        .prepare("SELECT id, path, created_at FROM dir_favorites")
        .map_err(|e| AppError::Db(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| AppError::Db(e.to_string()))?;
    for row in rows {
        let (id, path, created_at) = row.map_err(|e| AppError::Db(e.to_string()))?;
        if normalize_path_key(&path) == target_key {
            return Ok(Some((id, path, created_at)));
        }
    }
    Ok(None)
}

impl DirFavoritesStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn list(&self) -> AppResult<Vec<DirFavorite>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, path, sort_order, created_at
                     FROM dir_favorites
                     ORDER BY sort_order ASC, id ASC",
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(DirFavorite {
                        id: Some(row.get(0)?),
                        name: row.get(1)?,
                        path: row.get(2)?,
                        sort_order: row.get(3)?,
                        created_at: row.get(4)?,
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

    pub fn upsert(&self, item: DirFavorite, now_ms: i64) -> AppResult<DirFavorite> {
        let cleaned_path = clean_favorite_path(&item.path)?;
        let name = resolve_dir_favorite_name(Some(&item.name), &cleaned_path)?;
        let sort_order = item.sort_order;
        let target_key = normalize_path_key(&cleaned_path);

        self.db.with_conn(|conn| {
            let tx = crate::store::db::immediate_transaction(conn)?;

            let result = if let Some(id) = item.id {
                if let Some((other_id, _, _)) = find_by_normalized_key(&tx, &target_key)? {
                    if other_id != id {
                        return Err(AppError::InvalidInput(
                            "该目录路径已存在于收藏列表中".to_string(),
                        ));
                    }
                }
                let changes = tx
                    .execute(
                        "UPDATE dir_favorites
                         SET name = ?1, path = ?2, sort_order = ?3
                         WHERE id = ?4",
                        rusqlite::params![name, cleaned_path, sort_order, id],
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                if changes == 0 {
                    return Err(AppError::NotFound(format!("dir favorite not found: {id}")));
                }
                let created_at: i64 = tx
                    .query_row(
                        "SELECT created_at FROM dir_favorites WHERE id = ?1",
                        [id],
                        |row| row.get(0),
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                DirFavorite {
                    id: Some(id),
                    name,
                    path: cleaned_path,
                    sort_order,
                    created_at,
                }
            } else if let Some((existing_id, existing_path, existing_created_at)) =
                find_by_normalized_key(&tx, &target_key)?
            {
                tx.execute(
                    "UPDATE dir_favorites
                     SET name = ?1, sort_order = ?2
                     WHERE id = ?3",
                    rusqlite::params![name, sort_order, existing_id],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                DirFavorite {
                    id: Some(existing_id),
                    name,
                    path: existing_path,
                    sort_order,
                    created_at: existing_created_at,
                }
            } else {
                tx.execute(
                    "INSERT INTO dir_favorites (name, path, sort_order, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![name, cleaned_path, sort_order, now_ms],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                let id = tx.last_insert_rowid();
                DirFavorite {
                    id: Some(id),
                    name,
                    path: cleaned_path,
                    sort_order,
                    created_at: now_ms,
                }
            };

            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(result)
        })
    }

    pub fn toggle(
        &self,
        path: &str,
        name: Option<&str>,
        now_ms: i64,
    ) -> AppResult<Option<DirFavorite>> {
        let cleaned_path = clean_favorite_path(path)?;
        let resolved_name = resolve_dir_favorite_name(name, &cleaned_path)?;
        let target_key = normalize_path_key(&cleaned_path);

        self.db.with_conn(|conn| {
            let tx = crate::store::db::immediate_transaction(conn)?;
            let result = if let Some((existing_id, _, _)) =
                find_by_normalized_key(&tx, &target_key)?
            {
                tx.execute("DELETE FROM dir_favorites WHERE id = ?1", [existing_id])
                    .map_err(|e| AppError::Db(e.to_string()))?;
                None
            } else {
                tx.execute(
                    "INSERT INTO dir_favorites (name, path, sort_order, created_at)
                     VALUES (?1, ?2, 0, ?3)",
                    rusqlite::params![resolved_name, cleaned_path, now_ms],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                let id = tx.last_insert_rowid();
                Some(DirFavorite {
                    id: Some(id),
                    name: resolved_name,
                    path: cleaned_path,
                    sort_order: 0,
                    created_at: now_ms,
                })
            };
            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(result)
        })
    }

    pub fn delete(&self, id: i64) -> AppResult<()> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM dir_favorites WHERE id = ?1", [id])
                .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_store() -> DirFavoritesStore {
        DirFavoritesStore::new(Db::open_in_memory().unwrap())
    }

    #[test]
    fn crud_round_trip_and_ordering_by_sort_order_then_id() {
        let store = new_store();
        let a = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "B".to_string(),
                    path: r"D:\beta\".to_string(),
                    sort_order: 10,
                    created_at: 0,
                },
                100,
            )
            .unwrap();
        let b = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "A".to_string(),
                    path: r"C:\alpha".to_string(),
                    sort_order: 5,
                    created_at: 0,
                },
                200,
            )
            .unwrap();
        let c = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "A2".to_string(),
                    path: r"E:\gamma".to_string(),
                    sort_order: 5,
                    created_at: 0,
                },
                300,
            )
            .unwrap();

        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].id, b.id);
        assert_eq!(listed[1].id, c.id);
        assert_eq!(listed[2].id, a.id);
        assert_eq!(listed[2].path, r"D:\beta");

        let renamed = store
            .upsert(
                DirFavorite {
                    id: a.id,
                    name: "Beta Renamed".to_string(),
                    path: r"D:\beta".to_string(),
                    sort_order: 1,
                    created_at: 9999,
                },
                400,
            )
            .unwrap();
        assert_eq!(renamed.created_at, 100);
        assert_eq!(store.list().unwrap()[0].name, "Beta Renamed");

        store.delete(b.id.unwrap()).unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
    }

    #[test]
    fn auto_names_from_basename_and_preserves_roots() {
        let store = new_store();
        let proj = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "   ".to_string(),
                    path: r"L:\aisoft\rustcmd\".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                1,
            )
            .unwrap();
        assert_eq!(proj.name, "rustcmd");
        assert_eq!(proj.path, r"L:\aisoft\rustcmd");

        let win_root = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "".to_string(),
                    path: r"C:\".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                2,
            )
            .unwrap();
        assert_eq!(win_root.name, r"C:\");
        assert_eq!(win_root.path, r"C:\");

        let posix_root = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "".to_string(),
                    path: "/".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                3,
            )
            .unwrap();
        assert_eq!(posix_root.name, "/");
        assert_eq!(posix_root.path, "/");

        let bare_drive = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "C盘".to_string(),
                    path: "C:".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                4,
            )
            .unwrap();
        assert_eq!(bare_drive.id, win_root.id);
        assert_eq!(bare_drive.path, r"C:\");
        assert_eq!(bare_drive.name, "C盘");
    }

    #[test]
    fn deduplicates_case_and_slash_on_insert_and_rejects_collision_on_update() {
        let store = new_store();
        let first = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "Proj".to_string(),
                    path: r"L:\aisoft\rustcmd".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                10,
            )
            .unwrap();

        let dup = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "Proj Updated".to_string(),
                    path: "l:/aisoft/rustcmd/".to_string(),
                    sort_order: 3,
                    created_at: 0,
                },
                20,
            )
            .unwrap();
        assert_eq!(dup.id, first.id);
        assert_eq!(dup.path, r"L:\aisoft\rustcmd");
        assert_eq!(dup.name, "Proj Updated");
        assert_eq!(dup.sort_order, 3);
        assert_eq!(dup.created_at, 10);
        assert_eq!(store.list().unwrap().len(), 1);

        let second = store
            .upsert(
                DirFavorite {
                    id: None,
                    name: "Other".to_string(),
                    path: r"D:\other".to_string(),
                    sort_order: 0,
                    created_at: 0,
                },
                30,
            )
            .unwrap();

        let collision = store.upsert(
            DirFavorite {
                id: second.id,
                name: "Collision".to_string(),
                path: "l:/aisoft/rustcmd".to_string(),
                sort_order: 0,
                created_at: 0,
            },
            40,
        );
        assert!(matches!(collision, Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn update_missing_id_returns_not_found() {
        let store = new_store();
        let err = store.upsert(
            DirFavorite {
                id: Some(999),
                name: "Ghost".to_string(),
                path: r"C:\ghost".to_string(),
                sort_order: 0,
                created_at: 0,
            },
            1,
        );
        assert!(matches!(err, Err(AppError::NotFound(_))));
    }

    #[test]
    fn toggle_adds_and_removes_by_normalized_path() {
        let store = new_store();
        let added = store.toggle(r"L:\aisoft\rustcmd", None, 100).unwrap();
        assert!(added.is_some());
        assert_eq!(added.unwrap().name, "rustcmd");
        assert_eq!(store.list().unwrap().len(), 1);

        let removed = store.toggle("l:/aisoft/rustcmd/", None, 200).unwrap();
        assert!(removed.is_none());
        assert!(store.list().unwrap().is_empty());

        let custom = store
            .toggle(r"D:\work\app", Some("主力项目"), 300)
            .unwrap()
            .unwrap();
        assert_eq!(custom.name, "主力项目");
    }

    #[test]
    fn rejects_empty_and_control_char_paths() {
        let store = new_store();
        for bad in ["", "   ", "C:\\bad\npath", "C:\\bad\x00path", "C:\\bad\x1bdir"] {
            assert!(matches!(
                store.toggle(bad, None, 1),
                Err(AppError::InvalidInput(_))
            ));
            assert!(matches!(
                store.upsert(
                    DirFavorite {
                        id: None,
                        name: "bad".to_string(),
                        path: bad.to_string(),
                        sort_order: 0,
                        created_at: 0,
                    },
                    1,
                ),
                Err(AppError::InvalidInput(_))
            ));
        }
    }
}
