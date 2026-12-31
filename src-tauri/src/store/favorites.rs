use crate::error::{AppError, AppResult};
use crate::store::Db;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub id: Option<i64>,
    pub name: String,
    pub template: String,
    pub description: Option<String>,
    pub tags: Option<String>,
    pub shell: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Clone)]
pub struct FavoritesStore {
    db: Db,
}

fn has_control_char(s: &str, allow_newlines: bool) -> bool {
    s.bytes().any(|b| {
        if allow_newlines && (b == b'\n' || b == b'\r') {
            return false;
        }
        b < 0x20 || b == 0x7f
    })
}

fn normalize_opt_validated(
    value: Option<&str>,
    allow_newlines: bool,
    label: &str,
) -> AppResult<Option<String>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if has_control_char(raw, allow_newlines) {
        return Err(AppError::InvalidInput(format!("{label} 包含非法控制字符")));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

pub fn validate_favorite(item: &Favorite) -> AppResult<Favorite> {
    if has_control_char(&item.name, false) {
        return Err(AppError::InvalidInput("收藏命令名称包含非法控制字符".to_string()));
    }
    let name = item.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::InvalidInput("favorite name cannot be empty".to_string()));
    }
    if item.template.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "favorite template cannot be empty".to_string(),
        ));
    }
    Ok(Favorite {
        id: item.id,
        name,
        template: item.template.clone(),
        description: normalize_opt_validated(item.description.as_deref(), true, "收藏命令说明")?,
        tags: normalize_opt_validated(item.tags.as_deref(), false, "收藏命令标签")?,
        shell: normalize_opt_validated(item.shell.as_deref(), false, "收藏命令 Shell")?,
        sort_order: item.sort_order,
    })
}

