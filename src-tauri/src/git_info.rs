use crate::fs_browse::{resolve_safe_local_path_no_unc, validate_safe_local_path};
use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_ANCESTOR_DEPTH: usize = 64;
const GIT_STATUS_TIMEOUT: Duration = Duration::from_millis(1500);
const GIT_POLL_INTERVAL: Duration = Duration::from_millis(15);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitInfo {
    pub branch: String,
    pub dirty: bool,
    pub detached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RepoLocation {
    repo_root: PathBuf,
    git_dir: PathBuf,
}

fn validate_git_target_path(raw: &str) -> Option<&str> {
    let check_str = match raw.strip_prefix(r"\\?\") {
        Some(rest) => {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                rest
            } else {
                return None;
            }
        }
        None => raw,
    };
    validate_safe_local_path(check_str).ok()
}

fn find_repo_location(start: &Path) -> Option<RepoLocation> {
    let mut current = start;
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let dot_git = current.join(".git");
        if fs::symlink_metadata(&dot_git).is_ok() {
            let safe_dot_git = resolve_safe_local_path_no_unc(&dot_git, 8)?;
            let meta = fs::metadata(&safe_dot_git).ok()?;
            if meta.is_dir() {
                return Some(RepoLocation {
                    repo_root: current.to_path_buf(),
                    git_dir: safe_dot_git,
                });
            }
            if meta.is_file() {
                let text = fs::read_to_string(safe_dot_git).ok()?;
                let gitdir_raw = parse_gitdir_file(&text)?;
                let resolved = resolve_gitdir_path(current, &gitdir_raw)?;
                let safe_gitdir = resolve_safe_local_path_no_unc(&resolved, 8)?;
                if safe_gitdir.is_dir() {
                    return Some(RepoLocation {
                        repo_root: current.to_path_buf(),
                        git_dir: safe_gitdir,
                    });
                }
                return None;
            }
            return None;
        }
        current = current.parent()?;
    }
    None
}

fn local_git_config_has_custom_filter(git_dir: &Path) -> bool {
    let cfg_path = git_dir.join("config");
    let Some(safe_cfg) = resolve_safe_local_path_no_unc(&cfg_path, 8) else {
        return false;
    };
    let Ok(content) = fs::read_to_string(safe_cfg) else {
        return false;
    };
    config_text_has_custom_filter(&content)
}

fn config_text_has_custom_filter(content: &str) -> bool {
    let mut section_kind: u8 = 0; // 0 = other, 1 = filter, 2 = core
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let h = header.trim().to_ascii_lowercase();
            section_kind = if h.starts_with("filter ") || h == "filter" {
                1
            } else if h == "core" {
                2
            } else {
                0
            };
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let k = key.trim().to_ascii_lowercase();
            let v = val.trim();
            if section_kind == 1 && matches!(k.as_str(), "clean" | "process" | "smudge") && !v.is_empty() {
                return true;
            }
            if section_kind == 2
                && k == "fsmonitor"
                && !v.is_empty()
                && !v.eq_ignore_ascii_case("false")
                && v != "0"
            {
                return true;
            }
        }
    }
    false
}

fn parse_gitdir_file(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("gitdir:") {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn resolve_gitdir_path(base_dir: &Path, raw_target: &str) -> Option<PathBuf> {
    let safe_target = validate_git_target_path(raw_target)?;
    let target_path = Path::new(safe_target);
    let combined = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        base_dir.join(target_path)
    };
    let combined_str = combined.to_str()?;
    validate_git_target_path(combined_str)?;
    Some(combined)
}

fn parse_head_content(content: &str) -> Option<(String, bool)> {
    let line = content.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    if let Some(reference) = line.strip_prefix("ref:") {
        let r = reference.trim();
        if r.is_empty() {
            return None;
        }
        let branch = r
            .strip_prefix("refs/heads/")
            .or_else(|| r.strip_prefix("refs/"))
            .unwrap_or(r);
        if branch.is_empty() {
            return None;
        }
        return Some((branch.to_string(), false));
    }
    if line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some((line[..7].to_ascii_lowercase(), true));
    }
    None
}

