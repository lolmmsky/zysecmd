use crate::error::{AppError, AppResult};
use crate::pty::osc::{OscEvent, OscScanner};
use crate::shell::ShellKind;
use parking_lot::Mutex;
use portable_pty::{Child, ChildKiller, MasterPty, PtySize};
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BATCH_BYTES: usize = 65_536;
pub const BATCH_INTERVAL: Duration = Duration::from_millis(8);
const READER_CHANNEL_CAPACITY: usize = 64;
const READER_BUF_BYTES: usize = 16_384;
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub fn should_flush(buf_len: usize, elapsed: Duration) -> bool {
    buf_len > 0 && (buf_len >= BATCH_BYTES || elapsed >= BATCH_INTERVAL)
}

pub(crate) fn clamp_pty_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(2, i16::MAX as u16),
        rows.clamp(1, i16::MAX as u16),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellLifecycleEvent {
    PromptReady,
    CommandStart {
        command: Option<String>,
        started_at: i64,
    },
    CommandEnd {
        exit_code: Option<i32>,
        duration_ms: Option<i64>,
        command: Option<String>,
    },
    Cwd(String),
    Exit {
        exit_code: Option<i32>,
    },
}

#[derive(Debug, Clone)]
pub struct SessionEventCtx {
    pub pane_id: String,
    pub window_label: String,
    pub shell_name: String,
    pub shell_kind: ShellKind,
    pub native_osc_cmd: bool,
    pub cwd: Option<String>,
    pub event: ShellLifecycleEvent,
}

pub type EventSink = Arc<dyn Fn(SessionEventCtx) + Send + Sync>;
pub type DataSink = Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>;

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub pane_id: String,
    pub window_label: String,
    pub shell_name: String,
    pub shell_kind: ShellKind,
}

#[derive(Debug)]
pub struct SessionTracker {
    pub shell_kind: ShellKind,
    pub has_native_osc_cmd: bool,
    pub prompt_ready: bool,
    pub in_command: bool,
    pub command_started_at: Option<Instant>,
    pub last_command: Option<String>,
    pub current_cwd: Option<String>,
    pub alive: bool,
}

impl SessionTracker {
    pub fn new(shell_kind: ShellKind, initial_cwd: Option<String>) -> Self {
        Self {
            shell_kind,
            has_native_osc_cmd: false,
            prompt_ready: false,
            in_command: false,
            command_started_at: None,
            last_command: None,
            current_cwd: initial_cwd,
            alive: true,
        }
    }

    pub fn handle_osc(&mut self, event: OscEvent) -> Option<ShellLifecycleEvent> {
        match event {
            OscEvent::NativeOscIntegration => {
                self.has_native_osc_cmd = true;
                None
            }
            OscEvent::PromptStart => {
                self.prompt_ready = false;
                if self.shell_kind == ShellKind::Cmd && !self.has_native_osc_cmd && self.in_command {
                    let duration_ms = self
                        .command_started_at
                        .take()
                        .map(|t| t.elapsed().as_millis() as i64);
                    self.in_command = false;
                    let command = self.last_command.take();
                    Some(ShellLifecycleEvent::CommandEnd {
                        exit_code: None,
                        duration_ms,
                        command,
                    })
                } else {
                    if !self.in_command {
                        self.last_command = None;
                    }
                    None
                }
            }
            OscEvent::PromptReady => {
                self.prompt_ready = true;
                Some(ShellLifecycleEvent::PromptReady)
            }
            OscEvent::CommandLine(cmd) => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                }
                self.last_command = Some(cmd);
                None
            }
            OscEvent::CommandStart => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                    if self.in_command {
                        return None;
                    }
                }
                self.prompt_ready = false;
                self.in_command = true;
                self.command_started_at = Some(Instant::now());
                Some(ShellLifecycleEvent::CommandStart {
                    command: self.last_command.clone(),
                    started_at: unix_now_ms(),
                })
            }
            OscEvent::CommandEnd { exit_code } => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                }
                let duration_ms = self
                    .command_started_at
                    .take()
                    .map(|t| t.elapsed().as_millis() as i64);
                self.in_command = false;
                let command = self.last_command.take();
                Some(ShellLifecycleEvent::CommandEnd {
                    exit_code,
                    duration_ms,
                    command,
                })
            }
            OscEvent::Cwd(cwd) => {
                self.current_cwd = Some(cwd.clone());
                Some(ShellLifecycleEvent::Cwd(cwd))
            }
        }
    }

    pub fn handle_write(&mut self, data: &[u8]) -> Option<ShellLifecycleEvent> {
        if self.shell_kind == ShellKind::Cmd
            && !self.has_native_osc_cmd
            && self.prompt_ready
            && data.contains(&b'\r')
        {
            self.prompt_ready = false;
            self.in_command = true;
            self.command_started_at = Some(Instant::now());
            Some(ShellLifecycleEvent::CommandStart {
                command: None,
                started_at: unix_now_ms(),
            })
        } else {
            None
        }
    }
}

