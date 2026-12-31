use crate::error::{AppError, AppResult};
use serde::Serialize;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const MAX_ENTRIES: usize = 2000;

#[cfg(windows)]
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriveEntry {
    pub path: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirEntryInfo {
    pub name: String,
    pub path: String,
    pub is_hidden: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub drives: Vec<DriveEntry>,
    pub home_dir: Option<String>,
    pub entries: Vec<DirEntryInfo>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DroppedPathInfo {
    pub path: String,
    pub is_dir: bool,
}

/// Strips Windows verbatim prefixes (`\\?\UNC\` and `\\?\`) for clean display paths.
pub fn strip_verbatim_prefix(path: &str) -> &str {
    path.strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\?\"))
        .unwrap_or(path)
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Validates that a user-supplied path stays local and free of control chars,
/// UNC/device prefixes (preventing outbound SMB NTLM auth), NTFS ADS colons,
/// and Windows drive-relative paths like `C:sub`.
pub fn validate_safe_local_path(raw: &str) -> AppResult<&str> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(AppError::InvalidInput("路径包含非法控制字符".to_string()));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("目录路径不能为空".to_string()));
    }

    if trimmed.starts_with("\\\\")
        || trimmed.starts_with("//")
        || trimmed.starts_with("\\/")
        || trimmed.starts_with("/\\")
        || trimmed.starts_with(r"\??\")
        || trimmed == r"\??"
    {
        return Err(AppError::InvalidInput(
            "不支持网络路径 (UNC) 或设备路径".to_string(),
        ));
    }

    let has_drive = has_windows_drive_prefix(trimmed);
    let colon_check = if has_drive { &trimmed[2..] } else { trimmed };
    if colon_check.contains(':') {
        return Err(AppError::InvalidInput(
            "路径中不允许包含冒号 (NTFS 数据流或非法字符)".to_string(),
        ));
    }

    if has_drive && trimmed.len() > 2 && !matches!(trimmed.as_bytes()[2], b'\\' | b'/') {
        return Err(AppError::InvalidInput(
            "不支持盘符相对路径，请使用例如 D:\\path".to_string(),
        ));
    }

    Ok(trimmed)
}

fn default_home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

fn validate_home_dir(home_dir: Option<&Path>) -> AppResult<PathBuf> {
    let home = home_dir.ok_or_else(|| AppError::NotFound("无法解析主目录 (~)".to_string()))?;
    let home_str = home
        .to_str()
        .ok_or_else(|| AppError::InvalidInput("主目录路径包含无效编码".to_string()))?;
    let safe = validate_safe_local_path(home_str)?;
    if safe == "~" || safe.starts_with("~/") || safe.starts_with("~\\") {
        return Err(AppError::InvalidInput("主目录路径不能为 ~".to_string()));
    }
    if safe.len() == 2 && has_windows_drive_prefix(safe) {
        let letter = safe.as_bytes()[0].to_ascii_uppercase() as char;
        return Ok(PathBuf::from(format!("{letter}:\\")));
    }
    Ok(PathBuf::from(safe))
}

/// Strips `\\?\` ONLY when immediately followed by a Windows drive prefix (`X:`).
/// Rejects `\\?\UNC\...`, `\??\...`, `\\?\Volume{...}`, and other device namespaces.
pub fn strip_safe_verbatim_drive(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if has_windows_drive_prefix(rest) {
            Some(rest)
        } else {
            None
        }
    } else {
        Some(s)
    }
}

fn is_safe_link_target(target: &Path) -> bool {
    let Some(target_str) = target.to_str() else {
        return false;
    };
    let Some(check_str) = strip_safe_verbatim_drive(target_str) else {
        return false;
    };
    validate_safe_local_path(check_str).is_ok()
}

