use crate::error::{AppError, AppResult};
use crate::pty::osc::{OscEvent, OscScanner};
use crate::shell::ShellKind;
use crate::ssh_secrets::{zeroize_bytes, SshAutoPassword};
use parking_lot::{Condvar, Mutex};
use portable_pty::{Child, ChildKiller, MasterPty, PtySize};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BATCH_BYTES: usize = 65_536;
pub const BATCH_INTERVAL: Duration = Duration::from_millis(8);
const READER_CHANNEL_CAPACITY: usize = 64;
const READER_BUF_BYTES: usize = 16_384;
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(50);
const MAX_WRITE_QUEUE_BYTES: usize = 2 * 1024 * 1024;
const WRITE_BACKPRESSURE_TIMEOUT: Duration = Duration::from_secs(5);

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
        seq: u64,
        command: Option<String>,
        started_at: i64,
    },
    CommandEnd {
        seq: u64,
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
    next_seq: u64,
    active_seq: Option<u64>,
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
            next_seq: 1,
            active_seq: None,
        }
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        seq
    }

    fn close_active_command(&mut self, exit_code: Option<i32>) -> ShellLifecycleEvent {
        let duration_ms = self
            .command_started_at
            .take()
            .map(|t| t.elapsed().as_millis() as i64);
        self.in_command = false;
        let seq = self.active_seq.take().unwrap_or(0);
        let command = self.last_command.take();
        ShellLifecycleEvent::CommandEnd {
            seq,
            exit_code,
            duration_ms,
            command,
        }
    }

    pub fn handle_osc(&mut self, event: OscEvent) -> Vec<ShellLifecycleEvent> {
        let mut out = Vec::new();
        match event {
            OscEvent::NativeOscIntegration => {
                if self.shell_kind == ShellKind::Cmd && !self.has_native_osc_cmd && self.in_command {
                    out.push(self.close_active_command(None));
                }
                self.has_native_osc_cmd = true;
            }
            OscEvent::PromptStart => {
                self.prompt_ready = false;
                if self.shell_kind == ShellKind::Cmd && !self.has_native_osc_cmd && self.in_command {
                    out.push(self.close_active_command(None));
                } else if !self.in_command {
                    self.last_command = None;
                }
            }
            OscEvent::PromptReady => {
                self.prompt_ready = true;
                out.push(ShellLifecycleEvent::PromptReady);
            }
            OscEvent::CommandLine(cmd) => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                }
                self.last_command = Some(cmd);
            }
            OscEvent::CommandStart => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                    if self.in_command {
                        return out;
                    }
                } else if self.in_command {
                    // Close unclosed previous command before starting the next one.
                    let saved_cmd = self.last_command.take();
                    out.push(self.close_active_command(None));
                    self.last_command = saved_cmd;
                }
                self.prompt_ready = false;
                self.in_command = true;
                self.command_started_at = Some(Instant::now());
                let seq = self.alloc_seq();
                self.active_seq = Some(seq);
                out.push(ShellLifecycleEvent::CommandStart {
                    seq,
                    command: self.last_command.clone(),
                    started_at: unix_now_ms(),
                });
            }
            OscEvent::CommandEnd { exit_code } => {
                if self.shell_kind == ShellKind::Cmd {
                    self.has_native_osc_cmd = true;
                }
                if !self.in_command {
                    self.last_command = None;
                    self.command_started_at = None;
                    self.active_seq = None;
                    return out;
                }
                out.push(self.close_active_command(exit_code));
            }
            OscEvent::Cwd(cwd) => {
                self.current_cwd = Some(cwd.clone());
                out.push(ShellLifecycleEvent::Cwd(cwd));
            }
        }
        out
    }

    pub fn handle_write(&mut self, data: &[u8]) -> Option<ShellLifecycleEvent> {
        if self.shell_kind != ShellKind::Cmd || self.has_native_osc_cmd {
            return None;
        }
        let mut emitted = None;
        for &byte in data {
            if byte == 0x03 {
                self.prompt_ready = false;
            } else if byte == b'\r' && self.prompt_ready && !self.in_command {
                self.prompt_ready = false;
                self.in_command = true;
                self.command_started_at = Some(Instant::now());
                let seq = self.alloc_seq();
                self.active_seq = Some(seq);
                emitted = Some(ShellLifecycleEvent::CommandStart {
                    seq,
                    command: None,
                    started_at: unix_now_ms(),
                });
            }
        }
        emitted
    }
}