pub struct PtySession {
    meta: SessionMeta,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    tracker: Arc<Mutex<SessionTracker>>,
    stop_flag: Arc<AtomicBool>,
    on_event: EventSink,
}

impl PtySession {
    pub fn start(
        meta: SessionMeta,
        master: Box<dyn MasterPty + Send>,
        mut child: Box<dyn Child + Send + Sync>,
        initial_cwd: Option<String>,
        on_data: DataSink,
        on_event: EventSink,
    ) -> AppResult<Self> {
        let mut reader = match master.try_clone_reader() {
            Ok(reader) => reader,
            Err(e) => {
                let _ = child.kill();
                return Err(AppError::Pty(format!("failed to clone PTY reader: {e}")));
            }
        };
        let writer = match master.take_writer() {
            Ok(writer) => writer,
            Err(e) => {
                let _ = child.kill();
                return Err(AppError::Pty(format!("failed to acquire PTY writer: {e}")));
            }
        };

        let killer = Arc::new(Mutex::new(child.clone_killer()));
        let tracker = Arc::new(Mutex::new(SessionTracker::new(
            meta.shell_kind,
            initial_cwd,
        )));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(READER_CHANNEL_CAPACITY);

        let short_id = &meta.pane_id[..meta.pane_id.len().min(8)];
        let reader_stop = Arc::clone(&stop_flag);
        let reader_spawn = std::thread::Builder::new()
            .name(format!("zysecmd-pty-r-{short_id}"))
            .spawn(move || {
                let mut buf = vec![0u8; READER_BUF_BYTES];
                let mut tx_open = true;
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            // Keep draining until EOF/error even after stop or disconnect so
                            // ConPTY ClosePseudoConsole cannot deadlock on a full output pipe.
                            if tx_open && !reader_stop.load(Ordering::Acquire)
                                && tx.send(buf[..n].to_vec()).is_err()
                            {
                                tx_open = false;
                            }
                        }
                        Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            });
        if let Err(e) = reader_spawn {
            let _ = child.kill();
            return Err(AppError::Pty(format!(
                "failed to spawn PTY reader thread: {e}"
            )));
        }

        let flusher_meta = meta.clone();
        let flusher_tracker = Arc::clone(&tracker);
        let flusher_killer = Arc::clone(&killer);
        let flusher_stop = Arc::clone(&stop_flag);
        let flusher_on_event = Arc::clone(&on_event);
        let flusher_spawn = std::thread::Builder::new()
            .name(format!("zysecmd-pty-f-{short_id}"))
            .spawn(move || {
                run_flusher_loop(
                    rx,
                    flusher_meta,
                    flusher_tracker,
                    child,
                    flusher_killer,
                    flusher_stop,
                    on_data,
                    flusher_on_event,
                );
            });
        if let Err(e) = flusher_spawn {
            stop_flag.store(true, Ordering::Release);
            let _ = killer.lock().kill();
            return Err(AppError::Pty(format!(
                "failed to spawn PTY flusher thread: {e}"
            )));
        }

