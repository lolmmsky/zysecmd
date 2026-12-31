use crate::error::AppResult;
use crate::shell::detect::ShellProfile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const PS1_SCRIPT: &str = include_str!("../../resources/shell-integration/zysecmd.ps1");
const BASH_SCRIPT: &str = include_str!("../../resources/shell-integration/zysecmd.bash");
const LUA_SCRIPT: &str = include_str!("../../resources/shell-integration/zysecmd.lua");
const CMD_PROMPT: &str = r"$E]133;A$E\$E]6973;cwd;$P$E\$P$G$E]133;B$E\";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShellKind {
    Cmd,
    PowerShell,
    Bash,
    Wsl,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationScripts {
    pub ps1_path: PathBuf,
    pub bash_path: PathBuf,
    pub lua_dir: PathBuf,
    pub lua_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub kind: ShellKind,
}

/// Writes embedded shell integration scripts into `<data_dir>/shell-integration/` if missing or changed.
pub fn materialize_scripts(data_dir: &Path) -> AppResult<IntegrationScripts> {
    let dir = data_dir.join("shell-integration");
    std::fs::create_dir_all(&dir)?;

    let ps1_path = dir.join("zysecmd.ps1");
    let bash_path = dir.join("zysecmd.bash");
    let lua_path = dir.join("zysecmd.lua");

    write_if_changed(&ps1_path, PS1_SCRIPT.as_bytes())?;
    write_if_changed(&bash_path, BASH_SCRIPT.as_bytes())?;
    write_if_changed(&lua_path, LUA_SCRIPT.as_bytes())?;

    Ok(IntegrationScripts {
        ps1_path,
        bash_path,
        lua_dir: dir,
        lua_path,
    })
}

fn write_if_changed(path: &Path, content: &[u8]) -> AppResult<()> {
    if let Ok(existing) = std::fs::read(path) {
        if existing == content {
            return Ok(());
        }
    }
    std::fs::write(path, content)?;
    Ok(())
}

/// Classifies a shell profile from its executable basename.
pub fn classify_shell(profile: &ShellProfile) -> ShellKind {
    let base = profile
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&profile.command)
        .to_ascii_lowercase();

    match base.as_str() {
        "cmd" | "cmd.exe" => ShellKind::Cmd,
        "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe" => ShellKind::PowerShell,
        "bash" | "bash.exe" => ShellKind::Bash,
        "wsl" | "wsl.exe" => ShellKind::Wsl,
        _ => ShellKind::Other,
    }
}

/// Merges `lua_dir` into an existing `CLINK_PATH` value without duplicates
/// and without mutating user directories like `%LOCALAPPDATA%\clink`.
pub fn merge_clink_path(existing: Option<&str>, lua_dir: &Path) -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    let target = lua_dir.to_string_lossy();
    let target_norm = normalize_dir_compare(&target);

    let mut parts: Vec<String> = Vec::new();
    let mut seen = false;

    if let Some(raw) = existing {
        for segment in raw.split(sep) {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                continue;
            }
            if normalize_dir_compare(trimmed) == target_norm {
                seen = true;
            }
            parts.push(trimmed.to_string());
        }
    }

    if !seen && !target.trim().is_empty() {
        parts.push(target.trim().to_string());
    }

    parts.join(sep)
}

fn normalize_dir_compare(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// Read-only detection of whether Clink is installed on the host.
pub fn detect_clink() -> bool {
    let candidates = ["clink.exe", "clink_x64.exe", "clink_x86.exe", "clink.bat"];
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if candidates.iter().any(|name| dir.join(name).is_file()) {
                return true;
            }
        }
    }

    #[cfg(windows)]
    {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(env_key) {
                let clink_dir = PathBuf::from(base).join("clink");
                if candidates.iter().any(|name| clink_dir.join(name).is_file()) {
                    return true;
                }
            }
        }

        let sys_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let reg_exe = sys_root.join("System32").join("reg.exe");
        let mut cmd = std::process::Command::new(reg_exe);
        cmd.args([
            "query",
            r"HKCU\Software\Microsoft\Command Processor",
            "/v",
            "AutoRun",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if let Ok(output) = cmd.output() {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
                if is_clink_autorun(&stdout) {
                    return true;
                }
            }
        }
    }

    false
}

