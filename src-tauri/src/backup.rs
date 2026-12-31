use crate::config::{validate_config, AppConfig};
use crate::error::{AppError, AppResult};
use crate::fs_browse::validate_safe_local_path;
use crate::shell::ShellProfile;
use crate::store::dir_favorites::{clean_favorite_path, resolve_dir_favorite_name};
use crate::store::favorites::validate_favorite;
use crate::store::{
    normalize_path_key, validate_ssh_host, Db, DirFavorite, DirFavoritesStore, Favorite,
    FavoritesStore, SshHost, SshHostsStore, LAST_SESSION_KEY,
};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const BACKUP_SCHEMA_VERSION: u32 = 1;
pub const MAX_BACKUP_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupLayout {
    pub name: String,
    pub json: String,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackupBundle {
    pub version: u32,
    pub exported_at: i64,
    #[serde(default)]
    pub app_version: String,
    pub config: AppConfig,
    #[serde(default)]
    pub favorites: Vec<Favorite>,
    #[serde(default)]
    pub dir_favorites: Vec<DirFavorite>,
    #[serde(default)]
    pub layouts: Vec<BackupLayout>,
    #[serde(default)]
    pub ssh_hosts: Vec<SshHost>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupImportMode {
    Merge,
    Replace,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupImportReport {
    pub config_applied: bool,
    pub favorites_count: usize,
    pub dir_favorites_count: usize,
    pub layouts_count: usize,
    pub ssh_hosts_count: usize,
    pub hotkey_warning: Option<String>,
}

/// Exports non-sensitive configuration and user collections to a versioned JSON bundle.
/// Command history and SSH private key file contents are intentionally excluded.
pub fn export_backup(db: &Db, config: &AppConfig, now_ms: i64) -> AppResult<String> {
    let favorites = FavoritesStore::new(db.clone()).list()?;
    let dir_favorites = DirFavoritesStore::new(db.clone()).list()?;
    let mut ssh_hosts = SshHostsStore::new(db.clone()).list()?;
    for host in &mut ssh_hosts {
        // Never export saved-password metadata or secrets in plaintext backups.
        host.has_password = false;
    }
    let layouts = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT name, json, updated_at
                 FROM layouts
                 WHERE name != ?1
                 ORDER BY updated_at DESC, name ASC",
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
        let rows = stmt
            .query_map([LAST_SESSION_KEY], |row| {
                Ok(BackupLayout {
                    name: row.get(0)?,
                    json: row.get(1)?,
                    updated_at: row.get(2)?,
                })
            })
            .map_err(|e| AppError::Db(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| AppError::Db(e.to_string()))?);
        }
        Ok(out)
    })?;

    let bundle = BackupBundle {
        version: BACKUP_SCHEMA_VERSION,
        exported_at: now_ms,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        config: config.clone(),
        favorites,
        dir_favorites,
        layouts,
        ssh_hosts,
    };

    serde_json::to_string_pretty(&bundle)
        .map_err(|e| AppError::Serialization(format!("序列化备份 JSON 失败: {e}")))
}