        Ok(Self {
            meta,
            master: Mutex::new(Some(master)),
            writer: Mutex::new(Some(writer)),
            killer,
            tracker,
            stop_flag,
            on_event,
        })
    }

    pub fn write(&self, data: &[u8]) -> AppResult<()> {
        {
            let mut guard = self.writer.lock();
            let writer = guard
                .as_mut()
                .ok_or_else(|| AppError::Pty("PTY session is closed".to_string()))?;
            writer.write_all(data)?;
            writer.flush()?;
        }

        let pending = {
            let mut tracker = self.tracker.lock();
            tracker
                .handle_write(data)
                .map(|event| (tracker.current_cwd.clone(), tracker.has_native_osc_cmd, event))
        };
        if let Some((cwd, native_osc_cmd, event)) = pending {
            emit_event(&self.on_event, &self.meta, native_osc_cmd, cwd, event);
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> AppResult<()> {
        let (cols, rows) = clamp_pty_size(cols, rows);
        let guard = self.master.lock();
        let master = guard
            .as_ref()
            .ok_or_else(|| AppError::Pty("PTY session is closed".to_string()))?;
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| AppError::Pty(format!("failed to resize PTY: {e}")))
    }

    pub fn kill(&self) {
        self.stop_flag.store(true, Ordering::Release);
        {
            let mut tracker = self.tracker.lock();
            tracker.alive = false;
            tracker.in_command = false;
            tracker.command_started_at = None;
        }
        let _ = self.killer.lock().kill();
        drop(self.writer.lock().take());
        drop(self.master.lock().take());
    }

    pub fn is_alive(&self) -> bool {
        self.tracker.lock().alive
    }

    pub fn is_in_command(&self) -> bool {
        self.tracker.lock().in_command
    }

    pub fn has_child_process(&self) -> bool {
        let tracker = self.tracker.lock();
        tracker.alive && tracker.in_command
    }
}