fn normalize_bare_drive_or_tilde(input: &str, home_dir: Option<&Path>) -> AppResult<Option<PathBuf>> {
    if input == "~" {
        return validate_home_dir(home_dir).map(Some);
    }

    if let Some(rest) = input.strip_prefix("~/").or_else(|| input.strip_prefix("~\\")) {
        let home = validate_home_dir(home_dir)?;
        let trimmed_rest = rest.trim_start_matches(['/', '\\']);
        if trimmed_rest.is_empty() {
            return Ok(Some(home));
        }
        return Ok(Some(home.join(trimmed_rest)));
    }

    if input.len() == 2 && has_windows_drive_prefix(input) {
        let letter = (input.as_bytes()[0]).to_ascii_uppercase() as char;
        return Ok(Some(PathBuf::from(format!("{letter}:\\"))));
    }

    Ok(None)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;
    let mut normal_depth = 0usize;

    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str());
            }
            Component::RootDir => {
                has_root = true;
                out.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !has_root {
                    out.push(component.as_os_str());
                }
            }
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
        }
    }

    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn format_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let s = strip_verbatim_prefix(&raw);
    #[cfg(windows)]
    if has_windows_drive_prefix(s) {
        // Uppercase the ASCII drive letter so display paths align with GetLogicalDrives().
        let mut chars = s.chars();
        if let Some(first) = chars.next() {
            let mut out = String::with_capacity(s.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            return out;
        }
    }
    s.to_string()
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
}

/// Lists present logical drives on Windows via `GetLogicalDrives()` without
/// probing unmounted removable media. Returns `/` on non-Windows platforms.
pub fn list_drives() -> Vec<DriveEntry> {
    #[cfg(windows)]
    {
        let mask = unsafe { GetLogicalDrives() };
        let mut drives = Vec::new();
        for i in 0u32..26 {
            if (mask & (1u32 << i)) != 0 {
                let letter = (b'A' + i as u8) as char;
                drives.push(DriveEntry {
                    path: format!("{letter}:\\"),
                    label: format!("{letter}:"),
                });
            }
        }
        drives
    }

    #[cfg(not(windows))]
    {
        vec![DriveEntry {
            path: "/".to_string(),
            label: "/".to_string(),
        }]
    }
}

pub fn resolve_existing_dir(raw: &str, base_cwd: Option<&str>) -> AppResult<String> {
    let home = default_home_dir();
    resolve_existing_dir_with_home(raw, base_cwd, home.as_deref())
}

