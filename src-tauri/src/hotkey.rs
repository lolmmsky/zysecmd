use crate::error::{AppError, AppResult};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(180);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(3);

static MAIN_THREAD_ID: OnceLock<ThreadId> = OnceLock::new();
static ACTIVE_ENABLED: AtomicBool = AtomicBool::new(false);
static ACTIVE_ID: AtomicU32 = AtomicU32::new(0);
static LISTENER_STARTED: AtomicBool = AtomicBool::new(false);
static STOP_LISTENER: AtomicBool = AtomicBool::new(false);

struct MainThreadHotkeyState {
    manager: GlobalHotKeyManager,
    current_hotkey: Option<HotKey>,
}

thread_local! {
    static MANAGER: RefCell<Option<MainThreadHotkeyState>> = const { RefCell::new(None) };
}

fn is_function_key(code: Code) -> bool {
    matches!(
        code,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
    )
}

fn parse_key_code(token: &str) -> Option<Code> {
    if token.len() == 1 {
        let ch = token.as_bytes()[0];
        return match ch {
            b'a' => Some(Code::KeyA),
            b'b' => Some(Code::KeyB),
            b'c' => Some(Code::KeyC),
            b'd' => Some(Code::KeyD),
            b'e' => Some(Code::KeyE),
            b'f' => Some(Code::KeyF),
            b'g' => Some(Code::KeyG),
            b'h' => Some(Code::KeyH),
            b'i' => Some(Code::KeyI),
            b'j' => Some(Code::KeyJ),
            b'k' => Some(Code::KeyK),
            b'l' => Some(Code::KeyL),
            b'm' => Some(Code::KeyM),
            b'n' => Some(Code::KeyN),
            b'o' => Some(Code::KeyO),
            b'p' => Some(Code::KeyP),
            b'q' => Some(Code::KeyQ),
            b'r' => Some(Code::KeyR),
            b's' => Some(Code::KeyS),
            b't' => Some(Code::KeyT),
            b'u' => Some(Code::KeyU),
            b'v' => Some(Code::KeyV),
            b'w' => Some(Code::KeyW),
            b'x' => Some(Code::KeyX),
            b'y' => Some(Code::KeyY),
            b'z' => Some(Code::KeyZ),
            b'0' => Some(Code::Digit0),
            b'1' => Some(Code::Digit1),
            b'2' => Some(Code::Digit2),
            b'3' => Some(Code::Digit3),
            b'4' => Some(Code::Digit4),
            b'5' => Some(Code::Digit5),
            b'6' => Some(Code::Digit6),
            b'7' => Some(Code::Digit7),
            b'8' => Some(Code::Digit8),
            b'9' => Some(Code::Digit9),
            b'`' => Some(Code::Backquote),
            b'-' => Some(Code::Minus),
            b'=' => Some(Code::Equal),
            b'[' => Some(Code::BracketLeft),
            b']' => Some(Code::BracketRight),
            b';' => Some(Code::Semicolon),
            b'\'' => Some(Code::Quote),
            b',' => Some(Code::Comma),
            b'.' => Some(Code::Period),
            b'/' => Some(Code::Slash),
            b'\\' => Some(Code::Backslash),
            _ => None,
        };
    }

    match token {
        "space" => Some(Code::Space),
        "backquote" | "grave" | "tilde" => Some(Code::Backquote),
        "tab" => Some(Code::Tab),
        "enter" | "return" => Some(Code::Enter),
        "esc" | "escape" => Some(Code::Escape),
        "minus" => Some(Code::Minus),
        "equal" => Some(Code::Equal),
        "bracketleft" => Some(Code::BracketLeft),
        "bracketright" => Some(Code::BracketRight),
        "semicolon" => Some(Code::Semicolon),
        "quote" => Some(Code::Quote),
        "comma" => Some(Code::Comma),
        "period" => Some(Code::Period),
        "slash" => Some(Code::Slash),
        "backslash" => Some(Code::Backslash),
        "insert" => Some(Code::Insert),
        "home" => Some(Code::Home),
        "end" => Some(Code::End),
        "pageup" | "pgup" => Some(Code::PageUp),
        "pagedown" | "pgdn" => Some(Code::PageDown),
        "arrowup" | "up" => Some(Code::ArrowUp),
        "arrowdown" | "down" => Some(Code::ArrowDown),
        "arrowleft" | "left" => Some(Code::ArrowLeft),
        "arrowright" | "right" => Some(Code::ArrowRight),
        "f1" => Some(Code::F1),
        "f2" => Some(Code::F2),
        "f3" => Some(Code::F3),
        "f4" => Some(Code::F4),
        "f5" => Some(Code::F5),
        "f6" => Some(Code::F6),
        "f7" => Some(Code::F7),
        "f8" => Some(Code::F8),
        "f9" => Some(Code::F9),
        "f10" => Some(Code::F10),
        "f11" => Some(Code::F11),
        "f12" => Some(Code::F12),
        _ => None,
    }
}