struct WriteChunk {
    bytes: Vec<u8>,
    sensitive: bool,
}

impl WriteChunk {
    fn plain(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            sensitive: false,
        }
    }

    fn sensitive(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            sensitive: true,
        }
    }
}

impl Drop for WriteChunk {
    fn drop(&mut self) {
        if self.sensitive {
            zeroize_bytes(&mut self.bytes);
        }
    }
}

struct WriteQueueInner {
    chunks: VecDeque<WriteChunk>,
    queued_bytes: usize,
    closed: bool,
}

struct WriteQueue {
    inner: Mutex<WriteQueueInner>,
    not_empty: Condvar,
    not_full: Condvar,
    max_bytes: usize,
}

impl WriteQueue {
    fn new(max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(WriteQueueInner {
                chunks: VecDeque::new(),
                queued_bytes: 0,
                closed: false,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            max_bytes,
        }
    }

    fn enqueue_with<F>(&self, data: &[u8], timeout: Duration, before_push: F) -> AppResult<Option<ShellLifecycleEvent>>
    where
        F: FnOnce() -> Option<ShellLifecycleEvent>,
    {
        let mut guard = self.inner.lock();
        let deadline = Instant::now() + timeout;
        while !guard.closed && guard.queued_bytes >= self.max_bytes && !guard.chunks.is_empty() {
            if self.not_full.wait_until(&mut guard, deadline).timed_out() {
                return Err(AppError::Pty("PTY 写入缓冲区已满（子进程未读取输入）".to_string()));
            }
        }
        if guard.closed {
            return Err(AppError::Pty("PTY session is closed".to_string()));
        }
        // Run tracker transition BEFORE pushing bytes so fast shells cannot complete
        // OSC 133;A/B ahead of `in_command = true`.
        // Lock order is strictly `WriteQueue::inner` -> `tracker`.
        let pending = before_push();
        if !data.is_empty() {
            guard.queued_bytes = guard.queued_bytes.saturating_add(data.len());
            guard.chunks.push_back(WriteChunk::plain(data.to_vec()));
            self.not_empty.notify_one();
        }
        Ok(pending)
    }

    fn enqueue_sensitive(&self, chunk: WriteChunk, timeout: Duration) -> AppResult<()> {
        let mut guard = self.inner.lock();
        let deadline = Instant::now() + timeout;
        while !guard.closed && guard.queued_bytes >= self.max_bytes && !guard.chunks.is_empty() {
            if self.not_full.wait_until(&mut guard, deadline).timed_out() {
                return Err(AppError::Pty("PTY 写入缓冲区已满".to_string()));
            }
        }
        if guard.closed {
            return Err(AppError::Pty("PTY session is closed".to_string()));
        }
        if !chunk.bytes.is_empty() {
            guard.queued_bytes = guard.queued_bytes.saturating_add(chunk.bytes.len());
            guard.chunks.push_back(chunk);
            self.not_empty.notify_one();
        }
        Ok(())
    }

    fn pop(&self) -> Option<WriteChunk> {
        let mut guard = self.inner.lock();
        loop {
            if let Some(chunk) = guard.chunks.pop_front() {
                guard.queued_bytes = guard.queued_bytes.saturating_sub(chunk.bytes.len());
                self.not_full.notify_all();
                return Some(chunk);
            }
            if guard.closed {
                return None;
            }
            self.not_empty.wait(&mut guard);
        }
    }

    fn close(&self) {
        let mut guard = self.inner.lock();
        guard.closed = true;
        guard.chunks.clear();
        guard.queued_bytes = 0;
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }
}

pub struct PtySession {
    meta: SessionMeta,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    write_queue: Arc<WriteQueue>,
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    tracker: Arc<Mutex<SessionTracker>>,
    stop_flag: Arc<AtomicBool>,
    ssh_auto_password: Option<Arc<Mutex<SshAutoPassword>>>,
    on_event: EventSink,
}

impl PtySession {
    pub fn start(
        meta: SessionMeta,
        master: Box<dyn MasterPty + Send>,
        child: Box<dyn Child + Send + Sync>,
        initial_cwd: Option<String>,
        on_data: DataSink,
        on_event: EventSink,
    ) -> AppResult<Self> {
        Self::start_with_ssh_password(meta, master, child, initial_cwd, None, on_data, on_event)
    }

