pub mod error;
pub mod ipc;
pub mod pty;
pub mod shell;
pub mod store;

use crate::ipc::{AppState, WindowBootstrap};
use crate::pty::manager::PtyManager;
use crate::shell::{detect_profiles, materialize_scripts};
use crate::store::{
    now_unix_ms, Db, DirStore, FavoritesStore, HistoryStore, LayoutsStore, PrivacyFilter,
};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Manager, RunEvent};

fn resolve_data_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|dirs| dirs.config_dir().join("zysecmd"))
        .or_else(|| std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("zysecmd")))
        .unwrap_or_else(|| std::env::temp_dir().join("zysecmd"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = resolve_data_dir();
    let scripts = materialize_scripts(&data_dir)
        .expect("failed to materialize shell integration scripts");
    let db = Db::open(&data_dir.join("data.db")).expect("failed to open sqlite database");
    let history_store = HistoryStore::new(db.clone());
    let dir_store = DirStore::new(db.clone());
    let favorites_store = FavoritesStore::new(db.clone());
    let layouts_store = LayoutsStore::new(db);
    let privacy_filter = PrivacyFilter::default_filter();
    if let Err(err) = history_store.prune(180, now_unix_ms()) {
        tracing::warn!("failed to prune command_runs: {err}");
    }
    let profiles = detect_profiles();
    let app_state = AppState {
        pty_manager: Arc::new(PtyManager::new(scripts)),
        profiles: RwLock::new(profiles),
        data_dir,
        window_bootstrap: Mutex::new(HashMap::<String, WindowBootstrap>::new()),
        history_store,
        dir_store,
        favorites_store,
        layouts_store,
        privacy_filter: Arc::new(RwLock::new(privacy_filter)),
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = ipc::create_app_window(&handle, None, None) {
                    tracing::error!("failed to open window on secondary launch: {err}");
                }
            });
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_filter(|label| label == "main")
                .build(),
        )
        .manage(app_state)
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
            ipc::layout_save,
            ipc::layout_load,
            ipc::layout_list,
            ipc::layout_delete,
            ipc::window_take_bootstrap,
        ])
        .build(tauri::generate_context!())
        .expect("error while building zysecmd");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.pty_manager.kill_all();
            }
        }
    });
}
