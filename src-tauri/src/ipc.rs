use crate::error::{AppError, AppResult};
use crate::pty::manager::{PtyManager, SpawnResult};
use crate::pty::session::{DataSink, EventSink, SessionEventCtx, ShellLifecycleEvent};
use crate::shell::ShellProfile;
use parking_lot::RwLock;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

pub struct AppState {
    pub pty_manager: Arc<PtyManager>,
    pub profiles: RwLock<Vec<ShellProfile>>,
    pub data_dir: PathBuf,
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
    command: Option<String>,
    started_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandEndPayload {
    pane_id: String,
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

    let event_sink: EventSink = Arc::new(move |ctx: SessionEventCtx| {
        emit_shell_event(&app, ctx);
    });

    state.pty_manager.spawn(
        window.label().to_string(),
        &profile_spec,
        cwd,
        cols,
        rows,
        data_sink,
        event_sink,
    )
}

#[tauri::command]
pub fn pty_write(state: State<'_, AppState>, pane_id: String, data: String) -> AppResult<()> {
    state.pty_manager.write(&pane_id, data.as_bytes())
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

fn emit_shell_event(app: &AppHandle, ctx: SessionEventCtx) {
    let result = match ctx.event {
        ShellLifecycleEvent::PromptReady => app.emit_to(
            &ctx.window_label,
            "shell://prompt-ready",
            PromptReadyPayload {
                pane_id: ctx.pane_id,
            },
        ),
        ShellLifecycleEvent::CommandStart {
            command,
            started_at,
        } => app.emit_to(
            &ctx.window_label,
            "shell://command-start",
            CommandStartPayload {
                pane_id: ctx.pane_id,
                command,
                started_at,
            },
        ),
        ShellLifecycleEvent::CommandEnd {
            exit_code,
            duration_ms,
            command,
        } => app.emit_to(
            &ctx.window_label,
            "shell://command-end",
            CommandEndPayload {
                pane_id: ctx.pane_id,
                exit_code,
                duration_ms,
                command,
            },
        ),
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