fn is_clink_autorun(reg_output_lower: &str) -> bool {
    [
        "clink.bat",
        "clink.exe",
        "clink_x64.exe",
        "clink_x86.exe",
        r"\clink\",
        "/clink/",
    ]
    .iter()
    .any(|needle| reg_output_lower.contains(needle))
}

/// Builds shell launch args and environment variables for the requested profile.
pub fn build_launch_spec(profile: &ShellProfile, scripts: &IntegrationScripts) -> LaunchSpec {
    let existing_clink_path = std::env::var("CLINK_PATH").ok();
    build_launch_spec_with_clink_path(profile, scripts, existing_clink_path.as_deref())
}

fn has_ps_conflicting_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let stripped = arg.trim_start_matches(['-', '/']).to_ascii_lowercase();
        matches!(
            stripped.as_str(),
            "c" | "command" | "f" | "file" | "e" | "ec" | "enc" | "encodedcommand" | "encodedarguments"
        )
    })
}

fn has_ps_noexit(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let stripped = arg.trim_start_matches(['-', '/']).to_ascii_lowercase();
        stripped == "noexit"
    })
}

fn has_bash_conflicting_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        if arg == "--"
            || arg == "--rcfile"
            || arg.starts_with("--rcfile=")
            || arg == "--init-file"
            || arg.starts_with("--init-file=")
            || arg == "--norc"
            || arg == "--login"
            || arg == "--posix"
        {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if !short.is_empty() && !short.starts_with('-') {
                return short.chars().any(|c| matches!(c, 'c' | 'l'));
            }
        }
        false
    })
}

pub fn build_launch_spec_with_clink_path(
    profile: &ShellProfile,
    scripts: &IntegrationScripts,
    existing_clink_path: Option<&str>,
) -> LaunchSpec {
    let kind = classify_shell(profile);
    let mut args = profile.args.clone();
    let mut env = Vec::new();

    if !profile.shell_integration {
        return LaunchSpec { args, env, kind };
    }

    match kind {
        ShellKind::Cmd => {
            env.push(("PROMPT".to_string(), CMD_PROMPT.to_string()));
            env.push(("ZYSECMD_CLINK_INTEGRATION".to_string(), "1".to_string()));
            env.push((
                "CLINK_PATH".to_string(),
                merge_clink_path(existing_clink_path, &scripts.lua_dir),
            ));
        }
        ShellKind::PowerShell => {
            if !has_ps_conflicting_arg(&args) {
                let escaped = escape_ps_single_quoted(&scripts.ps1_path.to_string_lossy());
                if !has_ps_noexit(&args) {
                    args.push("-NoExit".to_string());
                }
                args.push("-Command".to_string());
                args.push(format!(
                    ". ([ScriptBlock]::Create([IO.File]::ReadAllText('{escaped}', [Text.Encoding]::UTF8)))"
                ));
            }
        }
        ShellKind::Bash => {
            if !has_bash_conflicting_arg(&args) {
                args.push("--rcfile".to_string());
                args.push(scripts.bash_path.to_string_lossy().into_owned());
            }
        }
        // WSL distros may use non-bash shells (e.g. zsh/fish/sh) and do not share Windows paths directly.
        ShellKind::Wsl | ShellKind::Other => {}
    }

    LaunchSpec { args, env, kind }
}