fn has_control_char(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Parses and validates an imported backup bundle before any database or config writes occur.
/// Local shell `profiles` are always preserved so cross-machine backups stay runnable.
pub fn prepare_and_validate_backup(
    json: &str,
    local_profiles: Vec<ShellProfile>,
) -> AppResult<(BackupBundle, AppConfig)> {
    if json.len() > MAX_BACKUP_BYTES {
        return Err(AppError::InvalidInput(
            "备份文件过大（最大支持 5 MB）".to_string(),
        ));
    }

    let mut bundle: BackupBundle = serde_json::from_str(json)
        .map_err(|e| AppError::InvalidInput(format!("备份 JSON 格式无效: {e}")))?;

    if bundle.version != BACKUP_SCHEMA_VERSION {
        return Err(AppError::InvalidInput(format!(
            "不支持的备份版本: {}（当前支持版本 {}）",
            bundle.version, BACKUP_SCHEMA_VERSION
        )));
    }

    let next_cfg = AppConfig {
        general: bundle.config.general.clone(),
        appearance: bundle.config.appearance.clone(),
        history: bundle.config.history.clone(),
        profiles: local_profiles,
        keybindings: bundle.config.keybindings.clone(),
        custom_themes: bundle.config.custom_themes.clone(),
    };
    let _ = validate_config(&next_cfg)?;

    let mut validated_favs = Vec::with_capacity(bundle.favorites.len());
    for fav in &bundle.favorites {
        validated_favs.push(validate_favorite(fav)?);
    }
    bundle.favorites = validated_favs;

    for df in &mut bundle.dir_favorites {
        let cleaned_path = clean_favorite_path(&df.path)?;
        validate_safe_local_path(&cleaned_path)?;
        let name = resolve_dir_favorite_name(Some(&df.name), &cleaned_path)?;
        df.path = cleaned_path;
        df.name = name;
    }

    for layout in &mut bundle.layouts {
        if has_control_char(&layout.name) {
            return Err(AppError::InvalidInput("备份中的启动配置名称包含非法控制字符".to_string()));
        }
        let name = layout.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::InvalidInput("备份中的启动配置名称不能为空".to_string()));
        }
        if name == LAST_SESSION_KEY {
            return Err(AppError::InvalidInput(
                "备份中的启动配置不能覆盖内部会话键 __last_session__".to_string(),
            ));
        }
        serde_json::from_str::<serde_json::Value>(&layout.json)
            .map_err(|e| AppError::InvalidInput(format!("启动配置 '{name}' JSON 无效: {e}")))?;
        layout.name = name;
    }

    let mut validated_ssh = Vec::with_capacity(bundle.ssh_hosts.len());
    for host in &bundle.ssh_hosts {
        let mut valid = validate_ssh_host(host)?;
        valid.has_password = false;
        validated_ssh.push(valid);
    }
    bundle.ssh_hosts = validated_ssh;

    Ok((bundle, next_cfg))
}

type FavoriteMergeKey = (String, String, String);
type SshMergeKey = (String, String, u16, String, String, String, String);

fn favorite_merge_key(fav: &Favorite) -> FavoriteMergeKey {
    (
        fav.name.trim().to_string(),
        fav.template.clone(),
        fav.shell.as_deref().unwrap_or("").to_lowercase(),
    )
}

fn ssh_merge_key(host: &SshHost) -> SshMergeKey {
    (
        host.name.to_lowercase(),
        host.host.to_lowercase(),
        host.port,
        host.user.as_deref().unwrap_or("").to_lowercase(),
        host.proxy_jump.as_deref().unwrap_or("").to_lowercase(),
        host.identity_file.as_deref().unwrap_or("").to_lowercase(),
        host.group_name.as_deref().unwrap_or("").to_lowercase(),
    )
}

fn load_existing_favorites_map(tx: &Transaction<'_>) -> AppResult<HashMap<FavoriteMergeKey, i64>> {
    let mut stmt = tx
        .prepare("SELECT id, name, template, shell FROM favorites")
        .map_err(|e| AppError::Db(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| AppError::Db(e.to_string()))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, name, template, shell) = row.map_err(|e| AppError::Db(e.to_string()))?;
        let key = (
            name.trim().to_string(),
            template,
            shell.as_deref().unwrap_or("").to_lowercase(),
        );
        map.entry(key).or_insert(id);
    }
    Ok(map)
}

fn load_existing_dir_favorites_map(tx: &Transaction<'_>) -> AppResult<HashMap<String, i64>> {
    let mut stmt = tx
        .prepare("SELECT id, path FROM dir_favorites")
        .map_err(|e| AppError::Db(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
        .map_err(|e| AppError::Db(e.to_string()))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, path) = row.map_err(|e| AppError::Db(e.to_string()))?;
        map.entry(normalize_path_key(&path)).or_insert(id);
    }
    Ok(map)
}

