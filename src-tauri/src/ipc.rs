use crate::config::{
    apply_config_to_handles, emit_config_changed, AppConfig, AppStateHandles, ConfigManager,
    RestoreSessionMode,
};
use crate::error::{AppError, AppResult};
use crate::pty::manager::{PtyManager, SpawnResult};
use crate::pty::session::{DataSink, EventSink, SessionEventCtx, ShellLifecycleEvent};
use crate::shell::{ShellKind, ShellProfile};
use crate::store::{
    now_unix_ms, Db, DirFavorite, DirFavoritesStore, DirHit, DirStore, Favorite, FavoritesStore,
    HistoryHit, HistoryStore, LayoutSummary, LayoutsStore, PrivacyFilter, SshHost, SshHostsStore,
    LAST_SESSION_KEY,
};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBootstrap {
    pub layout_name: Option<String>,
    pub initial_state: Option<String>,
    pub initial_cwd: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBootstrapPayload {
    pub config: AppConfig,
    pub profiles: Vec<ShellProfile>,
    pub bootstrap: Option<WindowBootstrap>,
    pub layout_json: Option<String>,
    pub start_hidden: bool,
    pub dir_favorites: Vec<DirFavorite>,
    pub is_primary: bool,
    pub pending_cwds: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrimaryChangedPayload {
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCwdPayload {
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowShownPayload {
    pub suppress_default_tab: bool,
}

pub struct AppState {
    pub pty_manager: Arc<PtyManager>,
    pub profiles: Arc<RwLock<Vec<ShellProfile>>>,
    pub data_dir: PathBuf,
    pub db: Db,
    pub window_bootstrap: Mutex<HashMap<String, WindowBootstrap>>,
    pub history_store: HistoryStore,
    pub dir_store: DirStore,
    pub dir_favorites_store: DirFavoritesStore,
    pub favorites_store: FavoritesStore,
    pub ssh_hosts_store: SshHostsStore,
    pub layouts_store: LayoutsStore,
    pub privacy_filter: Arc<RwLock<PrivacyFilter>>,
    pub capture_from_shell: Arc<AtomicBool>,
    pub config_manager: Arc<ConfigManager>,
    pub app_exiting: Arc<AtomicBool>,
    pub initial_start_hidden: AtomicBool,
    pub primary_window_label: Mutex<String>,
    pub bootstrapped_windows: Mutex<HashSet<String>>,
    pub pending_open_cwds: Mutex<HashMap<String, Vec<String>>>,
}

impl AppState {
    pub fn handles(&self) -> AppStateHandles {
        AppStateHandles {
            profiles: Arc::clone(&self.profiles),
            privacy_filter: Arc::clone(&self.privacy_filter),
            capture_from_shell: Arc::clone(&self.capture_from_shell),
        }
    }

    pub fn is_exiting(&self) -> bool {
        self.app_exiting.load(Ordering::SeqCst)
    }

    pub fn is_window_bootstrapped(&self, label: &str) -> bool {
        self.bootstrapped_windows.lock().contains(label)
    }

    pub fn queue_open_cwd_if_unbootstrapped(&self, label: &str, cwd: &str) -> bool {
        let bootstrapped = self.bootstrapped_windows.lock();
        if bootstrapped.contains(label) {
            return false;
        }
        self.pending_open_cwds
            .lock()
            .entry(label.to_string())
            .or_default()
            .push(cwd.to_string());
        true
    }
}

pub(crate) fn select_next_primary(current: &str, alive_labels: &[String]) -> Option<String> {
    if alive_labels.iter().any(|l| l == current) {
        return Some(current.to_string());
    }
    if alive_labels.iter().any(|l| l == "main") {
        return Some("main".to_string());
    }
    alive_labels.iter().min().cloned()
}

pub(crate) fn choose_new_window_label(alive_labels: &[String], uuid_simple: &str) -> String {
    if alive_labels.is_empty() {
        "main".to_string()
    } else {
        format!("win-{uuid_simple}")
    }
}

pub(crate) fn should_ignore_secondary_launch(argv: &[String]) -> bool {
    crate::autostart::is_autostart_arg(argv)
        && crate::context_menu::parse_cwd_from_args(argv).is_none()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PromptReadyPayload {
    pane_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandStartPayload {
    pane_id: String,
    seq: u64,
    command: Option<String>,
    started_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandEndPayload {
    pane_id: String,
    seq: u64,
    exit_code: Option<i32>,
    duration_ms: Option<i64>,
    command: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CwdPayload {
    pane_id: String,
    cwd: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PtyExitPayload {
    pane_id: String,
    exit_code: Option<i32>,
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn pty_spawn(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    profile: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    pane_id: Option<String>,
    on_data: Channel<InvokeResponseBody>,
) -> AppResult<SpawnResult> {
    let profile_spec = state
        .profiles
        .read()
        .iter()
        .find(|item| item.name == profile)
        .cloned()
        .ok_or_else(|| AppError::NotFound(format!("profile not found: {profile}")))?;

    let data_sink: DataSink =
        Arc::new(move |chunk: Vec<u8>| on_data.send(InvokeResponseBody::Raw(chunk)).is_ok());

    let history_store = state.history_store.clone();
    let dir_store = state.dir_store.clone();
    let privacy_filter = Arc::clone(&state.privacy_filter);
    let capture_from_shell = Arc::clone(&state.capture_from_shell);
    let event_sink: EventSink = Arc::new(move |ctx: SessionEventCtx| {
        persist_shell_event(
            &history_store,
            &dir_store,
            &privacy_filter,
            capture_from_shell.load(Ordering::Relaxed),
            &ctx,
        );
        emit_shell_event(&app, &privacy_filter, ctx);
    });

    state.pty_manager.spawn(
        window.label().to_string(),
        &profile_spec,
        cwd,
        cols,
        rows,
        pane_id,
        data_sink,
        event_sink,
    )
}

#[tauri::command]
pub async fn pty_write(state: State<'_, AppState>, pane_id: String, data: String) -> AppResult<()> {
    let manager = Arc::clone(&state.pty_manager);
    tauri::async_runtime::spawn_blocking(move || manager.write(&pane_id, data.as_bytes()))
        .await
        .map_err(|e| AppError::Pty(format!("failed to join pty_write task: {e}")))?
}

#[tauri::command]
pub fn pty_resize(
    state: State<'_, AppState>,
    pane_id: String,
    cols: u16,
    rows: u16,
) -> AppResult<()> {
    state.pty_manager.resize(&pane_id, cols, rows)
}

#[tauri::command]
pub async fn pty_kill(state: State<'_, AppState>, pane_id: String) -> AppResult<()> {
    let manager = Arc::clone(&state.pty_manager);
    tauri::async_runtime::spawn_blocking(move || manager.kill(&pane_id))
        .await
        .map_err(|e| AppError::Pty(format!("failed to join pty_kill task: {e}")))?
}

#[tauri::command]
pub fn pty_has_child_process(state: State<'_, AppState>, pane_id: String) -> bool {
    state.pty_manager.has_child_process(&pane_id)
}

#[tauri::command]
pub fn profiles_list(state: State<'_, AppState>) -> Vec<ShellProfile> {
    state.profiles.read().clone()
}

#[tauri::command]
pub fn history_record_best_effort(
    state: State<'_, AppState>,
    command: String,
    cwd: Option<String>,
    shell: String,
) -> AppResult<()> {
    if !state.capture_from_shell.load(Ordering::Relaxed) {
        return Ok(());
    }
    let filter = state.privacy_filter.read();
    let _ = state.history_store.record_run(
        &command,
        cwd.as_deref(),
        &shell,
        None,
        now_unix_ms(),
        None,
        &filter,
    )?;
    Ok(())
}

#[tauri::command]
pub fn history_search(
    state: State<'_, AppState>,
    query: String,
    cwd: Option<String>,
    limit: usize,
) -> AppResult<Vec<HistoryHit>> {
    state.history_store.search(&query, cwd.as_deref(), limit)
}

#[tauri::command]
pub fn history_delete(state: State<'_, AppState>, command: String) -> AppResult<()> {
    state.history_store.delete(&command)
}

#[tauri::command]
pub fn history_clear(state: State<'_, AppState>) -> AppResult<()> {
    state.history_store.clear()
}

#[tauri::command]
pub fn dirs_search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> AppResult<Vec<DirHit>> {
    state.dir_store.search(&query, limit)
}

#[tauri::command]
pub fn favorites_list(state: State<'_, AppState>) -> AppResult<Vec<Favorite>> {
    state.favorites_store.list()
}

#[tauri::command]
pub fn favorites_upsert(state: State<'_, AppState>, item: Favorite) -> AppResult<Favorite> {
    state.favorites_store.upsert(item)
}

#[tauri::command]
pub fn favorites_delete(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.favorites_store.delete(id)
}

#[tauri::command]
pub fn dir_favorites_list(state: State<'_, AppState>) -> AppResult<Vec<DirFavorite>> {
    state.dir_favorites_store.list()
}

pub fn emit_dir_favorites_changed(app: &AppHandle, store: &DirFavoritesStore) {
    let items = match store.list() {
        Ok(items) => items,
        Err(err) => {
            tracing::warn!("failed to list dir_favorites for broadcast: {err}");
            return;
        }
    };
    let labels: Vec<String> = app.webview_windows().into_keys().collect();
    for label in labels {
        if let Err(err) = app.emit_to(&label, "dir-favorites://changed", &items) {
            tracing::debug!("failed to emit dir-favorites://changed to {label}: {err}");
        }
    }
}

#[tauri::command]
pub fn dir_favorites_upsert(
    app: AppHandle,
    state: State<'_, AppState>,
    item: DirFavorite,
) -> AppResult<DirFavorite> {
    let saved = state.dir_favorites_store.upsert(item, now_unix_ms())?;
    emit_dir_favorites_changed(&app, &state.dir_favorites_store);
    Ok(saved)
}

#[tauri::command]
pub fn dir_favorites_toggle(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    name: Option<String>,
) -> AppResult<Option<DirFavorite>> {
    let result = state
        .dir_favorites_store
        .toggle(&path, name.as_deref(), now_unix_ms())?;
    emit_dir_favorites_changed(&app, &state.dir_favorites_store);
    Ok(result)
}

#[tauri::command]
pub fn dir_favorites_delete(app: AppHandle, state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.dir_favorites_store.delete(id)?;
    emit_dir_favorites_changed(&app, &state.dir_favorites_store);
    Ok(())
}

#[tauri::command]
pub fn layout_save(state: State<'_, AppState>, name: String, json: String) -> AppResult<()> {
    state.layouts_store.save(&name, &json, now_unix_ms())
}

#[tauri::command]
pub fn layout_load(state: State<'_, AppState>, name: String) -> AppResult<Option<String>> {
    state.layouts_store.load(&name)
}

#[tauri::command]
pub fn layout_list(state: State<'_, AppState>) -> AppResult<Vec<LayoutSummary>> {
    state.layouts_store.list()
}

#[tauri::command]
pub fn layout_delete(state: State<'_, AppState>, name: String) -> AppResult<()> {
    state.layouts_store.delete(&name)
}

#[tauri::command]
pub fn config_get(state: State<'_, AppState>) -> AppConfig {
    state.config_manager.get()
}

#[tauri::command]
pub async fn config_update(
    app: AppHandle,
    state: State<'_, AppState>,
    config: AppConfig,
) -> AppResult<AppConfig> {
    let config_manager = Arc::clone(&state.config_manager);
    let handles = state.handles();
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _apply_guard = config_manager.lock_apply();
        let prev_cfg = config_manager.get();
        let mut candidate = config;
        if candidate.profiles.is_empty() {
            candidate.profiles = prev_cfg.profiles.clone();
        }
        let _ = crate::config::validate_config(&candidate)?;
        let prev_hotkey = prev_cfg.general.global_hotkey;
        let desired_hk = candidate.general.global_hotkey.trim();
        let hotkey_changed = prev_hotkey.trim() != desired_hk
            || (!desired_hk.is_empty() && !crate::hotkey::is_registered());
        if hotkey_changed {
            crate::hotkey::update_hotkey(&app_handle, &candidate.general.global_hotkey)?;
        }

        match config_manager.update_with(candidate, |saved, filter| {
            apply_config_to_handles(saved, filter, &handles);
            emit_config_changed(&app_handle, saved);
        }) {
            Ok(saved) => Ok(saved),
            Err(err) => {
                if hotkey_changed {
                    let _ = crate::hotkey::update_hotkey(&app_handle, &prev_hotkey);
                }
                Err(err)
            }
        }
    })
    .await
    .map_err(|e| AppError::Config(format!("failed to join config_update: {e}")))?
}

#[tauri::command]
pub fn config_open_file(state: State<'_, AppState>) -> AppResult<()> {
    open::that_detached(state.config_manager.path()).map_err(AppError::Io)
}

#[tauri::command]
pub fn open_external(target: String) -> AppResult<()> {
    crate::config::open_external(&target)
}

#[tauri::command]
pub fn window_take_bootstrap(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Option<WindowBootstrap> {
    state.window_bootstrap.lock().remove(window.label())
}

#[tauri::command]
pub fn app_bootstrap(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<AppBootstrapPayload> {
    let config = state.config_manager.get();
    let profiles = state.profiles.read().clone();
    let label = window.label();
    let bootstrap = state.window_bootstrap.lock().remove(label);

    let is_primary = {
        let mut primary = state.primary_window_label.lock();
        if *primary == label {
            true
        } else if window.app_handle().get_webview_window(primary.as_str()).is_none() {
            *primary = label.to_string();
            true
        } else {
            false
        }
    };

    let layout_json = if let Some(name) = bootstrap.as_ref().and_then(|b| b.layout_name.as_deref()) {
        match state.layouts_store.load(name) {
            Ok(json) => json,
            Err(err) => {
                tracing::warn!("failed to preload bootstrap layout '{name}': {err}");
                None
            }
        }
    } else if is_primary
        && bootstrap
            .as_ref()
            .and_then(|b| b.initial_cwd.as_deref())
            .is_none()
        && config.general.restore_session != RestoreSessionMode::Never
    {
        match state.layouts_store.load(LAST_SESSION_KEY) {
            Ok(json) => json,
            Err(err) => {
                tracing::warn!("failed to preload last session layout: {err}");
                None
            }
        }
    } else {
        None
    };

    let start_hidden = if is_primary {
        state.initial_start_hidden.swap(false, Ordering::SeqCst)
            && !window.is_visible().unwrap_or(false)
    } else {
        false
    };

    let pending_cwds = {
        let mut bootstrapped = state.bootstrapped_windows.lock();
        bootstrapped.insert(label.to_string());
        state
            .pending_open_cwds
            .lock()
            .remove(label)
            .unwrap_or_default()
    };

    let dir_favorites = match state.dir_favorites_store.list() {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!("failed to preload dir_favorites: {err}");
            Vec::new()
        }
    };

    Ok(AppBootstrapPayload {
        config,
        profiles,
        bootstrap,
        layout_json,
        start_hidden,
        dir_favorites,
        is_primary,
        pending_cwds,
    })
}

pub fn resolve_primary_window(app: &AppHandle) -> Option<WebviewWindow> {
    let alive_map = app.webview_windows();
    if alive_map.is_empty() {
        return None;
    }
    let alive_labels: Vec<String> = alive_map.keys().cloned().collect();
    if let Some(state) = app.try_state::<AppState>() {
        let mut primary = state.primary_window_label.lock();
        let next = select_next_primary(&primary, &alive_labels)?;
        if *primary != next {
            *primary = next.clone();
        }
        return alive_map.get(&next).cloned();
    }
    alive_map
        .get("main")
        .cloned()
        .or_else(|| alive_labels.iter().min().and_then(|k| alive_map.get(k).cloned()))
}

pub fn on_window_destroyed(app: &AppHandle, label: &str) {
    let promoted = if let Some(state) = app.try_state::<AppState>() {
        state.window_bootstrap.lock().remove(label);
        state.bootstrapped_windows.lock().remove(label);
        state.pending_open_cwds.lock().remove(label);
        let mut primary = state.primary_window_label.lock();
        if *primary == label {
            let alive_labels: Vec<String> = app
                .webview_windows()
                .into_keys()
                .filter(|k| k != label)
                .collect();
            if let Some(next) = select_next_primary("", &alive_labels) {
                *primary = next.clone();
                Some(next)
            } else {
                *primary = "main".to_string();
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    if let Some(next_label) = promoted {
        if let Err(err) = app.emit_to(
            &next_label,
            "app://primary-changed",
            PrimaryChangedPayload { is_primary: true },
        ) {
            tracing::debug!("failed to emit app://primary-changed to {next_label}: {err}");
        }
    }
}

pub fn show_and_focus_primary(
    app: &AppHandle,
    suppress_default_tab: bool,
) -> AppResult<Option<String>> {
    let Some(win) = resolve_primary_window(app) else {
        return Ok(None);
    };
    let label = win.label().to_string();
    if let Some(state) = app.try_state::<AppState>() {
        state.initial_start_hidden.store(false, Ordering::SeqCst);
    }
    win.show().map_err(|e| AppError::Tauri(e.to_string()))?;
    let _ = win.unminimize();
    let _ = win.set_focus();
    if let Err(err) = app.emit_to(
        &label,
        "app://window-shown",
        WindowShownPayload {
            suppress_default_tab,
        },
    ) {
        tracing::debug!("failed to emit app://window-shown to {label}: {err}");
    }
    Ok(Some(label))
}

pub fn show_and_focus_main(app: &AppHandle, suppress_default_tab: bool) -> AppResult<bool> {
    Ok(show_and_focus_primary(app, suppress_default_tab)?.is_some())
}

pub fn toggle_main_window(app: &AppHandle) -> AppResult<()> {
    let Some(primary_win) = resolve_primary_window(app) else {
        return create_app_window(app, None, None, None);
    };
    let label = primary_win.label().to_string();
    let visible = primary_win.is_visible().unwrap_or(false);
    let minimized = primary_win.is_minimized().unwrap_or(false);
    let focused = primary_win.is_focused().unwrap_or(false);
    if visible && !minimized && focused {
        primary_win
            .hide()
            .map_err(|e| AppError::Tauri(e.to_string()))?;
        if let Err(err) = app.emit_to(&label, "app://window-hidden", ()) {
            tracing::debug!("failed to emit app://window-hidden to {label}: {err}");
        }
        Ok(())
    } else {
        let _ = show_and_focus_primary(app, false)?;
        Ok(())
    }
}

#[tauri::command]
pub fn window_hide_to_tray(app: AppHandle, window: WebviewWindow) -> AppResult<()> {
    window.hide().map_err(|e| AppError::Tauri(e.to_string()))?;
    if let Err(err) = app.emit_to(window.label(), "app://window-hidden", ()) {
        tracing::debug!(
            "failed to emit app://window-hidden to {}: {err}",
            window.label()
        );
    }
    Ok(())
}

#[tauri::command]
pub fn app_quit_now(app: AppHandle, state: State<'_, AppState>) {
    state.app_exiting.store(true, Ordering::SeqCst);
    state.pty_manager.kill_all();
    app.exit(0);
}

#[tauri::command]
pub async fn context_menu_status() -> AppResult<crate::context_menu::ContextMenuStatus> {
    tauri::async_runtime::spawn_blocking(crate::context_menu::status)
        .await
        .map_err(|e| AppError::Config(format!("failed to check context menu status: {e}")))?
}

#[tauri::command]
pub async fn context_menu_set(enabled: bool) -> AppResult<crate::context_menu::ContextMenuStatus> {
    tauri::async_runtime::spawn_blocking(move || crate::context_menu::set_registered(enabled))
        .await
        .map_err(|e| AppError::Config(format!("failed to update context menu: {e}")))?
}

#[tauri::command]
pub async fn autostart_status() -> AppResult<crate::autostart::AutostartStatus> {
    tauri::async_runtime::spawn_blocking(crate::autostart::status)
        .await
        .map_err(|e| AppError::Config(format!("failed to check autostart status: {e}")))?
}

#[tauri::command]
pub async fn autostart_set(enabled: bool) -> AppResult<crate::autostart::AutostartStatus> {
    tauri::async_runtime::spawn_blocking(move || crate::autostart::set_enabled(enabled))
        .await
        .map_err(|e| AppError::Config(format!("failed to update autostart setting: {e}")))?
}

#[tauri::command]
pub async fn fs_list_dir(
    path: Option<String>,
    show_hidden: bool,
) -> AppResult<crate::fs_browse::DirListing> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::fs_browse::list_directory(path.as_deref(), show_hidden)
    })
    .await
    .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to list dir: {e}"))))?
}

#[tauri::command]
pub async fn fs_resolve_dir(path: String, base_cwd: Option<String>) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::fs_browse::resolve_existing_dir(&path, base_cwd.as_deref())
    })
    .await
    .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to resolve dir: {e}"))))?
}

#[tauri::command]
pub async fn fs_inspect_paths(paths: Vec<String>) -> AppResult<Vec<crate::fs_browse::DroppedPathInfo>> {
    tauri::async_runtime::spawn_blocking(move || crate::fs_browse::inspect_dropped_paths(&paths))
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to inspect paths: {e}"))))
}

#[tauri::command]
pub async fn git_info(cwd: String) -> AppResult<Option<crate::git_info::GitInfo>> {
    tauri::async_runtime::spawn_blocking(move || crate::git_info::inspect_git_info(&cwd))
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to inspect git info: {e}"))))
}

#[tauri::command]
pub async fn clink_status() -> AppResult<bool> {
    tauri::async_runtime::spawn_blocking(crate::shell::detect_clink)
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to detect clink: {e}"))))
}

pub fn emit_ssh_hosts_changed(app: &AppHandle, store: &SshHostsStore) {
    let items = match store.list() {
        Ok(items) => items,
        Err(err) => {
            tracing::warn!("failed to list ssh_hosts for broadcast: {err}");
            return;
        }
    };
    let labels: Vec<String> = app.webview_windows().into_keys().collect();
    for label in labels {
        if let Err(err) = app.emit_to(&label, "ssh-hosts://changed", &items) {
            tracing::debug!("failed to emit ssh-hosts://changed to {label}: {err}");
        }
    }
}

#[tauri::command]
pub async fn ssh_list_all(state: State<'_, AppState>) -> AppResult<crate::ssh::SshOverview> {
    let store = state.ssh_hosts_store.clone();
    tauri::async_runtime::spawn_blocking(move || crate::ssh::load_ssh_overview(&store))
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to list ssh hosts: {e}"))))?
}

#[tauri::command]
pub async fn ssh_list_keys() -> AppResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(crate::ssh::list_ssh_keys)
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to list ssh keys: {e}"))))?
}

#[tauri::command]
pub async fn ssh_upload_key(
    file_name: String,
    content: String,
    overwrite: bool,
) -> AppResult<crate::ssh::SshKeyUploadResult> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::ssh::upload_ssh_key(&file_name, &content, overwrite)
    })
    .await
    .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to upload ssh key: {e}"))))?
}

#[tauri::command]
pub fn ssh_host_upsert(
    app: AppHandle,
    state: State<'_, AppState>,
    item: SshHost,
    password: Option<String>,
    clear_password: Option<bool>,
) -> AppResult<SshHost> {
    let clear = clear_password.unwrap_or(false);
    let new_secret = match password.as_deref() {
        Some(raw) if !raw.is_empty() && !clear => Some(crate::ssh_secrets::validate_ssh_password(raw)?),
        _ => None,
    };
    let is_new = item.id.is_none();
    let mut saved = state.ssh_hosts_store.upsert(item)?;
    let host_id = saved
        .id
        .ok_or_else(|| AppError::Db("missing ssh host id after upsert".to_string()))?;

    if clear {
        crate::ssh_secrets::delete_password(host_id)?;
        state.ssh_hosts_store.set_has_password(host_id, false)?;
        saved.has_password = false;
    } else if let Some(secret) = new_secret {
        if let Err(err) = crate::ssh_secrets::set_password(host_id, &secret) {
            if is_new {
                let _ = state.ssh_hosts_store.delete(host_id);
            }
            return Err(err);
        }
        state.ssh_hosts_store.set_has_password(host_id, true)?;
        saved.has_password = true;
    }

    emit_ssh_hosts_changed(&app, &state.ssh_hosts_store);
    Ok(saved)
}

#[tauri::command]
pub fn ssh_host_delete(app: AppHandle, state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.ssh_hosts_store.delete(id)?;
    if let Err(err) = crate::ssh_secrets::delete_password(id) {
        tracing::warn!("failed to delete saved password for ssh host {id}: {err}");
    }
    emit_ssh_hosts_changed(&app, &state.ssh_hosts_store);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn pty_spawn_ssh(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    target: crate::ssh::SshConnectTarget,
    cols: u16,
    rows: u16,
    pane_id: Option<String>,
    on_data: Channel<InvokeResponseBody>,
) -> AppResult<SpawnResult> {
    let ssh_bin = crate::ssh::resolve_ssh_binary()
        .ok_or_else(|| AppError::NotFound("未检测到 OpenSSH (ssh) 客户端".to_string()))?;
    let details =
        crate::ssh::build_ssh_launch_details(&target, &state.ssh_hosts_store, &ssh_bin)?;

    let mut password_warning: Option<String> = None;
    let ssh_auto_password = if details.has_password {
        if let Some(id) = details.saved_id {
            match crate::ssh_secrets::get_password(id) {
                Ok(Some(secret)) => Some(crate::ssh_secrets::SshAutoPassword::new(
                    secret,
                    details.target_host.clone().unwrap_or_default(),
                    details.has_proxy_jump,
                )),
                Ok(None) => {
                    password_warning = Some(
                        "未在系统凭据管理器中找到已保存密码，请手动输入或重新编辑保存".to_string(),
                    );
                    None
                }
                Err(err) => {
                    password_warning = Some(format!("读取已保存密码失败，请手动输入：{err}"));
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let data_sink: DataSink =
        Arc::new(move |chunk: Vec<u8>| on_data.send(InvokeResponseBody::Raw(chunk)).is_ok());

    let history_store = state.history_store.clone();
    let dir_store = state.dir_store.clone();
    let privacy_filter = Arc::clone(&state.privacy_filter);
    let capture_from_shell = Arc::clone(&state.capture_from_shell);
    let app_for_events = app.clone();
    let event_sink: EventSink = Arc::new(move |ctx: SessionEventCtx| {
        // SSH sessions do not emit local shell history directly into local command history,
        // and remote OSC 7 paths must not pollute local StatusBar / Git / Explorer state.
        let _ = (&history_store, &dir_store, &capture_from_shell);
        if !matches!(ctx.event, ShellLifecycleEvent::Cwd(_)) {
            emit_shell_event(&app_for_events, &privacy_filter, ctx);
        }
    });

    let mut result = state.pty_manager.spawn_with_ssh_password(
        window.label().to_string(),
        &details.profile,
        None,
        cols,
        rows,
        pane_id,
        ssh_auto_password,
        data_sink,
        event_sink,
    )?;
    if let Some(pw_warn) = password_warning {
        result.warning = Some(match result.warning {
            Some(existing) => format!("{existing}；{pw_warn}"),
            None => pw_warn,
        });
    }

    if let Some(id) = details.saved_id {
        if let Err(err) = state.ssh_hosts_store.touch_connected(id, now_unix_ms()) {
            tracing::warn!("failed to update last_connected_at for ssh host {id}: {err}");
        } else {
            emit_ssh_hosts_changed(&app, &state.ssh_hosts_store);
        }
    }

    Ok(result)
}

#[tauri::command]
pub async fn backup_export(state: State<'_, AppState>) -> AppResult<String> {
    let db = state.db.clone();
    let cfg = state.config_manager.get();
    tauri::async_runtime::spawn_blocking(move || {
        crate::backup::export_backup(&db, &cfg, now_unix_ms())
    })
    .await
    .map_err(|e| AppError::Io(std::io::Error::other(format!("failed to export backup: {e}"))))?
}

#[tauri::command]
pub async fn backup_import(
    app: AppHandle,
    state: State<'_, AppState>,
    json: String,
    mode: crate::backup::BackupImportMode,
) -> AppResult<crate::backup::BackupImportReport> {
    let db = state.db.clone();
    let config_manager = Arc::clone(&state.config_manager);
    let handles = state.handles();
    let dir_favorites_store = state.dir_favorites_store.clone();
    let ssh_hosts_store = state.ssh_hosts_store.clone();
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _apply_guard = config_manager.lock_apply();
        let prev_cfg = config_manager.get();
        let (bundle, mut next_cfg) =
            crate::backup::prepare_and_validate_backup(&json, prev_cfg.profiles.clone())?;

        let prev_hotkey = prev_cfg.general.global_hotkey.clone();
        let desired_hk = next_cfg.general.global_hotkey.trim();
        let mut hotkey_changed = prev_hotkey.trim() != desired_hk
            || (!desired_hk.is_empty() && !crate::hotkey::is_registered());
        let mut hotkey_warning: Option<String> = None;
        if hotkey_changed {
            if let Err(err) =
                crate::hotkey::update_hotkey(&app_handle, &next_cfg.general.global_hotkey)
            {
                hotkey_warning = Some(format!("全局快捷键未能应用（保留原设置）：{err}"));
                next_cfg.general.global_hotkey = prev_hotkey.clone();
                hotkey_changed = false;
            }
        }

        let replaced_pw_host_ids: Vec<i64> = if mode == crate::backup::BackupImportMode::Replace {
            ssh_hosts_store
                .list()
                .unwrap_or_default()
                .into_iter()
                .filter(|h| h.has_password)
                .filter_map(|h| h.id)
                .collect()
        } else {
            Vec::new()
        };

        let mut pending_filter = None;
        let mut report = match crate::backup::apply_db_import_with_hooks(
            &db,
            &bundle,
            mode,
            now_unix_ms(),
            || {
                pending_filter = Some(config_manager.write_disk_only(&next_cfg)?);
                Ok(())
            },
            || {
                if let Err(restore_err) = config_manager.restore_disk_only(&prev_cfg) {
                    tracing::error!(
                        "failed to restore config.toml after backup commit failure: {restore_err}"
                    );
                }
            },
        ) {
            Ok(report) => report,
            Err(err) => {
                if hotkey_changed {
                    let _ = crate::hotkey::update_hotkey(&app_handle, &prev_hotkey);
                }
                return Err(err);
            }
        };

        for old_id in replaced_pw_host_ids {
            if let Err(err) = crate::ssh_secrets::delete_password(old_id) {
                tracing::warn!("failed to clear replaced ssh password for host {old_id}: {err}");
            }
        }

        if let Some(filter) = pending_filter {
            config_manager.commit_memory_only(next_cfg, filter, |saved, f| {
                apply_config_to_handles(saved, f, &handles);
                emit_config_changed(&app_handle, saved);
            });
        }
        report.hotkey_warning = hotkey_warning;

        emit_dir_favorites_changed(&app_handle, &dir_favorites_store);
        emit_ssh_hosts_changed(&app_handle, &ssh_hosts_store);
        Ok(report)
    })
    .await
    .map_err(|e| AppError::Config(format!("failed to join backup_import: {e}")))?
}

pub fn create_app_window(
    app: &AppHandle,
    layout_name: Option<String>,
    initial_state: Option<String>,
    initial_cwd: Option<String>,
) -> AppResult<()> {
    let alive_labels: Vec<String> = app.webview_windows().into_keys().collect();
    let label = choose_new_window_label(&alive_labels, &uuid::Uuid::new_v4().simple().to_string());
    let has_bootstrap = layout_name.is_some() || initial_state.is_some() || initial_cwd.is_some();

    if has_bootstrap {
        if let Some(state) = app.try_state::<AppState>() {
            state.window_bootstrap.lock().insert(
                label.clone(),
                WindowBootstrap {
                    layout_name,
                    initial_state,
                    initial_cwd,
                },
            );
        }
    }
    if label == "main" {
        if let Some(state) = app.try_state::<AppState>() {
            *state.primary_window_label.lock() = "main".to_string();
        }
    }

    let window = match WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("zysecmd")
        .inner_size(1100.0, 700.0)
        .min_inner_size(480.0, 320.0)
        .build()
    {
        Ok(window) => window,
        Err(err) => {
            if has_bootstrap {
                if let Some(state) = app.try_state::<AppState>() {
                    state.window_bootstrap.lock().remove(&label);
                }
            }
            return Err(AppError::Tauri(err.to_string()));
        }
    };

    let app_handle = app.clone();
    let label_for_cleanup = label;
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            on_window_destroyed(&app_handle, &label_for_cleanup);
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn window_new(
    app: AppHandle,
    layout_name: Option<String>,
    initial_state: Option<String>,
    initial_cwd: Option<String>,
) -> AppResult<()> {
    create_app_window(&app, layout_name, initial_state, initial_cwd)
}

fn persist_shell_event(
    history_store: &HistoryStore,
    dir_store: &DirStore,
    privacy_filter: &RwLock<PrivacyFilter>,
    capture_from_shell: bool,
    ctx: &SessionEventCtx,
) {
    match &ctx.event {
        ShellLifecycleEvent::Cwd(cwd) => {
            if let Err(err) = dir_store.record_visit(cwd, now_unix_ms()) {
                tracing::warn!("failed to record dir visit '{cwd}': {err}");
            }
        }
        ShellLifecycleEvent::CommandEnd {
            seq: _,
            exit_code,
            duration_ms,
            command: Some(cmd),
        } if capture_from_shell && (ctx.shell_kind != ShellKind::Cmd || ctx.native_osc_cmd) => {
            let started_at = now_unix_ms().saturating_sub(duration_ms.unwrap_or(0).max(0));
            let filter = privacy_filter.read();
            if let Err(err) = history_store.record_run(
                cmd,
                ctx.cwd.as_deref(),
                &ctx.shell_name,
                *exit_code,
                started_at,
                *duration_ms,
                &filter,
            ) {
                tracing::warn!("failed to record command run: {err}");
            }
        }
        _ => {}
    }
}

fn redact_command_for_event(command: Option<String>, filter: &PrivacyFilter) -> Option<String> {
    command.filter(|cmd| !filter.should_ignore(cmd))
}

fn emit_shell_event(
    app: &AppHandle,
    privacy_filter: &RwLock<PrivacyFilter>,
    ctx: SessionEventCtx,
) {
    let result = match ctx.event {
        ShellLifecycleEvent::PromptReady => app.emit_to(
            &ctx.window_label,
            "shell://prompt-ready",
            PromptReadyPayload {
                pane_id: ctx.pane_id,
            },
        ),
        ShellLifecycleEvent::CommandStart {
            seq,
            command,
            started_at,
        } => {
            let command = redact_command_for_event(command, &privacy_filter.read());
            app.emit_to(
                &ctx.window_label,
                "shell://command-start",
                CommandStartPayload {
                    pane_id: ctx.pane_id,
                    seq,
                    command,
                    started_at,
                },
            )
        }
        ShellLifecycleEvent::CommandEnd {
            seq,
            exit_code,
            duration_ms,
            command,
        } => {
            let command = redact_command_for_event(command, &privacy_filter.read());
            app.emit_to(
                &ctx.window_label,
                "shell://command-end",
                CommandEndPayload {
                    pane_id: ctx.pane_id,
                    seq,
                    exit_code,
                    duration_ms,
                    command,
                },
            )
        }
        ShellLifecycleEvent::Cwd(cwd) => app.emit_to(
            &ctx.window_label,
            "shell://cwd",
            CwdPayload {
                pane_id: ctx.pane_id,
                cwd,
            },
        ),
        ShellLifecycleEvent::Exit { exit_code } => app.emit_to(
            &ctx.window_label,
            "pty://exit",
            PtyExitPayload {
                pane_id: ctx.pane_id,
                exit_code,
            },
        ),
    };

    if let Err(err) = result {
        tracing::debug!("failed to emit shell event to {}: {err}", ctx.window_label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Db;

    fn make_ctx(shell_kind: ShellKind, shell_name: &str, cwd: Option<&str>, event: ShellLifecycleEvent) -> SessionEventCtx {
        SessionEventCtx {
            pane_id: "pane-1".to_string(),
            window_label: "main".to_string(),
            shell_name: shell_name.to_string(),
            shell_kind,
            native_osc_cmd: false,
            cwd: cwd.map(ToOwned::to_owned),
            event,
        }
    }

    #[test]
    fn persist_shell_event_skips_cmd_end_records_pwsh_with_filter_and_tracks_cwd() {
        let db = Db::open_in_memory().expect("open in-memory db");
        let history_store = HistoryStore::new(db.clone());
        let dir_store = DirStore::new(db);
        let filter = RwLock::new(PrivacyFilter::default_filter());

        // cmd.exe CommandEnd must be skipped to prevent double-recording.
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            true,
            &make_ctx(
                ShellKind::Cmd,
                "cmd",
                Some("L:\\aisoft\\rustcmd"),
                ShellLifecycleEvent::CommandEnd {
                    seq: 1,
                    exit_code: None,
                    duration_ms: Some(120),
                    command: Some("dir".to_string()),
                },
            ),
        );
        assert!(history_store
            .search("", None, 10)
            .expect("search history")
            .is_empty());

        // When capture_from_shell is false, non-cmd CommandEnd must also be skipped.
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            false,
            &make_ctx(
                ShellKind::PowerShell,
                "pwsh",
                Some("L:\\aisoft\\rustcmd"),
                ShellLifecycleEvent::CommandEnd {
                    seq: 2,
                    exit_code: Some(0),
                    duration_ms: Some(100),
                    command: Some("git status".to_string()),
                },
            ),
        );
        assert!(history_store
            .search("", None, 10)
            .expect("search history")
            .is_empty());

        // Non-cmd CommandEnd persists normal commands and filters private ones.
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            true,
            &make_ctx(
                ShellKind::PowerShell,
                "pwsh",
                Some("L:\\aisoft\\rustcmd"),
                ShellLifecycleEvent::CommandEnd {
                    seq: 3,
                    exit_code: Some(1),
                    duration_ms: Some(250),
                    command: Some("cargo test".to_string()),
                },
            ),
        );
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            true,
            &make_ctx(
                ShellKind::PowerShell,
                "pwsh",
                Some("L:\\aisoft\\rustcmd"),
                ShellLifecycleEvent::CommandEnd {
                    seq: 4,
                    exit_code: Some(0),
                    duration_ms: Some(50),
                    command: Some(" echo hidden".to_string()),
                },
            ),
        );
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            true,
            &make_ctx(
                ShellKind::Bash,
                "git-bash",
                Some("/tmp"),
                ShellLifecycleEvent::CommandEnd {
                    seq: 5,
                    exit_code: Some(0),
                    duration_ms: Some(30),
                    command: Some("curl -H token=secret".to_string()),
                },
            ),
        );

        let hits = history_store
            .search("", None, 10)
            .expect("search history");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].command, "cargo test");
        assert_eq!(hits[0].fail_count, 1);

        // Cwd events persist directory visits into DirStore.
        persist_shell_event(
            &history_store,
            &dir_store,
            &filter,
            true,
            &make_ctx(
                ShellKind::Cmd,
                "cmd",
                Some("L:\\aisoft\\rustcmd"),
                ShellLifecycleEvent::Cwd("L:\\aisoft\\rustcmd".to_string()),
            ),
        );
        let dirs = dir_store.search("", 10).expect("search dirs");
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].path, "L:\\aisoft\\rustcmd");
        assert_eq!(dirs[0].visit_count, 1);

        // Clink-upgraded cmd.exe CommandEnd MUST persist with exact exit code.
        let mut clink_ctx = make_ctx(
            ShellKind::Cmd,
            "cmd",
            Some("L:\\aisoft\\rustcmd"),
            ShellLifecycleEvent::CommandEnd {
                seq: 6,
                exit_code: Some(2),
                duration_ms: Some(90),
                command: Some("findstr foo bar".to_string()),
            },
        );
        clink_ctx.native_osc_cmd = true;
        persist_shell_event(&history_store, &dir_store, &filter, true, &clink_ctx);
        let hits = history_store.search("findstr", None, 10).expect("search clink hit");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].command, "findstr foo bar");
        assert_eq!(hits[0].fail_count, 1);
    }

    #[test]
    fn redact_command_for_event_hides_sensitive_and_leading_space_commands() {
        let filter = PrivacyFilter::default_filter();

        assert_eq!(
            redact_command_for_event(Some("cargo test".to_string()), &filter),
            Some("cargo test".to_string())
        );
        assert_eq!(redact_command_for_event(None, &filter), None);
        assert_eq!(
            redact_command_for_event(Some(" echo secret".to_string()), &filter),
            None
        );
        assert_eq!(
            redact_command_for_event(Some("export DB_PASSWORD=hunter2".to_string()), &filter),
            None
        );
        assert_eq!(
            redact_command_for_event(Some("curl -H token=abc".to_string()), &filter),
            None
        );
        assert_eq!(
            redact_command_for_event(Some("mysql -u root -p secret".to_string()), &filter),
            None
        );
    }

    #[test]
    fn primary_window_promotion_and_secondary_autostart_rules() {
        let alive_both = vec!["main".to_string(), "win-b".to_string(), "win-a".to_string()];
        assert_eq!(select_next_primary("win-b", &alive_both), Some("win-b".to_string()));
        assert_eq!(select_next_primary("gone", &alive_both), Some("main".to_string()));

        let no_main = vec!["win-b".to_string(), "win-a".to_string()];
        assert_eq!(select_next_primary("main", &no_main), Some("win-a".to_string()));
        assert_eq!(select_next_primary("main", &[]), None);

        assert_eq!(choose_new_window_label(&[], "abc"), "main");
        assert_eq!(choose_new_window_label(&["win-1".to_string()], "abc"), "win-abc");

        assert!(should_ignore_secondary_launch(&[
            "zysecmd.exe".to_string(),
            "--autostart".to_string()
        ]));
        assert!(!should_ignore_secondary_launch(&[
            "zysecmd.exe".to_string(),
            "--autostart".to_string(),
            "--cwd".to_string(),
            r"C:\work".to_string()
        ]));
        assert!(!should_ignore_secondary_launch(&["zysecmd.exe".to_string()]));
    }
}
