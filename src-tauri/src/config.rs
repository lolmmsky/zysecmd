use crate::error::{AppError, AppResult};
use crate::shell::ShellProfile;
use crate::store::{PrivacyFilter, DEFAULT_IGNORE_PATTERNS};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const CONFIG_FILE_NAME: &str = "config.toml";
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);

const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta",
    "msi", "msp", "msc", "cpl", "scr", "pif", "lnk", "reg", "url", "chm", "jar", "scf",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RestoreSessionMode {
    #[default]
    Always,
    Ask,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    Block,
    #[default]
    Bar,
    Underline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub default_profile: String,
    pub restore_session: RestoreSessionMode,
    pub confirm_close_running: bool,
    pub notify_after_secs: u64,
    pub show_status_bar: bool,
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub global_hotkey: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            default_profile: "cmd".to_string(),
            restore_session: RestoreSessionMode::Always,
            confirm_close_running: true,
            notify_after_secs: 10,
            show_status_bar: true,
            minimize_to_tray: true,
            global_hotkey: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: String,
    pub font_family: String,
    pub font_size: f64,
    pub line_height: f64,
    pub opacity: f64,
    pub cursor: CursorStyle,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: "zyse-dark".to_string(),
            font_family: "Cascadia Mono, Sarasa Mono SC, Consolas, monospace".to_string(),
            font_size: 14.0,
            line_height: 1.2,
            opacity: 1.0,
            cursor: CursorStyle::Bar,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryConfig {
    pub capture_from_shell: bool,
    pub ignore_leading_space: bool,
    pub ignore_patterns: Vec<String>,
    pub retention_days: u32,
    pub ctrl_r_takeover: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            capture_from_shell: true,
            ignore_leading_space: true,
            ignore_patterns: DEFAULT_IGNORE_PATTERNS
                .iter()
                .map(|p| (*p).to_string())
                .collect(),
            retention_days: 180,
            ctrl_r_takeover: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    pub name: String,
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    #[serde(default)]
    pub selection_background: Option<String>,
    pub black: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub blue: String,
    pub magenta: String,
    pub cyan: String,
    pub white: String,
    pub bright_black: String,
    pub bright_red: String,
    pub bright_green: String,
    pub bright_yellow: String,
    pub bright_blue: String,
    pub bright_magenta: String,
    pub bright_cyan: String,
    pub bright_white: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub appearance: AppearanceConfig,
    pub history: HistoryConfig,
    pub profiles: Vec<ShellProfile>,
    pub keybindings: BTreeMap<String, String>,
    #[serde(default)]
    pub custom_themes: BTreeMap<String, CustomTheme>,
}

impl AppConfig {
    pub fn with_profiles(profiles: Vec<ShellProfile>) -> Self {
        Self {
            profiles,
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub struct AppStateHandles {
    pub profiles: Arc<RwLock<Vec<ShellProfile>>>,
    pub privacy_filter: Arc<RwLock<PrivacyFilter>>,
    pub capture_from_shell: Arc<AtomicBool>,
}

fn is_valid_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_rgb_byte(part: &str) -> bool {
    let trimmed = part.trim();
    !trimmed.is_empty()
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && trimmed.parse::<u8>().is_ok()
}

fn is_valid_alpha(part: &str) -> bool {
    let trimmed = part.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut dot_seen = false;
    let mut digit_seen = false;
    for b in trimmed.bytes() {
        if b.is_ascii_digit() {
            digit_seen = true;
        } else if b == b'.' && !dot_seen {
            dot_seen = true;
        } else {
            return false;
        }
    }
    digit_seen
        && trimmed
            .parse::<f64>()
            .is_ok_and(|a| a.is_finite() && (0.0..=1.0).contains(&a))
}

fn is_valid_selection_color(value: &str) -> bool {
    if is_valid_hex_color(value) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        return parts.len() == 3 && parts.iter().all(|p| is_valid_rgb_byte(p));
    }
    if let Some(inner) = lower.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        return parts.len() == 4
            && parts[..3].iter().all(|p| is_valid_rgb_byte(p))
            && is_valid_alpha(parts[3]);
    }
    false
}

fn validate_custom_themes(themes: &BTreeMap<String, CustomTheme>) -> AppResult<()> {
    for (id, theme) in themes {
        let hex_fields: &[(&str, &str)] = &[
            ("background", &theme.background),
            ("foreground", &theme.foreground),
            ("cursor", &theme.cursor),
            ("black", &theme.black),
            ("red", &theme.red),
            ("green", &theme.green),
            ("yellow", &theme.yellow),
            ("blue", &theme.blue),
            ("magenta", &theme.magenta),
            ("cyan", &theme.cyan),
            ("white", &theme.white),
            ("bright_black", &theme.bright_black),
            ("bright_red", &theme.bright_red),
            ("bright_green", &theme.bright_green),
            ("bright_yellow", &theme.bright_yellow),
            ("bright_blue", &theme.bright_blue),
            ("bright_magenta", &theme.bright_magenta),
            ("bright_cyan", &theme.bright_cyan),
            ("bright_white", &theme.bright_white),
        ];
        for (field, value) in hex_fields {
            if !is_valid_hex_color(value) {
                return Err(AppError::Config(format!(
                    "custom_themes.{id}.{field} has invalid hex color: {value}"
                )));
            }
        }
        if let Some(sel) = &theme.selection_background {
            if !is_valid_selection_color(sel) {
                return Err(AppError::Config(format!(
                    "custom_themes.{id}.selection_background has invalid color: {sel}"
                )));
            }
        }
    }
    Ok(())
}

pub fn validate_config(cfg: &AppConfig) -> AppResult<PrivacyFilter> {
    let filter = PrivacyFilter::new(cfg.history.ignore_leading_space, &cfg.history.ignore_patterns)?;

    let font_size = cfg.appearance.font_size;
    if !font_size.is_finite() || !(8.0..=36.0).contains(&font_size) {
        return Err(AppError::Config(format!(
            "appearance.font_size must be between 8 and 36 (got {font_size})"
        )));
    }

    let line_height = cfg.appearance.line_height;
    if !line_height.is_finite() || !(0.9..=2.2).contains(&line_height) {
        return Err(AppError::Config(format!(
            "appearance.line_height must be between 0.9 and 2.2 (got {line_height})"
        )));
    }

    let opacity = cfg.appearance.opacity;
    if !opacity.is_finite() || !(0.3..=1.0).contains(&opacity) {
        return Err(AppError::Config(format!(
            "appearance.opacity must be between 0.3 and 1.0 (got {opacity})"
        )));
    }

    let retention_days = cfg.history.retention_days;
    if !(1..=3650).contains(&retention_days) {
        return Err(AppError::Config(format!(
            "history.retention_days must be between 1 and 3650 (got {retention_days})"
        )));
    }

    let notify_after_secs = cfg.general.notify_after_secs;
    if notify_after_secs > 86_400 {
        return Err(AppError::Config(format!(
            "general.notify_after_secs must be at most 86400 (got {notify_after_secs})"
        )));
    }

    for (idx, profile) in cfg.profiles.iter().enumerate() {
        if profile.name.trim().is_empty() {
            return Err(AppError::Config(format!(
                "profiles[{idx}].name cannot be empty"
            )));
        }
        if profile.command.trim().is_empty() {
            return Err(AppError::Config(format!(
                "profiles[{idx}].command cannot be empty"
            )));
        }
    }

    validate_custom_themes(&cfg.custom_themes)?;
    let _ = crate::hotkey::parse_hotkey(&cfg.general.global_hotkey)?;

    Ok(filter)
}

pub fn apply_config_to_handles(cfg: &AppConfig, filter: PrivacyFilter, handles: &AppStateHandles) {
    *handles.privacy_filter.write() = filter;
    handles
        .capture_from_shell
        .store(cfg.history.capture_from_shell, Ordering::Relaxed);
    if !cfg.profiles.is_empty() {
        *handles.profiles.write() = cfg.profiles.clone();
    }
}

pub fn emit_config_changed(app: &AppHandle, cfg: &AppConfig) {
    let labels: Vec<String> = app.webview_windows().into_keys().collect();
    for label in labels {
        if let Err(err) = app.emit_to(&label, "config://changed", cfg) {
            tracing::debug!("failed to emit config://changed to {label}: {err}");
        }
    }
}

fn write_config_atomically(path: &Path, cfg: &AppConfig) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Config("config path has no parent directory".to_string()))?;
    fs::create_dir_all(parent)?;

    let toml_text = toml::to_string_pretty(cfg)
        .map_err(|e| AppError::Serialization(format!("failed to serialize config.toml: {e}")))?;
    let tmp_path = parent.join(format!("config.toml.{}.tmp", uuid::Uuid::new_v4().simple()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(toml_text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    Ok(())
}

fn parse_and_validate(toml_str: &str) -> AppResult<(AppConfig, PrivacyFilter)> {
    let cfg: AppConfig = toml::from_str(toml_str)
        .map_err(|e| AppError::Config(format!("invalid config.toml syntax: {e}")))?;
    let filter = validate_config(&cfg)?;
    Ok((cfg, filter))
}

fn is_config_toml_path(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case(CONFIG_FILE_NAME))
        .unwrap_or(false)
}

pub struct ConfigManager {
    path: PathBuf,
    current: Arc<RwLock<AppConfig>>,
    /// Serializes full config apply/reload cycles (including `hotkey::update_hotkey`).
    /// Strict lock order: `apply_lock` -> `db` -> `write_lock` -> `current`.
    /// The UI main thread never acquires `apply_lock` or `write_lock`.
    apply_lock: Arc<Mutex<()>>,
    write_lock: Arc<Mutex<()>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
}

impl ConfigManager {
    pub fn load_or_create_with<F>(data_dir: &Path, detect_fn: F) -> AppResult<Self>
    where
        F: FnOnce() -> Vec<ShellProfile>,
    {
        let path = data_dir.join(CONFIG_FILE_NAME);
        let initial = if path.exists() {
            match fs::read_to_string(&path) {
                Ok(text) => match parse_and_validate(&text) {
                    Ok((mut cfg, _)) => {
                        if cfg.profiles.is_empty() {
                            cfg.profiles = detect_fn();
                        }
                        cfg
                    }
                    Err(err) => {
                        tracing::error!(
                            "failed to parse/validate existing {}: {err}; falling back to defaults in memory without overwriting file",
                            path.display()
                        );
                        AppConfig::with_profiles(detect_fn())
                    }
                },
                Err(err) => {
                    tracing::error!(
                        "failed to read existing {}: {err}; falling back to defaults in memory without overwriting file",
                        path.display()
                    );
                    AppConfig::with_profiles(detect_fn())
                }
            }
        } else {
            let defaults = AppConfig::with_profiles(detect_fn());
            let _ = validate_config(&defaults)?;
            write_config_atomically(&path, &defaults)?;
            defaults
        };

        Ok(Self {
            path,
            current: Arc::new(RwLock::new(initial)),
            apply_lock: Arc::new(Mutex::new(())),
            write_lock: Arc::new(Mutex::new(())),
            watcher: Mutex::new(None),
        })
    }

    pub fn load_or_create(data_dir: &Path, detected_profiles: Vec<ShellProfile>) -> AppResult<Self> {
        Self::load_or_create_with(data_dir, move || detected_profiles)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self) -> AppConfig {
        self.current.read().clone()
    }

    pub fn reload_from_str(&self, toml_str: &str) -> AppResult<AppConfig> {
        let (mut cfg, _filter) = match parse_and_validate(toml_str) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::warn!("ignoring invalid config reload: {err}");
                return Err(err);
            }
        };
        let mut current = self.current.write();
        if cfg.profiles.is_empty() && !current.profiles.is_empty() {
            cfg.profiles = current.profiles.clone();
        }
        *current = cfg.clone();
        Ok(cfg)
    }

    pub fn lock_apply(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.apply_lock.lock()
    }

    pub fn write_disk_only(&self, cfg: &AppConfig) -> AppResult<PrivacyFilter> {
        let _guard = self.write_lock.lock();
        let filter = validate_config(cfg)?;
        write_config_atomically(&self.path, cfg)?;
        Ok(filter)
    }

    pub fn restore_disk_only(&self, cfg: &AppConfig) -> AppResult<()> {
        let _guard = self.write_lock.lock();
        let _ = validate_config(cfg)?;
        write_config_atomically(&self.path, cfg)
    }

    pub fn commit_memory_only<F>(&self, cfg: AppConfig, filter: PrivacyFilter, on_applied: F) -> AppConfig
    where
        F: FnOnce(&AppConfig, PrivacyFilter),
    {
        let _guard = self.write_lock.lock();
        *self.current.write() = cfg.clone();
        on_applied(&cfg, filter);
        cfg
    }

    pub fn update(&self, new_cfg: AppConfig) -> AppResult<AppConfig> {
        self.update_with(new_cfg, |_, _| {})
    }

    pub fn update_with<F>(&self, mut new_cfg: AppConfig, on_applied: F) -> AppResult<AppConfig>
    where
        F: FnOnce(&AppConfig, PrivacyFilter),
    {
        let _guard = self.write_lock.lock();
        if new_cfg.profiles.is_empty() {
            let existing = self.current.read().profiles.clone();
            if existing.is_empty() {
                return Err(AppError::Config("profiles cannot be empty".to_string()));
            }
            new_cfg.profiles = existing;
        }
        let filter = validate_config(&new_cfg)?;
        write_config_atomically(&self.path, &new_cfg)?;
        *self.current.write() = new_cfg.clone();
        on_applied(&new_cfg, filter);
        Ok(new_cfg)
    }

    pub fn start_watcher(&self, app: AppHandle, state: AppStateHandles) {
        let Some(watch_dir) = self.path.parent().map(Path::to_path_buf) else {
            tracing::warn!("config watcher disabled: config path has no parent directory");
            return;
        };

        let (tx, rx) = mpsc::channel::<()>();
        let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else {
                if let Err(err) = res {
                    tracing::warn!("config file watcher error: {err}");
                }
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            if event.paths.iter().any(|p| is_config_toml_path(p)) {
                let _ = tx.send(());
            }
        }) {
            Ok(watcher) => watcher,
            Err(err) => {
                tracing::warn!("failed to create config watcher: {err}");
                return;
            }
        };

        if let Err(err) = watcher.watch(&watch_dir, RecursiveMode::NonRecursive) {
            tracing::warn!(
                "failed to watch config directory {}: {err}",
                watch_dir.display()
            );
            return;
        }

        let config_path = self.path.clone();
        let current = Arc::clone(&self.current);
        let apply_lock = Arc::clone(&self.apply_lock);
        let write_lock = Arc::clone(&self.write_lock);
        let spawn_res = std::thread::Builder::new()
            .name("zysecmd-config-watcher".to_string())
            .spawn(move || {
                while rx.recv().is_ok() {
                    loop {
                        match rx.recv_timeout(WATCH_DEBOUNCE) {
                            Ok(()) => continue,
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }

                    // Hold `apply_lock` across the entire reload cycle so watcher never races
                    // with `config_update` or `backup_import`. The main thread never acquires
                    // `apply_lock` or `write_lock`, so calling `hotkey::update_hotkey` is safe.
                    let _apply_guard = apply_lock.lock();
                    let (mut next_cfg, filter, prev_hk, hk_changed) = {
                        let _guard = write_lock.lock();
                        let text = match fs::read_to_string(&config_path) {
                            Ok(content) => content,
                            Err(err) => {
                                tracing::warn!(
                                    "failed to read {} during hot reload: {err}",
                                    config_path.display()
                                );
                                continue;
                            }
                        };

                        let (mut parsed_cfg, parsed_filter) = match parse_and_validate(&text) {
                            Ok(parsed) => parsed,
                            Err(err) => {
                                tracing::warn!(
                                    "keeping previous valid config; invalid {}: {err}",
                                    config_path.display()
                                );
                                continue;
                            }
                        };

                        let guard = current.read();
                        if parsed_cfg.profiles.is_empty() && !guard.profiles.is_empty() {
                            parsed_cfg.profiles = guard.profiles.clone();
                        }
                        if *guard == parsed_cfg {
                            continue;
                        }
                        let prev = guard.general.global_hotkey.clone();
                        let changed = prev.trim() != parsed_cfg.general.global_hotkey.trim();
                        (parsed_cfg, parsed_filter, prev, changed)
                    };

                    if hk_changed {
                        if let Err(err) =
                            crate::hotkey::update_hotkey(&app, &next_cfg.general.global_hotkey)
                        {
                            tracing::warn!(
                                "hot-reload global_hotkey failed; keeping previous hotkey: {err}"
                            );
                            next_cfg.general.global_hotkey = prev_hk;
                        }
                    }

                    let should_emit = {
                        let _guard = write_lock.lock();
                        let mut guard = current.write();
                        if *guard == next_cfg {
                            false
                        } else {
                            *guard = next_cfg.clone();
                            true
                        }
                    };

                    if should_emit {
                        apply_config_to_handles(&next_cfg, filter, &state);
                        emit_config_changed(&app, &next_cfg);
                    }
                }
            });

        if let Err(err) = spawn_res {
            tracing::warn!("failed to spawn config watcher thread: {err}");
            return;
        }

        *self.watcher.lock() = Some(watcher);
    }
}