pub fn resolve_existing_dir_with_home(
    raw: &str,
    base_cwd: Option<&str>,
    home_dir: Option<&Path>,
) -> AppResult<String> {
    let safe = validate_safe_local_path(raw)?;

    let candidate = if let Some(expanded) = normalize_bare_drive_or_tilde(safe, home_dir)? {
        expanded
    } else {
        let p = Path::new(safe);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            let base = if let Some(raw_base) = base_cwd.filter(|b| !b.trim().is_empty()) {
                let safe_base = validate_safe_local_path(raw_base)?;
                normalize_bare_drive_or_tilde(safe_base, home_dir)?
                    .unwrap_or_else(|| PathBuf::from(safe_base))
            } else if home_dir.is_some() {
                validate_home_dir(home_dir)?
            } else {
                return Err(AppError::InvalidInput("无法解析相对目录路径".to_string()));
            };
            base.join(p)
        }
    };

    let normalized = normalize_lexical(&candidate);
    let resolved = resolve_safe_local_path_no_unc_result(&normalized, 8)?;
    let display = format_display_path(&resolved);

    match fs::metadata(&resolved) {
        Ok(meta) if meta.is_dir() => Ok(display),
        Ok(_) => Err(AppError::InvalidInput(format!("不是有效目录: {display}"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(AppError::NotFound(format!("目录不存在: {display}")))
        }
        Err(err) => Err(AppError::Io(err)),
    }
}

fn is_entry_hidden(name: &str, meta: Option<&fs::Metadata>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.is_some_and(|m| (m.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

pub fn list_directory(path: Option<&str>, show_hidden: bool) -> AppResult<DirListing> {
    let home = default_home_dir();
    list_directory_with_options(path, show_hidden, home.as_deref(), MAX_ENTRIES)
}

pub(crate) fn list_directory_with_options(
    path: Option<&str>,
    show_hidden: bool,
    home_dir: Option<&Path>,
    max_entries: usize,
) -> AppResult<DirListing> {
    let drives = list_drives();
    let home_display = home_dir
        .and_then(|p| validate_home_dir(Some(p)).ok())
        .map(|p| format_display_path(&normalize_lexical(&p)));

    let target_raw = match path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => {
            if home_dir.is_some() {
                // Validate explicitly so an unsafe home_dir errors rather than silently falling back.
                format_display_path(&normalize_lexical(&validate_home_dir(home_dir)?))
            } else if let Some(first_drive) = drives.first() {
                first_drive.path.clone()
            } else if cfg!(windows) {
                "C:\\".to_string()
            } else {
                "/".to_string()
            }
        }
    };

    let current_path = resolve_existing_dir_with_home(&target_raw, None, home_dir)?;
    let current_buf = PathBuf::from(&current_path);
    let parent_path = current_buf.parent().map(format_display_path);

    let read_dir = fs::read_dir(&current_buf).map_err(AppError::Io)?;
    let mut entries = Vec::new();

    for item in read_dir {
        let Ok(entry) = item else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let entry_path = entry.path();
        let is_dir = if file_type.is_dir() {
            true
        } else if file_type.is_file() {
            false
        } else {
            // Walk all hops and intermediate components safely before calling metadata().
            resolve_safe_local_path_no_unc(&entry_path, 8)
                .and_then(|resolved| fs::metadata(&resolved).ok())
                .is_some_and(|m| m.is_dir())
        };
        if !is_dir {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().ok();
        let is_hidden = is_entry_hidden(&name, meta.as_ref());
        if !show_hidden && is_hidden {
            continue;
        }

        entries.push(DirEntryInfo {
            name,
            path: format_display_path(&entry_path),
            is_hidden,
        });
    }

    entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));

    let truncated = entries.len() > max_entries;
    if truncated {
        entries.truncate(max_entries);
    }

    Ok(DirListing {
        current_path,
        parent_path,
        drives,
        home_dir: home_display,
        entries,
        truncated,
    })
}

#[derive(Debug, Clone)]
enum OwnedComponent {
    Prefix(OsString),
    RootDir,
    ParentDir,
    Normal(OsString),
}

fn push_path_components_front(queue: &mut VecDeque<OwnedComponent>, path: &Path) {
    let mut items = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => items.push(OwnedComponent::Prefix(p.as_os_str().to_os_string())),
            Component::RootDir => items.push(OwnedComponent::RootDir),
            Component::CurDir => {}
            Component::ParentDir => items.push(OwnedComponent::ParentDir),
            Component::Normal(n) => items.push(OwnedComponent::Normal(n.to_os_string())),
        }
    }
    for item in items.into_iter().rev() {
        queue.push_front(item);
    }
}

#[derive(Debug)]
enum HopInspect {
    Regular,
    Link(PathBuf),
    NotFound(String),
    Unsafe(String),
}

fn inspect_path_component(path: &Path) -> HopInspect {
    let sym_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return HopInspect::NotFound(format!("路径不存在: {}", format_display_path(path)));
        }
        Err(err) => {
            return HopInspect::Unsafe(format!("无法检查路径 {}: {err}", format_display_path(path)));
        }
    };

    let is_reparse = {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            sym_meta.file_type().is_symlink()
                || (sym_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        }
        #[cfg(not(windows))]
        {
            sym_meta.file_type().is_symlink()
        }
    };

    if !is_reparse {
        return HopInspect::Regular;
    }

    match fs::read_link(path) {
        Ok(target) => HopInspect::Link(target),
        Err(_) if sym_meta.file_type().is_symlink() => {
            HopInspect::Unsafe(format!("无法读取符号链接目标: {}", format_display_path(path)))
        }
        // Non-symlink reparse points (e.g. OneDrive cloud placeholders) do not redirect via read_link.
        Err(_) => HopInspect::Regular,
    }
}