    pub fn start_with_ssh_password(
        meta: SessionMeta,
        master: Box<dyn MasterPty + Send>,
        mut child: Box<dyn Child + Send + Sync>,
        initial_cwd: Option<String>,
        ssh_auto_password: Option<SshAutoPassword>,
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
        let mut writer = match master.take_writer() {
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
        let write_queue = Arc::new(WriteQueue::new(MAX_WRITE_QUEUE_BYTES));
        let ssh_auto_password = ssh_auto_password.map(|ap| Arc::new(Mutex::new(ap)));
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(READER_CHANNEL_CAPACITY);

        let short_id = &meta.pane_id[..meta.pane_id.len().min(8)];
        let writer_queue = Arc::clone(&write_queue);
        let writer_stop = Arc::clone(&stop_flag);
        let writer_spawn = std::thread::Builder::new()
            .name(format!("zysecmd-pty-w-{short_id}"))
            .spawn(move || {
                while !writer_stop.load(Ordering::Acquire) {
                    let Some(chunk) = writer_queue.pop() else {
                        break;
                    };
                    if writer.write_all(&chunk.bytes).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
                writer_queue.close();
                drop(writer);
            });
        if let Err(e) = writer_spawn {
            let _ = child.kill();
            return Err(AppError::Pty(format!(
                "failed to spawn PTY writer thread: {e}"
            )));
        }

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
            stop_flag.store(true, Ordering::Release);
            write_queue.close();
            let _ = child.kill();
            return Err(AppError::Pty(format!(
                "failed to spawn PTY reader thread: {e}"
            )));
        }

        let flusher_meta = meta.clone();
        let flusher_tracker = Arc::clone(&tracker);
        let flusher_killer = Arc::clone(&killer);
        let flusher_stop = Arc::clone(&stop_flag);
        let flusher_queue = Arc::clone(&write_queue);
        let flusher_auto_pw = ssh_auto_password.clone();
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
                    flusher_queue,
                    flusher_auto_pw,
                    on_data,
                    flusher_on_event,
                );
            });
        if let Err(e) = flusher_spawn {
            stop_flag.store(true, Ordering::Release);
            write_queue.close();
            let _ = killer.lock().kill();
            return Err(AppError::Pty(format!(
                "failed to spawn PTY flusher thread: {e}"
            )));
        }