/// Parses a global hotkey string such as `"Alt+Space"`, `"Ctrl+Shift+Space"`,
/// `"Alt+`"`, or `"F12"`. Empty/whitespace disables the global hotkey.
pub fn parse_hotkey(raw: &str) -> AppResult<Option<HotKey>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let mut mods = Modifiers::empty();
    let mut key: Option<Code> = None;

    for part in trimmed.split('+') {
        let token = part.trim().to_ascii_lowercase();
        if token.is_empty() {
            return Err(AppError::Config(format!(
                "全局快捷键格式无效：{raw}"
            )));
        }
        match token.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" | "option" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "super" | "meta" | "cmd" | "win" => mods |= Modifiers::SUPER,
            other => {
                if key.is_some() {
                    return Err(AppError::Config(format!(
                        "全局快捷键不能包含多个主键：{raw}"
                    )));
                }
                let parsed = parse_key_code(other).ok_or_else(|| {
                    AppError::Config(format!("不支持的全局快捷键按键：{other}"))
                })?;
                key = Some(parsed);
            }
        }
    }

    let code = key.ok_or_else(|| {
        AppError::Config(format!("全局快捷键缺少主键：{raw}"))
    })?;

    if mods.is_empty() && !is_function_key(code) {
        return Err(AppError::Config(format!(
            "全局快捷键必须包含修饰键（Ctrl/Alt/Shift/Win）或使用 F1–F12：{raw}"
        )));
    }

    let modifiers = if mods.is_empty() { None } else { Some(mods) };
    Ok(Some(HotKey::new(modifiers, code)))
}

pub fn is_registered() -> bool {
    ACTIVE_ENABLED.load(Ordering::Acquire)
}

fn apply_hotkey_on_main_thread(next: Option<HotKey>, label: &str) -> AppResult<()> {
    MANAGER.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(state) = guard.as_mut() else {
            if next.is_none() {
                return Ok(());
            }
            return Err(AppError::Config(
                "全局快捷键管理器尚未初始化或当前环境不支持".to_string(),
            ));
        };

        if state.current_hotkey == next && (next.is_none() || ACTIVE_ENABLED.load(Ordering::Acquire))
        {
            return Ok(());
        }

        let prev = state.current_hotkey.take();
        if let Some(old_hk) = prev {
            let _ = state.manager.unregister(old_hk);
        }

        if let Some(new_hk) = next {
            if let Err(err) = state.manager.register(new_hk) {
                tracing::warn!("failed to register global hotkey '{label}': {err}");
                // Best-effort restore of the previous hotkey so we never leave the user stranded.
                if let Some(old_hk) = prev {
                    if state.manager.register(old_hk).is_ok() {
                        state.current_hotkey = Some(old_hk);
                        ACTIVE_ID.store(old_hk.id(), Ordering::Release);
                        ACTIVE_ENABLED.store(true, Ordering::Release);
                    } else {
                        ACTIVE_ENABLED.store(false, Ordering::Release);
                    }
                } else {
                    ACTIVE_ENABLED.store(false, Ordering::Release);
                }
                return Err(AppError::Config(format!(
                    "全局快捷键 {label} 注册失败（可能已被其他程序占用）"
                )));
            }
            state.current_hotkey = Some(new_hk);
            ACTIVE_ID.store(new_hk.id(), Ordering::Release);
            ACTIVE_ENABLED.store(true, Ordering::Release);
        } else {
            ACTIVE_ENABLED.store(false, Ordering::Release);
        }

        Ok(())
    })
}

