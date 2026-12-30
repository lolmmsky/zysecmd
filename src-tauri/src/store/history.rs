use crate::error::{AppError, AppResult};
use crate::store::db::{normalize_path_key, now_unix_ms, Db};
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use regex::Regex;
use serde::Serialize;

pub const DEFAULT_IGNORE_PATTERNS: &[&str] = &["(?i)password=", "(?i)token=", "(?i)\\s-p\\s+\\S+"];

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;
pub const WEEK_MS: i64 = 7 * DAY_MS;

const MAX_SEARCH_LIMIT: usize = 500;

pub fn frecency_score(count: i64, last_used_ms: i64, now_ms: i64) -> f64 {
    let count = count.max(0) as f64;
    let age_ms = now_ms.saturating_sub(last_used_ms).max(0);
    let weight = if age_ms < HOUR_MS {
        4.0
    } else if age_ms < DAY_MS {
        2.0
    } else if age_ms < WEEK_MS {
        0.5
    } else {
        0.25
    };
    count * weight
}

pub struct PrivacyFilter {
    ignore_leading_space: bool,
    patterns: Vec<Regex>,
}

impl PrivacyFilter {
    pub fn new(ignore_leading_space: bool, patterns: &[String]) -> AppResult<Self> {
        let compiled = patterns
            .iter()
            .map(|p| {
                Regex::new(p).map_err(|e| AppError::Config(format!("invalid ignore pattern '{p}': {e}")))
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            ignore_leading_space,
            patterns: compiled,
        })
    }

    pub fn default_filter() -> Self {
        let patterns = DEFAULT_IGNORE_PATTERNS
            .iter()
            .map(|p| Regex::new(p).expect("default ignore pattern must be valid regex"))
            .collect();
        Self {
            ignore_leading_space: true,
            patterns,
        }
    }

