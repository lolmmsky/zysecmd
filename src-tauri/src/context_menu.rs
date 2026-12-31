use crate::error::AppResult;
use serde::Serialize;

#[cfg(windows)]
use crate::error::AppError;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const MENU_LABEL: &str = "在此处打开 zysecmd";
#[cfg(windows)]
const BG_KEY: &str = r"HKCU\Software\Classes\Directory\Background\shell\zysecmd";
#[cfg(windows)]
const BG_CMD_KEY: &str = r"HKCU\Software\Classes\Directory\Background\shell\zysecmd\command";
#[cfg(windows)]
const DIR_KEY: &str = r"HKCU\Software\Classes\Directory\shell\zysecmd";
#[cfg(windows)]
const DIR_CMD_KEY: &str = r"HKCU\Software\Classes\Directory\shell\zysecmd\command";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMenuStatus {
    pub supported: bool,
    pub registered: bool,
    pub exe_path: String,
}

/// Builds the Explorer `command` default value using `<placeholder>\.` so
/// drive roots (e.g. `D:\`) never escape the closing double quote under
/// `CommandLineToArgvW`.
pub fn build_command_value(exe_path: &str, placeholder: &str) -> String {
    format!("\"{exe_path}\" --cwd \"{placeholder}\\.\"")
}

/// Builds the quoted Explorer `Icon` registry value pointing at the executable's main icon.
pub fn build_icon_value(exe_path: &str) -> String {
    format!("\"{exe_path}\",0")
}

fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

fn normalize_cwd(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "." {
        return Some(trimmed.to_string());
    }
    let normalized = if let Some(stripped) = trimmed
        .strip_suffix("\\.")
        .or_else(|| trimmed.strip_suffix("/."))
    {
        if stripped.is_empty() {
            trimmed.to_string()
        } else {
            let base = stripped.trim_end_matches(['\\', '/']);
            let bytes = base.as_bytes();
            if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                format!("{base}\\")
            } else if base.is_empty() {
                trimmed.to_string()
            } else {
                base.to_string()
            }
        }
    } else {
        trimmed.to_string()
    };
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Extracts and normalizes `--cwd <path>` or `--cwd=<path>` from CLI arguments.
pub fn parse_cwd_from_args(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--cwd" {
            let val = iter.next()?;
            return normalize_cwd(val);
        }
        if let Some(val) = arg.strip_prefix("--cwd=") {
            return normalize_cwd(val);
        }
    }
    None
}

#[cfg(any(windows, test))]
fn has_non_empty_reg_sz_value(stdout: &str) -> bool {
    stdout.lines().any(|line| {
        if let Some((before, after)) = line.split_once("REG_SZ") {
            let bounded_before = before.ends_with([' ', '\t']);
            let bounded_after = after.is_empty() || after.starts_with([' ', '\t']);
            let value = after.trim();
            // Reject empty values and localized placeholders like "(value not set)" / "(数值未设置)".
            let is_unset_placeholder = value.starts_with('(') && value.ends_with(')');
            bounded_before && bounded_after && !value.is_empty() && !is_unset_placeholder
        } else {
            false
        }
    })
}

fn current_exe_path() -> AppResult<String> {
    let exe = std::env::current_exe()?;
    Ok(strip_verbatim_prefix(&exe.to_string_lossy()))
}

#[cfg(windows)]
fn reg_exe_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("reg.exe")
}

#[cfg(windows)]
fn reg_command() -> Command {
    let mut cmd = Command::new(reg_exe_path());
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
fn reg_run(args: &[&str], action: &str) -> AppResult<()> {
    let output = reg_command().args(args).output().map_err(AppError::Io)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit code {:?}", output.status.code())
    };
    Err(AppError::Config(format!(
        "failed to {action} registry key: {detail}"
    )))
}

#[cfg(windows)]
fn reg_add_default(key: &str, value: &str) -> AppResult<()> {
    reg_run(&["add", key, "/ve", "/t", "REG_SZ", "/d", value, "/f"], "set")
}

#[cfg(windows)]
fn reg_add_named(key: &str, name: &str, value: &str) -> AppResult<()> {
    reg_run(
        &["add", key, "/v", name, "/t", "REG_SZ", "/d", value, "/f"],
        "set",
    )
}