        Ok(Self {
            meta,
            master: Mutex::new(Some(master)),
            write_queue,
            killer,
            tracker,
            stop_flag,
            ssh_auto_password,
            on_event,
        })
    }

    pub fn write(&self, data: &[u8]) -> AppResult<()> {
        if let Some(ref ap) = self.ssh_auto_password {
            ap.lock().on_user_input(data);
        }
        let mut meta_out: Option<(Option<String>, bool)> = None;
        let pending = self
            .write_queue
            .enqueue_with(data, WRITE_BACKPRESSURE_TIMEOUT, || {
                let mut tracker = self.tracker.lock();
                tracker.handle_write(data).inspect(|_| {
                    meta_out = Some((tracker.current_cwd.clone(), tracker.has_native_osc_cmd));
                })
            })?;
        if let (Some(event), Some((cwd, native_osc_cmd))) = (pending, meta_out) {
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
        if let Some(ref ap) = self.ssh_auto_password {
            ap.lock().disarm();
        }
        self.write_queue.close();
        {
            let mut tracker = self.tracker.lock();
            tracker.alive = false;
            tracker.in_command = false;
            tracker.command_started_at = None;
            tracker.active_seq = None;
        }
        let _ = self.killer.lock().kill();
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
    write_queue: Arc<WriteQueue>,
    ssh_auto_password: Option<Arc<Mutex<SshAutoPassword>>>,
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
                let matched_secret = ssh_auto_password
                    .as_ref()
                    .and_then(|ap| ap.lock().feed_output(&chunk));
                let osc_events = scanner.feed(&chunk);
                if batch_started.is_none() {
                    batch_started = Some(Instant::now());
                }
                batch.extend_from_slice(&chunk);

                if let Some(secret) = matched_secret {
                    if !batch.is_empty() && !flush_batch(&mut batch, &mut batch_started, &on_data) {
                        channel_closed = true;
                        break;
                    }
                    let q = Arc::clone(&write_queue);
                    let stop = Arc::clone(&stop_flag);
                    let _ = std::thread::Builder::new()
                        .name("zysecmd-ssh-pw".to_string())
                        .spawn(move || {
                            std::thread::sleep(Duration::from_millis(60));
                            if stop.load(Ordering::Acquire) {
                                return;
                            }
                            let mut payload = Vec::with_capacity(secret.as_bytes().len() + 1);
                            payload.extend_from_slice(secret.as_bytes());
                            payload.push(b'\r');
                            drop(secret);
                            let _ = q.enqueue_sensitive(
                                WriteChunk::sensitive(payload),
                                WRITE_BACKPRESSURE_TIMEOUT,
                            );
                        });
                }

                if !osc_events.is_empty() {
                    let pending: Vec<(Option<String>, bool, ShellLifecycleEvent)> = {
                        let mut guard = tracker.lock();
                        osc_events
                            .into_iter()
                            .flat_map(|osc| {
                                let events = guard.handle_osc(osc);
                                let cwd = guard.current_cwd.clone();
                                let native = guard.has_native_osc_cmd;
                                events
                                    .into_iter()
                                    .map(move |evt| (cwd.clone(), native, evt))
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

    if let Some(ref ap) = ssh_auto_password {
        ap.lock().disarm();
    }

    if channel_closed || stop_flag.load(Ordering::Acquire) {
        let _ = killer.lock().kill();
    }

    write_queue.close();
    let exit_code = child.wait().ok().map(|status| status.exit_code() as i32);

    let (cwd, native_osc_cmd) = {
        let mut guard = tracker.lock();
        guard.alive = false;
        guard.in_command = false;
        guard.command_started_at = None;
        guard.active_seq = None;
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
            vec![ShellLifecycleEvent::PromptReady]
        );
        assert!(tracker.prompt_ready);

        // Ctrl+C clears prompt_ready so a following CR does not synthesize a command.
        assert_eq!(tracker.handle_write(b"\x03"), None);
        assert!(!tracker.prompt_ready);
        assert_eq!(tracker.handle_write(b"\r"), None);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            vec![ShellLifecycleEvent::PromptReady]
        );

        let started = tracker.handle_write(b"dir\r");
        let start_seq = match started {
            Some(ShellLifecycleEvent::CommandStart {
                seq,
                command: None,
                started_at: _,
            }) => seq,
            other => panic!("expected CommandStart, got {other:?}"),
        };
        assert!(!tracker.prompt_ready);
        assert!(tracker.in_command);
        assert!(tracker.command_started_at.is_some());

        // Second Enter while running must not emit another CommandStart.
        assert_eq!(tracker.handle_write(b"\r"), None);

        let ended = tracker.handle_osc(OscEvent::PromptStart);
        assert!(matches!(
            ended.as_slice(),
            [ShellLifecycleEvent::CommandEnd {
                seq,
                exit_code: None,
                duration_ms: Some(_),
                command: None
            }] if *seq == start_seq
        ));
        assert!(!tracker.in_command);
        assert!(tracker.command_started_at.is_none());

        // Idle PromptStart without in_command must not emit CommandEnd.
        assert!(tracker.handle_osc(OscEvent::PromptStart).is_empty());
    }

    #[test]
    fn tracker_handles_powershell_osc_lifecycle() {
        let mut tracker = SessionTracker::new(ShellKind::PowerShell, None);

        assert_eq!(
            tracker.handle_osc(OscEvent::Cwd(r"L:\aisoft\rustcmd".to_string())),
            vec![ShellLifecycleEvent::Cwd(r"L:\aisoft\rustcmd".to_string())]
        );
        assert_eq!(tracker.current_cwd.as_deref(), Some(r"L:\aisoft\rustcmd"));

        assert!(tracker
            .handle_osc(OscEvent::CommandLine("cargo test".to_string()))
            .is_empty());
        assert_eq!(tracker.last_command.as_deref(), Some("cargo test"));

        // Non-cmd write with \r after PromptReady must not synthesize CommandStart.
        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            vec![ShellLifecycleEvent::PromptReady]
        );
        assert_eq!(tracker.handle_write(b"\r"), None);

        let started = tracker.handle_osc(OscEvent::CommandStart);
        let start_seq = match started.as_slice() {
            [ShellLifecycleEvent::CommandStart {
                seq,
                command: Some(cmd),
                started_at: _,
            }] if cmd == "cargo test" => *seq,
            other => panic!("expected CommandStart, got {other:?}"),
        };
        assert!(tracker.in_command);

        let ended = tracker.handle_osc(OscEvent::CommandEnd { exit_code: Some(42) });
        assert!(matches!(
            ended.as_slice(),
            [ShellLifecycleEvent::CommandEnd {
                seq,
                exit_code: Some(42),
                duration_ms: Some(_),
                command: Some(cmd)
            }] if *seq == start_seq && cmd == "cargo test"
        ));
        assert!(!tracker.in_command);
        assert!(tracker.last_command.is_none());

        // Redundant CommandEnd when idle must be ignored.
        assert!(tracker
            .handle_osc(OscEvent::CommandEnd { exit_code: Some(0) })
            .is_empty());
    }

    #[test]
    fn non_cmd_prompt_start_clears_stale_command_only_when_idle() {
        let mut tracker = SessionTracker::new(ShellKind::PowerShell, None);

        assert!(tracker
            .handle_osc(OscEvent::CommandLine("aborted".to_string()))
            .is_empty());
        assert_eq!(tracker.last_command.as_deref(), Some("aborted"));

        // Idle PromptStart clears stale last_command.
        assert!(tracker.handle_osc(OscEvent::PromptStart).is_empty());
        assert!(tracker.last_command.is_none());

        // Active command preserves last_command across PromptStart.
        assert!(tracker
            .handle_osc(OscEvent::CommandLine("running".to_string()))
            .is_empty());
        assert!(matches!(
            tracker.handle_osc(OscEvent::CommandStart).as_slice(),
            [ShellLifecycleEvent::CommandStart { .. }]
        ));
        assert!(tracker.handle_osc(OscEvent::PromptStart).is_empty());
        assert_eq!(tracker.last_command.as_deref(), Some("running"));
    }

    #[test]
    fn cmd_write_cr_without_prompt_ready_does_not_start_command() {
        let mut tracker = SessionTracker::new(ShellKind::Cmd, None);

        assert_eq!(tracker.handle_write(b"echo hi\r"), None);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            vec![ShellLifecycleEvent::PromptReady]
        );
        // PromptStart clears prompt_ready back to false.
        assert!(tracker.handle_osc(OscEvent::PromptStart).is_empty());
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

        // Stale synthetic command must settle when NativeOscIntegration arrives.
        let _ = tracker.handle_osc(OscEvent::PromptReady);
        let synth_start = tracker.handle_write(b"clink inject\r");
        let synth_seq = match synth_start {
            Some(ShellLifecycleEvent::CommandStart { seq, .. }) => seq,
            other => panic!("expected synthetic CommandStart, got {other:?}"),
        };
        let upgraded = tracker.handle_osc(OscEvent::NativeOscIntegration);
        assert!(matches!(
            upgraded.as_slice(),
            [ShellLifecycleEvent::CommandEnd { seq, exit_code: None, .. }] if *seq == synth_seq
        ));
        assert!(tracker.has_native_osc_cmd);
        assert!(!tracker.in_command);

        assert_eq!(
            tracker.handle_osc(OscEvent::PromptReady),
            vec![ShellLifecycleEvent::PromptReady]
        );

        // Once Clink is active, Enter must not synthesize CommandStart.
        assert_eq!(tracker.handle_write(b"dir\r"), None);
        assert!(!tracker.in_command);

        assert!(tracker
            .handle_osc(OscEvent::CommandLine("dir /b".to_string()))
            .is_empty());
        let started = tracker.handle_osc(OscEvent::CommandStart);
        let start_seq = match started.as_slice() {
            [ShellLifecycleEvent::CommandStart {
                seq,
                command: Some(cmd),
                started_at: _,
            }] if cmd == "dir /b" => *seq,
            other => panic!("expected CommandStart, got {other:?}"),
        };

        // Duplicate CommandStart while already running is suppressed.
        assert!(tracker.handle_osc(OscEvent::CommandStart).is_empty());

        // PromptStart while running must not synthesize CommandEnd when Clink is active.
        assert!(tracker.handle_osc(OscEvent::PromptStart).is_empty());
        assert!(tracker.in_command);

        let ended = tracker.handle_osc(OscEvent::CommandEnd { exit_code: Some(3) });
        assert!(matches!(
            ended.as_slice(),
            [ShellLifecycleEvent::CommandEnd {
                seq,
                exit_code: Some(3),
                duration_ms: Some(_),
                command: Some(cmd)
            }] if *seq == start_seq && cmd == "dir /b"
        ));
    }

    #[test]
    fn write_queue_preserves_fifo_and_unblocks_on_close() {
        let q = Arc::new(WriteQueue::new(4));
        q.enqueue_with(b"ab", Duration::from_secs(1), || None).unwrap();
        q.enqueue_with(b"cd", Duration::from_secs(1), || None).unwrap();

        let q_sender = Arc::clone(&q);
        let handle = std::thread::spawn(move || {
            q_sender.enqueue_with(b"ef", Duration::from_secs(5), || None)
        });
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(q.pop().as_ref().map(|c| c.bytes.as_slice()), Some(b"ab".as_slice()));
        handle.join().unwrap().unwrap();
        assert_eq!(q.pop().as_ref().map(|c| c.bytes.as_slice()), Some(b"cd".as_slice()));
        assert_eq!(q.pop().as_ref().map(|c| c.bytes.as_slice()), Some(b"ef".as_slice()));

        // Fill queue and close -> blocked writer must fail promptly.
        q.enqueue_with(b"1234", Duration::from_secs(1), || None).unwrap();
        let q_blocked = Arc::clone(&q);
        let handle2 = std::thread::spawn(move || {
            q_blocked.enqueue_with(b"5", Duration::from_secs(5), || None)
        });
        std::thread::sleep(Duration::from_millis(20));
        q.close();
        assert!(handle2.join().unwrap().is_err());
    }
}