#[allow(clippy::too_many_arguments)]
fn run_flusher_loop(
    rx: mpsc::Receiver<Vec<u8>>,
    meta: SessionMeta,
    tracker: Arc<Mutex<SessionTracker>>,
    mut child: Box<dyn Child + Send + Sync>,
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    stop_flag: Arc<AtomicBool>,
    on_data: DataSink,
    on_event: EventSink,
) {
    let mut scanner = OscScanner::new();
    let mut batch: Vec<u8> = Vec::with_capacity(8192);
    let mut batch_started: Option<Instant> = None;
    let mut channel_closed = false;

    loop {
        if stop_flag.load(Ordering::Acquire) {
            break;
        }

        let timeout = match batch_started {
            Some(started) => BATCH_INTERVAL.saturating_sub(started.elapsed()),
            None => IDLE_POLL_INTERVAL,
        };

        match rx.recv_timeout(timeout) {
            Ok(chunk) => {
                if chunk.is_empty() {
                    continue;
                }
                let osc_events = scanner.feed(&chunk);
                if batch_started.is_none() {
                    batch_started = Some(Instant::now());
                }
                batch.extend_from_slice(&chunk);

                if !osc_events.is_empty() {
                    let pending: Vec<(Option<String>, bool, ShellLifecycleEvent)> = {
                        let mut guard = tracker.lock();
                        osc_events
                            .into_iter()
                            .filter_map(|osc| {
                                guard
                                    .handle_osc(osc)
                                    .map(|evt| (guard.current_cwd.clone(), guard.has_native_osc_cmd, evt))
                            })
                            .collect()
                    };

                    // Flush raw bytes before PromptReady/CommandEnd so consumers reading the
                    // terminal buffer observe up-to-date output, and skip if channel closed.
                    let needs_pre_flush = pending.iter().any(|(_, _, evt)| {
                        matches!(
                            evt,
                            ShellLifecycleEvent::PromptReady
                                | ShellLifecycleEvent::CommandEnd { .. }
                        )
                    });
                    if needs_pre_flush
                        && !batch.is_empty()
                        && !flush_batch(&mut batch, &mut batch_started, &on_data)
                    {
                        channel_closed = true;
                        break;
                    }

                    for (cwd, native_osc_cmd, event) in pending {
                        emit_event(&on_event, &meta, native_osc_cmd, cwd, event);
                    }
                }

                let elapsed = batch_started.map_or(Duration::ZERO, |t| t.elapsed());
                if should_flush(batch.len(), elapsed)
                    && !flush_batch(&mut batch, &mut batch_started, &on_data)
                {
                    channel_closed = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(started) = batch_started {
                    if should_flush(batch.len(), started.elapsed())
                        && !flush_batch(&mut batch, &mut batch_started, &on_data)
                    {
                        channel_closed = true;
                        break;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Release rx immediately so the reader unblocks and continues draining ConPTY output.
    drop(rx);

    if !channel_closed && !batch.is_empty() {
        let _ = on_data(std::mem::take(&mut batch));
    }

    if channel_closed || stop_flag.load(Ordering::Acquire) {
        let _ = killer.lock().kill();
    }

    let exit_code = child.wait().ok().map(|status| status.exit_code() as i32);

    let (cwd, native_osc_cmd) = {
        let mut guard = tracker.lock();
        guard.alive = false;
        guard.in_command = false;
        guard.command_started_at = None;
        (guard.current_cwd.clone(), guard.has_native_osc_cmd)
    };

    emit_event(
        &on_event,
        &meta,
        native_osc_cmd,
        cwd,
        ShellLifecycleEvent::Exit { exit_code },
    );
}

fn flush_batch(batch: &mut Vec<u8>, batch_started: &mut Option<Instant>, on_data: &DataSink) -> bool {
    *batch_started = None;
    let payload = std::mem::take(batch);
    on_data(payload)
}

fn emit_event(
    on_event: &EventSink,
    meta: &SessionMeta,
    native_osc_cmd: bool,
    cwd: Option<String>,
    event: ShellLifecycleEvent,
) {
    on_event(SessionEventCtx {
        pane_id: meta.pane_id.clone(),
        window_label: meta.window_label.clone(),
        shell_name: meta.shell_name.clone(),
        shell_kind: meta.shell_kind,
        native_osc_cmd,
        cwd,
        event,
    });
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty::osc::OscEvent;

    #[test]
    fn should_flush_respects_size_and_interval_thresholds() {
        assert!(!should_flush(0, Duration::ZERO));
        assert!(!should_flush(0, Duration::from_secs(10)));
        assert!(!should_flush(65_535, Duration::from_millis(1)));
        assert!(should_flush(65_536, Duration::ZERO));
        assert!(should_flush(1, Duration::from_millis(8)));
        assert!(should_flush(1, Duration::from_millis(20)));
    }

    #[test]
    fn tracker_handles_cmd_synthetic_lifecycle() {
        let mut tracker = SessionTracker::new(ShellKind::Cmd, Some(r"C:\Users\dev".to_string()));

        // Enter before PromptReady must not start a command.
        assert_eq!(tracker.handle_write(b"\r"), None);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            Some(ShellLifecycleEvent::PromptReady)
        );
        assert!(tracker.prompt_ready);

        let started = tracker.handle_write(b"dir\r");
        assert!(matches!(
            started,
            Some(ShellLifecycleEvent::CommandStart {
                command: None,
                started_at: _
            })
        ));
        assert!(!tracker.prompt_ready);
        assert!(tracker.in_command);
        assert!(tracker.command_started_at.is_some());

        // Second Enter while running must not emit another CommandStart.
        assert_eq!(tracker.handle_write(b"\r"), None);

        let ended = tracker.handle_osc(OscEvent::PromptStart);
        assert!(matches!(
            ended,
            Some(ShellLifecycleEvent::CommandEnd {
                exit_code: None,
                duration_ms: Some(_),
                command: None
            })
        ));
        assert!(!tracker.in_command);
        assert!(tracker.command_started_at.is_none());

        // Idle PromptStart without in_command must not emit CommandEnd.
        assert_eq!(tracker.handle_osc(OscEvent::PromptStart), None);
    }

    #[test]
    fn tracker_handles_powershell_osc_lifecycle() {
        let mut tracker = SessionTracker::new(ShellKind::PowerShell, None);

        assert_eq!(
            tracker.handle_osc(OscEvent::Cwd(r"L:\aisoft\rustcmd".to_string())),
            Some(ShellLifecycleEvent::Cwd(r"L:\aisoft\rustcmd".to_string()))
        );
        assert_eq!(tracker.current_cwd.as_deref(), Some(r"L:\aisoft\rustcmd"));

        assert_eq!(
            tracker.handle_osc(OscEvent::CommandLine("cargo test".to_string())),
            None
        );
        assert_eq!(tracker.last_command.as_deref(), Some("cargo test"));

        // Non-cmd write with \r after PromptReady must not synthesize CommandStart.
        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            Some(ShellLifecycleEvent::PromptReady)
        );
        assert_eq!(tracker.handle_write(b"\r"), None);

        let started = tracker.handle_osc(OscEvent::CommandStart);
        assert!(matches!(
            started,
            Some(ShellLifecycleEvent::CommandStart {
                command: Some(ref cmd),
                started_at: _
            }) if cmd == "cargo test"
        ));
        assert!(tracker.in_command);

        let ended = tracker.handle_osc(OscEvent::CommandEnd { exit_code: Some(42) });
        assert!(matches!(
            ended,
            Some(ShellLifecycleEvent::CommandEnd {
                exit_code: Some(42),
                duration_ms: Some(_),
                command: Some(ref cmd)
            }) if cmd == "cargo test"
        ));
        assert!(!tracker.in_command);
        assert!(tracker.last_command.is_none());
    }

    #[test]
    fn non_cmd_prompt_start_clears_stale_command_only_when_idle() {
        let mut tracker = SessionTracker::new(ShellKind::PowerShell, None);

        assert_eq!(
            tracker.handle_osc(OscEvent::CommandLine("aborted".to_string())),
            None
        );
        assert_eq!(tracker.last_command.as_deref(), Some("aborted"));

        // Idle PromptStart clears stale last_command.
        assert_eq!(tracker.handle_osc(OscEvent::PromptStart), None);
        assert!(tracker.last_command.is_none());

        // Active command preserves last_command across PromptStart.
        assert_eq!(
            tracker.handle_osc(OscEvent::CommandLine("running".to_string())),
            None
        );
        assert!(matches!(
            tracker.handle_osc(OscEvent::CommandStart),
            Some(ShellLifecycleEvent::CommandStart { .. })
        ));
        assert_eq!(tracker.handle_osc(OscEvent::PromptStart), None);
        assert_eq!(tracker.last_command.as_deref(), Some("running"));
    }

    #[test]
    fn cmd_write_cr_without_prompt_ready_does_not_start_command() {
        let mut tracker = SessionTracker::new(ShellKind::Cmd, None);

        assert_eq!(tracker.handle_write(b"echo hi\r"), None);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            Some(ShellLifecycleEvent::PromptReady)
        );
        // PromptStart clears prompt_ready back to false.
        assert_eq!(tracker.handle_osc(OscEvent::PromptStart), None);
        assert!(!tracker.prompt_ready);

        assert_eq!(tracker.handle_write(b"\r"), None);
        assert!(!tracker.in_command);
    }

    #[test]
    fn clamp_pty_size_bounds_to_positive_i16_range() {
        assert_eq!(clamp_pty_size(0, 0), (2, 1));
        assert_eq!(clamp_pty_size(1, 0), (2, 1));
        assert_eq!(clamp_pty_size(80, 24), (80, 24));
        assert_eq!(
            clamp_pty_size(u16::MAX, u16::MAX),
            (i16::MAX as u16, i16::MAX as u16)
        );
    }

    #[test]
    fn tracker_upgrades_cmd_session_when_clink_osc_arrives() {
        let mut tracker = SessionTracker::new(ShellKind::Cmd, Some(r"C:\work".to_string()));
        assert!(!tracker.has_native_osc_cmd);

        assert_eq!(tracker.handle_osc(OscEvent::NativeOscIntegration), None);
        assert!(tracker.has_native_osc_cmd);
        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            Some(ShellLifecycleEvent::PromptReady)
        );

        // Once Clink is active, Enter must not synthesize CommandStart.
        assert_eq!(tracker.handle_write(b"dir\r"), None);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::CommandLine("dir /b".to_string())),
            None
        );
        let started = tracker.handle_osc(OscEvent::CommandStart);
        assert!(matches!(
            started,
            Some(ShellLifecycleEvent::CommandStart {
                command: Some(ref cmd),
                started_at: _
            }) if cmd == "dir /b"
        ));

        // Duplicate CommandStart while already running is suppressed.
        assert_eq!(tracker.handle_osc(OscEvent::CommandStart), None);

        // PromptStart while running must not synthesize CommandEnd when Clink is active.
        assert_eq!(tracker.handle_osc(OscEvent::PromptStart), None);
        assert!(tracker.in_command);

        let ended = tracker.handle_osc(OscEvent::CommandEnd { exit_code: Some(3) });
        assert!(matches!(
            ended,
            Some(ShellLifecycleEvent::CommandEnd {
                exit_code: Some(3),
                duration_ms: Some(_),
                command: Some(ref cmd)
            }) if cmd == "dir /b"
        ));
    }
}
