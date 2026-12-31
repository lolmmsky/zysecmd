pub mod autostart;
pub mod backup;
pub mod config;
pub mod context_menu;
pub mod error;
pub mod fs_browse;
pub mod git_info;
pub mod hotkey;
pub mod ipc;
pub mod pty;
pub mod shell;
pub mod ssh;
pub mod ssh_secrets;
pub mod store;

use crate::config::{validate_config, ConfigManager};
use crate::ipc::{AppState, WindowBootstrap};
use crate::pty::manager::PtyManager;
use crate::shell::{detect_profiles, materialize_scripts};
use crate::store::{
    now_unix_ms, Db, DirFavoritesStore, DirStore, FavoritesStore, HistoryStore, LayoutsStore,
    PrivacyFilter, SshHostsStore,
};
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_window_state::StateFlags;

const LOG_RETENTION_FILES: usize = 7;

fn resolve_data_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|dirs| dirs.config_dir().join("zysecmd"))
        .or_else(|| std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("zysecmd")))
        .unwrap_or_else(|| std::env::temp_dir().join("zysecmd"))
}

fn is_zysecmd_log_file(name: &str) -> bool {
    name == "zysecmd.log" || name.starts_with("zysecmd.log.")
}

/// Retains only the newest `keep` files matching `zysecmd.log` or `zysecmd.log.*`
/// in `logs_dir`, ignoring unrelated files and subdirectories.
pub(crate) fn prune_old_logs(logs_dir: &Path, keep: usize) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(logs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    let mut logs: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_zysecmd_log_file(&name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        logs.push((modified, name, entry.path()));
    }

    // Sort newest first by modification time, breaking ties by filename descending.
    logs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, _, path) in logs.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }

    Ok(())
}

fn init_logging(data_dir: &Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let logs_dir = data_dir.join("logs");
    if let Err(err) = std::fs::create_dir_all(&logs_dir) {
        eprintln!(
            "failed to create log directory {}: {err}",
            logs_dir.display()
        );
        return None;
    }
    if let Err(err) = prune_old_logs(&logs_dir, LOG_RETENTION_FILES) {
        eprintln!("failed to prune old logs in {}: {err}", logs_dir.display());
    }

    let file_appender = match tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("zysecmd.log")
        .max_log_files(LOG_RETENTION_FILES)
        .build(&logs_dir)
    {
        Ok(appender) => appender,
        Err(err) => {
            eprintln!("failed to initialize rolling log appender: {err}");
            return None;
        }
    };

    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("zysecmd=info,zysecmd_lib=info,warn"));

    if tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(non_blocking)
        .try_init()
        .is_err()
    {
        return None;
    }

    Some(guard)
}

