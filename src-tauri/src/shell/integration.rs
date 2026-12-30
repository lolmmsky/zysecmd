use crate::error::AppResult;
use crate::shell::detect::ShellProfile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const PS1_SCRIPT: &str = include_str!("../../resources/shell-integration/zysecmd.ps1");
const BASH_SCRIPT: &str = include_str!("../../resources/shell-integration/zysecmd.bash");
const CMD_PROMPT: &str = r"$E]133;A$E\$E]7;file:///$P$E\$P$G$E]133;B$E\";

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

    write_if_changed(&ps1_path, PS1_SCRIPT.as_bytes())?;
    write_if_changed(&bash_path, BASH_SCRIPT.as_bytes())?;

    Ok(IntegrationScripts {
        ps1_path,
        bash_path,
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

/// Builds shell launch args and environment variables for the requested profile.
pub fn build_launch_spec(profile: &ShellProfile, scripts: &IntegrationScripts) -> LaunchSpec {
    let kind = classify_shell(profile);
    let mut args = profile.args.clone();
    let mut env = Vec::new();

    if !profile.shell_integration {
        return LaunchSpec { args, env, kind };
    }

    match kind {
        ShellKind::Cmd => {
            env.push(("PROMPT".to_string(), CMD_PROMPT.to_string()));
        }
        ShellKind::PowerShell => {
            let escaped = escape_ps_single_quoted(&scripts.ps1_path.to_string_lossy());
            args.push("-NoExit".to_string());
            args.push("-Command".to_string());
            args.push(format!(". '{escaped}'"));
        }
        ShellKind::Bash => {
            let has_rcfile = args
                .iter()
                .any(|arg| arg == "--rcfile" || arg.starts_with("--rcfile="));
            if !has_rcfile {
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
        let spec = build_launch_spec(&profile, &sample_scripts());
        assert_eq!(spec.kind, ShellKind::Cmd);
        assert!(spec.args.is_empty());
        assert_eq!(
            spec.env,
            vec![(
                "PROMPT".to_string(),
                r"$E]133;A$E\$E]7;file:///$P$E\$P$G$E]133;B$E\".to_string()
            )]
        );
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
                r". 'C:\Users\o''brien\AppData\Roaming\zysecmd\shell-integration\zysecmd.ps1'"
            ]
        );

        let curly_scripts = IntegrationScripts {
            ps1_path: PathBuf::from(
                "C:\\Users\\a\u{2018}b\u{2019}c\u{201A}d\u{201B}e\\zysecmd.ps1",
            ),
            bash_path: sample_scripts().bash_path,
        };
        let curly_spec = build_launch_spec(&profile, &curly_scripts);
        assert_eq!(
            curly_spec.args[3],
            ". 'C:\\Users\\a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201A}\u{201A}d\u{201B}\u{201B}e\\zysecmd.ps1'"
        );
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

        let with_rc = make_profile("bash.exe", &["--rcfile", "custom.bashrc"], true);
        let spec_existing = build_launch_spec(&with_rc, &scripts);
        assert_eq!(spec_existing.args, vec!["--rcfile", "custom.bashrc"]);

        let with_rc_eq = make_profile("bash.exe", &["--rcfile=custom.bashrc"], true);
        let spec_existing_eq = build_launch_spec(&with_rc_eq, &scripts);
        assert_eq!(spec_existing_eq.args, vec!["--rcfile=custom.bashrc"]);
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

        let ps1_text = std::fs::read_to_string(&scripts.ps1_path).unwrap();
        let bash_text = std::fs::read_to_string(&scripts.bash_path).unwrap();
        assert!(ps1_text.contains("__ZyseCmdIntegrated"));
        assert!(bash_text.contains("__ZYSECMD_INTEGRATED"));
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

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