fn is_valid_http_url(trimmed: &str) -> bool {
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &trimmed[8..]
    } else if lower.starts_with("http://") {
        &trimmed[7..]
    } else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return false;
    }
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if host_port.is_empty() {
        return false;
    }
    if let Some(ipv6) = host_port.strip_prefix('[') {
        return ipv6.find(']').is_some_and(|idx| idx > 0);
    }
    let host = host_port.split(':').next().unwrap_or("");
    !host.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalTarget {
    Url(String),
    LocalPath(PathBuf),
}

fn has_blocked_extension(path: &str) -> bool {
    let stripped = path.trim_end_matches(['.', ' ']);
    let ext = Path::new(stripped)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    ext.is_some_and(|e| BLOCKED_EXTENSIONS.contains(&e.as_str()))
}

fn resolve_allowed_external_target(target: &str) -> Option<ExternalTarget> {
    if target.chars().any(|c| c.is_ascii_control()) {
        return None;
    }
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return is_valid_http_url(trimmed).then(|| ExternalTarget::Url(trimmed.to_string()));
    }

    if trimmed.contains("://") {
        return None;
    }

    let safe = crate::fs_browse::validate_safe_local_path(trimmed).ok()?;
    if has_blocked_extension(safe) {
        return None;
    }
    let resolved = crate::fs_browse::resolve_safe_local_path_no_unc(Path::new(safe), 8)?;
    let meta = fs::metadata(&resolved).ok()?;
    if meta.is_dir() {
        return Some(ExternalTarget::LocalPath(resolved));
    }
    if meta.is_file() {
        if has_blocked_extension(&resolved.to_string_lossy()) {
            return None;
        }
        return Some(ExternalTarget::LocalPath(resolved));
    }

    None
}