    pub fn should_ignore(&self, raw_cmd: &str) -> bool {
        let without_eol = raw_cmd.trim_end_matches(['\r', '\n']);
        let trimmed = without_eol.trim();
        if trimmed.is_empty() {
            return true;
        }
        if self.ignore_leading_space && without_eol.chars().next().is_some_and(char::is_whitespace) {
            return true;
        }
        let candidate = without_eol.trim_end();
        self.patterns.iter().any(|re| re.is_match(candidate))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryHit {
    pub command: String,
    pub run_count: i64,
    pub fail_count: i64,
    pub last_used: i64,
    pub last_cwd: Option<String>,
    pub score: f64,
}

#[derive(Clone)]
pub struct HistoryStore {
    db: Db,
}

impl HistoryStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_run(
        &self,
        command: &str,
        cwd: Option<&str>,
        shell: &str,
        exit_code: Option<i32>,
        started_at_ms: i64,
        duration_ms: Option<i64>,
        filter: &PrivacyFilter,
    ) -> AppResult<bool> {
        if filter.should_ignore(command) {
            return Ok(false);
        }

        let clean_cmd = command.trim_end_matches(['\r', '\n']).trim();
        let clean_cwd = cwd.map(str::trim).filter(|s| !s.is_empty());
        let is_fail = i64::from(matches!(exit_code, Some(c) if c != 0));

        self.db.with_conn(|conn| {
            let tx = conn.transaction().map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute(
                "INSERT INTO command_runs (command, cwd, shell, exit_code, started_at, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![clean_cmd, clean_cwd, shell, exit_code, started_at_ms, duration_ms],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute(
                "INSERT INTO commands (command, run_count, fail_count, last_used, last_cwd)
                 VALUES (?1, 1, ?2, ?3, ?4)
                 ON CONFLICT(command) DO UPDATE SET
                   run_count = run_count + 1,
                   fail_count = fail_count + excluded.fail_count,
                   last_used = MAX(last_used, excluded.last_used),
                   last_cwd = CASE
                     WHEN excluded.last_used >= last_used AND excluded.last_cwd IS NOT NULL
                       THEN excluded.last_cwd
                     ELSE last_cwd
                   END",
                rusqlite::params![clean_cmd, is_fail, started_at_ms, clean_cwd],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(true)
        })
    }

    pub fn search(
        &self,
        query: &str,
        cwd: Option<&str>,
        limit: usize,
    ) -> AppResult<Vec<HistoryHit>> {
        self.search_at(query, cwd, limit, now_unix_ms())
    }

    pub fn search_at(
        &self,
        query: &str,
        cwd: Option<&str>,
        limit: usize,
        now_ms: i64,
    ) -> AppResult<Vec<HistoryHit>> {
        let limit = limit.min(MAX_SEARCH_LIMIT);
        if limit == 0 {
            return Ok(Vec::new());
        }

        let cwd_key = cwd.map(normalize_path_key).filter(|s| !s.is_empty());
        let trimmed_query = query.trim();

        let rows = self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT command, run_count, fail_count, last_used, last_cwd FROM commands")
                .map_err(|e| AppError::Db(e.to_string()))?;
            let mapped = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<String>>(4)?,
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
        for (command, run_count, fail_count, last_used, last_cwd) in rows {
            let mut score = frecency_score(run_count, last_used, now_ms);
            if let (Some(target), Some(last)) = (&cwd_key, &last_cwd) {
                if normalize_path_key(last) == *target {
                    score *= 1.5;
                }
            }
            if run_count > 0 && (fail_count as f64 / run_count as f64) > 0.5 {
                score *= 0.5;
            }

            if let (Some(m), Some(a)) = (&mut matcher, &atom) {
                let haystack = Utf32Str::new(&command, &mut buf);
                let Some(match_score) = a.score(haystack, m) else {
                    continue;
                };
                score *= match_score as f64;
            }

            hits.push(HistoryHit {
                command,
                run_count,
                fail_count,
                last_used,
                last_cwd,
                score,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.last_used.cmp(&a.last_used))
                .then_with(|| a.command.cmp(&b.command))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    pub fn delete(&self, command: &str) -> AppResult<()> {
        self.db.with_conn(|conn| {
            let tx = conn.transaction().map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute("DELETE FROM commands WHERE command = ?1", [command])
                .map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute("DELETE FROM command_runs WHERE command = ?1", [command])
                .map_err(|e| AppError::Db(e.to_string()))?;
            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }

    pub fn clear(&self) -> AppResult<()> {
        self.db.with_conn(|conn| {
            let tx = conn.transaction().map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute("DELETE FROM commands", [])
                .map_err(|e| AppError::Db(e.to_string()))?;
            tx.execute("DELETE FROM command_runs", [])
                .map_err(|e| AppError::Db(e.to_string()))?;
            tx.commit().map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }

    pub fn prune(&self, retention_days: u32, now_ms: i64) -> AppResult<usize> {
        let retention_ms = (retention_days as i64).saturating_mul(DAY_MS);
        let cutoff = now_ms.saturating_sub(retention_ms);
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM command_runs WHERE started_at < ?1", [cutoff])
                .map_err(|e| AppError::Db(e.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f64, b: f64) {
        assert!(
            (a - b).abs() < 1e-6,
            "expected {a} to approximately equal {b}"
        );
    }

    fn count_rows(db: &Db, table: &str) -> i64 {
        let sql = match table {
            "command_runs" => "SELECT COUNT(*) FROM command_runs",
            "commands" => "SELECT COUNT(*) FROM commands",
            _ => panic!("unexpected table {table}"),
        };
        db.with_conn(|conn| {
            conn.query_row(sql, [], |row| row.get(0))
                .map_err(|e| AppError::Db(e.to_string()))
        })
        .expect("count rows")
    }

    #[test]
    fn frecency_score_buckets_and_boundaries() {
        let now = 100 * DAY_MS;

        // Inside each bucket
        approx_eq(frecency_score(3, now - 30 * 60_000, now), 12.0);
        approx_eq(frecency_score(3, now - 2 * HOUR_MS, now), 6.0);
        approx_eq(frecency_score(3, now - 3 * DAY_MS, now), 1.5);
        approx_eq(frecency_score(3, now - 30 * DAY_MS, now), 0.75);

        // Exact boundaries: <1h -> 4.0, ==1h -> 2.0; <1d -> 2.0, ==1d -> 0.5; <1w -> 0.5, ==1w -> 0.25
        approx_eq(frecency_score(2, now - (HOUR_MS - 1), now), 8.0);
        approx_eq(frecency_score(2, now - HOUR_MS, now), 4.0);
        approx_eq(frecency_score(2, now - (DAY_MS - 1), now), 4.0);
        approx_eq(frecency_score(2, now - DAY_MS, now), 1.0);
        approx_eq(frecency_score(2, now - (WEEK_MS - 1), now), 1.0);
        approx_eq(frecency_score(2, now - WEEK_MS, now), 0.5);

        // Future timestamp clamps age to 0; negative count clamps to 0
        approx_eq(frecency_score(2, now + 5 * HOUR_MS, now), 8.0);
        approx_eq(frecency_score(-5, now - 1000, now), 0.0);
    }

    #[test]
    fn privacy_filter_ignores_sensitive_and_leading_space_commands() {
        let filter = PrivacyFilter::default_filter();

        assert!(filter.should_ignore(" echo hi"));
        assert!(filter.should_ignore("\techo hi"));
        assert!(filter.should_ignore("curl -H token=abc"));
        assert!(filter.should_ignore("set PASSWORD=123"));
        assert!(filter.should_ignore("mysql -u root -p secret"));
        assert!(filter.should_ignore("   \r\n"));
        assert!(filter.should_ignore(""));

        assert!(!filter.should_ignore("cargo test\r\n"));
        assert!(!filter.should_ignore("git log -p"));

        let allow_leading = PrivacyFilter::new(false, &[]).expect("valid empty patterns");
        assert!(!allow_leading.should_ignore(" echo hi"));
        assert!(allow_leading.should_ignore("   \r\n"));

        let default_patterns: Vec<String> = DEFAULT_IGNORE_PATTERNS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let allow_leading_default =
            PrivacyFilter::new(false, &default_patterns).expect("valid default patterns");
        assert!(allow_leading_default.should_ignore(" -p secret"));

        let invalid = PrivacyFilter::new(true, &["[unclosed".to_string()]);
        assert!(matches!(invalid, Err(AppError::Config(_))));
    }

    #[test]
    fn same_cwd_boost_matches_case_insensitively_and_normalized_slashes() {
        let db = Db::open_in_memory().unwrap();
        let store = HistoryStore::new(db);
        let filter = PrivacyFilter::default_filter();
        let now = 10 * DAY_MS;

        assert!(store
            .record_run(
                "cargo build",
                Some(r"L:\aisoft\rustcmd"),
                "cmd",
                Some(0),
                now - 10_000,
                Some(120),
                &filter
            )
            .unwrap());
        assert!(store
            .record_run(
                "npm test",
                Some(r"D:\other\project"),
                "cmd",
                Some(0),
                now - 10_000,
                Some(120),
                &filter
            )
            .unwrap());

        let hits = store
            .search_at("", Some("l:/aisoft/rustcmd/"), 10, now)
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].command, "cargo build");
        approx_eq(hits[0].score, 4.0 * 1.5);
        assert_eq!(hits[1].command, "npm test");
        approx_eq(hits[1].score, 4.0);
    }

    #[test]
    fn failure_penalty_applies_only_above_half_and_ignores_none_exit_code() {
        let db = Db::open_in_memory().unwrap();
        let store = HistoryStore::new(db);
        let filter = PrivacyFilter::default_filter();
        let now = 10 * DAY_MS;

        // 2 fails out of 3 -> 0.666 > 0.5 -> penalized (3 * 4 * 0.5 = 6.0)
        for code in [Some(1), Some(2), Some(0)] {
            store
                .record_run("flaky", None, "pwsh", code, now - 5_000, Some(50), &filter)
                .unwrap();
        }
        // 1 fail out of 2 -> exactly 0.5 -> NOT penalized (2 * 4 = 8.0)
        for code in [Some(1), Some(0)] {
            store
                .record_run("half", None, "pwsh", code, now - 5_000, Some(50), &filter)
                .unwrap();
        }
        // 1 fail + 1 None -> 1 / 2 = 0.5 -> NOT penalized (2 * 4 = 8.0)
        for code in [Some(1), None] {
            store
                .record_run("unknown", None, "cmd", code, now - 5_000, None, &filter)
                .unwrap();
        }

        let hits = store.search_at("", None, 10, now).unwrap();
        let by_cmd = |name: &str| hits.iter().find(|h| h.command == name).unwrap();

        assert_eq!(by_cmd("flaky").fail_count, 2);
        approx_eq(by_cmd("flaky").score, 6.0);

        assert_eq!(by_cmd("half").fail_count, 1);
        approx_eq(by_cmd("half").score, 8.0);

        assert_eq!(by_cmd("unknown").fail_count, 1);
        approx_eq(by_cmd("unknown").score, 8.0);
    }

    #[test]
    fn empty_query_uses_frecency_and_fuzzy_query_multiplies_nucleo_score() {
        let db = Db::open_in_memory().unwrap();
        let store = HistoryStore::new(db);
        let filter = PrivacyFilter::default_filter();
        let now = 30 * DAY_MS;

        // Higher frecency command that does NOT match fuzzy query "CTEST"
        for i in 0..5 {
            store
                .record_run("git status", None, "pwsh", Some(0), now - 1000 - i, None, &filter)
                .unwrap();
        }
        // Strong consecutive match (1 run)
        store
            .record_run("cargo test", None, "pwsh", Some(0), now - 2000, None, &filter)
            .unwrap();
        // Spread-out match (1 run)
        store
            .record_run(
                "compile_tool_extra_slow_task",
                None,
                "pwsh",
                Some(0),
                now - 2000,
                None,
                &filter,
            )
            .unwrap();

        let empty_hits = store.search_at("", None, 10, now).unwrap();
        assert_eq!(empty_hits[0].command, "git status");

        let fuzzy_hits = store.search_at("CTEST", None, 10, now).unwrap();
        assert!(!fuzzy_hits.iter().any(|h| h.command == "git status"));
        assert_eq!(fuzzy_hits.len(), 2);
        assert_eq!(fuzzy_hits[0].command, "cargo test");
        assert!(fuzzy_hits[0].score > fuzzy_hits[1].score);

        // Recording a second run doubles frecency and therefore doubles the combined fuzzy score
        let single_score = fuzzy_hits[0].score;
        store
            .record_run("cargo test", None, "pwsh", Some(0), now - 1500, None, &filter)
            .unwrap();
        let doubled_hits = store.search_at("CTEST", None, 10, now).unwrap();
        approx_eq(doubled_hits[0].score, single_score * 2.0);

        // Limit 0 returns empty
        assert!(store.search_at("", None, 0, now).unwrap().is_empty());
    }

    #[test]
    fn record_trims_crlf_and_delete_clear_prune_behave_as_specified() {
        let db = Db::open_in_memory().unwrap();
        let store = HistoryStore::new(db.clone());
        let filter = PrivacyFilter::default_filter();
        let now = 400 * DAY_MS;

        // Ignored command is not written
        assert!(!store
            .record_run(" secret", None, "cmd", None, now, None, &filter)
            .unwrap());
        assert_eq!(count_rows(&db, "command_runs"), 0);
        assert_eq!(count_rows(&db, "commands"), 0);

        // Old run (200 days ago) and recent run (10 days ago)
        assert!(store
            .record_run("cargo test\r\n", None, "cmd", Some(0), now - 200 * DAY_MS, None, &filter)
            .unwrap());
        assert!(store
            .record_run("cargo test", None, "cmd", Some(0), now - 10 * DAY_MS, None, &filter)
            .unwrap());
        assert!(store
            .record_run("git status", None, "cmd", Some(0), now - 200 * DAY_MS, None, &filter)
            .unwrap());

        assert_eq!(count_rows(&db, "command_runs"), 3);
        assert_eq!(count_rows(&db, "commands"), 2);

        // Prune 180 days: removes 2 old command_runs, keeps all commands aggregates
        let pruned = store.prune(180, now).unwrap();
        assert_eq!(pruned, 2);
        assert_eq!(count_rows(&db, "command_runs"), 1);
        assert_eq!(count_rows(&db, "commands"), 2);

        // Very large retention_days must not overflow
        assert_eq!(store.prune(u32::MAX, now).unwrap(), 0);

        // Delete removes from both tables
        store.delete("cargo test").unwrap();
        assert_eq!(count_rows(&db, "command_runs"), 0);
        assert_eq!(count_rows(&db, "commands"), 1);

        // Clear empties both tables
        store
            .record_run("dir", None, "cmd", None, now, None, &filter)
            .unwrap();
        store.clear().unwrap();
        assert_eq!(count_rows(&db, "command_runs"), 0);
        assert_eq!(count_rows(&db, "commands"), 0);
    }
}
