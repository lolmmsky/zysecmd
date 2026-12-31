use crate::error::{AppError, AppResult};
use crate::pty::session::{
    clamp_pty_size, DataSink, EventSink, PtySession, SessionEventCtx, SessionMeta,
    ShellLifecycleEvent,
};
use crate::shell::{build_launch_spec, IntegrationScripts, ShellProfile};
use crate::ssh_secrets::SshAutoPassword;
use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnResult {
    pub pane_id: String,
    pub warning: Option<String>,
}

pub fn resolve_cwd(requested: Option<&str>, home: &Path) -> (PathBuf, Option<String>) {
    match requested {
        Some(raw) if !raw.trim().is_empty() => {
            let Ok(safe) = crate::fs_browse::validate_safe_local_path(raw) else {
                return (
                    home.to_path_buf(),
                    Some(format!("目录不安全，已回退到主目录：{raw}")),
                );
            };
            let candidate = Path::new(safe);
            match crate::fs_browse::resolve_safe_local_path_no_unc_result(candidate, 8) {
                Ok(resolved) if resolved.is_dir() => (resolved, None),
                Ok(_) | Err(AppError::NotFound(_)) => (
                    home.to_path_buf(),
                    Some(format!("目录不存在，已回退到主目录：{raw}")),
                ),
                Err(_) => (
                    home.to_path_buf(),
                    Some(format!("目录不安全，已回退到主目录：{raw}")),
                ),
            }
        }
        _ => (home.to_path_buf(), None),
    }
}

pub fn validate_pane_id(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(AppError::InvalidInput("pane_id 长度无效".to_string()));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(AppError::InvalidInput("pane_id 包含非法字符".to_string()));
    }
    Ok(trimmed.to_string())
}

pub struct PtyManager {
    scripts: IntegrationScripts,
    sessions: Arc<Mutex<HashMap<String, Arc<PtySession>>>>,
}