fn is_git_dirty(repo_root: &Path, timeout: Duration) -> bool {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(repo_root)
        .arg("--no-optional-locks")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.untrackedCache=false")
        .arg("-c")
        .arg("core.pager=cat")
        .arg("-c")
        .arg("diff.external=")
        .arg("-c")
        .arg("status.submoduleSummary=false")
        .arg("status")
        .arg("--porcelain=v1")
        .arg("-uno")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) => return false,
    };

    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel::<bool>();
    if let Some(mut pipe) = stdout {
        let _ = std::thread::Builder::new()
            .name("zysecmd-git-status".to_string())
            .spawn(move || {
                let mut buf = [0u8; 512];
                let mut has_output = false;
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if !has_output && buf[..n].iter().any(|b| !b.is_ascii_whitespace()) {
                                has_output = true;
                            }
                        }
                    }
                }
                let _ = tx.send(has_output);
            });
    } else {
        let _ = tx.send(false);
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return false;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                return rx.recv_timeout(remaining).unwrap_or(false);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(GIT_POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

pub fn inspect_git_info(cwd: &str) -> Option<GitInfo> {
    let safe_cwd = validate_safe_local_path(cwd).ok()?;
    let cwd_path = resolve_safe_local_path_no_unc(Path::new(safe_cwd), 8)?;
    if !cwd_path.is_dir() {
        return None;
    }

    let repo = find_repo_location(&cwd_path)?;
    let head_path = resolve_safe_local_path_no_unc(&repo.git_dir.join("HEAD"), 8)?;
    let head_text = fs::read_to_string(head_path).ok()?;
    let (branch, detached) = parse_head_content(&head_text)?;
    let dirty = if local_git_config_has_custom_filter(&repo.git_dir) {
        false
    } else {
        is_git_dirty(&repo.repo_root, GIT_STATUS_TIMEOUT)
    };

    Some(GitInfo {
        branch,
        dirty,
        detached,
    })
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
            let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn parse_head_content_handles_branches_detached_and_invalid() {
        assert_eq!(
            parse_head_content("ref: refs/heads/master\n"),
            Some(("master".to_string(), false))
        );
        assert_eq!(
            parse_head_content("ref: refs/heads/feat/ssh-manager\r\n"),
            Some(("feat/ssh-manager".to_string(), false))
        );
        assert_eq!(
            parse_head_content("ref: refs/tags/v1.0.0\n"),
            Some(("tags/v1.0.0".to_string(), false))
        );
        assert_eq!(
            parse_head_content("0123456789ABCDEFabcdef0123456789abcdef01\n"),
            Some(("0123456".to_string(), true))
        );
        assert_eq!(parse_head_content(""), None);
        assert_eq!(parse_head_content("not-a-head"), None);
    }

    #[test]
    fn inspect_git_info_rejects_non_repo_and_unsafe_paths() {
        let dir = TempDir::new("zysecmd-git-none");
        assert_eq!(inspect_git_info(dir.path.to_str().unwrap()), None);
        assert_eq!(inspect_git_info(r"\\server\share\repo"), None);
        assert_eq!(inspect_git_info(r"\\?\UNC\server\share\repo"), None);
        assert_eq!(inspect_git_info(""), None);
    }

    #[test]
    fn inspect_git_info_reads_worktree_git_file_and_rejects_unc_gitdir() {
        let root = TempDir::new("zysecmd-git-wt");
        let worktree = root.path.join("wt");
        let nested = worktree.join("src").join("sub");
        let real_gitdir = root.path.join("main").join(".git").join("worktrees").join("wt");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&real_gitdir).unwrap();
        fs::write(real_gitdir.join("HEAD"), "ref: refs/heads/worktree-branch\n").unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", real_gitdir.display()),
        )
        .unwrap();

        let info = inspect_git_info(nested.to_str().unwrap()).expect("worktree git info");
        assert_eq!(info.branch, "worktree-branch");
        assert!(!info.detached);

        // UNC gitdir must be rejected.
        let bad = root.path.join("bad-wt");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join(".git"), r"gitdir: \\evil\share\gitdir").unwrap();
        assert_eq!(inspect_git_info(bad.to_str().unwrap()), None);
    }

    #[test]
    fn inspect_git_info_detects_clean_dirty_and_detached_in_real_repo() {
        let git_ok = Command::new("git")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !git_ok {
            return;
        }

        let dir = TempDir::new("zysecmd-git-real");
        let run_git = |args: &[&str]| {
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(&dir.path).args(args);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let status = cmd.status().expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };

        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@zysecmd.local"]);
        run_git(&["config", "user.name", "zysecmd test"]);
        fs::write(dir.path.join("a.txt"), "hello").unwrap();
        run_git(&["add", "a.txt"]);
        run_git(&["commit", "-m", "init"]);

        let clean = inspect_git_info(dir.path.to_str().unwrap()).expect("clean info");
        assert_eq!(clean.branch, "main");
        assert!(!clean.dirty);
        assert!(!clean.detached);

        // Untracked file should not mark dirty with -uno; modifying tracked file should.
        fs::write(dir.path.join("untracked.txt"), "temp").unwrap();
        let still_clean = inspect_git_info(dir.path.to_str().unwrap()).expect("still clean");
        assert!(!still_clean.dirty);

        fs::write(dir.path.join("a.txt"), "modified").unwrap();
        let dirty = inspect_git_info(dir.path.to_str().unwrap()).expect("dirty info");
        assert_eq!(dirty.branch, "main");
        assert!(dirty.dirty);

        run_git(&["checkout", "--", "a.txt"]);
        run_git(&["checkout", "--detach", "HEAD"]);
        let detached = inspect_git_info(dir.path.to_str().unwrap()).expect("detached info");
        assert!(detached.detached);
        assert_eq!(detached.branch.len(), 7);
        assert!(!detached.dirty);

        // Regression (#22): detect custom filter.clean / core.fsmonitor hooks.
        assert!(config_text_has_custom_filter(
            "[filter \"evil\"]\n  clean = calc.exe\n"
        ));
        assert!(config_text_has_custom_filter(
            "[core]\n  fsmonitor = /tmp/hook\n"
        ));
        assert!(!config_text_has_custom_filter(
            "[core]\n  repositoryformatversion = 0\n  fsmonitor = false\n"
        ));
    }
}