pub fn is_allowed_external(target: &str) -> bool {
    resolve_allowed_external_target(target).is_some()
}

pub fn open_external(target: &str) -> AppResult<()> {
    match resolve_allowed_external_target(target) {
        Some(ExternalTarget::Url(url)) => open::that_detached(url).map_err(AppError::Io),
        Some(ExternalTarget::LocalPath(path)) => open::that_detached(path).map_err(AppError::Io),
        None => Err(AppError::InvalidInput(format!(
            "blocked external target: {target}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "zysecmd-config-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample_profiles() -> Vec<ShellProfile> {
        vec![
            ShellProfile {
                name: "cmd".to_string(),
                command: "cmd.exe".to_string(),
                args: Vec::new(),
                shell_integration: true,
            },
            ShellProfile {
                name: "pwsh".to_string(),
                command: "pwsh.exe".to_string(),
                args: vec!["-NoLogo".to_string()],
                shell_integration: true,
            },
        ]
    }

    #[test]
    fn default_config_round_trips_toml_and_accepts_integer_font_size() {
        let cfg = AppConfig::with_profiles(sample_profiles());
        assert_eq!(cfg.general.default_profile, "cmd");
        assert_eq!(cfg.general.restore_session, RestoreSessionMode::Always);
        assert!(cfg.general.confirm_close_running);
        assert_eq!(cfg.general.notify_after_secs, 10);
        assert!(cfg.general.show_status_bar);
        assert!(cfg.general.minimize_to_tray);
        assert_eq!(cfg.general.global_hotkey, "");
        assert_eq!(cfg.appearance.theme, "zyse-dark");
        assert_eq!(cfg.appearance.font_size, 14.0);
        assert_eq!(cfg.appearance.line_height, 1.2);
        assert_eq!(cfg.appearance.opacity, 1.0);
        assert_eq!(cfg.appearance.cursor, CursorStyle::Bar);
        assert!(cfg.history.capture_from_shell);
        assert!(cfg.history.ignore_leading_space);
        assert_eq!(cfg.history.retention_days, 180);
        assert!(cfg.history.ctrl_r_takeover);

        let serialized = toml::to_string_pretty(&cfg).expect("serialize default config");
        let parsed: AppConfig = toml::from_str(&serialized).expect("deserialize default config");
        assert_eq!(parsed, cfg);

        let int_toml = "[appearance]\nfont_size = 14\nline_height = 1\nopacity = 1\n";
        let from_int: AppConfig = toml::from_str(int_toml).expect("deserialize integer floats");
        assert_eq!(from_int.appearance.font_size, 14.0);
        assert_eq!(from_int.appearance.line_height, 1.0);
        assert_eq!(from_int.appearance.opacity, 1.0);
        assert!(from_int.general.minimize_to_tray);

        let mut tray_off = cfg;
        tray_off.general.minimize_to_tray = false;
        let tray_off_toml = toml::to_string_pretty(&tray_off).expect("serialize tray_off");
        let parsed_tray_off: AppConfig =
            toml::from_str(&tray_off_toml).expect("deserialize tray_off");
        assert!(!parsed_tray_off.general.minimize_to_tray);
    }

    #[test]
    fn load_or_create_with_skips_detection_when_valid_profiles_exist() {
        use std::sync::atomic::AtomicUsize;

        let dir = make_temp_dir("lazy-detect");
        let calls = AtomicUsize::new(0);

        // Missing file -> must invoke detect_fn and persist config.toml.
        let mgr1 = ConfigManager::load_or_create_with(&dir, || {
            calls.fetch_add(1, Ordering::SeqCst);
            sample_profiles()
        })
        .expect("initial create");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(mgr1.get().profiles.len(), 2);

        // Valid existing config with non-empty profiles -> must NOT invoke detect_fn.
        let mgr2 = ConfigManager::load_or_create_with(&dir, || {
            calls.fetch_add(1, Ordering::SeqCst);
            panic!("detect_fn should not be called when config.toml has valid profiles");
        })
        .expect("load existing");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(mgr2.get().profiles.len(), 2);

        // Valid existing config with empty profiles -> must invoke detect_fn.
        fs::write(mgr2.path(), "[general]\ndefault_profile = \"cmd\"\n")
            .expect("write config without profiles");
        let mgr3 = ConfigManager::load_or_create_with(&dir, || {
            calls.fetch_add(1, Ordering::SeqCst);
            sample_profiles()
        })
        .expect("load empty profiles");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(mgr3.get().profiles.len(), 2);

        // Corrupt existing config -> must invoke detect_fn.
        fs::write(mgr3.path(), "[broken = ").expect("write corrupt config");
        let mgr4 = ConfigManager::load_or_create_with(&dir, || {
            calls.fetch_add(1, Ordering::SeqCst);
            sample_profiles()
        })
        .expect("load corrupt config");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(mgr4.get().profiles.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_create_writes_default_and_preserves_corrupt_file() {
        let dir = make_temp_dir("corrupt");
        let manager = ConfigManager::load_or_create(&dir, sample_profiles()).expect("create");
        assert!(manager.path().is_file());
        assert_eq!(manager.get().profiles.len(), 2);

        let corrupt = "[general\nrestore_session = invalid";
        fs::write(manager.path(), corrupt).expect("write corrupt toml");

        let reloaded_mgr =
            ConfigManager::load_or_create(&dir, sample_profiles()).expect("fallback on corrupt");
        assert_eq!(reloaded_mgr.get().general.default_profile, "cmd");
        assert_eq!(
            fs::read_to_string(manager.path()).expect("read corrupt file"),
            corrupt
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_from_str_invalid_toml_keeps_previous_valid_config() {
        let dir = make_temp_dir("reload");
        let manager = ConfigManager::load_or_create(&dir, sample_profiles()).expect("create");
        let mut custom = manager.get();
        custom.appearance.theme = "tokyo-night".to_string();
        custom.appearance.font_size = 16.0;
        let saved = manager.update(custom.clone()).expect("update valid config");
        assert_eq!(saved.appearance.theme, "tokyo-night");

        assert!(manager.reload_from_str("[broken = ").is_err());
        assert_eq!(manager.get(), custom);

        assert!(manager
            .reload_from_str("[history]\nignore_patterns = [\"(\"]\n")
            .is_err());
        assert_eq!(manager.get(), custom);

        let mut next = custom;
        next.appearance.theme = "zyse-light".to_string();
        let next_toml = toml::to_string_pretty(&next).expect("serialize next");
        let reloaded = manager.reload_from_str(&next_toml).expect("reload valid");
        assert_eq!(reloaded.appearance.theme, "zyse-light");
        assert_eq!(manager.get().appearance.theme, "zyse-light");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_rejects_invalid_regex_and_out_of_range_numbers() {
        let dir = make_temp_dir("validate");
        let manager = ConfigManager::load_or_create(&dir, sample_profiles()).expect("create");
        let baseline = manager.get();

        let mut bad_regex = baseline.clone();
        bad_regex.history.ignore_patterns = vec!["[unclosed".to_string()];
        assert!(manager.update(bad_regex).is_err());
        assert_eq!(manager.get(), baseline);

        let mut bad_font = baseline.clone();
        bad_font.appearance.font_size = 7.5;
        assert!(validate_config(&bad_font).is_err());
        bad_font.appearance.font_size = 37.0;
        assert!(validate_config(&bad_font).is_err());
        bad_font.appearance.font_size = f64::NAN;
        assert!(validate_config(&bad_font).is_err());

        let mut bad_line = baseline.clone();
        bad_line.appearance.line_height = 0.8;
        assert!(validate_config(&bad_line).is_err());
        bad_line.appearance.line_height = 2.3;
        assert!(validate_config(&bad_line).is_err());

        let mut bad_opacity = baseline.clone();
        bad_opacity.appearance.opacity = 0.2;
        assert!(validate_config(&bad_opacity).is_err());
        bad_opacity.appearance.opacity = 1.1;
        assert!(validate_config(&bad_opacity).is_err());

        let mut bad_retention = baseline.clone();
        bad_retention.history.retention_days = 0;
        assert!(validate_config(&bad_retention).is_err());
        bad_retention.history.retention_days = 3651;
        assert!(validate_config(&bad_retention).is_err());

        let mut bad_notify = baseline.clone();
        bad_notify.general.notify_after_secs = 86_401;
        assert!(validate_config(&bad_notify).is_err());

        let mut edge_ok = baseline;
        edge_ok.appearance.font_size = 8.0;
        edge_ok.appearance.line_height = 2.2;
        edge_ok.appearance.opacity = 0.3;
        edge_ok.history.retention_days = 1;
        edge_ok.general.notify_after_secs = 86_400;
        assert!(validate_config(&edge_ok).is_ok());

        // Blank profile name/command must be rejected.
        let mut blank_name = edge_ok.clone();
        blank_name.profiles[0].name = "   ".to_string();
        assert!(validate_config(&blank_name).is_err());

        let mut blank_cmd = edge_ok.clone();
        blank_cmd.profiles[0].command = "".to_string();
        assert!(validate_config(&blank_cmd).is_err());

        // Empty profiles in update preserves existing non-empty profiles.
        let mut empty_profiles = edge_ok.clone();
        empty_profiles.profiles.clear();
        let saved = manager.update(empty_profiles).expect("preserve existing profiles");
        assert_eq!(saved.profiles.len(), 2);
        assert_eq!(manager.get().profiles.len(), 2);

        // Invalid custom theme colors must be rejected; valid hex and rgba selection allowed.
        let mut good_theme = edge_ok.clone();
        good_theme.custom_themes.insert(
            "valid".to_string(),
            CustomTheme {
                name: "Valid".to_string(),
                background: "#0f172a".to_string(),
                foreground: "#fff".to_string(),
                cursor: "#2dd4bfcc".to_string(),
                selection_background: Some("rgba(56, 189, 248, 0.3)".to_string()),
                black: "#000000".to_string(),
                red: "#ff0000".to_string(),
                green: "#00ff00".to_string(),
                yellow: "#ffff00".to_string(),
                blue: "#0000ff".to_string(),
                magenta: "#ff00ff".to_string(),
                cyan: "#00ffff".to_string(),
                white: "#ffffff".to_string(),
                bright_black: "#555555".to_string(),
                bright_red: "#ff5555".to_string(),
                bright_green: "#55ff55".to_string(),
                bright_yellow: "#ffff55".to_string(),
                bright_blue: "#5555ff".to_string(),
                bright_magenta: "#ff55ff".to_string(),
                bright_cyan: "#55ffff".to_string(),
                bright_white: "#ffffff".to_string(),
            },
        );
        assert!(validate_config(&good_theme).is_ok());

        let mut bad_hex = good_theme.clone();
        bad_hex.custom_themes.get_mut("valid").unwrap().background =
            "#0f172a; background: url(evil)".to_string();
        assert!(validate_config(&bad_hex).is_err());

        let mut bad_sel = good_theme;
        bad_sel
            .custom_themes
            .get_mut("valid")
            .unwrap()
            .selection_background = Some("rgba(300, 0, 0, 0.5)".to_string());
        assert!(validate_config(&bad_sel).is_err());

        let mut bad_hk = edge_ok;
        bad_hk.general.global_hotkey = "Space".to_string();
        assert!(validate_config(&bad_hk).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_allowed_external_enforces_url_scheme_and_local_extension_policy() {
        let dir = make_temp_dir("external");
        let safe_file = dir.join("notes.txt");
        let unsafe_bat = dir.join("evil.bat");
        let unsafe_ps1 = dir.join("evil.ps1");
        let unsafe_exe = dir.join("evil.exe");
        let unsafe_url = dir.join("evil.url");
        let unsafe_wsh = dir.join("evil.wsh");
        let unsafe_cpl = dir.join("evil.cpl");
        let unsafe_msc = dir.join("evil.msc");
        let unsafe_msp = dir.join("evil.msp");
        let unsafe_chm = dir.join("evil.chm");
        let unsafe_jar = dir.join("evil.jar");
        let unsafe_scf = dir.join("evil.scf");
        fs::write(&safe_file, "hello").expect("write safe file");
        fs::write(&unsafe_bat, "@echo off").expect("write bat file");
        fs::write(&unsafe_ps1, "Write-Host hi").expect("write ps1 file");
        fs::write(&unsafe_exe, "MZ").expect("write exe file");
        fs::write(&unsafe_url, "[InternetShortcut]").expect("write url file");
        fs::write(&unsafe_wsh, "wsh").expect("write wsh file");
        fs::write(&unsafe_cpl, "cpl").expect("write cpl file");
        fs::write(&unsafe_msc, "msc").expect("write msc file");
        fs::write(&unsafe_msp, "msp").expect("write msp file");
        fs::write(&unsafe_chm, "chm").expect("write chm file");
        fs::write(&unsafe_jar, "jar").expect("write jar file");
        fs::write(&unsafe_scf, "scf").expect("write scf file");

        assert!(is_allowed_external("https://example.com"));
        assert!(is_allowed_external("HTTPS://example.com/path?a=1#b"));
        assert!(is_allowed_external("http://localhost:3000"));
        assert!(is_allowed_external(&dir.to_string_lossy()));
        assert!(is_allowed_external(&safe_file.to_string_lossy()));

        assert!(!is_allowed_external(""));
        assert!(!is_allowed_external("   "));
        assert!(!is_allowed_external("https://example.com\n"));
        assert!(!is_allowed_external("https://example.com\0"));
        assert!(!is_allowed_external("https://"));
        assert!(!is_allowed_external("javascript:alert(1)"));
        assert!(!is_allowed_external("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_allowed_external("vbscript:foo"));
        assert!(!is_allowed_external("data:text/html,<script>alert(1)</script>"));
        assert!(!is_allowed_external("ms-msdt:/id PCWDiagnostic"));
        assert!(!is_allowed_external("cmd:/c whoami"));
        assert!(!is_allowed_external(r"C:\evil.bat"));
        assert!(!is_allowed_external(r"C:\dir\evil.bat::$DATA"));
        assert!(!is_allowed_external(r"C:\dir\notes.txt:stream"));
        assert!(!is_allowed_external(&format!(
            "{}:stream",
            safe_file.to_string_lossy()
        )));
        assert!(!is_allowed_external(r"\\server\share\file.txt"));
        assert!(!is_allowed_external("//server/share/file.txt"));
        assert!(!is_allowed_external(r"\\?\C:\foo"));
        assert!(!is_allowed_external(r"\\.\pipe\foo"));
        assert!(!is_allowed_external(&unsafe_bat.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_ps1.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_exe.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_url.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_wsh.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_cpl.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_msc.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_msp.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_chm.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_jar.to_string_lossy()));
        assert!(!is_allowed_external(&unsafe_scf.to_string_lossy()));

        // Trailing dots/spaces on blocked extensions must be blocked.
        assert!(has_blocked_extension(r"C:\dir\evil.exe."));
        assert!(has_blocked_extension(r"C:\dir\evil.bat  "));
        assert!(!has_blocked_extension(r"C:\dir\notes.txt"));

        // Regression (#2): symlink with benign .txt extension targeting .exe must be blocked.
        #[cfg(windows)]
        {
            let link_txt = dir.join("innocent.txt");
            if std::os::windows::fs::symlink_file(&unsafe_exe, &link_txt).is_ok() {
                assert!(!is_allowed_external(&link_txt.to_string_lossy()));
            }
        }
        #[cfg(unix)]
        {
            let link_txt = dir.join("innocent.txt");
            if std::os::unix::fs::symlink(&unsafe_exe, &link_txt).is_ok() {
                assert!(!is_allowed_external(&link_txt.to_string_lossy()));
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
