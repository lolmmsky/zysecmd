use crate::error::{AppError, AppResult};
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use uuid::Uuid;

pub const AUTOSTART_ARG: &str = "--autostart";
pub const MACOS_LAUNCH_AGENT_LABEL: &str = "com.zysecmd.app";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const VALUE_NAME: &str = "zysecmd";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub supported: bool,
    pub enabled: bool,
    pub platform: String,
    pub location: String,
    pub exe_path: String,
}

/// Returns true when `--autostart` is present in process arguments (ignoring `argv[0]`).
pub fn is_autostart_arg(args: &[String]) -> bool {
    args.iter().skip(1).any(|arg| arg == AUTOSTART_ARG)
}

/// Strips Windows verbatim prefixes (`\\?\UNC\` and `\\?\`) for clean display/command paths.
pub fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

/// Validates an executable path before embedding it into a startup entry.
pub fn validate_exe_path(exe_path: &str) -> AppResult<&str> {
    if exe_path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(AppError::InvalidInput(
            "可执行文件路径包含非法控制字符".to_string(),
        ));
    }
    if exe_path.trim().is_empty() {
        return Err(AppError::InvalidInput("可执行文件路径不能为空".to_string()));
    }
    Ok(exe_path)
}

/// Builds the quoted Windows `HKCU\...\Run` command value (`"<exe>" --autostart`).
pub fn build_windows_run_value(exe_path: &str) -> AppResult<String> {
    let clean = validate_exe_path(exe_path)?;
    if clean.contains('"') {
        return Err(AppError::InvalidInput(
            "Windows 启动项路径不能包含双引号".to_string(),
        ));
    }
    Ok(format!("\"{clean}\" {AUTOSTART_ARG}"))
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds an Apple LaunchAgent plist for macOS per-user login startup.
pub fn build_macos_plist(exe_path: &str) -> AppResult<String> {
    let clean = validate_exe_path(exe_path)?;
    let escaped = xml_escape(clean);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{MACOS_LAUNCH_AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{escaped}</string>
    <string>{AUTOSTART_ARG}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
</dict>
</plist>
"#
    ))
}

/// Escapes a double-quoted argument for FreeDesktop `.desktop` `Exec=` (two-pass:
/// GKeyFile string unescaping followed by Exec double-quote unescaping, plus `%` -> `%%`).
fn escape_desktop_exec_arg(input: &str) -> String {
    let mut exec_quoted = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => exec_quoted.push_str(r"\\"),
            '"' => exec_quoted.push_str(r#"\""#),
            '`' => exec_quoted.push_str(r"\`"),
            '$' => exec_quoted.push_str(r"\$"),
            '%' => exec_quoted.push_str("%%"),
            _ => exec_quoted.push(ch),
        }
    }
    // Pass 1 (GKeyFile string parser) consumes one layer of backslashes.
    exec_quoted.replace('\\', r"\\")
}

/// Builds a FreeDesktop XDG Autostart `.desktop` entry for Linux login startup.
pub fn build_linux_desktop_entry(exe_path: &str) -> AppResult<String> {
    let clean = validate_exe_path(exe_path)?;
    let escaped = escape_desktop_exec_arg(clean);
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=zysecmd\n\
         Comment=Lightweight multi-window terminal\n\
         Exec=\"{escaped}\" {AUTOSTART_ARG}\n\
         Terminal=false\n\
         Hidden=false\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    ))
}

/// Parses `[Desktop Entry]` to determine whether a Linux `.desktop` autostart file is enabled.
pub fn is_linux_desktop_enabled(content: &str) -> bool {
    let mut in_desktop_entry = false;
    let mut hidden = false;
    let mut gnome_enabled = true;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key == "Hidden" {
            hidden = value.eq_ignore_ascii_case("true");
        } else if key == "X-GNOME-Autostart-enabled" {
            gnome_enabled = !value.eq_ignore_ascii_case("false");
        }
    }

    !hidden && gnome_enabled
}