fn normalize_initial_safe_path(raw: &Path) -> AppResult<PathBuf> {
    let raw_str = raw
        .to_str()
        .ok_or_else(|| AppError::InvalidInput("路径包含无效编码".to_string()))?;
    let stripped = strip_safe_verbatim_drive(raw_str)
        .ok_or_else(|| AppError::InvalidInput("不支持网络路径 (UNC) 或设备路径".to_string()))?;
    let safe = validate_safe_local_path(stripped)?;
    let normalized_bare = if safe.len() == 2 && has_windows_drive_prefix(safe) {
        let letter = safe.as_bytes()[0].to_ascii_uppercase() as char;
        PathBuf::from(format!("{letter}:\\"))
    } else {
        PathBuf::from(safe)
    };
    if normalized_bare.is_absolute() {
        Ok(normalized_bare)
    } else {
        let cwd = std::env::current_dir().map_err(AppError::Io)?;
        let cwd_str = cwd
            .to_str()
            .ok_or_else(|| AppError::InvalidInput("当前目录包含无效编码".to_string()))?;
        let cwd_stripped = strip_safe_verbatim_drive(cwd_str)
            .ok_or_else(|| AppError::InvalidInput("不支持网络路径 (UNC) 或设备路径".to_string()))?;
        validate_safe_local_path(cwd_stripped)?;
        Ok(PathBuf::from(cwd_stripped).join(normalized_bare))
    }
}

fn resolve_safe_local_path_with<F>(
    raw: &Path,
    max_hops: usize,
    mut inspect: F,
) -> AppResult<PathBuf>
where
    F: FnMut(&Path) -> HopInspect,
{
    let start = normalize_initial_safe_path(raw)?;
    let mut queue = VecDeque::new();
    push_path_components_front(&mut queue, &start);

    let mut resolved = PathBuf::new();
    let mut normal_depth = 0usize;
    let mut hops = 0usize;

    while let Some(comp) = queue.pop_front() {
        match comp {
            OwnedComponent::Prefix(p) => {
                resolved.push(p);
            }
            OwnedComponent::RootDir => {
                resolved.push(Path::new(if cfg!(windows) { "\\" } else { "/" }));
            }
            OwnedComponent::ParentDir => {
                if normal_depth > 0 {
                    resolved.pop();
                    normal_depth -= 1;
                }
            }
            OwnedComponent::Normal(part) => {
                resolved.push(part);
                normal_depth += 1;
                match inspect(&resolved) {
                    HopInspect::Regular => {}
                    HopInspect::NotFound(msg) => return Err(AppError::NotFound(msg)),
                    HopInspect::Unsafe(msg) => return Err(AppError::InvalidInput(msg)),
                    HopInspect::Link(target) => {
                        hops += 1;
                        if hops > max_hops {
                            return Err(AppError::InvalidInput(
                                "符号链接层级过深或存在循环".to_string(),
                            ));
                        }
                        if !is_safe_link_target(&target) {
                            return Err(AppError::InvalidInput(
                                "不支持网络路径 (UNC) 或不安全的符号链接目标".to_string(),
                            ));
                        }
                        let target_str = target.to_str().ok_or_else(|| {
                            AppError::InvalidInput("符号链接目标包含无效编码".to_string())
                        })?;
                        let stripped = strip_safe_verbatim_drive(target_str).ok_or_else(|| {
                            AppError::InvalidInput(
                                "不支持网络路径 (UNC) 或不安全的符号链接目标".to_string(),
                            )
                        })?;
                        let clean_target = if stripped.len() == 2 && has_windows_drive_prefix(stripped)
                        {
                            let letter = stripped.as_bytes()[0].to_ascii_uppercase() as char;
                            PathBuf::from(format!("{letter}:\\"))
                        } else {
                            PathBuf::from(stripped)
                        };
                        if clean_target.is_absolute() {
                            resolved = PathBuf::new();
                            normal_depth = 0;
                        } else {
                            resolved.pop();
                            normal_depth = normal_depth.saturating_sub(1);
                        }
                        push_path_components_front(&mut queue, &clean_target);
                    }
                }
            }
        }
    }

    let final_str = resolved
        .to_str()
        .ok_or_else(|| AppError::InvalidInput("解析后的路径包含无效编码".to_string()))?;
    let final_stripped = strip_safe_verbatim_drive(final_str)
        .ok_or_else(|| AppError::InvalidInput("不支持网络路径 (UNC) 或设备路径".to_string()))?;
    validate_safe_local_path(final_stripped)?;
    Ok(PathBuf::from(final_stripped))
}

