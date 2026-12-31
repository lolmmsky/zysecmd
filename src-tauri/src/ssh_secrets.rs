use crate::error::{AppError, AppResult};
use std::fmt;
use std::sync::atomic::{compiler_fence, Ordering};
use std::time::{Duration, Instant};

pub const MAX_SSH_PASSWORD_BYTES: usize = 512;
const AUTO_PASSWORD_TIMEOUT: Duration = Duration::from_secs(45);
const TAIL_BUFFER_MAX_BYTES: usize = 512;

/// Zeroizes a mutable byte slice using volatile writes so the compiler cannot elide clearing.
pub fn zeroize_bytes(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid aligned mutable reference to a single `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Sensitive UTF-8 string whose memory is wiped on drop and never printed in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8 and we immediately clear the String.
        unsafe {
            let bytes = self.0.as_bytes_mut();
            zeroize_bytes(bytes);
        }
        self.0.clear();
    }
}

pub fn validate_ssh_password(raw: &str) -> AppResult<SecretString> {
    if raw.is_empty() {
        return Err(AppError::InvalidInput("密码不能为空".to_string()));
    }
    if raw.len() > MAX_SSH_PASSWORD_BYTES {
        return Err(AppError::InvalidInput(format!(
            "密码长度不能超过 {MAX_SSH_PASSWORD_BYTES} 字节"
        )));
    }
    if raw.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(AppError::InvalidInput(
            "密码不能包含换行或空字符".to_string(),
        ));
    }
    Ok(SecretString::new(raw.to_string()))
}

#[cfg(target_os = "windows")]
fn host_target_key(host_id: i64) -> String {
    format!("zysecmd:ssh:{host_id}")
}

#[cfg(not(target_os = "windows"))]
fn host_account_key(host_id: i64) -> String {
    format!("ssh:{host_id}")
}

pub fn set_password(host_id: i64, password: &SecretString) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        win_cred::write(&host_target_key(host_id), password)
    }
    #[cfg(target_os = "macos")]
    {
        macos_keychain::set(&host_account_key(host_id), password)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux_secret_tool::set(&host_account_key(host_id), password)
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = (host_id, password);
        Err(AppError::Config("当前平台不支持系统凭据库存储密码".to_string()))
    }
}

pub fn get_password(host_id: i64) -> AppResult<Option<SecretString>> {
    #[cfg(target_os = "windows")]
    {
        win_cred::read(&host_target_key(host_id))
    }
    #[cfg(target_os = "macos")]
    {
        macos_keychain::get(&host_account_key(host_id))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux_secret_tool::get(&host_account_key(host_id))
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = host_id;
        Ok(None)
    }
}

pub fn delete_password(host_id: i64) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        win_cred::delete(&host_target_key(host_id))
    }
    #[cfg(target_os = "macos")]
    {
        macos_keychain::delete(&host_account_key(host_id))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux_secret_tool::delete(&host_account_key(host_id))
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = host_id;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod win_cred {
    use super::{zeroize_bytes, SecretString};
    use crate::error::{AppError, AppResult};
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;

    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn write(target: &str, password: &SecretString) -> AppResult<()> {
        let mut target_w = to_wide_nul(target);
        let mut user_w = to_wide_nul("zysecmd");
        let mut blob = password.as_bytes().to_vec();
        let blob_size = u32::try_from(blob.len())
            .map_err(|_| AppError::InvalidInput("密码长度超出系统凭据库限制".to_string()))?;

        let cred = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target_w.as_mut_ptr(),
            comment: ptr::null_mut(),
            last_written: FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            credential_blob_size: blob_size,
            credential_blob: blob.as_mut_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null_mut(),
            target_alias: ptr::null_mut(),
            user_name: user_w.as_mut_ptr(),
        };

        // SAFETY: all pointers inside `cred` remain valid for the duration of `CredWriteW`.
        let ok = unsafe { CredWriteW(&cred, 0) };
        zeroize_bytes(&mut blob);
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(AppError::Config(format!(
                "写入 Windows 凭据管理器失败: {err}"
            )));
        }
        Ok(())
    }

    pub fn read(target: &str) -> AppResult<Option<SecretString>> {
        let target_w = to_wide_nul(target);
        let mut cred_ptr: *mut CredentialW = ptr::null_mut();
        // SAFETY: `target_w` is NUL-terminated and `cred_ptr` is initialized.
        let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(None);
            }
            return Err(AppError::Config(format!(
                "读取 Windows 凭据管理器失败: {err}"
            )));
        }
        if cred_ptr.is_null() {
            return Ok(None);
        }

        struct CredGuard(*mut CredentialW);
        impl Drop for CredGuard {
            fn drop(&mut self) {
                // SAFETY: `self.0` was allocated by `CredReadW`.
                unsafe { CredFree(self.0.cast()) };
            }
        }
        let guard = CredGuard(cred_ptr);

        // SAFETY: `guard.0` is non-null and valid until `guard` drops.
        let cred = unsafe { &*guard.0 };
        if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
            return Ok(None);
        }
        let slice = unsafe {
            std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize)
        };
        let mut bytes = slice.to_vec();
        let text = match String::from_utf8(bytes.clone()) {
            Ok(s) => {
                zeroize_bytes(&mut bytes);
                s
            }
            Err(_) => {
                zeroize_bytes(&mut bytes);
                return Err(AppError::Config(
                    "系统凭据管理器中保存的 SSH 密码编码无效".to_string(),
                ));
            }
        };
        Ok(Some(SecretString::new(text)))
    }

    pub fn delete(target: &str) -> AppResult<()> {
        let target_w = to_wide_nul(target);
        // SAFETY: `target_w` is NUL-terminated.
        let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(());
            }
            return Err(AppError::Config(format!(
                "删除 Windows 凭据管理器中的密码失败: {err}"
            )));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos_keychain {
    use super::{zeroize_bytes, SecretString};
    use crate::error::{AppError, AppResult};
    use std::ffi::c_void;
    use std::ptr;

    const SERVICE: &str = "zysecmd";
    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainAddGenericPassword(
            keychain: *mut c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: u32,
            password_data: *const u8,
            item_ref: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainFindGenericPassword(
            keychain_or_array: *mut c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: *mut u32,
            password_data: *mut *mut c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;
        fn SecKeychainItemModifyAttributesAndData(
            item_ref: *mut c_void,
            attr_list: *const c_void,
            length: u32,
            data: *const c_void,
        ) -> i32;
        fn SecKeychainItemDelete(item_ref: *mut c_void) -> i32;
        fn SecKeychainItemFreeContent(attr_list: *mut c_void, data: *mut c_void) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *mut c_void);
    }

    struct CfGuard(*mut c_void);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub fn set(account: &str, password: &SecretString) -> AppResult<()> {
        let mut item_ref: *mut c_void = ptr::null_mut();
        let find_status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut item_ref,
            )
        };
        if find_status == ERR_SEC_SUCCESS && !item_ref.is_null() {
            let _guard = CfGuard(item_ref);
            let status = unsafe {
                SecKeychainItemModifyAttributesAndData(
                    item_ref,
                    ptr::null(),
                    password.as_bytes().len() as u32,
                    password.as_bytes().as_ptr().cast(),
                )
            };
            if status != ERR_SEC_SUCCESS {
                return Err(AppError::Config(format!(
                    "更新 macOS 钥匙串密码失败 (OSStatus={status})"
                )));
            }
            return Ok(());
        }

        let status = unsafe {
            SecKeychainAddGenericPassword(
                ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                password.as_bytes().len() as u32,
                password.as_bytes().as_ptr(),
                ptr::null_mut(),
            )
        };
        if status != ERR_SEC_SUCCESS {
            return Err(AppError::Config(format!(
                "写入 macOS 钥匙串密码失败 (OSStatus={status})"
            )));
        }
        Ok(())
    }

    pub fn get(account: &str) -> AppResult<Option<SecretString>> {
        let mut len: u32 = 0;
        let mut data: *mut c_void = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                &mut len,
                &mut data,
                ptr::null_mut(),
            )
        };
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(None);
        }
        if status != ERR_SEC_SUCCESS {
            return Err(AppError::Config(format!(
                "读取 macOS 钥匙串密码失败 (OSStatus={status})"
            )));
        }
        if data.is_null() || len == 0 {
            return Ok(None);
        }
        let slice = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len as usize) };
        let mut bytes = slice.to_vec();
        unsafe { SecKeychainItemFreeContent(ptr::null_mut(), data) };
        let text = match String::from_utf8(bytes.clone()) {
            Ok(s) => {
                zeroize_bytes(&mut bytes);
                s
            }
            Err(_) => {
                zeroize_bytes(&mut bytes);
                return Err(AppError::Config("钥匙串中保存的 SSH 密码编码无效".to_string()));
            }
        };
        Ok(Some(SecretString::new(text)))
    }

    pub fn delete(account: &str) -> AppResult<()> {
        let mut item_ref: *mut c_void = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null_mut(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut item_ref,
            )
        };
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(());
        }
        if status != ERR_SEC_SUCCESS {
            return Err(AppError::Config(format!(
                "查找 macOS 钥匙串密码失败 (OSStatus={status})"
            )));
        }
        if !item_ref.is_null() {
            let _guard = CfGuard(item_ref);
            let del_status = unsafe { SecKeychainItemDelete(item_ref) };
            if del_status != ERR_SEC_SUCCESS {
                return Err(AppError::Config(format!(
                    "删除 macOS 钥匙串密码失败 (OSStatus={del_status})"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux_secret_tool {
    use super::SecretString;
    use crate::error::{AppError, AppResult};
    use std::io::Write;
    use std::process::{Command, Stdio};

    const SERVICE: &str = "zysecmd";

    fn missing_keyring_err(detail: &str) -> AppError {
        AppError::Config(format!(
            "当前 Linux 环境未检测到可用的系统密钥环（需安装 libsecret-tools 并启用密钥环服务），无法安全保存密码；建议使用 SSH 私钥认证（{detail}）"
        ))
    }

    pub fn set(account: &str, password: &SecretString) -> AppResult<()> {
        let label = format!("zysecmd SSH ({account})");
        let mut child = Command::new("secret-tool")
            .args(["store", "--label", &label, "service", SERVICE, "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| missing_keyring_err(&e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(password.as_bytes())
                .map_err(|e| missing_keyring_err(&e.to_string()))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| missing_keyring_err(&e.to_string()))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(missing_keyring_err(&stderr));
        }
        Ok(())
    }

    pub fn get(account: &str) -> AppResult<Option<SecretString>> {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", SERVICE, "account", account])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| missing_keyring_err(&e.to_string()))?;
        if !out.status.success() {
            // `secret-tool lookup` exits with code 1 when no item matches.
            if out.stderr.is_empty() {
                return Ok(None);
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if stderr.is_empty() {
                return Ok(None);
            }
            return Err(missing_keyring_err(&stderr));
        }
        let mut s = String::from_utf8(out.stdout)
            .map_err(|_| AppError::Config("系统密钥环中保存的 SSH 密码编码无效".to_string()))?;
        while s.ends_with('\n') || s.ends_with('\r') {
            s.pop();
        }
        if s.is_empty() {
            Ok(None)
        } else {
            Ok(Some(SecretString::new(s)))
        }
    }

    pub fn delete(account: &str) -> AppResult<()> {
        let out = Command::new("secret-tool")
            .args(["clear", "service", SERVICE, "account", account])
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) if o.stderr.is_empty() => Ok(()),
            Ok(o) => Err(missing_keyring_err(
                String::from_utf8_lossy(&o.stderr).trim(),
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(missing_keyring_err(&e.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnsiStripState {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

/// One-shot SSH password prompt watcher used inside a PTY session.
/// Consumes and zeroizes the password on first match, abort (`Ctrl+C`/`Ctrl+D`), timeout, or drop.
pub struct SshAutoPassword {
    password: Option<SecretString>,
    target_host: String,
    has_proxy_jump: bool,
    tail: String,
    ansi_state: AnsiStripState,
    armed_at: Instant,
    timeout: Duration,
}

impl SshAutoPassword {
    pub fn new(password: SecretString, target_host: String, has_proxy_jump: bool) -> Self {
        Self::with_timeout(password, target_host, has_proxy_jump, AUTO_PASSWORD_TIMEOUT)
    }

    pub fn with_timeout(
        password: SecretString,
        target_host: String,
        has_proxy_jump: bool,
        timeout: Duration,
    ) -> Self {
        Self {
            password: Some(password),
            target_host: target_host.trim().to_ascii_lowercase(),
            has_proxy_jump,
            tail: String::with_capacity(256),
            ansi_state: AnsiStripState::Normal,
            armed_at: Instant::now(),
            timeout,
        }
    }

    pub fn is_armed(&self) -> bool {
        self.password.is_some()
    }

    pub fn disarm(&mut self) {
        self.password = None;
        self.tail.clear();
    }

    /// Disarms when the user explicitly aborts (`Ctrl+C` or `Ctrl+D`).
    /// Keeps armed across normal host-key verification answers (`yes\r`) and clears
    /// stale pre-Enter prompt text so it cannot bleed into the subsequent password prompt.
    pub fn on_user_input(&mut self, data: &[u8]) {
        if self.password.is_none() {
            return;
        }
        if data.iter().any(|&b| b == 0x03 || b == 0x04) {
            self.disarm();
        } else if data.iter().any(|&b| b == b'\r' || b == b'\n') {
            self.tail.clear();
        }
    }

    pub fn feed_output(&mut self, chunk: &[u8]) -> Option<SecretString> {
        self.password.as_ref()?;
        if self.armed_at.elapsed() > self.timeout {
            self.disarm();
            return None;
        }

        self.append_stripped(chunk);
        if is_ssh_password_prompt(&self.tail, &self.target_host, self.has_proxy_jump) {
            self.tail.clear();
            return self.password.take();
        }
        None
    }

    fn append_stripped(&mut self, chunk: &[u8]) {
        let mut clean = Vec::with_capacity(chunk.len());
        for &b in chunk {
            match self.ansi_state {
                AnsiStripState::Normal => match b {
                    0x1b => self.ansi_state = AnsiStripState::Esc,
                    b'\r' | b'\n' => clean.push(b'\n'),
                    0x08 => {
                        let _ = clean.pop();
                    }
                    0x20..=0x7e | 0x80..=0xff => clean.push(b),
                    _ => {}
                },
                AnsiStripState::Esc => match b {
                    b'[' => self.ansi_state = AnsiStripState::Csi,
                    b']' => self.ansi_state = AnsiStripState::Osc,
                    // 2-byte escape sequence or charset designation
                    b'(' | b')' | b'*' | b'+' => {}
                    _ => self.ansi_state = AnsiStripState::Normal,
                },
                AnsiStripState::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.ansi_state = AnsiStripState::Normal;
                    }
                }
                AnsiStripState::Osc => match b {
                    0x07 => self.ansi_state = AnsiStripState::Normal,
                    0x1b => self.ansi_state = AnsiStripState::OscEsc,
                    _ => {}
                },
                AnsiStripState::OscEsc => {
                    if b == b'\\' {
                        self.ansi_state = AnsiStripState::Normal;
                    } else if b == 0x1b {
                        self.ansi_state = AnsiStripState::OscEsc;
                    } else {
                        self.ansi_state = AnsiStripState::Osc;
                    }
                }
            }
        }

        let text = String::from_utf8_lossy(&clean);
        self.tail.push_str(&text);
        if self.tail.len() > TAIL_BUFFER_MAX_BYTES {
            let mut cut = self.tail.len() - TAIL_BUFFER_MAX_BYTES;
            while cut < self.tail.len() && !self.tail.is_char_boundary(cut) {
                cut += 1;
            }
            self.tail.drain(..cut);
        }
    }
}

fn is_ssh_password_prompt(tail: &str, target_host_lower: &str, has_proxy_jump: bool) -> bool {
    let Some(last_line) = tail
        .rsplit('\n')
        .map(str::trim)
        .find(|line| !line.is_empty())
    else {
        return false;
    };

    if !last_line.ends_with(':') {
        return false;
    }

    let lower = last_line.to_ascii_lowercase();
    for forbidden in [
        "passphrase",
        "new password",
        "old password",
        "current password",
        "retype",
        "confirm",
        "[sudo]",
        "sudo ",
        "verification code",
        "one-time",
        "authenticator",
        "otp",
        "(yes/no",
    ] {
        if lower.contains(forbidden) {
            return false;
        }
    }

    let matches_generic = lower == "password:"
        || lower == "enter password:"
        || lower.ends_with("'s password:")
        || lower.ends_with(") password:")
        || (lower.starts_with("password for ") && lower.ends_with(':'))
        || (lower.contains(") password for ") && lower.ends_with(':'));

    if !matches_generic {
        return false;
    }

    if has_proxy_jump {
        // When ProxyJump is configured, refuse to send the destination password to a jump host.
        if target_host_lower.is_empty() {
            return false;
        }
        let host_bare = target_host_lower
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(target_host_lower);
        return lower.contains(target_host_lower) || lower.contains(host_bare);
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_ssh_password_enforces_limits_and_redacts_debug() {
        assert!(validate_ssh_password("").is_err());
        assert!(validate_ssh_password("abc\ndef").is_err());
        assert!(validate_ssh_password("abc\rdef").is_err());
        assert!(validate_ssh_password("abc\0def").is_err());
        assert!(validate_ssh_password(&"a".repeat(MAX_SSH_PASSWORD_BYTES + 1)).is_err());

        let pw = validate_ssh_password("P@ssw0rd!中文").unwrap();
        assert_eq!(pw.as_str(), "P@ssw0rd!中文");
        assert_eq!(format!("{pw:?}"), "[REDACTED]");
    }

    #[test]
    fn auto_password_matches_openssh_prompts_once_and_rejects_unsafe_prompts() {
        let mut ap = SshAutoPassword::new(
            SecretString::new("s3cr3t".to_string()),
            "10.0.0.10".to_string(),
            false,
        );
        // Host key verification prompt must NOT trigger password send.
        assert!(ap
            .feed_output(
                b"The authenticity of host '10.0.0.10' can't be established.\r\n\
                  Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            )
            .is_none());
        // User types `yes\r` — must stay armed.
        ap.on_user_input(b"yes\r");
        assert!(ap.is_armed());

        // ANSI-decorated OpenSSH password prompt triggers ONCE.
        let hit = ap
            .feed_output(b"\x1b[1mroot@10.0.0.10's password:\x1b[0m ")
            .expect("should match OpenSSH password prompt");
        assert_eq!(hit.as_str(), "s3cr3t");
        assert!(!ap.is_armed());
        // Second prompt (e.g. wrong password retry) must NOT trigger again.
        assert!(ap.feed_output(b"root@10.0.0.10's password: ").is_none());
    }

    #[test]
    fn auto_password_rejects_passphrase_sudo_and_proxy_jump_mismatch() {
        for bad_prompt in [
            "Enter passphrase for key '/home/user/.ssh/id_ed25519': ",
            "[sudo] password for root: ",
            "New password: ",
            "Current password: ",
            "Retype new password: ",
            "Verification code: ",
        ] {
            let mut ap = SshAutoPassword::new(
                SecretString::new("pw".to_string()),
                "10.0.0.10".to_string(),
                false,
            );
            assert!(
                ap.feed_output(bad_prompt.as_bytes()).is_none(),
                "must not match {bad_prompt:?}"
            );
            assert!(ap.is_armed());
        }

        // ProxyJump: ignore jump host prompt, trigger only on target host prompt.
        let mut jump_ap = SshAutoPassword::new(
            SecretString::new("target-pw".to_string()),
            "10.0.0.10".to_string(),
            true,
        );
        assert!(jump_ap.feed_output(b"admin@bastion.example.com's password: ").is_none());
        assert!(jump_ap.feed_output(b"Password: ").is_none());
        assert!(jump_ap.is_armed());
        let hit = jump_ap
            .feed_output(b"\r\nroot@10.0.0.10's password: ")
            .expect("should trigger on target host prompt");
        assert_eq!(hit.as_str(), "target-pw");
    }

    #[test]
    fn auto_password_disarms_on_ctrl_c_and_timeout_and_handles_split_ansi() {
        let mut ap_abort = SshAutoPassword::new(
            SecretString::new("pw".to_string()),
            "10.0.0.10".to_string(),
            false,
        );
        ap_abort.on_user_input(b"\x03");
        assert!(!ap_abort.is_armed());
        assert!(ap_abort.feed_output(b"Password: ").is_none());

        let mut ap_timeout = SshAutoPassword::with_timeout(
            SecretString::new("pw".to_string()),
            "10.0.0.10".to_string(),
            false,
            Duration::ZERO,
        );
        std::thread::sleep(Duration::from_millis(2));
        assert!(ap_timeout.feed_output(b"Password: ").is_none());
        assert!(!ap_timeout.is_armed());

        // Split ANSI escape across chunks
        let mut ap_split = SshAutoPassword::new(
            SecretString::new("pw".to_string()),
            "10.0.0.10".to_string(),
            false,
        );
        assert!(ap_split.feed_output(b"(root@10.0.0.10) \x1b[3").is_none());
        let hit = ap_split
            .feed_output(b"2mPassword\x1b[0m: ")
            .expect("split ANSI prompt should match");
        assert_eq!(hit.as_str(), "pw");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_credential_manager_round_trip() {
        let target = format!("zysecmd:ssh:test-{}", uuid::Uuid::new_v4());
        assert!(win_cred::read(&target).unwrap().is_none());

        let secret1 = validate_ssh_password("Alpha#123!").unwrap();
        win_cred::write(&target, &secret1).unwrap();
        let read1 = win_cred::read(&target).unwrap().expect("should exist");
        assert_eq!(read1.as_str(), "Alpha#123!");

        let secret2 = validate_ssh_password("Beta#456中文").unwrap();
        win_cred::write(&target, &secret2).unwrap();
        let read2 = win_cred::read(&target).unwrap().expect("should exist after overwrite");
        assert_eq!(read2.as_str(), "Beta#456中文");

        win_cred::delete(&target).unwrap();
        assert!(win_cred::read(&target).unwrap().is_none());
        // Deleting a missing credential must be idempotent.
        win_cred::delete(&target).unwrap();
    }
}