pub fn init_on_main_thread(app: &AppHandle, initial_combo: &str) {
    let _ = MAIN_THREAD_ID.set(std::thread::current().id());
    STOP_LISTENER.store(false, Ordering::Release);

    let manager = match GlobalHotKeyManager::new() {
        Ok(m) => m,
        Err(err) => {
            tracing::warn!("failed to initialize GlobalHotKeyManager: {err}");
            return;
        }
    };

    MANAGER.with(|slot| {
        *slot.borrow_mut() = Some(MainThreadHotkeyState {
            manager,
            current_hotkey: None,
        });
    });

    if !initial_combo.trim().is_empty() {
        match parse_hotkey(initial_combo) {
            Ok(Some(hk)) => {
                if let Err(err) = apply_hotkey_on_main_thread(Some(hk), initial_combo.trim()) {
                    tracing::warn!("startup global hotkey registration skipped: {err}");
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!("invalid startup global_hotkey '{initial_combo}': {err}");
            }
        }
    }

    if !LISTENER_STARTED.swap(true, Ordering::AcqRel) {
        let app_handle = app.clone();
        let _ = std::thread::Builder::new()
            .name("zysecmd-hotkey-listener".to_string())
            .spawn(move || {
                let receiver = GlobalHotKeyEvent::receiver();
                let mut last_fired: Option<Instant> = None;
                while let Ok(event) = receiver.recv() {
                    if STOP_LISTENER.load(Ordering::Acquire) {
                        break;
                    }
                    if event.state != HotKeyState::Pressed {
                        continue;
                    }
                    if !ACTIVE_ENABLED.load(Ordering::Acquire)
                        || event.id != ACTIVE_ID.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    let now = Instant::now();
                    if last_fired
                        .is_some_and(|prev| now.saturating_duration_since(prev) < DEBOUNCE_WINDOW)
                    {
                        continue;
                    }
                    last_fired = Some(now);
                    let handle = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        if handle
                            .try_state::<crate::ipc::AppState>()
                            .is_some_and(|s| s.is_exiting())
                        {
                            return;
                        }
                        if let Err(err) = crate::ipc::toggle_main_window(&handle) {
                            tracing::warn!("global hotkey toggle failed: {err}");
                        }
                    });
                }
            });
    }
}

pub fn update_hotkey(app: &AppHandle, combo: &str) -> AppResult<()> {
    let trimmed = combo.trim().to_string();
    let parsed = parse_hotkey(&trimmed)?;

    if MAIN_THREAD_ID.get() == Some(&std::thread::current().id()) {
        return apply_hotkey_on_main_thread(parsed, &trimmed);
    }

    let (tx, rx) = mpsc::sync_channel::<AppResult<()>>(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_clone = Arc::clone(&cancelled);
    app.run_on_main_thread(move || {
        if cancelled_clone.load(Ordering::Acquire) {
            return;
        }
        let res = apply_hotkey_on_main_thread(parsed, &trimmed);
        let _ = tx.send(res);
    })
    .map_err(|e| AppError::Tauri(format!("failed to schedule hotkey update: {e}")))?;

    match rx.recv_timeout(UPDATE_TIMEOUT) {
        Ok(res) => res,
        Err(_) => {
            cancelled.store(true, Ordering::Release);
            Err(AppError::Config("更新全局快捷键超时".to_string()))
        }
    }
}

pub fn shutdown_on_main_thread() {
    STOP_LISTENER.store(true, Ordering::Release);
    ACTIVE_ENABLED.store(false, Ordering::Release);
    MANAGER.with(|slot| {
        if let Some(mut state) = slot.borrow_mut().take() {
            if let Some(hk) = state.current_hotkey.take() {
                let _ = state.manager.unregister(hk);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hotkey_accepts_valid_combos_and_empty() {
        assert_eq!(parse_hotkey("").unwrap(), None);
        assert_eq!(parse_hotkey("   ").unwrap(), None);

        assert_eq!(
            parse_hotkey("Alt+Space").unwrap(),
            Some(HotKey::new(Some(Modifiers::ALT), Code::Space))
        );
        assert_eq!(
            parse_hotkey("ctrl+alt+space").unwrap(),
            Some(HotKey::new(
                Some(Modifiers::CONTROL | Modifiers::ALT),
                Code::Space
            ))
        );
        assert_eq!(
            parse_hotkey("Control + Shift + Space").unwrap(),
            Some(HotKey::new(
                Some(Modifiers::CONTROL | Modifiers::SHIFT),
                Code::Space
            ))
        );
        assert_eq!(
            parse_hotkey("Alt+`").unwrap(),
            Some(HotKey::new(Some(Modifiers::ALT), Code::Backquote))
        );
        assert_eq!(
            parse_hotkey("F12").unwrap(),
            Some(HotKey::new(None, Code::F12))
        );
        assert_eq!(
            parse_hotkey("Win+Shift+T").unwrap(),
            Some(HotKey::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyT
            ))
        );
    }

    #[test]
    fn parse_hotkey_rejects_bare_keys_modifier_only_and_unknown_tokens() {
        for bad in [
            "Space",
            "a",
            "Ctrl+Alt",
            "Alt+",
            "+Space",
            "Alt+FooBar",
            "Ctrl+A+B",
        ] {
            assert!(
                parse_hotkey(bad).is_err(),
                "expected hotkey to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn is_registered_reflects_active_flag() {
        let prev = ACTIVE_ENABLED.load(Ordering::Acquire);
        ACTIVE_ENABLED.store(false, Ordering::Release);
        assert!(!is_registered());
        ACTIVE_ENABLED.store(true, Ordering::Release);
        assert!(is_registered());
        ACTIVE_ENABLED.store(prev, Ordering::Release);
    }
}