/// Incrementally walks every path component from root/drive resolving symlink
/// and NTFS junction hops (up to `max_hops`), rejecting UNC/device/ADS targets
/// at every intermediate component and hop before touching downstream entries.
pub fn resolve_safe_local_path_no_unc_result(raw: &Path, max_hops: usize) -> AppResult<PathBuf> {
    resolve_safe_local_path_with(raw, max_hops, inspect_path_component)
}

/// Option-returning wrapper around `resolve_safe_local_path_no_unc_result`.
pub fn resolve_safe_local_path_no_unc(raw: &Path, max_hops: usize) -> Option<PathBuf> {
    resolve_safe_local_path_no_unc_result(raw, max_hops).ok()
}

/// Validates dropped OS paths against local-path safety checks (blocking UNC,
/// device paths, ADS colons, control chars, and unsafe symlink/junction chains) and
/// reports whether each existing entry is a directory.
pub fn inspect_dropped_paths(paths: &[String]) -> Vec<DroppedPathInfo> {
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        // Reject control characters on the raw input BEFORE trimming.
        if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
            continue;
        }
        let Some(candidate) = strip_safe_verbatim_drive(raw.trim()) else {
            continue;
        };
        let Ok(safe) = validate_safe_local_path(candidate) else {
            continue;
        };
        let normalized_buf = if safe.len() == 2 && has_windows_drive_prefix(safe) {
            let letter = safe.as_bytes()[0].to_ascii_uppercase() as char;
            PathBuf::from(format!("{letter}:\\"))
        } else {
            PathBuf::from(safe)
        };
        let Some(resolved) = resolve_safe_local_path_no_unc(&normalized_buf, 8) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&resolved) else {
            continue;
        };
        let is_dir = if meta.is_dir() {
            true
        } else if meta.is_file() {
            false
        } else {
            continue;
        };

        out.push(DroppedPathInfo {
            path: format_display_path(&normalized_buf),
            is_dir,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let raw = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
            fs::create_dir_all(&raw).expect("create temp dir");
            let canonical = fs::canonicalize(&raw).unwrap_or(raw);
            let path = PathBuf::from(format_display_path(&canonical));
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn strip_verbatim_prefix_handles_extended_and_unc_prefixes() {
        assert_eq!(strip_verbatim_prefix(r"\\?\C:\Users\demo"), r"C:\Users\demo");
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\dir"),
            r"server\share\dir"
        );
        assert_eq!(strip_verbatim_prefix(r"C:\Users\demo"), r"C:\Users\demo");
        assert_eq!(strip_verbatim_prefix("/home/demo"), "/home/demo");
    }

    #[test]
    fn validate_safe_local_path_rejects_unsafe_inputs() {
        let rejected = [
            "",
            "   ",
            r"\\server\share",
            "//server/share",
            r"\/server\share",
            r"/\server\share",
            r"\\?\C:\Windows",
            r"\\.\pipe\zyse",
            r"\??\C:\Windows",
            r"\??",
            r"C:\dir:stream",
            r"C:\dir::$DATA",
            "foo:bar",
            "C:sub",
            "C:\\dir\x03",
            "C:\\dir\x1b",
            "C:\\dir\n",
            "C:\\dir\r",
            "C:\\dir\0",
            "C:\\dir\x7f",
        ];

        for input in rejected {
            assert!(
                validate_safe_local_path(input).is_err(),
                "expected input to be rejected: {input:?}"
            );
        }

        assert_eq!(validate_safe_local_path("  D:  ").unwrap(), "D:");
        assert_eq!(validate_safe_local_path("~").unwrap(), "~");
        assert_eq!(validate_safe_local_path("~/sub").unwrap(), "~/sub");
        assert_eq!(validate_safe_local_path(r"~\sub").unwrap(), r"~\sub");
        assert_eq!(validate_safe_local_path("..").unwrap(), "..");
        assert_eq!(validate_safe_local_path("src").unwrap(), "src");
        assert_eq!(
            validate_safe_local_path(r"L:\aisoft\rustcmd").unwrap(),
            r"L:\aisoft\rustcmd"
        );
    }

    #[test]
    fn resolve_existing_dir_handles_home_relative_drive_and_errors() {
        let root = TempDir::new("zysecmd-fs-resolve");
        let home = root.path.join("home");
        let sub = home.join("sub");
        let child = sub.join("child");
        let file = sub.join("note.txt");
        fs::create_dir_all(&child).unwrap();
        fs::write(&file, "hello").unwrap();

        let resolved_home = resolve_existing_dir_with_home("~", None, Some(&home)).unwrap();
        assert_eq!(PathBuf::from(&resolved_home), home);

        let resolved_tilde_fwd =
            resolve_existing_dir_with_home("~/sub/child", None, Some(&home)).unwrap();
        assert_eq!(PathBuf::from(&resolved_tilde_fwd), child);

        #[cfg(windows)]
        {
            let resolved_tilde_back =
                resolve_existing_dir_with_home(r"~\sub\child", None, Some(&home)).unwrap();
            assert_eq!(PathBuf::from(&resolved_tilde_back), child);
        }

        let resolved_rel = resolve_existing_dir_with_home(
            "child",
            Some(sub.to_str().unwrap()),
            Some(&home),
        )
        .unwrap();
        assert_eq!(PathBuf::from(&resolved_rel), child);

        let resolved_parent = resolve_existing_dir_with_home(
            "..",
            Some(child.to_str().unwrap()),
            Some(&home),
        )
        .unwrap();
        assert_eq!(PathBuf::from(&resolved_parent), sub);

        let resolved_dot_parent_fwd = resolve_existing_dir_with_home(
            "./sub/child/..",
            Some(home.to_str().unwrap()),
            Some(&home),
        )
        .unwrap();
        assert_eq!(PathBuf::from(&resolved_dot_parent_fwd), sub);

        #[cfg(windows)]
        {
            let resolved_dot_parent = resolve_existing_dir_with_home(
                r".\sub\child\..",
                Some(home.to_str().unwrap()),
                Some(&home),
            )
            .unwrap();
            assert_eq!(PathBuf::from(&resolved_dot_parent), sub);
        }

        // Must reject nonexistent dir and regular files.
        assert!(resolve_existing_dir_with_home(
            "does-not-exist",
            Some(sub.to_str().unwrap()),
            Some(&home),
        )
        .is_err());
        assert!(resolve_existing_dir_with_home(
            file.to_str().unwrap(),
            None,
            Some(&home),
        )
        .is_err());

        // Must reject unsafe base_cwd when resolving a relative path.
        assert!(
            resolve_existing_dir_with_home("..", Some(r"\\evil\share"), Some(&home)).is_err()
        );

        #[cfg(windows)]
        {
            let drive = root
                .path
                .to_str()
                .and_then(|s| s.get(0..2))
                .expect("drive prefix");
            let expected = format!("{drive}\\").to_ascii_uppercase();
            let resolved_drive =
                resolve_existing_dir_with_home(&drive.to_ascii_lowercase(), None, Some(&home))
                    .unwrap();
            assert_eq!(resolved_drive, expected);
            assert!(!resolved_drive.starts_with(r"\\?\"));
        }
    }

    #[test]
    fn list_directory_filters_sorts_truncates_and_sets_parent() {
        let root = TempDir::new("zysecmd-fs-list");
        let base = root.path.join("workspace");
        fs::create_dir_all(base.join("zeta")).unwrap();
        fs::create_dir_all(base.join("Alpha")).unwrap();
        fs::create_dir_all(base.join("beta")).unwrap();
        fs::create_dir_all(base.join(".hidden_dir")).unwrap();
        fs::write(base.join("file.txt"), "not a dir").unwrap();

        let hidden_off =
            list_directory_with_options(base.to_str(), false, Some(&root.path), MAX_ENTRIES)
                .unwrap();
        let names_off: Vec<&str> = hidden_off.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names_off, vec!["Alpha", "beta", "zeta"]);
        assert!(!hidden_off.truncated);
        assert_eq!(
            hidden_off.parent_path.as_deref().map(Path::new),
            Some(root.path.as_path())
        );

        let hidden_on =
            list_directory_with_options(base.to_str(), true, Some(&root.path), MAX_ENTRIES)
                .unwrap();
        let names_on: Vec<&str> = hidden_on.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names_on, vec![".hidden_dir", "Alpha", "beta", "zeta"]);
        assert!(hidden_on.entries[0].is_hidden);
        assert!(!hidden_on.entries[1].is_hidden);

        let capped =
            list_directory_with_options(base.to_str(), false, Some(&root.path), 2).unwrap();
        let capped_names: Vec<&str> = capped.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(capped_names, vec!["Alpha", "beta"]);
        assert!(capped.truncated);

        // Falls back to home_dir when path is None or empty.
        let fallback =
            list_directory_with_options(Some("  "), false, Some(&base), MAX_ENTRIES).unwrap();
        assert_eq!(Path::new(&fallback.current_path), base.as_path());
    }

    #[test]
    fn resolve_safe_local_path_blocks_intermediate_and_multihop_unc_and_cycles() {
        let base = if cfg!(windows) { r"C:\work" } else { "/work" };
        let link = Path::new(base).join("link");
        let sub_path = link.join("sub");
        let mut seen = Vec::new();
        let res = resolve_safe_local_path_with(&sub_path, 8, |p| {
            seen.push(p.to_path_buf());
            if p == link {
                HopInspect::Link(PathBuf::from(r"\\attacker\share"))
            } else {
                HopInspect::Regular
            }
        });
        assert!(res.is_err());
        assert!(
            !seen.iter().any(|p| p.ends_with("sub")),
            "must stop at intermediate UNC symlink before inspecting sub: {seen:?}"
        );

        // Multi-hop symlink resolving to \\?\UNC\attacker\share must be rejected.
        let a = Path::new(base).join("a");
        let b = Path::new(base).join("b");
        let multi = resolve_safe_local_path_with(&a.join("sub"), 8, |p| {
            if p == a {
                HopInspect::Link(b.clone())
            } else if p == b {
                HopInspect::Link(PathBuf::from(r"\\?\UNC\attacker\share"))
            } else {
                HopInspect::Regular
            }
        });
        assert!(multi.is_err());

        // Symlink cycle must terminate at max_hops.
        let cycle = resolve_safe_local_path_with(&a, 4, |p| {
            if p == a {
                HopInspect::Link(b.clone())
            } else {
                HopInspect::Link(a.clone())
            }
        });
        assert!(cycle.is_err());

        // Valid relative symlink resolves cleanly.
        let target = Path::new(base).join("real");
        let ok = resolve_safe_local_path_with(&a.join("sub"), 8, |p| {
            if p == a {
                HopInspect::Link(PathBuf::from("real"))
            } else {
                HopInspect::Regular
            }
        })
        .unwrap();
        assert_eq!(ok, target.join("sub"));
    }

    #[cfg(windows)]
    #[test]
    fn list_drives_returns_valid_drive_entries_and_root_has_no_parent() {
        let drives = list_drives();
        assert!(!drives.is_empty(), "expected at least one logical drive");
        for drive in &drives {
            assert_eq!(drive.label.len(), 2);
            assert!(drive.label.as_bytes()[0].is_ascii_uppercase());
            assert!(drive.label.ends_with(':'));
            assert_eq!(drive.path, format!("{}\\", drive.label));
        }

        let first = &drives[0].path;
        let listing = list_directory_with_options(Some(first), false, None, 5).unwrap();
        assert_eq!(listing.parent_path, None);
    }

    #[test]
    fn unsafe_home_dir_is_rejected_and_hidden_from_listing() {
        let root = TempDir::new("zysecmd-fs-unsafe-home");
        let unsafe_homes = [
            Path::new(r"\\evil\share"),
            Path::new(r"\\.\pipe\zyse"),
            Path::new(r"\\?\C:\Windows"),
            Path::new(r"\??\C:\Windows"),
            Path::new("~"),
        ];

        for home in unsafe_homes {
            assert!(
                resolve_existing_dir_with_home("~", None, Some(home)).is_err(),
                "expected ~ to fail for unsafe home {home:?}"
            );
            assert!(
                resolve_existing_dir_with_home("~/sub", None, Some(home)).is_err(),
                "expected ~/sub to fail for unsafe home {home:?}"
            );
            assert!(
                resolve_existing_dir_with_home("sub", None, Some(home)).is_err(),
                "expected relative fallback to fail for unsafe home {home:?}"
            );
            assert!(
                list_directory_with_options(None, false, Some(home), MAX_ENTRIES).is_err(),
                "expected default listing fallback to fail for unsafe home {home:?}"
            );
            assert!(
                list_directory_with_options(Some("  "), false, Some(home), MAX_ENTRIES).is_err(),
                "expected blank listing fallback to fail for unsafe home {home:?}"
            );

            let explicit = list_directory_with_options(
                root.path.to_str(),
                false,
                Some(home),
                MAX_ENTRIES,
            )
            .unwrap();
            assert_eq!(explicit.home_dir, None);
        }
    }

    #[test]
    fn is_safe_link_target_rejects_unc_and_device_paths_and_allows_local_verbatim() {
        assert!(!is_safe_link_target(Path::new(r"\\evil\share\dir")));
        assert!(!is_safe_link_target(Path::new(r"\\?\UNC\evil\share\dir")));
        assert!(!is_safe_link_target(Path::new(r"\\.\pipe\zyse")));
        assert!(!is_safe_link_target(Path::new(r"\??\C:\Windows")));
        assert!(!is_safe_link_target(Path::new(r"\\?\C:\bad:ads")));
        assert!(is_safe_link_target(Path::new(r"\\?\C:\Users\demo")));
        assert!(is_safe_link_target(Path::new(r"C:\Users\demo")));
        assert!(is_safe_link_target(Path::new(r"..\sibling")));
    }

    #[test]
    fn inspect_dropped_paths_classifies_entries_and_filters_unsafe_inputs() {
        let root = TempDir::new("zysecmd-drop-test");
        let dir = root.path.join("folder");
        let file = root.path.join("note.txt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&file, "hi").unwrap();

        let dir_str = dir.to_string_lossy().into_owned();
        // Regression (#33): control char before trim must be rejected; \\?\C: gets trailing backslash.
        let with_ctrl = format!("\\\\?\\{dir_str}\n");
        assert!(inspect_dropped_paths(&[with_ctrl]).is_empty());
        #[cfg(windows)]
        {
            let drive = dir_str.get(0..2).unwrap();
            let bare_drive_items = inspect_dropped_paths(&[format!(r"\\?\{drive}")]);
            if !bare_drive_items.is_empty() {
                assert!(bare_drive_items[0].path.ends_with('\\'));
            }
        }
        let file_str = file.to_string_lossy().into_owned();
        let verbatim_file = if cfg!(windows) {
            format!(r"\\?\{file_str}")
        } else {
            file_str.clone()
        };

        let inputs = vec![
            dir_str.clone(),
            file_str.clone(),
            verbatim_file,
            r"\\evil\share\file.txt".to_string(),
            r"\\?\UNC\evil\share\file.txt".to_string(),
            r"\\.\pipe\zyse".to_string(),
            r"C:\dir:stream".to_string(),
            "C:\\bad\npath".to_string(),
            root.path.join("missing.txt").to_string_lossy().into_owned(),
        ];

        let res = inspect_dropped_paths(&inputs);
        assert_eq!(res.len(), 3);
        assert!(res[0].is_dir);
        assert_eq!(PathBuf::from(&res[0].path), dir);
        assert!(!res[1].is_dir);
        assert_eq!(PathBuf::from(&res[1].path), file);
        assert!(!res[2].is_dir);
        assert!(!res[2].path.starts_with(r"\\?\"));
    }
}
