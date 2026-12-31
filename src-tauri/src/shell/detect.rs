use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellProfile {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub shell_integration: bool,
}

/// Auto-detects available shell profiles (`cmd` first on Windows; `$SHELL`/POSIX shells elsewhere).
pub fn detect_profiles() -> Vec<ShellProfile> {
    #[cfg(windows)]
    let mut profiles = vec![ShellProfile {
        name: "cmd".to_string(),
        command: "cmd.exe".to_string(),
        args: Vec::new(),
        shell_integration: true,
    }];

    #[cfg(not(windows))]
    let profiles = detect_unix_profiles();

    #[cfg(windows)]
    {
        if let Some(cmd) = detect_pwsh() {
            profiles.push(ShellProfile {
                name: "pwsh".to_string(),
                command: cmd,
                args: vec!["-NoLogo".to_string()],
                shell_integration: true,
            });
        }

        if let Some(cmd) = detect_windows_powershell() {
            profiles.push(ShellProfile {
                name: "powershell".to_string(),
                command: cmd,
                args: vec!["-NoLogo".to_string()],
                shell_integration: true,
            });
        }

        if let Some(bash_path) = detect_git_bash() {
            profiles.push(ShellProfile {
                name: "git-bash".to_string(),
                command: bash_path.to_string_lossy().into_owned(),
                args: Vec::new(),
                shell_integration: true,
            });
        }

        // WSL distros may default to zsh/fish/sh rather than bash, so integration starts opt-in.
        for distro in detect_wsl_distros() {
            profiles.push(ShellProfile {
                name: format!("wsl:{distro}"),
                command: "wsl.exe".to_string(),
                args: vec!["-d".to_string(), distro],
                shell_integration: false,
            });
        }
    }

    profiles
}

/// Parses `wsl.exe -l -q` output supporting UTF-16LE (with or without BOM) and UTF-8 fallback.
pub fn parse_wsl_distros(raw_bytes: &[u8]) -> Vec<String> {
    let decoded = if let Some(rest) = raw_bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16le(rest)
    } else if raw_bytes.len() % 2 == 0 && raw_bytes.contains(&0) {
        decode_utf16le(raw_bytes)
    } else {
        String::from_utf8_lossy(raw_bytes).into_owned()
    };

    decoded
        .replace('\0', "")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Resolves Git Bash from a `git.exe` path (e.g. `D:\Program Files\Git\cmd\git.exe`).
pub fn find_git_bash_from_git_path(git_exe: &Path) -> Option<PathBuf> {
    find_git_bash_from_git_path_with(git_exe, |p| p.is_file())
}

pub(crate) fn find_git_bash_from_git_path_with(
    git_exe: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let parent = git_exe.parent()?;
    for root in parent.ancestors().skip(1).take(2) {
        if let Some(found) = find_git_bash_in_root(root, &exists) {
            return Some(found);
        }
    }
    None
}

fn find_git_bash_in_root(root: &Path, exists: &impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let candidates = [
        root.join("usr").join("bin").join("bash.exe"),
        root.join("bin").join("bash.exe"),
    ];
    candidates.into_iter().find(|path| exists(path))
}

#[cfg(any(windows, test))]
fn parse_reg_install_path(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        if !name.eq_ignore_ascii_case("installpath") {
            continue;
        }
        let Some(reg_type) = parts.next() else {
            continue;
        };
        if !reg_type.eq_ignore_ascii_case("REG_SZ")
            && !reg_type.eq_ignore_ascii_case("REG_EXPAND_SZ")
        {
            continue;
        }
        // Slice after name and type tokens so spaces (or literal REG_SZ) inside the path survive.
        let after_name_trimmed = trimmed[name.len()..].trim_start();
        let value = after_name_trimmed[reg_type.len()..].trim();
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    None
}