impl PtyManager {
    pub fn new(scripts: IntegrationScripts) -> Self {
        Self {
            scripts,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &self,
        window_label: String,
        profile: &ShellProfile,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        requested_pane_id: Option<String>,
        on_data: DataSink,
        on_event: EventSink,
    ) -> AppResult<SpawnResult> {
        self.spawn_with_ssh_password(
            window_label,
            profile,
            cwd,
            cols,
            rows,
            requested_pane_id,
            None,
            on_data,
            on_event,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_ssh_password(
        &self,
        window_label: String,
        profile: &ShellProfile,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        requested_pane_id: Option<String>,
        ssh_auto_password: Option<SshAutoPassword>,
        on_data: DataSink,
        on_event: EventSink,
    ) -> AppResult<SpawnResult> {
        let pane_id = match requested_pane_id {
            Some(raw) => {
                let valid = validate_pane_id(&raw)?;
                if self.sessions.lock().contains_key(&valid) {
                    return Err(AppError::InvalidInput(format!("pane_id 已存在：{valid}")));
                }
                valid
            }
            None => Uuid::new_v4().to_string(),
        };
        let (cols, rows) = clamp_pty_size(cols, rows);
        let home = user_home_dir();
        let (resolved_cwd, warning) = resolve_cwd(cwd.as_deref(), &home);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| AppError::Pty(format!("failed to open PTY: {e}")))?;

        let launch_spec = build_launch_spec(profile, &self.scripts);
        let mut cmd = CommandBuilder::new(&profile.command);
        for arg in &launch_spec.args {
            cmd.arg(arg);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in &launch_spec.env {
            cmd.env(key, value);
        }
        cmd.cwd(&resolved_cwd);

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| AppError::Pty(format!("failed to spawn {}: {e}", profile.command)))?;
        drop(pair.slave);

        let meta = SessionMeta {
            pane_id: pane_id.clone(),
            window_label,
            shell_name: profile.name.clone(),
            shell_kind: launch_spec.kind,
        };

        let sessions_ref = Arc::clone(&self.sessions);
        let event_wrapper: EventSink = Arc::new(move |ctx: SessionEventCtx| {
            if matches!(ctx.event, ShellLifecycleEvent::Exit { .. }) {
                sessions_ref.lock().remove(&ctx.pane_id);
            }
            on_event(ctx);
        });

        let initial_cwd = Some(resolved_cwd.to_string_lossy().into_owned());
        let session = Arc::new(PtySession::start_with_ssh_password(
            meta,
            pair.master,
            child,
            initial_cwd,
            ssh_auto_password,
            on_data,
            event_wrapper,
        )?);

        {
            // Lock order is strictly sessions -> tracker; skip insert if Exit raced first.
            let mut map = self.sessions.lock();
            if session.is_alive() {
                map.insert(pane_id.clone(), session);
            }
        }

        Ok(SpawnResult { pane_id, warning })
    }

    pub fn write(&self, pane_id: &str, data: &[u8]) -> AppResult<()> {
        let session = self.get_session(pane_id)?;
        session.write(data)
    }

    pub fn resize(&self, pane_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        let session = self.get_session(pane_id)?;
        session.resize(cols, rows)
    }

    pub fn kill(&self, pane_id: &str) -> AppResult<()> {
        let session = self.sessions.lock().remove(pane_id);
        if let Some(session) = session {
            session.kill();
        }
        Ok(())
    }

    pub fn has_child_process(&self, pane_id: &str) -> bool {
        let session = self.sessions.lock().get(pane_id).cloned();
        session.is_some_and(|s| s.has_child_process())
    }

    pub fn kill_all(&self) {
        let sessions: Vec<Arc<PtySession>> = {
            let mut map = self.sessions.lock();
            map.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.kill();
        }
    }

    fn get_session(&self, pane_id: &str) -> AppResult<Arc<PtySession>> {
        self.sessions
            .lock()
            .get(pane_id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("pane not found: {pane_id}")))
    }
}

fn user_home_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_cwd_handles_missing_existing_and_empty() {
        let home = std::env::temp_dir();
        let existing = std::env::current_dir().expect("cwd should exist");
        let missing = r"Z:\nonexistent\zysecmd-test-dir";

        let (resolved_missing, warning) = resolve_cwd(Some(missing), &home);
        assert_eq!(resolved_missing, home);
        let warning_text = warning.expect("missing directory should produce warning");
        assert!(
            warning_text.contains(missing),
            "warning should contain missing path, got: {warning_text}"
        );

        let (resolved_existing, warning) =
            resolve_cwd(Some(&existing.to_string_lossy()), &home);
        assert_eq!(resolved_existing, existing);
        assert_eq!(warning, None);

        for unsafe_dir in [
            r"\\attacker\share",
            "//attacker/share",
            r"\\?\UNC\attacker\share",
            r"\??\C:\Windows",
        ] {
            let (resolved_unsafe, warn) = resolve_cwd(Some(unsafe_dir), &home);
            assert_eq!(resolved_unsafe, home, "unsafe dir must fall back: {unsafe_dir}");
            assert!(warn.is_some(), "unsafe dir must warn: {unsafe_dir}");
        }

        let (resolved_none, warning) = resolve_cwd(None, &home);
        assert_eq!(resolved_none, home);
        assert_eq!(warning, None);

        let (resolved_empty, warning) = resolve_cwd(Some(""), &home);
        assert_eq!(resolved_empty, home);
        assert_eq!(warning, None);
    }

    #[test]
    fn validate_pane_id_checks_charset_and_length() {
        assert_eq!(validate_pane_id("pane_1-abc").unwrap(), "pane_1-abc");
        assert!(validate_pane_id("").is_err());
        assert!(validate_pane_id("bad id").is_err());
        assert!(validate_pane_id("../etc").is_err());
        assert!(validate_pane_id(&"a".repeat(65)).is_err());
    }
}