fn load_existing_ssh_map(tx: &Transaction<'_>) -> AppResult<HashMap<SshMergeKey, i64>> {
    let mut stmt = tx
        .prepare(
            "SELECT id, name, host, port, user, proxy_jump, identity_file, group_name
             FROM ssh_hosts",
        )
        .map_err(|e| AppError::Db(e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            let port_raw: i64 = row.get(3)?;
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                u16::try_from(port_raw).unwrap_or(22).max(1),
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(|e| AppError::Db(e.to_string()))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, name, host, port, user, proxy_jump, identity_file, group_name) =
            row.map_err(|e| AppError::Db(e.to_string()))?;
        let key = (
            name.to_lowercase(),
            host.to_lowercase(),
            port,
            user.as_deref().unwrap_or("").to_lowercase(),
            proxy_jump.as_deref().unwrap_or("").to_lowercase(),
            identity_file.as_deref().unwrap_or("").to_lowercase(),
            group_name.as_deref().unwrap_or("").to_lowercase(),
        );
        map.entry(key).or_insert(id);
    }
    Ok(map)
}

pub fn apply_db_import_tx(
    tx: &Transaction<'_>,
    bundle: &BackupBundle,
    mode: BackupImportMode,
    now_ms: i64,
) -> AppResult<BackupImportReport> {
    if mode == BackupImportMode::Replace {
        tx.execute("DELETE FROM favorites", [])
            .map_err(|e| AppError::Db(e.to_string()))?;
        tx.execute("DELETE FROM dir_favorites", [])
            .map_err(|e| AppError::Db(e.to_string()))?;
        tx.execute("DELETE FROM layouts WHERE name != ?1", [LAST_SESSION_KEY])
            .map_err(|e| AppError::Db(e.to_string()))?;
        tx.execute("DELETE FROM ssh_hosts", [])
            .map_err(|e| AppError::Db(e.to_string()))?;
    }

    let mut fav_map = if mode == BackupImportMode::Merge {
        load_existing_favorites_map(tx)?
    } else {
        HashMap::new()
    };
    let mut touched_favs: HashSet<i64> = HashSet::new();
    for fav in &bundle.favorites {
        if mode == BackupImportMode::Merge {
            let key = favorite_merge_key(fav);
            if let Some(&existing_id) = fav_map.get(&key) {
                tx.execute(
                    "UPDATE favorites
                     SET description = ?1, tags = ?2, shell = ?3, sort_order = ?4
                     WHERE id = ?5",
                    rusqlite::params![
                        fav.description,
                        fav.tags,
                        fav.shell,
                        fav.sort_order,
                        existing_id
                    ],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                touched_favs.insert(existing_id);
                continue;
            }
            tx.execute(
                "INSERT INTO favorites (name, template, description, tags, shell, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    fav.name,
                    fav.template,
                    fav.description,
                    fav.tags,
                    fav.shell,
                    fav.sort_order
                ],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            let id = tx.last_insert_rowid();
            fav_map.insert(key, id);
            touched_favs.insert(id);
        } else {
            tx.execute(
                "INSERT INTO favorites (name, template, description, tags, shell, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    fav.name,
                    fav.template,
                    fav.description,
                    fav.tags,
                    fav.shell,
                    fav.sort_order
                ],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            touched_favs.insert(tx.last_insert_rowid());
        }
    }

    let mut dir_map = load_existing_dir_favorites_map(tx)?;
    let mut touched_dirs: HashSet<i64> = HashSet::new();
    for df in &bundle.dir_favorites {
        let key = normalize_path_key(&df.path);
        if let Some(&existing_id) = dir_map.get(&key) {
            tx.execute(
                "UPDATE dir_favorites SET name = ?1, sort_order = ?2 WHERE id = ?3",
                rusqlite::params![df.name, df.sort_order, existing_id],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            touched_dirs.insert(existing_id);
        } else {
            let created_at = if df.created_at > 0 { df.created_at } else { now_ms };
            tx.execute(
                "INSERT INTO dir_favorites (name, path, sort_order, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![df.name, df.path, df.sort_order, created_at],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            let id = tx.last_insert_rowid();
            dir_map.insert(key, id);
            touched_dirs.insert(id);
        }
    }

    let mut touched_layouts: HashSet<String> = HashSet::new();
    for layout in &bundle.layouts {
        let updated_at = if layout.updated_at > 0 {
            layout.updated_at
        } else {
            now_ms
        };
        tx.execute(
            "INSERT INTO layouts (name, json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET
               json = excluded.json,
               updated_at = excluded.updated_at",
            rusqlite::params![layout.name, layout.json, updated_at],
        )
        .map_err(|e| AppError::Db(e.to_string()))?;
        touched_layouts.insert(layout.name.clone());
    }

    let mut ssh_map = if mode == BackupImportMode::Merge {
        load_existing_ssh_map(tx)?
    } else {
        HashMap::new()
    };
    let mut touched_ssh: HashSet<i64> = HashSet::new();
    for host in &bundle.ssh_hosts {
        if mode == BackupImportMode::Merge {
            let key = ssh_merge_key(host);
            if let Some(&existing_id) = ssh_map.get(&key) {
                tx.execute(
                    "UPDATE ssh_hosts
                     SET name = ?1, host = ?2, port = ?3, user = ?4,
                         identity_file = ?5, proxy_jump = ?6, extra_args = ?7,
                         group_name = ?8, tags = ?9, notes = ?10, sort_order = ?11
                     WHERE id = ?12",
                    rusqlite::params![
                        host.name,
                        host.host,
                        i64::from(host.port),
                        host.user,
                        host.identity_file,
                        host.proxy_jump,
                        host.extra_args,
                        host.group_name,
                        host.tags,
                        host.notes,
                        host.sort_order,
                        existing_id
                    ],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                touched_ssh.insert(existing_id);
                continue;
            }
            tx.execute(
                "INSERT INTO ssh_hosts
                 (name, host, port, user, identity_file, proxy_jump, extra_args,
                  group_name, tags, notes, last_connected_at, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    host.name,
                    host.host,
                    i64::from(host.port),
                    host.user,
                    host.identity_file,
                    host.proxy_jump,
                    host.extra_args,
                    host.group_name,
                    host.tags,
                    host.notes,
                    host.last_connected_at,
                    host.sort_order
                ],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            let id = tx.last_insert_rowid();
            ssh_map.insert(key, id);
            touched_ssh.insert(id);
        } else {
            tx.execute(
                "INSERT INTO ssh_hosts
                 (name, host, port, user, identity_file, proxy_jump, extra_args,
                  group_name, tags, notes, last_connected_at, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    host.name,
                    host.host,
                    i64::from(host.port),
                    host.user,
                    host.identity_file,
                    host.proxy_jump,
                    host.extra_args,
                    host.group_name,
                    host.tags,
                    host.notes,
                    host.last_connected_at,
                    host.sort_order
                ],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            touched_ssh.insert(tx.last_insert_rowid());
        }
    }

    Ok(BackupImportReport {
        config_applied: true,
        favorites_count: touched_favs.len(),
        dir_favorites_count: touched_dirs.len(),
        layouts_count: touched_layouts.len(),
        ssh_hosts_count: touched_ssh.len(),
        hotkey_warning: None,
    })
}

/// Applies DB import inside a transaction, runs `on_before_commit` (e.g. writing
/// `config.toml` to disk) before committing, and invokes `on_commit_failed` if
/// `tx.commit()` fails after `on_before_commit` succeeded so disk config rolls back.
/// Lock order is strictly `config_manager.apply_lock` -> `db` -> `config_manager.write_lock`.
pub fn apply_db_import_with_hooks<F, R>(
    db: &Db,
    bundle: &BackupBundle,
    mode: BackupImportMode,
    now_ms: i64,
    on_before_commit: F,
    on_commit_failed: R,
) -> AppResult<BackupImportReport>
where
    F: FnOnce() -> AppResult<()>,
    R: FnOnce(),
{
    db.with_conn(|conn| {
        let tx = crate::store::db::immediate_transaction(conn)?;
        let report = apply_db_import_tx(&tx, bundle, mode, now_ms)?;
        on_before_commit()?;
        if let Err(err) = tx.commit() {
            on_commit_failed();
            return Err(AppError::Db(err.to_string()));
        }
        Ok(report)
    })
}

pub fn apply_db_import_with_commit_hook<F>(
    db: &Db,
    bundle: &BackupBundle,
    mode: BackupImportMode,
    now_ms: i64,
    on_before_commit: F,
) -> AppResult<BackupImportReport>
where
    F: FnOnce() -> AppResult<()>,
{
    apply_db_import_with_hooks(db, bundle, mode, now_ms, on_before_commit, || {})
}

pub fn apply_db_import(
    db: &Db,
    bundle: &BackupBundle,
    mode: BackupImportMode,
    now_ms: i64,
) -> AppResult<BackupImportReport> {
    apply_db_import_with_commit_hook(db, bundle, mode, now_ms, || Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{HistoryStore, LayoutsStore, PrivacyFilter};

    fn sample_profiles(cmd: &str) -> Vec<ShellProfile> {
        vec![ShellProfile {
            name: "cmd".to_string(),
            command: cmd.to_string(),
            args: Vec::new(),
            shell_integration: true,
        }]
    }

    fn seed_db(db: &Db) {
        let favs = FavoritesStore::new(db.clone());
        favs.upsert(Favorite {
            id: None,
            name: "Build".to_string(),
            template: "cargo build --release".to_string(),
            description: Some("Release".to_string()),
            tags: Some("rust".to_string()),
            shell: None,
            sort_order: 1,
        })
        .unwrap();

        let dir_favs = DirFavoritesStore::new(db.clone());
        dir_favs
            .upsert(
                DirFavorite {
                    id: None,
                    name: "rustcmd".to_string(),
                    path: r"L:\aisoft\rustcmd".to_string(),
                    sort_order: 0,
                    created_at: 100,
                },
                100,
            )
            .unwrap();

        let layouts = LayoutsStore::new(db.clone());
        layouts
            .save("dev-layout", r#"{"version":1,"tabs":[],"activeTabIndex":0}"#, 200)
            .unwrap();
        layouts
            .save(LAST_SESSION_KEY, r#"{"version":1,"tabs":["keep"],"activeTabIndex":0}"#, 300)
            .unwrap();

        let ssh = SshHostsStore::new(db.clone());
        ssh.upsert(SshHost {
            id: None,
            name: "Prod".to_string(),
            host: "10.0.0.10".to_string(),
            port: 2222,
            user: Some("deploy".to_string()),
            identity_file: Some("~/.ssh/id_ed25519".to_string()),
            proxy_jump: None,
            extra_args: Some("-A -o ServerAliveInterval=30".to_string()),
            group_name: Some("prod".to_string()),
            tags: Some("web".to_string()),
            notes: None,
            last_connected_at: Some(500),
            sort_order: 0,
            has_password: false,
        })
        .unwrap();

        // History must never be included in backups.
        let history = HistoryStore::new(db.clone());
        history
            .record_run(
                "secret-cmd",
                Some(r"L:\aisoft\rustcmd"),
                "cmd",
                Some(0),
                100,
                Some(10),
                &PrivacyFilter::default_filter(),
            )
            .unwrap();
    }

    #[test]
    fn export_excludes_history_and_last_session_and_round_trips_merge_and_replace() {
        let src_db = Db::open_in_memory().unwrap();
        seed_db(&src_db);
        let mut src_cfg = AppConfig::with_profiles(sample_profiles("old-cmd.exe"));
        src_cfg.appearance.theme = "tokyo-night".to_string();

        let json = export_backup(&src_db, &src_cfg, 1000).unwrap();
        assert!(!json.contains("secret-cmd"));
        assert!(!json.contains(LAST_SESSION_KEY));

        let local_profiles = sample_profiles("local-cmd.exe");
        let (bundle, next_cfg) = prepare_and_validate_backup(&json, local_profiles.clone()).unwrap();
        assert_eq!(next_cfg.appearance.theme, "tokyo-night");
        assert_eq!(next_cfg.profiles, local_profiles);

        // Merge into DB that already has overlapping + extra items.
        let dst_db = Db::open_in_memory().unwrap();
        seed_db(&dst_db);
        FavoritesStore::new(dst_db.clone())
            .upsert(Favorite {
                id: None,
                name: "Extra".to_string(),
                template: "echo extra".to_string(),
                description: None,
                tags: None,
                shell: None,
                sort_order: 2,
            })
            .unwrap();

        let merge_report = apply_db_import(&dst_db, &bundle, BackupImportMode::Merge, 2000).unwrap();
        assert_eq!(merge_report.favorites_count, 1);
        assert_eq!(merge_report.dir_favorites_count, 1);
        assert_eq!(merge_report.layouts_count, 1);
        assert_eq!(merge_report.ssh_hosts_count, 1);
        assert_eq!(FavoritesStore::new(dst_db.clone()).list().unwrap().len(), 2);
        assert_eq!(DirFavoritesStore::new(dst_db.clone()).list().unwrap().len(), 1);
        assert_eq!(SshHostsStore::new(dst_db.clone()).list().unwrap().len(), 1);
        assert!(LayoutsStore::new(dst_db.clone())
            .load(LAST_SESSION_KEY)
            .unwrap()
            .unwrap()
            .contains("keep"));

        // Replace clears Extra but preserves __last_session__.
        apply_db_import(&dst_db, &bundle, BackupImportMode::Replace, 3000).unwrap();
        assert_eq!(FavoritesStore::new(dst_db.clone()).list().unwrap().len(), 1);
        assert!(LayoutsStore::new(dst_db.clone())
            .load(LAST_SESSION_KEY)
            .unwrap()
            .unwrap()
            .contains("keep"));
    }

    #[test]
    fn validation_rejects_oversize_wrong_version_bad_regex_last_session_and_ssh_injection() {
        let local_profiles = sample_profiles("cmd.exe");
        let base_db = Db::open_in_memory().unwrap();
        let base_json = export_backup(&base_db, &AppConfig::with_profiles(local_profiles.clone()), 1).unwrap();

        let huge = "a".repeat(MAX_BACKUP_BYTES + 1);
        assert!(prepare_and_validate_backup(&huge, local_profiles.clone()).is_err());

        let mut wrong_ver: BackupBundle = serde_json::from_str(&base_json).unwrap();
        wrong_ver.version = 99;
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&wrong_ver).unwrap(),
            local_profiles.clone()
        )
        .is_err());

        let mut bad_regex: BackupBundle = serde_json::from_str(&base_json).unwrap();
        bad_regex.config.history.ignore_patterns = vec!["[unclosed".to_string()];
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&bad_regex).unwrap(),
            local_profiles.clone()
        )
        .is_err());

        let mut bad_layout: BackupBundle = serde_json::from_str(&base_json).unwrap();
        bad_layout.layouts.push(BackupLayout {
            name: LAST_SESSION_KEY.to_string(),
            json: "{}".to_string(),
            updated_at: 1,
        });
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&bad_layout).unwrap(),
            local_profiles.clone()
        )
        .is_err());

        let mut bad_ssh: BackupBundle = serde_json::from_str(&base_json).unwrap();
        bad_ssh.ssh_hosts.push(SshHost {
            id: None,
            name: "Evil".to_string(),
            host: "10.0.0.1".to_string(),
            port: 22,
            user: None,
            identity_file: None,
            proxy_jump: None,
            extra_args: Some("-o ProxyCommand=calc".to_string()),
            group_name: None,
            tags: None,
            notes: None,
            last_connected_at: None,
            sort_order: 0,
            has_password: false,
        });
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&bad_ssh).unwrap(),
            local_profiles.clone()
        )
        .is_err());

        // UNC dir favorite must be rejected.
        let mut bad_dir: BackupBundle = serde_json::from_str(&base_json).unwrap();
        bad_dir.dir_favorites.push(DirFavorite {
            id: None,
            name: "SMB".to_string(),
            path: r"\\evil\share\dir".to_string(),
            sort_order: 0,
            created_at: 1,
        });
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&bad_dir).unwrap(),
            local_profiles.clone()
        )
        .is_err());

        // Commit hook error must roll back SQLite transaction atomically.
        let dst_db = Db::open_in_memory().unwrap();
        seed_db(&dst_db);
        let empty_bundle: BackupBundle = serde_json::from_str(&base_json).unwrap();
        let res = apply_db_import_with_commit_hook(
            &dst_db,
            &empty_bundle,
            BackupImportMode::Replace,
            999,
            || Err(AppError::Config("simulated disk full".to_string())),
        );
        assert!(res.is_err());
        assert_eq!(FavoritesStore::new(dst_db.clone()).list().unwrap().len(), 1);
        assert_eq!(DirFavoritesStore::new(dst_db.clone()).list().unwrap().len(), 1);
        assert_eq!(SshHostsStore::new(dst_db).list().unwrap().len(), 1);
        let _ = local_profiles;
    }

    #[test]
    fn backup_preserves_distinct_ssh_and_favorites_and_dedups_counts() {
        let local_profiles = sample_profiles("cmd.exe");
        let base_db = Db::open_in_memory().unwrap();
        let base_json =
            export_backup(&base_db, &AppConfig::with_profiles(local_profiles.clone()), 1).unwrap();
        let mut bundle: BackupBundle = serde_json::from_str(&base_json).unwrap();

        // Two favorites with same (name, template) but different shell.
        bundle.favorites.push(Favorite {
            id: None,
            name: "Run".to_string(),
            template: "ls".to_string(),
            description: None,
            tags: None,
            shell: Some("pwsh".to_string()),
            sort_order: 0,
        });
        bundle.favorites.push(Favorite {
            id: None,
            name: "Run".to_string(),
            template: "ls".to_string(),
            description: None,
            tags: None,
            shell: Some("bash".to_string()),
            sort_order: 1,
        });

        // Two SSH hosts with same (name, host, port) but different user.
        let make_ssh = |user: &str| SshHost {
            id: None,
            name: "App".to_string(),
            host: "10.0.0.1".to_string(),
            port: 22,
            user: Some(user.to_string()),
            identity_file: None,
            proxy_jump: None,
            extra_args: None,
            group_name: Some("prod".to_string()),
            tags: None,
            notes: None,
            last_connected_at: None,
            sort_order: 0,
            has_password: false,
        };
        bundle.ssh_hosts.push(make_ssh("alice"));
        bundle.ssh_hosts.push(make_ssh("bob"));

        // Duplicate dir_favorites and layouts must report deduplicated counts.
        bundle.dir_favorites.push(DirFavorite {
            id: None,
            name: "A".to_string(),
            path: r"C:\work".to_string(),
            sort_order: 0,
            created_at: 1,
        });
        bundle.dir_favorites.push(DirFavorite {
            id: None,
            name: "B".to_string(),
            path: "c:/work/".to_string(),
            sort_order: 1,
            created_at: 2,
        });
        bundle.layouts.push(BackupLayout {
            name: "ws".to_string(),
            json: "{}".to_string(),
            updated_at: 1,
        });
        bundle.layouts.push(BackupLayout {
            name: "ws".to_string(),
            json: r#"{"v":2}"#.to_string(),
            updated_at: 2,
        });

        let dst_db = Db::open_in_memory().unwrap();
        let merge_report = apply_db_import(&dst_db, &bundle, BackupImportMode::Merge, 100).unwrap();
        assert_eq!(merge_report.favorites_count, 2);
        assert_eq!(merge_report.ssh_hosts_count, 2);
        assert_eq!(merge_report.dir_favorites_count, 1);
        assert_eq!(merge_report.layouts_count, 1);
        assert_eq!(FavoritesStore::new(dst_db.clone()).list().unwrap().len(), 2);
        assert_eq!(SshHostsStore::new(dst_db.clone()).list().unwrap().len(), 2);

        let replace_report =
            apply_db_import(&dst_db, &bundle, BackupImportMode::Replace, 200).unwrap();
        assert_eq!(replace_report.favorites_count, 2);
        assert_eq!(replace_report.ssh_hosts_count, 2);
        assert_eq!(replace_report.dir_favorites_count, 1);
        assert_eq!(replace_report.layouts_count, 1);
        assert_eq!(FavoritesStore::new(dst_db.clone()).list().unwrap().len(), 2);
        assert_eq!(SshHostsStore::new(dst_db).list().unwrap().len(), 2);

        // Regression (#1): backup JSON containing RCE ProxyJump payload must be rejected.
        let mut rce_bundle: BackupBundle = serde_json::from_str(&base_json).unwrap();
        rce_bundle.ssh_hosts.push(SshHost {
            id: None,
            name: "RCE".to_string(),
            host: "10.0.0.1".to_string(),
            port: 22,
            user: None,
            identity_file: None,
            proxy_jump: Some("%r".to_string()),
            extra_args: Some(r#"-l "127.0.0.1 -oProxyCommand=calc.exe""#.to_string()),
            group_name: None,
            tags: None,
            notes: None,
            last_connected_at: None,
            sort_order: 0,
            has_password: false,
        });
        assert!(prepare_and_validate_backup(
            &serde_json::to_string(&rce_bundle).unwrap(),
            local_profiles,
        )
        .is_err());
    }
}