/// Checks whether a file-backed autostart entry (macOS plist or Linux `.desktop`) is enabled.
pub fn file_autostart_status(path: &Path, is_linux_desktop: bool) -> bool {
    if !path.is_file() {
        return false;
    }
    if is_linux_desktop {
        fs::read_to_string(path)
            .map(|content| is_linux_desktop_enabled(&content))
            .unwrap_or(false)
    } else {
        true
    }
}

/// Writes `content` to `path` atomically via a unique sibling `.tmp` file (`create_new`).
pub fn write_file_atomically(path: &Path, content: &str) -> AppResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Config("autostart path has no parent directory".to_string()))?;
    fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "autostart".to_string());
    let tmp_path = parent.join(format!("{file_name}.{}.tmp", Uuid::new_v4()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    Ok(())
}

/// Removes `path` if it exists; ignores `NotFound`.
pub fn remove_file_if_exists(path: &Path) -> AppResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::Io(err)),
    }
}

#[cfg(any(target_os = "windows", test))]
fn has_non_empty_reg_sz_value(stdout: &str) -> bool {
    stdout.lines().any(|line| {
        if let Some((before, after)) = line.split_once("REG_SZ") {
            let bounded_before = before.ends_with([' ', '\t']);
            let bounded_after = after.is_empty() || after.starts_with([' ', '\t']);
            let value = after.trim();
            bounded_before && bounded_after && !value.is_empty() && value != "(value not set)"
        } else {
            false
        }
    })
}

