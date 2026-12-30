pub mod error;
pub mod ipc;
pub mod pty;
pub mod shell;
pub mod store;

use crate::ipc::{AppState, WindowBootstrap};
use crate::pty::manager::PtyManager;
use crate::shell::{detect_profiles, materialize_scripts};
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
    let profiles = detect_profiles();
    let app_state = AppState {
        pty_manager: Arc::new(PtyManager::new(scripts)),
        profiles: RwLock::new(profiles),
        data_dir,
        window_bootstrap: Mutex::new(HashMap::<String, WindowBootstrap>::new()),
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