impl FavoritesStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn list(&self) -> AppResult<Vec<Favorite>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, template, description, tags, shell, sort_order
                     FROM favorites
                     ORDER BY sort_order ASC, id ASC",
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(Favorite {
                        id: Some(row.get::<_, i64>(0)?),
                        name: row.get::<_, String>(1)?,
                        template: row.get::<_, String>(2)?,
                        description: row.get::<_, Option<String>>(3)?,
                        tags: row.get::<_, Option<String>>(4)?,
                        shell: row.get::<_, Option<String>>(5)?,
                        sort_order: row.get::<_, i64>(6)?,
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

    pub fn upsert(&self, item: Favorite) -> AppResult<Favorite> {
        let valid = validate_favorite(&item)?;
        let name = valid.name;
        let template = valid.template;
        let description = valid.description;
        let tags = valid.tags;
        let shell = valid.shell;
        let sort_order = valid.sort_order;

        self.db.with_conn(|conn| {
            if let Some(id) = item.id {
                let changes = conn
                    .execute(
                        "UPDATE favorites
                         SET name = ?1,
                             template = ?2,
                             description = ?3,
                             tags = ?4,
                             shell = ?5,
                             sort_order = ?6
                         WHERE id = ?7",
                        rusqlite::params![name, template, description, tags, shell, sort_order, id],
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                if changes == 0 {
                    return Err(AppError::NotFound(format!("favorite not found: {id}")));
                }
                Ok(Favorite {
                    id: Some(id),
                    name,
                    template,
                    description,
                    tags,
                    shell,
                    sort_order,
                })
            } else {
                conn.execute(
                    "INSERT INTO favorites (name, template, description, tags, shell, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![name, template, description, tags, shell, sort_order],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                let id = conn.last_insert_rowid();
                Ok(Favorite {
                    id: Some(id),
                    name,
                    template,
                    description,
                    tags,
                    shell,
                    sort_order,
                })
            }
        })
    }

    pub fn delete(&self, id: i64) -> AppResult<()> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM favorites WHERE id = ?1", [id])
                .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppError;

    #[test]
    fn crud_round_trip_and_ordering_by_sort_order_then_id() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = FavoritesStore::new(db);

        assert!(store.list().expect("initial list").is_empty());

        let first = store
            .upsert(Favorite {
                id: None,
                name: "  Deploy prod  ".to_string(),
                template: "deploy --env {{env:prod}}".to_string(),
                description: Some("  Release pipeline  ".to_string()),
                tags: Some("ops, release".to_string()),
                shell: Some("pwsh".to_string()),
                sort_order: 10,
            })
            .expect("insert first");
        assert!(first.id.is_some());
        assert_eq!(first.name, "Deploy prod");
        assert_eq!(first.description.as_deref(), Some("Release pipeline"));

        let second = store
            .upsert(Favorite {
                id: None,
                name: "Git branch".to_string(),
                template: "git checkout -b {{branch:feat/demo}}".to_string(),
                description: Some("   ".to_string()),
                tags: None,
                shell: Some("".to_string()),
                sort_order: 0,
            })
            .expect("insert second");
        assert_eq!(second.description, None);
        assert_eq!(second.shell, None);

        let third = store
            .upsert(Favorite {
                id: None,
                name: "Tail logs".to_string(),
                template: "tail -f app.log".to_string(),
                description: None,
                tags: Some("logs".to_string()),
                shell: None,
                sort_order: 0,
            })
            .expect("insert third");

        let fourth = store
            .upsert(Favorite {
                id: None,
                name: "Top item".to_string(),
                template: "echo top".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: -5,
            })
            .expect("insert fourth");

        let listed = store.list().expect("list after inserts");
        let names: Vec<&str> = listed.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Top item", "Git branch", "Tail logs", "Deploy prod"]);
        assert_eq!(listed[0].id, fourth.id);
        assert_eq!(listed[1].id, second.id);
        assert_eq!(listed[2].id, third.id);
        assert_eq!(listed[3].id, first.id);

        let updated = store
            .upsert(Favorite {
                id: first.id,
                name: "Deploy staging".to_string(),
                template: "deploy --env {{env:staging}}".to_string(),
                description: None,
                tags: Some("ops".to_string()),
                shell: Some("cmd".to_string()),
                sort_order: -10,
            })
            .expect("update first");
        assert_eq!(updated.id, first.id);
        assert_eq!(updated.name, "Deploy staging");
        assert_eq!(updated.description, None);
        assert_eq!(updated.sort_order, -10);

        let after_update = store.list().expect("list after update");
        assert_eq!(after_update.len(), 4);
        assert_eq!(after_update[0], updated);

        store.delete(second.id.unwrap()).expect("delete second");
        let after_delete = store.list().expect("list after delete");
        assert_eq!(after_delete.len(), 3);
        assert!(after_delete.iter().all(|f| f.id != second.id));
    }

    #[test]
    fn rejects_empty_name_or_template() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = FavoritesStore::new(db);

        let existing = store
            .upsert(Favorite {
                id: None,
                name: "Valid".to_string(),
                template: "echo ok".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            })
            .expect("insert valid");

        for bad in [
            Favorite {
                id: None,
                name: "".to_string(),
                template: "echo hi".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            },
            Favorite {
                id: None,
                name: "   \t ".to_string(),
                template: "echo hi".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            },
            Favorite {
                id: None,
                name: "Empty cmd".to_string(),
                template: "".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            },
            Favorite {
                id: None,
                name: "Blank cmd".to_string(),
                template: "  \r\n  ".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            },
            Favorite {
                id: existing.id,
                name: "  ".to_string(),
                template: "echo hi".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            },
        ] {
            let err = store.upsert(bad).expect_err("invalid input must error");
            assert!(
                matches!(err, AppError::InvalidInput(_)),
                "expected InvalidInput, got {err:?}"
            );
        }

        assert_eq!(store.list().expect("list unchanged"), vec![existing]);
    }

    #[test]
    fn update_missing_id_returns_not_found() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let store = FavoritesStore::new(db);

        let err = store
            .upsert(Favorite {
                id: Some(9999),
                name: "Ghost".to_string(),
                template: "echo boo".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 0,
            })
            .expect_err("missing id must fail");
        assert!(
            matches!(err, AppError::NotFound(_)),
            "expected NotFound, got {err:?}"
        );
    }

    #[test]
    fn preserves_leading_space_in_template_and_serde_defaults_sort_order() {
        let parsed: Favorite = serde_json::from_str(
            r#"{"name":"Quiet","template":" echo secret"}"#,
        )
        .expect("deserialize without sortOrder");
        assert_eq!(parsed.id, None);
        assert_eq!(parsed.sort_order, 0);

        let db = Db::open_in_memory().expect("open in-memory db");
        let store = FavoritesStore::new(db);
        let saved = store.upsert(parsed).expect("insert quiet");
        assert_eq!(saved.template, " echo secret");

        let json = serde_json::to_string(&saved).expect("serialize");
        assert!(json.contains("\"sortOrder\":0"));
    }
}
