use crate::error::{AppError, AppResult};
use crate::store::db::{normalize_path_key, now_unix_ms, Db};
use crate::store::history::frecency_score;
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::Serialize;

const MAX_SEARCH_LIMIT: usize = 500;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DirHit {
    pub path: String,
    pub visit_count: i64,
    pub last_visit: i64,
    pub score: f64,
}

#[derive(Clone)]
pub struct DirStore {
    db: Db,
}

impl DirStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn record_visit(&self, path: &str, now_ms: i64) -> AppResult<()> {
        let Some(display) = clean_display_path(path) else {
            return Ok(());
        };
        let target_key = normalize_path_key(&display);

        self.db.with_conn(|conn| {
            let tx = crate::store::db::immediate_transaction(conn)?;
            let existing = {
                let mut stmt = tx
                    .prepare("SELECT path FROM dirs")
                    .map_err(|e| AppError::Db(e.to_string()))?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|e| AppError::Db(e.to_string()))?;
                let mut found = None;
                for row in rows {
                    let p = row.map_err(|e| AppError::Db(e.to_string()))?;
                    if normalize_path_key(&p) == target_key {
                        found = Some(p);
                        break;
                    }
                }
                found
            };

            if let Some(existing_path) = existing {
                tx.execute(
                    "UPDATE dirs
                     SET visit_count = visit_count + 1,
                         last_visit = MAX(last_visit, ?2)
                     WHERE path = ?1",
                    rusqlite::params![existing_path, now_ms],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            } else {
                tx.execute(
                    "INSERT INTO dirs (path, visit_count, last_visit) VALUES (?1, 1, ?2)",
                    rusqlite::params![display, now_ms],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            }

            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }

    pub fn search(&self, query: &str, limit: usize) -> AppResult<Vec<DirHit>> {
        self.search_at(query, limit, now_unix_ms())
    }

    pub fn search_at(&self, query: &str, limit: usize, now_ms: i64) -> AppResult<Vec<DirHit>> {
        let limit = limit.min(MAX_SEARCH_LIMIT);
        if limit == 0 {
            return Ok(Vec::new());
        }

        let trimmed_query = query.trim();
        let rows = self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT path, visit_count, last_visit FROM dirs")
                .map_err(|e| AppError::Db(e.to_string()))?;
            let mapped = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .map_err(|e| AppError::Db(e.to_string()))?;
            let mut out = Vec::new();
            for item in mapped {
                out.push(item.map_err(|e| AppError::Db(e.to_string()))?);
            }
            Ok(out)
        })?;

        let mut matcher = (!trimmed_query.is_empty()).then(|| Matcher::new(Config::DEFAULT));
        let atom = (!trimmed_query.is_empty()).then(|| {
            Atom::new(
                trimmed_query,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Fuzzy,
                false,
            )
        });
        let mut buf = Vec::new();

        let mut hits = Vec::with_capacity(rows.len());
        for (path, visit_count, last_visit) in rows {
            let mut score = frecency_score(visit_count, last_visit, now_ms);
            if let (Some(m), Some(a)) = (&mut matcher, &atom) {
                let haystack = Utf32Str::new(&path, &mut buf);
                let Some(match_score) = a.score(haystack, m) else {
                    continue;
                };
                score *= match_score as f64;
            }
            hits.push(DirHit {
                path,
                visit_count,
                last_visit,
                score,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.last_visit.cmp(&a.last_visit))
                .then_with(|| a.path.cmp(&b.path))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}

fn clean_display_path(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return None;
    }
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
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::history::DAY_MS;

    #[test]
    fn record_visit_deduplicates_slash_case_and_trailing_slashes_and_preserves_roots() {
        let db = Db::open_in_memory().unwrap();
        let store = DirStore::new(db);
        let now = 10 * DAY_MS;

        store.record_visit("   ", now).unwrap();
        store.record_visit("", now).unwrap();
        store.record_visit(r"L:\aisoft\rustcmd", now - 2_000).unwrap();
        store.record_visit("l:/aisoft/rustcmd/", now - 1_000).unwrap();
        store.record_visit(r"C:\", now - 1_000).unwrap();
        store.record_visit("c:/", now - 500).unwrap();
        store.record_visit("/", now - 1_000).unwrap();

        let hits = store.search_at("", 20, now).unwrap();
        assert_eq!(hits.len(), 3);

        let proj = hits
            .iter()
            .find(|h| h.path.to_lowercase().contains("rustcmd"))
            .unwrap();
        assert_eq!(proj.path, r"L:\aisoft\rustcmd");
        assert_eq!(proj.visit_count, 2);
        assert_eq!(proj.last_visit, now - 1_000);

        let c_root = hits
            .iter()
            .find(|h| h.path.to_lowercase().starts_with("c:"))
            .unwrap();
        assert_eq!(c_root.path, r"C:\");
        assert_eq!(c_root.visit_count, 2);

        let posix_root = hits.iter().find(|h| h.path == "/").unwrap();
        assert_eq!(posix_root.visit_count, 1);
    }

    #[test]
    fn search_fuzzy_matches_case_insensitively_and_respects_limit() {
        let db = Db::open_in_memory().unwrap();
        let store = DirStore::new(db);
        let now = 10 * DAY_MS;

        store.record_visit(r"L:\aisoft\rustcmd", now - 1_000).unwrap();
        store.record_visit(r"L:\aisoft\rustcmd", now - 500).unwrap();
        store.record_visit(r"D:\notes\archive", now - 500).unwrap();

        let hits = store.search_at("RUSTCMD", 10, now).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, r"L:\aisoft\rustcmd");
        assert_eq!(hits[0].visit_count, 2);

        assert!(store.search_at("", 0, now).unwrap().is_empty());
    }
}