fn escape_ps_single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(ch);
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn sample_scripts() -> IntegrationScripts {
        IntegrationScripts {
            ps1_path: PathBuf::from(
                r"C:\Users\o'brien\AppData\Roaming\zysecmd\shell-integration\zysecmd.ps1",
            ),
            bash_path: PathBuf::from(
                r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration\zysecmd.bash",
            ),
            lua_dir: PathBuf::from(
                r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration",
            ),
            lua_path: PathBuf::from(
                r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration\zysecmd.lua",
            ),
        }
    }

    fn make_profile(command: &str, args: &[&str], shell_integration: bool) -> ShellProfile {
        ShellProfile {
            name: "test".to_string(),
            command: command.to_string(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            shell_integration,
        }
    }

    #[test]
    fn classify_shell_identifies_all_kinds() {
        assert_eq!(
            classify_shell(&make_profile("cmd.exe", &[], true)),
            ShellKind::Cmd
        );
        assert_eq!(
            classify_shell(&make_profile(r"C:\Windows\System32\CMD.EXE", &[], true)),
            ShellKind::Cmd
        );
        assert_eq!(
            classify_shell(&make_profile("pwsh.exe", &["-NoLogo"], true)),
            ShellKind::PowerShell
        );
        assert_eq!(
            classify_shell(&make_profile(
                r"C:\Program Files\PowerShell\7\pwsh.exe",
                &[],
                true
            )),
            ShellKind::PowerShell
        );
        assert_eq!(
            classify_shell(&make_profile("powershell.exe", &[], true)),
            ShellKind::PowerShell
        );
        assert_eq!(
            classify_shell(&make_profile(
                r"D:\Program Files\Git\usr\bin\bash.exe",
                &[],
                true
            )),
            ShellKind::Bash
        );
        assert_eq!(
            classify_shell(&make_profile("wsl.exe", &["-d", "Ubuntu"], false)),
            ShellKind::Wsl
        );
        assert_eq!(
            classify_shell(&make_profile("nu.exe", &[], false)),
            ShellKind::Other
        );
    }

    #[test]
    fn build_launch_spec_for_cmd_sets_prompt_without_slash_k() {
        let profile = make_profile("cmd.exe", &[], true);
        let scripts = sample_scripts();
        let spec = build_launch_spec_with_clink_path(&profile, &scripts, None);
        assert_eq!(spec.kind, ShellKind::Cmd);
        assert!(spec.args.is_empty());
        assert_eq!(
            spec.env,
            vec![
                (
                    "PROMPT".to_string(),
                    r"$E]133;A$E\$E]6973;cwd;$P$E\$P$G$E]133;B$E\".to_string()
                ),
                ("ZYSECMD_CLINK_INTEGRATION".to_string(), "1".to_string()),
                (
                    "CLINK_PATH".to_string(),
                    scripts.lua_dir.to_string_lossy().into_owned()
                ),
            ]
        );
    }

    #[test]
    fn merge_clink_path_appends_and_deduplicates() {
        let lua_dir = PathBuf::from(r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration");
        assert_eq!(
            merge_clink_path(None, &lua_dir),
            r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration"
        );
        let sep = if cfg!(windows) { ";" } else { ":" };
        let existing = format!(r"D:\clink-scripts{sep} ");
        assert_eq!(
            merge_clink_path(Some(&existing), &lua_dir),
            format!(r"D:\clink-scripts{sep}C:\Users\poa\AppData\Roaming\zysecmd\shell-integration")
        );
        if cfg!(windows) {
            let dup = r"D:\clink;c:\users\poa\appdata\roaming\zysecmd\shell-integration\";
            assert_eq!(merge_clink_path(Some(dup), &lua_dir), dup.trim_end_matches(';'));
        }
    }

    #[test]
    fn build_launch_spec_for_powershell_escapes_single_quotes() {
        let profile = make_profile("pwsh.exe", &["-NoLogo"], true);
        let spec = build_launch_spec(&profile, &sample_scripts());
        assert_eq!(spec.kind, ShellKind::PowerShell);
        assert!(spec.env.is_empty());
        assert_eq!(
            spec.args,
            vec![
                "-NoLogo",
                "-NoExit",
                "-Command",
                r". ([ScriptBlock]::Create([IO.File]::ReadAllText('C:\Users\o''brien\AppData\Roaming\zysecmd\shell-integration\zysecmd.ps1', [Text.Encoding]::UTF8)))"
            ]
        );

        let curly_scripts = IntegrationScripts {
            ps1_path: PathBuf::from(
                "C:\\Users\\a\u{2018}b\u{2019}c\u{201A}d\u{201B}e\\zysecmd.ps1",
            ),
            bash_path: sample_scripts().bash_path,
            lua_dir: sample_scripts().lua_dir,
            lua_path: sample_scripts().lua_path,
        };
        let curly_spec = build_launch_spec(&profile, &curly_scripts);
        assert_eq!(
            curly_spec.args[3],
            ". ([ScriptBlock]::Create([IO.File]::ReadAllText('C:\\Users\\a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201A}\u{201A}d\u{201B}\u{201B}e\\zysecmd.ps1', [Text.Encoding]::UTF8)))"
        );

        // Existing -NoExit must not be duplicated.
        let with_noexit = make_profile("pwsh.exe", &["-NoExit"], true);
        let noexit_spec = build_launch_spec(&with_noexit, &sample_scripts());
        assert_eq!(
            noexit_spec.args.iter().filter(|a| a.eq_ignore_ascii_case("-noexit")).count(),
            1
        );

        // Conflicting PowerShell flags must skip appending integration.
        for flag in ["-Command", "-c", "-File", "-f", "-EncodedCommand", "/Command"] {
            let p = make_profile("pwsh.exe", &[flag, "foo"], true);
            assert_eq!(build_launch_spec(&p, &sample_scripts()).args, vec![flag, "foo"]);
        }
    }

    #[test]
    fn build_launch_spec_for_bash_injects_rcfile_unless_present() {
        let scripts = sample_scripts();
        let profile = make_profile(r"D:\Program Files\Git\usr\bin\bash.exe", &[], true);
        let spec = build_launch_spec(&profile, &scripts);
        assert_eq!(spec.kind, ShellKind::Bash);
        assert!(spec.env.is_empty());
        assert_eq!(
            spec.args,
            vec![
                "--rcfile",
                r"C:\Users\poa\AppData\Roaming\zysecmd\shell-integration\zysecmd.bash"
            ]
        );

        for existing in [
            vec!["--rcfile", "custom.bashrc"],
            vec!["--rcfile=custom.bashrc"],
            vec!["--init-file", "custom.bashrc"],
            vec!["--init-file=custom.bashrc"],
            vec!["--norc"],
            vec!["--login"],
            vec!["--posix"],
            vec!["-l"],
            vec!["-lc", "echo hi"],
            vec!["-c", "echo hi"],
            vec!["-ic", "echo hi"],
            vec!["--", "script.sh"],
        ] {
            let p = make_profile("bash.exe", &existing, true);
            assert_eq!(
                build_launch_spec(&p, &scripts).args,
                existing,
                "expected conflicting bash args untouched: {existing:?}"
            );
        }
    }

    #[test]
    fn build_launch_spec_leaves_wsl_and_disabled_integration_untouched() {
        let scripts = sample_scripts();
        let wsl_enabled = make_profile("wsl.exe", &["-d", "Ubuntu"], true);
        let wsl_spec = build_launch_spec(&wsl_enabled, &scripts);
        assert_eq!(wsl_spec.kind, ShellKind::Wsl);
        assert_eq!(wsl_spec.args, vec!["-d", "Ubuntu"]);
        assert!(wsl_spec.env.is_empty());

        let cmd_disabled = make_profile("cmd.exe", &["/Q"], false);
        let cmd_spec = build_launch_spec(&cmd_disabled, &scripts);
        assert_eq!(cmd_spec.kind, ShellKind::Cmd);
        assert_eq!(cmd_spec.args, vec!["/Q"]);
        assert!(cmd_spec.env.is_empty());

        let pwsh_disabled = make_profile("pwsh.exe", &["-NoLogo"], false);
        let pwsh_spec = build_launch_spec(&pwsh_disabled, &scripts);
        assert_eq!(pwsh_spec.kind, ShellKind::PowerShell);
        assert_eq!(pwsh_spec.args, vec!["-NoLogo"]);
        assert!(pwsh_spec.env.is_empty());
    }

    #[test]
    fn materialize_scripts_writes_both_and_skips_rewrite_when_unchanged() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("zysecmd-shell-test-{unique}"));
        let _ = std::fs::remove_dir_all(&temp_dir);

        let scripts = materialize_scripts(&temp_dir).expect("materialize should succeed");
        assert!(scripts.ps1_path.is_file());
        assert!(scripts.bash_path.is_file());
        assert!(scripts.lua_path.is_file());

        let ps1_text = std::fs::read_to_string(&scripts.ps1_path).unwrap();
        let bash_text = std::fs::read_to_string(&scripts.bash_path).unwrap();
        let lua_text = std::fs::read_to_string(&scripts.lua_path).unwrap();
        assert!(ps1_text.contains("__ZyseCmdIntegrated"));
        assert!(bash_text.contains("__ZYSECMD_INTEGRATED"));
        assert!(lua_text.contains("__zysecmd_clink_loaded"));
        assert!(!bash_text.contains('\r'), "zysecmd.bash must use LF endings");

        // Set old mtime and re-materialize to verify unchanged files are not rewritten.
        let old_time = SystemTime::now() - Duration::from_secs(120);
        let ps1_file = std::fs::File::options()
            .write(true)
            .open(&scripts.ps1_path)
            .unwrap();
        ps1_file.set_modified(old_time).unwrap();
        drop(ps1_file);

        let bash_file = std::fs::File::options()
            .write(true)
            .open(&scripts.bash_path)
            .unwrap();
        bash_file.set_modified(old_time).unwrap();
        drop(bash_file);

        let expected_ps1_mtime = std::fs::metadata(&scripts.ps1_path)
            .unwrap()
            .modified()
            .unwrap();
        let expected_bash_mtime = std::fs::metadata(&scripts.bash_path)
            .unwrap()
            .modified()
            .unwrap();

        let second = materialize_scripts(&temp_dir).expect("second materialize should succeed");
        assert_eq!(second, scripts);
        assert_eq!(
            std::fs::metadata(&scripts.ps1_path)
                .unwrap()
                .modified()
                .unwrap(),
            expected_ps1_mtime
        );
        assert_eq!(
            std::fs::metadata(&scripts.bash_path)
                .unwrap()
                .modified()
                .unwrap(),
            expected_bash_mtime
        );

        // Overwrite with stale bytes and verify materialize restores the embedded content.
        std::fs::write(&scripts.ps1_path, "stale").unwrap();
        materialize_scripts(&temp_dir).expect("third materialize should succeed");
        assert_eq!(std::fs::read_to_string(&scripts.ps1_path).unwrap(), ps1_text);
        assert!(lua_text.contains("clink.onbeginedit"));
        assert!(lua_text.contains("line:match(\"%S\")"));

        #[cfg(windows)]
        {
            let ps_profile = make_profile("powershell.exe", &["-NoLogo", "-NoProfile"], true);
            let ps_spec = build_launch_spec(&ps_profile, &scripts);
            let mut cmd_args = Vec::new();
            let mut i = 0;
            while i < ps_spec.args.len() {
                if ps_spec.args[i].eq_ignore_ascii_case("-NoExit") {
                    i += 1;
                    continue;
                }
                if ps_spec.args[i].eq_ignore_ascii_case("-Command") {
                    cmd_args.push("-Command".to_string());
                    let inner = ps_spec.args.get(i + 1).cloned().unwrap_or_default();
                    let pct_dir = temp_dir.join("100%20done");
                    std::fs::create_dir_all(&pct_dir).unwrap();
                    let pct_escaped = escape_ps_single_quoted(&pct_dir.to_string_lossy());
                    cmd_args.push(format!(
                        "{inner}; \
                         if (-not $global:__ZyseCmdIntegrated) {{ exit 2 }}; \
                         $global:__ZyseCmdHasRun = $true; cmd /c 'exit 42'; $p1 = prompt; \
                         if ($p1 -notmatch '\\]133;D;42') {{ Write-Error \"p1=$p1\"; exit 3 }}; \
                         $global:__ZyseCmdHasRun = $true; Get-Item 'Z:\\definitely-missing-zysecmd' -ErrorAction SilentlyContinue; $p2 = prompt; \
                         if ($p2 -notmatch '\\]133;D;1') {{ Write-Error \"p2=$p2\"; exit 4 }}; \
                         Set-Location -LiteralPath '{pct_escaped}'; $p3 = prompt; \
                         if ($p3 -notmatch '100%2520done') {{ Write-Error \"p3=$p3\"; exit 5 }}; \
                         exit 0"
                    ));
                    break;
                }
                cmd_args.push(ps_spec.args[i].clone());
                i += 1;
            }
            let out = std::process::Command::new("powershell.exe")
                .arg("-ExecutionPolicy")
                .arg("Restricted")
                .args(&cmd_args)
                .output()
                .expect("powershell.exe should run");
            assert!(
                out.status.success(),
                "PS Restricted integration failed: status={:?}, stderr={}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn bash_integration_preserves_leading_space_filter_and_compound_commands() {
        let profiles = crate::shell::detect::detect_profiles();
        let Some(bash) = profiles.iter().find(|p| classify_shell(p) == ShellKind::Bash) else {
            return;
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("zysecmd-bash-test-{unique}"));
        let scripts = materialize_scripts(&temp_dir).expect("materialize should succeed");
        let bash_path_fwd = scripts.bash_path.to_string_lossy().replace('\\', "/");

        let test_script = format!(
            r#"
set -e
source "{bash_path_fwd}"
trap - DEBUG
HISTFILE=/dev/null
HISTCONTROL=""
set +o history

# Simulate leading-space command already in history (unchanged across prompt)
history -s " echo secret_space"
__zysecmd_prompt_command >/dev/null
__zysecmd_at_prompt=1
__zysecmd_debug_trap "echo secret_space" >/tmp/zyse_t1.out

# Simulate compound command recorded by readline before DEBUG trap runs
__zysecmd_prompt_command >/dev/null
history -s "echo alpha && echo beta"
__zysecmd_at_prompt=1
__zysecmd_debug_trap "echo alpha" >/tmp/zyse_t2.out

# Simulate new leading-space command advancing history (e.g. without ignorespace)
__zysecmd_prompt_command >/dev/null
history -s " echo hidden_new"
__zysecmd_at_prompt=1
__zysecmd_debug_trap "echo hidden_new" >/tmp/zyse_t3.out

# Simulate ignorespace/ignoreboth where leading-space command does NOT advance history
HISTCONTROL="ignoreboth"
history -s "echo repeat_ok"
__zysecmd_prompt_command >/dev/null
__zysecmd_at_prompt=1
__zysecmd_debug_trap "echo hidden_ignorespace" >/tmp/zyse_t4.out

echo "T1=$(base64 </tmp/zyse_t1.out | tr -d '\r\n')"
echo "T2=$(base64 </tmp/zyse_t2.out | tr -d '\r\n')"
echo "T3=$(base64 </tmp/zyse_t3.out | tr -d '\r\n')"
echo "T4=$(base64 </tmp/zyse_t4.out | tr -d '\r\n')"
mkdir -p "/tmp/zyse_100%20done"
(cd "/tmp/zyse_100%20done" && __zysecmd_prompt_command >/tmp/zyse_t5.out)
echo "T5=$(base64 </tmp/zyse_t5.out | tr -d '\r\n')"
rm -rf /tmp/zyse_t1.out /tmp/zyse_t2.out /tmp/zyse_t3.out /tmp/zyse_t4.out /tmp/zyse_t5.out "/tmp/zyse_100%20done"
"#
        );

        let out = std::process::Command::new(&bash.command)
            .args(["--noprofile", "--norc", "-c", &test_script])
            .output()
            .expect("bash should execute");
        let _ = std::fs::remove_dir_all(&temp_dir);
        assert!(
            out.status.success(),
            "bash test failed: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let decode_line = |key: &str| -> String {
            use base64::Engine;
            let b64 = stdout
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key}=")))
                .unwrap_or("");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let t1 = decode_line("T1");
        let t2 = decode_line("T2");
        let t3 = decode_line("T3");
        let t4 = decode_line("T4");
        let t5 = decode_line("T5");
        assert!(!t1.contains("6973;cmd;"), "unchanged leading-space cmd leaked: {t1:?}");
        assert!(!t3.contains("6973;cmd;"), "new leading-space cmd leaked: {t3:?}");
        assert!(!t4.contains("6973;cmd;"), "ignoreboth leading-space cmd leaked: {t4:?}");
        assert!(
            t5.contains("100%2520done"),
            "bash OSC 7 did not percent-encode literal %20: {t5:?}"
        );
        use base64::Engine;
        let expected_b64 = base64::engine::general_purpose::STANDARD.encode("echo alpha && echo beta");
        assert!(
            t2.contains(&format!("6973;cmd;{expected_b64}")),
            "compound command was truncated: {t2:?}"
        );
    }
}