#[cfg(not(windows))]
fn detect_unix_profiles() -> Vec<ShellProfile> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push_shell = |path: &str| {
        let trimmed = path.trim();
        if trimmed.is_empty() || !Path::new(trimmed).is_file() {
            return;
        }
        let base = Path::new(trimmed)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| trimmed.to_string());
        if seen.insert(trimmed.to_string()) {
            let is_bash = base.eq_ignore_ascii_case("bash");
            out.push(ShellProfile {
                name: base,
                command: trimmed.to_string(),
                args: Vec::new(),
                shell_integration: is_bash,
            });
        }
    };
    if let Ok(env_shell) = std::env::var("SHELL") {
        push_shell(&env_shell);
    }
    for candidate in ["/bin/zsh", "/bin/bash", "/usr/bin/fish", "/bin/sh"] {
        push_shell(candidate);
    }
    if out.is_empty() {
        out.push(ShellProfile {
            name: "sh".to_string(),
            command: "/bin/sh".to_string(),
            args: Vec::new(),
            shell_integration: false,
        });
    }
    out
}

#[cfg(windows)]
fn system32_exe(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(name)
}

#[cfg(windows)]
fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    find_in_path_var(&path_var, exe)
}

#[cfg(any(windows, test))]
fn find_in_path_var(path_var: &std::ffi::OsStr, exe: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(exe))
        .find(|candidate| candidate.is_file())
}

#[cfg(windows)]
fn detect_pwsh() -> Option<String> {
    if find_in_path("pwsh.exe").is_some() {
        return Some("pwsh.exe".to_string());
    }
    let default_path = Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
    if default_path.is_file() {
        return Some(default_path.to_string_lossy().into_owned());
    }
    None
}

#[cfg(windows)]
fn detect_windows_powershell() -> Option<String> {
    if find_in_path("powershell.exe").is_some() {
        return Some("powershell.exe".to_string());
    }
    let system_root = std::env::var_os("SystemRoot")?;
    let fallback = PathBuf::from(system_root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if fallback.is_file() {
        Some(fallback.to_string_lossy().into_owned())
    } else {
        None
    }
}

#[cfg(windows)]
fn detect_git_bash() -> Option<PathBuf> {
    let exists = |p: &Path| p.is_file();

    if let Ok(output) = hidden_command(system32_exe("reg.exe"))
        .args(["query", r"HKLM\SOFTWARE\GitForWindows", "/v", "InstallPath"])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(root) = parse_reg_install_path(&stdout) {
                if let Some(bash) = find_git_bash_in_root(&root, &exists) {
                    return Some(bash);
                }
            }
        }
    }

    if let Some(git_exe) = find_in_path("git.exe") {
        if let Some(bash) = find_git_bash_from_git_path(&git_exe) {
            return Some(bash);
        }
    }

    for root in [r"C:\Program Files\Git", r"D:\Program Files\Git"] {
        if let Some(bash) = find_git_bash_in_root(Path::new(root), &exists) {
            return Some(bash);
        }
    }

    None
}