fn current_exe_path() -> AppResult<String> {
    let exe = std::env::current_exe()?;
    Ok(strip_verbatim_prefix(&exe.to_string_lossy()))
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;

    fn reg_exe_path() -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join("reg.exe")
    }

    fn reg_command() -> Command {
        let mut cmd = Command::new(reg_exe_path());
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }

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
            "failed to {action} autostart registry value: {detail}"
        )))
    }

    fn value_exists() -> bool {
        reg_command()
            .args(["query", RUN_KEY, "/v", VALUE_NAME])
            .output()
            .map(|o| {
                o.status.success()
                    && has_non_empty_reg_sz_value(&String::from_utf8_lossy(&o.stdout))
            })
            .unwrap_or(false)
    }

    pub fn status() -> AppResult<AutostartStatus> {
        Ok(AutostartStatus {
            supported: true,
            enabled: value_exists(),
            platform: "Windows 注册表".to_string(),
            location: format!(r"{RUN_KEY}\{VALUE_NAME}"),
            exe_path: current_exe_path()?,
        })
    }

    pub fn set_enabled(enabled: bool) -> AppResult<AutostartStatus> {
        if enabled {
            let exe_path = current_exe_path()?;
            let value = build_windows_run_value(&exe_path)?;
            reg_run(
                &[
                    "add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &value, "/f",
                ],
                "set",
            )?;
        } else if value_exists() {
            // Always pass `/v zysecmd` so only our own value is removed, never the Run key itself.
            reg_run(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"], "delete")?;
        }
        status()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::path::PathBuf;

    fn plist_path() -> AppResult<PathBuf> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| AppError::NotFound("无法定位用户主目录".to_string()))?;
        Ok(base
            .home_dir()
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist")))
    }

    pub fn status() -> AppResult<AutostartStatus> {
        let path = plist_path()?;
        Ok(AutostartStatus {
            supported: true,
            enabled: file_autostart_status(&path, false),
            platform: "macOS LaunchAgent".to_string(),
            location: path.to_string_lossy().into_owned(),
            exe_path: current_exe_path()?,
        })
    }

    pub fn set_enabled(enabled: bool) -> AppResult<AutostartStatus> {
        let path = plist_path()?;
        if enabled {
            let exe_path = current_exe_path()?;
            let content = build_macos_plist(&exe_path)?;
            write_file_atomically(&path, &content)?;
        } else {
            remove_file_if_exists(&path)?;
        }
        status()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::path::PathBuf;

    fn desktop_path() -> AppResult<PathBuf> {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let xdg_path = PathBuf::from(xdg);
            if xdg_path.is_absolute() {
                return Ok(xdg_path.join("autostart").join("zysecmd.desktop"));
            }
        }
        let base = directories::BaseDirs::new()
            .ok_or_else(|| AppError::NotFound("无法定位用户配置目录".to_string()))?;
        Ok(base
            .config_dir()
            .join("autostart")
            .join("zysecmd.desktop"))
    }

    pub fn status() -> AppResult<AutostartStatus> {
        let path = desktop_path()?;
        Ok(AutostartStatus {
            supported: true,
            enabled: file_autostart_status(&path, true),
            platform: "Linux XDG Autostart".to_string(),
            location: path.to_string_lossy().into_owned(),
            exe_path: current_exe_path()?,
        })
    }

    pub fn set_enabled(enabled: bool) -> AppResult<AutostartStatus> {
        let path = desktop_path()?;
        if enabled {
            let exe_path = current_exe_path()?;
            let content = build_linux_desktop_entry(&exe_path)?;
            write_file_atomically(&path, &content)?;
        } else {
            remove_file_if_exists(&path)?;
        }
        status()
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod imp {
    use super::*;

    pub fn status() -> AppResult<AutostartStatus> {
        Ok(AutostartStatus {
            supported: false,
            enabled: false,
            platform: std::env::consts::OS.to_string(),
            location: String::new(),
            exe_path: current_exe_path().unwrap_or_default(),
        })
    }

    pub fn set_enabled(_enabled: bool) -> AppResult<AutostartStatus> {
        Err(AppError::Config(
            "当前平台暂不支持开机自启动设置".to_string(),
        ))
    }
}

pub fn status() -> AppResult<AutostartStatus> {
    imp::status()
}

pub fn set_enabled(enabled: bool) -> AppResult<AutostartStatus> {
    imp::set_enabled(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn is_autostart_arg_checks_only_non_argv0_entries() {
        assert!(!is_autostart_arg(&[]));
        assert!(!is_autostart_arg(&["--autostart".to_string()]));
        assert!(!is_autostart_arg(&[
            "zysecmd.exe".to_string(),
            "--cwd".to_string(),
            r"D:\proj".to_string(),
        ]));
        assert!(is_autostart_arg(&[
            "zysecmd.exe".to_string(),
            "--autostart".to_string(),
        ]));
        assert!(is_autostart_arg(&[
            "zysecmd.exe".to_string(),
            "--cwd".to_string(),
            r"D:\proj".to_string(),
            "--autostart".to_string(),
        ]));
    }

    #[test]
    fn build_windows_run_value_quotes_spaces_and_rejects_unsafe_chars() {
        let val = build_windows_run_value(r"C:\Program Files\zysecmd\zysecmd.exe").unwrap();
        assert_eq!(val, r#""C:\Program Files\zysecmd\zysecmd.exe" --autostart"#);
        assert!(build_windows_run_value("").is_err());
        assert!(build_windows_run_value("   ").is_err());
        assert!(build_windows_run_value("C:\\bad\"path\\zysecmd.exe").is_err());
        assert!(build_windows_run_value("C:\\bad\npath\\zysecmd.exe").is_err());
        assert!(build_windows_run_value("C:\\bad\x00path\\zysecmd.exe").is_err());
    }

    #[test]
    fn build_macos_plist_escapes_xml_and_sets_launch_agent_fields() {
        let plist =
            build_macos_plist("/Applications/zyse & <cmd> 'test' \"1\"/Contents/MacOS/zysecmd")
                .unwrap();
        assert!(plist.contains("<string>com.zysecmd.app</string>"));
        assert!(plist.contains(
            "<string>/Applications/zyse &amp; &lt;cmd&gt; &apos;test&apos; &quot;1&quot;/Contents/MacOS/zysecmd</string>"
        ));
        assert!(plist.contains("<string>--autostart</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n  <false/>"));
        assert!(build_macos_plist("/bad\x1b/zysecmd").is_err());
    }

    #[test]
    fn build_linux_desktop_entry_escapes_exec_metacharacters() {
        let entry = build_linux_desktop_entry(r#"/opt/zyse "cmd" $1 `x` %u \bin/zysecmd"#).unwrap();
        assert!(entry.contains("[Desktop Entry]"));
        assert!(entry.contains("Type=Application"));
        assert!(entry.contains("Name=zysecmd"));
        // Two-pass FreeDesktop escaping: GKeyFile unescapes `\\` -> `\`, then Exec unescapes `\\`, `\"`, `\$`, `\``.
        assert!(entry.contains(
            r#"Exec="/opt/zyse \\"cmd\\" \\$1 \\`x\\` %%u \\\\bin/zysecmd" --autostart"#
        ));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
        assert!(entry.contains("Hidden=false"));
        assert!(build_linux_desktop_entry("/bad\n/zysecmd").is_err());
    }

    #[test]
    fn is_linux_desktop_enabled_respects_hidden_gnome_flag_and_sections() {
        let enabled = "[Desktop Entry]\nType=Application\nX-GNOME-Autostart-enabled=true\n";
        assert!(is_linux_desktop_enabled(enabled));

        let hidden = "[Desktop Entry]\n# Hidden=false\nHidden = true\n";
        assert!(!is_linux_desktop_enabled(hidden));

        let gnome_disabled =
            "[Desktop Entry]\nX-GNOME-Autostart-enabled = false\n[Desktop Action New]\nHidden=false\n";
        assert!(!is_linux_desktop_enabled(gnome_disabled));

        let other_section =
            "[Desktop Entry]\nType=Application\n[Other]\nHidden=true\nX-GNOME-Autostart-enabled=false\n";
        assert!(is_linux_desktop_enabled(other_section));
    }

    #[test]
    fn file_autostart_round_trip_works_for_macos_plist_and_linux_desktop() {
        let temp = TempDir::new("zysecmd-autostart-test");

        let plist_path = temp
            .path
            .join("Library")
            .join("LaunchAgents")
            .join("com.zysecmd.app.plist");
        assert!(!file_autostart_status(&plist_path, false));
        let plist = build_macos_plist("/Applications/zysecmd.app/Contents/MacOS/zysecmd").unwrap();
        write_file_atomically(&plist_path, &plist).unwrap();
        assert!(file_autostart_status(&plist_path, false));
        remove_file_if_exists(&plist_path).unwrap();
        assert!(!file_autostart_status(&plist_path, false));
        remove_file_if_exists(&plist_path).unwrap();

        let desktop_path = temp.path.join("autostart").join("zysecmd.desktop");
        assert!(!file_autostart_status(&desktop_path, true));
        let entry = build_linux_desktop_entry("/usr/local/bin/zysecmd").unwrap();
        write_file_atomically(&desktop_path, &entry).unwrap();
        assert!(file_autostart_status(&desktop_path, true));
        write_file_atomically(
            &desktop_path,
            "[Desktop Entry]\nType=Application\nHidden=true\n",
        )
        .unwrap();
        assert!(!file_autostart_status(&desktop_path, true));
        remove_file_if_exists(&desktop_path).unwrap();
        assert!(!file_autostart_status(&desktop_path, true));
    }

    #[test]
    fn has_non_empty_reg_sz_value_validates_windows_run_query_output() {
        assert!(has_non_empty_reg_sz_value(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    zysecmd    REG_SZ    \"L:\\zysecmd.exe\" --autostart\r\n"
        ));
        assert!(!has_non_empty_reg_sz_value(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    zysecmd    REG_SZ    (value not set)\r\n"
        ));
        assert!(!has_non_empty_reg_sz_value(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    zysecmd    REG_SZ    \r\n"
        ));
        assert!(!has_non_empty_reg_sz_value(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    zysecmd    REG_EXPAND_SZ    \"L:\\zysecmd.exe\"\r\n"
        ));
    }
}