#[cfg(windows)]
fn reg_key_exists(key: &str) -> bool {
    reg_command()
        .args(["query", key])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn reg_default_value_exists(key: &str) -> bool {
    reg_command()
        .args(["query", key, "/ve"])
        .output()
        .map(|o| {
            o.status.success() && has_non_empty_reg_sz_value(&String::from_utf8_lossy(&o.stdout))
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn reg_delete_key(key: &str) -> AppResult<()> {
    reg_run(&["delete", key, "/f"], "delete")
}

#[cfg(windows)]
pub fn status() -> AppResult<ContextMenuStatus> {
    Ok(ContextMenuStatus {
        supported: true,
        registered: reg_default_value_exists(BG_CMD_KEY) && reg_default_value_exists(DIR_CMD_KEY),
        exe_path: current_exe_path()?,
    })
}

#[cfg(not(windows))]
pub fn status() -> AppResult<ContextMenuStatus> {
    Ok(ContextMenuStatus {
        supported: false,
        registered: false,
        exe_path: current_exe_path().unwrap_or_default(),
    })
}

#[cfg(windows)]
pub fn set_registered(enabled: bool) -> AppResult<ContextMenuStatus> {
    if enabled {
        let exe_path = current_exe_path()?;
        let icon = build_icon_value(&exe_path);
        let bg_cmd = build_command_value(&exe_path, "%V");
        let dir_cmd = build_command_value(&exe_path, "%1");

        reg_add_default(BG_KEY, MENU_LABEL)?;
        reg_add_named(BG_KEY, "Icon", &icon)?;
        reg_add_default(BG_CMD_KEY, &bg_cmd)?;

        reg_add_default(DIR_KEY, MENU_LABEL)?;
        reg_add_named(DIR_KEY, "Icon", &icon)?;
        reg_add_default(DIR_CMD_KEY, &dir_cmd)?;
    } else {
        for key in [BG_KEY, DIR_KEY] {
            if reg_key_exists(key) {
                reg_delete_key(key)?;
            }
        }
    }
    status()
}

#[cfg(not(windows))]
pub fn set_registered(_enabled: bool) -> AppResult<ContextMenuStatus> {
    Err(crate::error::AppError::Config(
        "Windows Explorer context menu is only supported on Windows".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_cwd_strips_explorer_dot_suffix_for_regular_folder() {
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", r"D:\my folder\."])),
            Some(r"D:\my folder".to_string())
        );
        assert_eq!(
            normalize_cwd(r"D:\my folder\\."),
            Some(r"D:\my folder".to_string())
        );
    }

    #[test]
    fn parse_cwd_preserves_drive_root_backslash() {
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", r"D:\."])),
            Some(r"D:\".to_string())
        );
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", r"D:\\."])),
            Some(r"D:\".to_string())
        );
        assert_eq!(normalize_cwd("D:/."), Some(r"D:\".to_string()));
    }

    #[test]
    fn parse_cwd_supports_equals_syntax() {
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", r"--cwd=L:\aisoft\rustcmd\."])),
            Some(r"L:\aisoft\rustcmd".to_string())
        );
    }

    #[test]
    fn parse_cwd_handles_folder_without_suffix() {
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", r"D:\my folder"])),
            Some(r"D:\my folder".to_string())
        );
    }

    #[test]
    fn parse_cwd_handles_relative_dot_and_empty_or_missing() {
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", "."])),
            Some(".".to_string())
        );
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", ""])),
            None
        );
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd", "   "])),
            None
        );
        assert_eq!(parse_cwd_from_args(&args(&["zysecmd.exe"])), None);
        assert_eq!(
            parse_cwd_from_args(&args(&[r"C:\--cwd\zysecmd.exe"])),
            None
        );
        assert_eq!(
            parse_cwd_from_args(&args(&["zysecmd.exe", "--cwd"])),
            None
        );
    }

    #[test]
    fn build_command_and_icon_values_match_explorer_format() {
        let exe = r"C:\Users\demo\AppData\Local\zysecmd\zysecmd.exe";
        assert_eq!(
            build_command_value(exe, "%V"),
            r#""C:\Users\demo\AppData\Local\zysecmd\zysecmd.exe" --cwd "%V\.""#
        );
        assert_eq!(
            build_command_value(exe, "%1"),
            r#""C:\Users\demo\AppData\Local\zysecmd\zysecmd.exe" --cwd "%1\.""#
        );
        assert_eq!(
            build_icon_value(exe),
            r#""C:\Users\demo\AppData\Local\zysecmd\zysecmd.exe",0"#
        );

        let exe_with_spaces = r"C:\Program Files\zysecmd\zysecmd.exe";
        assert_eq!(
            build_command_value(exe_with_spaces, "%V"),
            r#""C:\Program Files\zysecmd\zysecmd.exe" --cwd "%V\.""#
        );
        assert_eq!(
            build_icon_value(exe_with_spaces),
            r#""C:\Program Files\zysecmd\zysecmd.exe",0"#
        );
    }

    #[test]
    fn strip_verbatim_prefix_normalizes_extended_paths() {
        assert_eq!(
            strip_verbatim_prefix(r"\\?\C:\Program Files\zysecmd\zysecmd.exe"),
            r"C:\Program Files\zysecmd\zysecmd.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\zysecmd.exe"),
            r"\\server\share\zysecmd.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(r"C:\zysecmd.exe"),
            r"C:\zysecmd.exe"
        );
    }

    #[test]
    fn has_non_empty_reg_sz_value_validates_type_and_content() {
        let valid_en = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (Default)    REG_SZ    \"C:\\zysecmd.exe\" --cwd \"%1\\.\"\r\n";
        let valid_zh = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (默认)    REG_SZ    \"C:\\zysecmd.exe\" --cwd \"%1\\.\"\r\n";
        let empty = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (Default)    REG_SZ    \r\n";
        let unset = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (Default)    REG_SZ    (value not set)\r\n";
        let wrong_type = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (Default)    REG_DWORD    0x1\r\n";
        assert!(has_non_empty_reg_sz_value(valid_en));
        assert!(has_non_empty_reg_sz_value(valid_zh));
        assert!(!has_non_empty_reg_sz_value(empty));
        assert!(!has_non_empty_reg_sz_value(unset));
        assert!(!has_non_empty_reg_sz_value(wrong_type));

        let unset_zh = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (默认)    REG_SZ    (数值未设置)\r\n";
        let unset_jp = "HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\zysecmd\\command\r\n    (既定)    REG_SZ    (値の設定なし)\r\n";
        assert!(!has_non_empty_reg_sz_value(unset_zh));
        assert!(!has_non_empty_reg_sz_value(unset_jp));
    }

    #[cfg(windows)]
    #[test]
    fn reg_exe_path_points_to_system32() {
        let path = reg_exe_path();
        assert!(path.is_absolute());
        let lower = path.to_string_lossy().to_ascii_lowercase();
        assert!(lower.ends_with(r"\system32\reg.exe"), "unexpected reg path: {lower}");
    }
}