#[cfg(windows)]
fn detect_wsl_distros() -> Vec<String> {
    let output = match hidden_command(system32_exe("wsl.exe")).args(["-l", "-q"]).output() {
        Ok(out) if out.status.success() => out,
        _ => return Vec::new(),
    };
    parse_wsl_distros(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16le(text: &str, with_bom: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if with_bom {
            out.extend_from_slice(&[0xFF, 0xFE]);
        }
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    #[test]
    fn detect_profiles_always_puts_cmd_first() {
        let profiles = detect_profiles();
        assert!(!profiles.is_empty());
        #[cfg(windows)]
        {
            assert_eq!(profiles[0].name, "cmd");
            assert_eq!(profiles[0].command, "cmd.exe");
            assert!(profiles[0].args.is_empty());
            assert!(profiles[0].shell_integration);
        }
        #[cfg(not(windows))]
        {
            assert!(!profiles[0].name.is_empty());
            assert!(!profiles[0].command.is_empty());
        }
    }

    #[test]
    fn parse_wsl_distros_handles_utf16le_bom_and_no_bom() {
        let with_bom = encode_utf16le("Ubuntu\r\nDebian\r\n\r\n  Alpine  \r\n", true);
        let without_bom = encode_utf16le("Ubuntu\r\nDebian\r\n", false);

        assert_eq!(
            parse_wsl_distros(&with_bom),
            vec!["Ubuntu", "Debian", "Alpine"]
        );
        assert_eq!(parse_wsl_distros(&without_bom), vec!["Ubuntu", "Debian"]);
    }

    #[test]
    fn parse_wsl_distros_handles_utf8_fallback_and_empty() {
        assert_eq!(
            parse_wsl_distros(b"Ubuntu-24.04\r\n\nDebian \r\n"),
            vec!["Ubuntu-24.04", "Debian"]
        );
        assert_eq!(parse_wsl_distros(b""), Vec::<String>::new());
        assert_eq!(parse_wsl_distros(b"Arch"), vec!["Arch"]);
    }

    #[test]
    fn parse_wsl_distros_strips_embedded_nuls() {
        let with_nuls = encode_utf16le("Ubuntu\0\r\nDebian\0\0\r\n", false);
        assert_eq!(parse_wsl_distros(&with_nuls), vec!["Ubuntu", "Debian"]);
    }

    #[cfg(windows)]
    #[test]
    fn find_git_bash_resolves_usr_bin_and_bin_bash() {
        let git_cmd = Path::new(r"D:\Program Files\Git\cmd\git.exe");
        let usr_bash = PathBuf::from(r"D:\Program Files\Git\usr\bin\bash.exe");
        let bin_bash = PathBuf::from(r"D:\Program Files\Git\bin\bash.exe");

        assert_eq!(
            find_git_bash_from_git_path_with(git_cmd, |p| p == usr_bash || p == bin_bash),
            Some(usr_bash.clone())
        );
        assert_eq!(
            find_git_bash_from_git_path_with(git_cmd, |p| p == bin_bash),
            Some(bin_bash)
        );
        assert_eq!(
            find_git_bash_from_git_path_with(Path::new(r"D:\Program Files\Git\bin\git.exe"), |p| {
                p == usr_bash
            }),
            Some(usr_bash.clone())
        );
        assert_eq!(
            find_git_bash_from_git_path_with(
                Path::new(r"D:\Program Files\Git\mingw64\bin\git.exe"),
                |p| p == usr_bash
            ),
            Some(usr_bash)
        );
        assert_eq!(find_git_bash_from_git_path_with(git_cmd, |_| false), None);
    }

    #[test]
    fn parse_reg_install_path_extracts_git_root() {
        let output = concat!(
            "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\GitForWindows\r\n",
            "    InstallPathExtra    REG_SZ    C:\\Wrong\\Git\r\n",
            "    InstallPath    REG_SZ    D:\\Program Files\\Git\r\n",
        );
        assert_eq!(
            parse_reg_install_path(output),
            Some(PathBuf::from(r"D:\Program Files\Git"))
        );

        let expand = "    InstallPath   REG_EXPAND_SZ   C:\\My Tools\\REG_SZ Git\r\n";
        assert_eq!(
            parse_reg_install_path(expand),
            Some(PathBuf::from(r"C:\My Tools\REG_SZ Git"))
        );

        assert_eq!(
            parse_reg_install_path("    InstallPathExtra    REG_SZ    C:\\Wrong\\Git\r\n"),
            None
        );
        assert_eq!(parse_reg_install_path("ERROR: unable to find key"), None);
    }

    #[test]
    fn find_in_path_var_skips_empty_segments() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("zysecmd-path-test-{unique}"));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let fake_exe = temp_dir.join("zyse-fake-tool.exe");
        std::fs::write(&fake_exe, b"").unwrap();

        let empty_only = std::ffi::OsString::from(";;");
        assert_eq!(find_in_path_var(&empty_only, "Cargo.toml"), None);

        let with_empty = std::env::join_paths([
            std::path::PathBuf::new(),
            temp_dir.clone(),
            std::path::PathBuf::new(),
        ])
        .unwrap();
        assert_eq!(
            find_in_path_var(&with_empty, "zyse-fake-tool.exe"),
            Some(fake_exe)
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