struct LogGuard(#[allow(dead_code)] Option<tracing_appender::non_blocking::WorkerGuard>);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if app.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                return;
            }
            if ipc::should_ignore_secondary_launch(&argv) {
                tracing::info!("ignoring secondary --autostart launch");
                return;
            }
            let initial_cwd = context_menu::parse_cwd_from_args(&argv);
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if handle.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                    return;
                }
                if let Some(primary) = ipc::resolve_primary_window(&handle) {
                    let hidden = !primary.is_visible().unwrap_or(false);
                    if hidden {
                        let label = primary.label().to_string();
                        let queued_cwd = initial_cwd.as_deref().is_some_and(|cwd| {
                            handle
                                .try_state::<AppState>()
                                .is_some_and(|s| s.queue_open_cwd_if_unbootstrapped(&label, cwd))
                        });
                        match ipc::show_and_focus_primary(&handle, initial_cwd.is_some()) {
                            Ok(Some(shown_label)) => {
                                if let Some(cwd) = initial_cwd {
                                    if !queued_cwd {
                                        if let Err(err) = handle.emit_to(
                                            &shown_label,
                                            "app://open-cwd",
                                            ipc::OpenCwdPayload { cwd },
                                        ) {
                                            tracing::warn!(
                                                "failed to emit app://open-cwd to {shown_label}: {err}"
                                            );
                                        }
                                    }
                                }
                                return;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                tracing::error!("failed to show hidden primary window: {err}");
                            }
                        }
                    }
                }
                if let Err(err) = ipc::create_app_window(&handle, None, None, initial_cwd) {
                    tracing::error!("failed to open window on secondary launch: {err}");
                }
            });
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_filter(|label| label == "main")
                .with_state_flags(StateFlags::all() - StateFlags::VISIBLE)
                .build(),
        )
        .setup(move |app| {
            // Defer all disk/DB/log/thread initialization until after `single_instance`
            // has claimed ownership so secondary launches exit without racing on state files.
            let data_dir = resolve_data_dir();
            let log_guard = init_logging(&data_dir);
            tracing::info!(
                "starting zysecmd v{} (data_dir={})",
                env!("CARGO_PKG_VERSION"),
                data_dir.display()
            );
            let scripts = materialize_scripts(&data_dir)
                .expect("failed to materialize shell integration scripts");
            let db = Db::open(&data_dir.join("data.db")).expect("failed to open sqlite database");
            let history_store = HistoryStore::new(db.clone());
            let dir_store = DirStore::new(db.clone());
            let dir_favorites_store = DirFavoritesStore::new(db.clone());
            let favorites_store = FavoritesStore::new(db.clone());
            let ssh_hosts_store = SshHostsStore::new(db.clone());
            let layouts_store = LayoutsStore::new(db.clone());
            let config_manager = Arc::new(
                ConfigManager::load_or_create_with(&data_dir, detect_profiles)
                    .expect("failed to load or create config.toml"),
            );
            let initial_cfg = config_manager.get();
            let privacy_filter = validate_config(&initial_cfg).unwrap_or_else(|err| {
                tracing::error!(
                    "invalid initial config filter: {err}; falling back to default filter"
                );
                PrivacyFilter::default_filter()
            });
            {
                let prune_store = history_store.clone();
                let retention_days = initial_cfg.history.retention_days;
                let _ = std::thread::Builder::new()
                    .name("zysecmd-history-prune".to_string())
                    .spawn(move || {
                        if let Err(err) = prune_store.prune(retention_days, now_unix_ms()) {
                            tracing::warn!("failed to prune command_runs: {err}");
                        }
                    });
            }
            let initial_args: Vec<String> = std::env::args().collect();
            let initial_cwd = context_menu::parse_cwd_from_args(&initial_args);
            let launched_via_autostart = autostart::is_autostart_arg(&initial_args);
            let start_hidden = launched_via_autostart
                && initial_cfg.general.minimize_to_tray
                && initial_cwd.is_none();
            if start_hidden {
                tracing::info!("launched with --autostart; starting hidden in system tray");
            }
            let mut initial_bootstrap = HashMap::<String, WindowBootstrap>::new();
            if let Some(cwd) = initial_cwd {
                tracing::info!("initial launch cwd from CLI: {cwd}");
                initial_bootstrap.insert(
                    "main".to_string(),
                    WindowBootstrap {
                        layout_name: None,
                        initial_state: None,
                        initial_cwd: Some(cwd),
                    },
                );
            }
            let app_state = AppState {
                pty_manager: Arc::new(PtyManager::new(scripts)),
                profiles: Arc::new(RwLock::new(initial_cfg.profiles)),
                data_dir,
                db,
                window_bootstrap: Mutex::new(initial_bootstrap),
                history_store,
                dir_store,
                dir_favorites_store,
                favorites_store,
                ssh_hosts_store,
                layouts_store,
                privacy_filter: Arc::new(RwLock::new(privacy_filter)),
                capture_from_shell: Arc::new(AtomicBool::new(
                    initial_cfg.history.capture_from_shell,
                )),
                config_manager: Arc::clone(&config_manager),
                app_exiting: Arc::new(AtomicBool::new(false)),
                initial_start_hidden: AtomicBool::new(start_hidden),
                primary_window_label: Mutex::new("main".to_string()),
                bootstrapped_windows: Mutex::new(HashSet::new()),
                pending_open_cwds: Mutex::new(HashMap::new()),
            };
            let initial_hotkey = initial_cfg.general.global_hotkey.clone();
            let watcher_handles = app_state.handles();
            app.manage(LogGuard(log_guard));
            app.manage(app_state);

            config_manager.start_watcher(app.handle().clone(), watcher_handles);
            hotkey::init_on_main_thread(app.handle(), &initial_hotkey);
            if let Some(main_win) = app.get_webview_window("main") {
                let app_for_destroy = app.handle().clone();
                main_win.on_window_event(move |event| {
                    if matches!(event, WindowEvent::Destroyed) {
                        ipc::on_window_destroyed(&app_for_destroy, "main");
                    }
                });
                if start_hidden {
                    if let Err(err) = main_win.hide() {
                        tracing::warn!("failed to hide main window on autostart: {err}");
                    }
                } else {
                    if let Err(err) = main_win.show() {
                        tracing::warn!("failed to show main window on launch: {err}");
                    }
                    let _ = main_win.set_focus();
                }
            }

            let show_item = MenuItemBuilder::with_id("show", "显示 zysecmd").build(app)?;
            let new_window_item = MenuItemBuilder::with_id("new_window", "新建窗口").build(app)?;
            let quit_item = MenuItemBuilder::with_id("quit", "退出 zysecmd").build(app)?;
            let tray_menu = MenuBuilder::new(app)
                .item(&show_item)
                .item(&new_window_item)
                .separator()
                .item(&quit_item)
                .build()?;

            let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                .menu(&tray_menu)
                .tooltip("zysecmd")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => {
                        if app.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                            return;
                        }
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if handle.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                                return;
                            }
                            match ipc::show_and_focus_primary(&handle, false) {
                                Ok(Some(_)) => {}
                                Ok(None) => {
                                    if let Err(err) =
                                        ipc::create_app_window(&handle, None, None, None)
                                    {
                                        tracing::error!(
                                            "failed to create window from tray show: {err}"
                                        );
                                    }
                                }
                                Err(err) => {
                                    tracing::error!("failed to show primary window from tray: {err}");
                                }
                            }
                        });
                    }
                    "new_window" => {
                        if app.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                            return;
                        }
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if handle.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                                return;
                            }
                            if let Err(err) = ipc::create_app_window(&handle, None, None, None) {
                                tracing::error!("failed to create new window from tray: {err}");
                            }
                        });
                    }
                    "quit" => {
                        if let Some(state) = app.try_state::<AppState>() {
                            state.app_exiting.store(true, Ordering::SeqCst);
                        }
                        if let Some(primary) = ipc::resolve_primary_window(app) {
                            let label = primary.label().to_string();
                            let _ = app.emit_to(&label, "app://quit-requested", ());
                            let handle = app.clone();
                            let _ = std::thread::Builder::new()
                                .name("zysecmd-quit-fallback".to_string())
                                .spawn(move || {
                                    std::thread::sleep(Duration::from_millis(1500));
                                    if let Some(state) = handle.try_state::<AppState>() {
                                        state.pty_manager.kill_all();
                                    }
                                    handle.exit(0);
                                });
                        } else {
                            if let Some(state) = app.try_state::<AppState>() {
                                state.pty_manager.kill_all();
                            }
                            app.exit(0);
                        }
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if app.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                            return;
                        }
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if handle.try_state::<AppState>().is_some_and(|s| s.is_exiting()) {
                                return;
                            }
                            match ipc::show_and_focus_primary(&handle, false) {
                                Ok(Some(_)) => {}
                                Ok(None) => {
                                    if let Err(err) =
                                        ipc::create_app_window(&handle, None, None, None)
                                    {
                                        tracing::error!(
                                            "failed to create window on tray click: {err}"
                                        );
                                    }
                                }
                                Err(err) => {
                                    tracing::error!(
                                        "failed to show primary window on tray click: {err}"
                                    );
                                }
                            }
                        });
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _tray = tray_builder.build(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc::pty_spawn,
            ipc::pty_write,
            ipc::pty_resize,
            ipc::pty_kill,
            ipc::pty_has_child_process,
            ipc::profiles_list,
            ipc::window_new,
            ipc::history_record_best_effort,
            ipc::history_search,
            ipc::history_delete,
            ipc::history_clear,
            ipc::dirs_search,
            ipc::favorites_list,
            ipc::favorites_upsert,
            ipc::favorites_delete,
            ipc::dir_favorites_list,
            ipc::dir_favorites_upsert,
            ipc::dir_favorites_toggle,
            ipc::dir_favorites_delete,
            ipc::layout_save,
            ipc::layout_load,
            ipc::layout_list,
            ipc::layout_delete,
            ipc::config_get,
            ipc::config_update,
            ipc::config_open_file,
            ipc::open_external,
            ipc::window_take_bootstrap,
            ipc::app_bootstrap,
            ipc::window_hide_to_tray,
            ipc::app_quit_now,
            ipc::context_menu_status,
            ipc::context_menu_set,
            ipc::autostart_status,
            ipc::autostart_set,
            ipc::fs_list_dir,
            ipc::fs_resolve_dir,
            ipc::fs_inspect_paths,
            ipc::git_info,
            ipc::clink_status,
            ipc::ssh_list_all,
            ipc::ssh_list_keys,
            ipc::ssh_upload_key,
            ipc::ssh_host_upsert,
            ipc::ssh_host_delete,
            ipc::pty_spawn_ssh,
            ipc::backup_export,
            ipc::backup_import,
        ])
        .build(tauri::generate_context!())
        .expect("error while building zysecmd");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            hotkey::shutdown_on_main_thread();
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.pty_manager.kill_all();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::prune_old_logs;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn prune_old_logs_keeps_newest_seven_and_ignores_unrelated() {
        let dir = std::env::temp_dir().join(format!("zysecmd-log-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        for day in 1..=10 {
            let name = format!("zysecmd.log.2026-12-{day:02}");
            fs::write(dir.join(name), format!("day {day}")).unwrap();
        }
        fs::write(dir.join("other.log"), "keep").unwrap();
        fs::write(dir.join("notes.txt"), "keep").unwrap();
        fs::write(dir.join("zysecmd.logger.txt"), "keep").unwrap();
        fs::create_dir_all(dir.join("zysecmd.log.dir")).unwrap();

        prune_old_logs(&dir, 7).unwrap();

        for day in 1..=3 {
            let name = format!("zysecmd.log.2026-12-{day:02}");
            assert!(!dir.join(&name).exists(), "expected {name} to be pruned");
        }
        for day in 4..=10 {
            let name = format!("zysecmd.log.2026-12-{day:02}");
            assert!(dir.join(&name).exists(), "expected {name} to be kept");
        }
        assert!(dir.join("other.log").exists());
        assert!(dir.join("notes.txt").exists());
        assert!(dir.join("zysecmd.logger.txt").exists());
        assert!(dir.join("zysecmd.log.dir").is_dir());

        let _ = fs::remove_dir_all(&dir);
    }
}
