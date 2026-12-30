use crate::error::{AppError, AppResult};
use crate::fs_browse::{resolve_safe_local_path_no_unc, validate_safe_local_path};
use crate::shell::ShellProfile;
use crate::store::{validate_ssh_token, SshHost, SshHostsStore};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_INCLUDE_DEPTH: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigEntry {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub source_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SshConnectTarget {
    Saved {
        id: i64,
    },
    ConfigAlias {
        alias: String,
    },
    Quick {
        host: String,
        port: Option<u16>,
        user: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshOverview {
    pub saved: Vec<SshHost>,
    pub config_hosts: Vec<SshConfigEntry>,
    pub ssh_available: bool,
    pub ssh_path: Option<String>,
    pub config_path: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct HostBlock {
    patterns: Vec<String>,
    host_name: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_file: Option<String>,
    proxy_jump: Option<String>,
    source_file: String,
}

#[derive(Debug)]
enum ConfigItem {
    Block(HostBlock),
    Include(String),
}

fn is_wildcard_pattern(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?') || pattern.starts_with('!')
}

fn glob_match_simple(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        let eq = pi < p.len()
            && if cfg!(windows) {
                p[pi].eq_ignore_ascii_case(&t[ti])
            } else {
                p[pi] == t[ti]
            };
        if pi < p.len() && (p[pi] == b'?' || eq) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn strip_outer_quotes(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn parse_directive_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let split_pos = trimmed.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = trimmed[..split_pos].trim().to_ascii_lowercase();
    let mut rest = trimmed[split_pos..].trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
        rest = after_eq.trim_start();
    }
    let value = rest.trim();
    if key.is_empty() || value.is_empty() {
        return None;
    }
    Some((key, value.to_string()))
}

fn split_pattern_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;

    for ch in raw.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn parse_raw_ssh_config(content: &str, source_file: &str) -> Vec<ConfigItem> {
    let mut items = Vec::new();
    let mut current: Option<HostBlock> = None;

    for line in content.lines() {
        let Some((key, value)) = parse_directive_line(line) else {
            continue;
        };

        if key == "include" {
            if let Some(block) = current.take() {
                items.push(ConfigItem::Block(block));
            }
            for pattern in split_pattern_tokens(&value) {
                items.push(ConfigItem::Include(pattern));
            }
            continue;
        }

        if key == "host" {
            if let Some(block) = current.take() {
                items.push(ConfigItem::Block(block));
            }
            let patterns = split_pattern_tokens(&value);
            if !patterns.is_empty() {
                current = Some(HostBlock {
                    patterns,
                    source_file: source_file.to_string(),
                    ..HostBlock::default()
                });
            }
            continue;
        }

        if key == "match" {
            if let Some(block) = current.take() {
                items.push(ConfigItem::Block(block));
            }
            continue;
        }

        let Some(block) = current.as_mut() else {
            continue;
        };

        let val = strip_outer_quotes(&value);
        match key.as_str() {
            "hostname" => {
                if block.host_name.is_none() {
                    block.host_name = Some(val.to_string());
                }
            }
            "user" => {
                if block.user.is_none() {
                    block.user = Some(val.to_string());
                }
            }
            "port" => {
                if block.port.is_none() {
                    if let Ok(port) = val.parse::<u16>() {
                        if port > 0 {
                            block.port = Some(port);
                        }
                    }
                }
            }
            "identityfile" => {
                if block.identity_file.is_none() {
                    block.identity_file = Some(val.to_string());
                }
            }
            "proxyjump" => {
                if block.proxy_jump.is_none() {
                    block.proxy_jump = Some(val.to_string());
                }
            }
            _ => {}
        }
    }

    if let Some(block) = current.take() {
        items.push(ConfigItem::Block(block));
    }

    items
}

fn block_matches_alias(block: &HostBlock, alias: &str) -> bool {
    let mut positive_match = false;
    for pattern in &block.patterns {
        if let Some(neg) = pattern.strip_prefix('!') {
            if !neg.is_empty() && glob_match_simple(neg, alias) {
                return false;
            }
        } else if glob_match_simple(pattern, alias) {
            positive_match = true;
        }
    }
    positive_match
}

fn finalize_entries(blocks: &[HostBlock]) -> Vec<SshConfigEntry> {
    let mut ordered_aliases: Vec<String> = Vec::new();
    let mut primary_source: BTreeMap<String, String> = BTreeMap::new();

    for block in blocks {
        for pattern in &block.patterns {
            if is_wildcard_pattern(pattern) {
                continue;
            }
            if pattern.chars().any(char::is_whitespace) || pattern.starts_with('-') {
                continue;
            }
            if !primary_source.contains_key(pattern) {
                primary_source.insert(pattern.clone(), block.source_file.clone());
                ordered_aliases.push(pattern.clone());
            }
        }
    }

    ordered_aliases
        .into_iter()
        .map(|alias| {
            let mut host_name = None;
            let mut user = None;
            let mut port = None;
            let mut identity_file = None;
            let mut proxy_jump = None;

            for block in blocks {
                if !block_matches_alias(block, &alias) {
                    continue;
                }
                if host_name.is_none() {
                    host_name.clone_from(&block.host_name);
                }
                if user.is_none() {
                    user.clone_from(&block.user);
                }
                if port.is_none() {
                    port = block.port;
                }
                if identity_file.is_none() {
                    identity_file.clone_from(&block.identity_file);
                }
                if proxy_jump.is_none() {
                    proxy_jump.clone_from(&block.proxy_jump);
                }
            }

            let source_file = primary_source.remove(&alias).unwrap_or_default();
            SshConfigEntry {
                alias,
                host_name,
                user,
                port,
                identity_file,
                proxy_jump,
                source_file,
            }
        })
        .collect()
}

/// Parses a single SSH config text (without following `Include` directives).
pub fn parse_ssh_config_str(content: &str, source_file: &str) -> Vec<SshConfigEntry> {
    let blocks: Vec<HostBlock> = parse_raw_ssh_config(content, source_file)
        .into_iter()
        .filter_map(|item| match item {
            ConfigItem::Block(b) => Some(b),
            ConfigItem::Include(_) => None,
        })
        .collect();
    finalize_entries(&blocks)
}

fn expand_include_paths(
    include_pattern: &str,
    ssh_dir: &Path,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let Ok(safe) = validate_safe_local_path(include_pattern) else {
        return Vec::new();
    };
    let expanded = if let Some(rest) = safe.strip_prefix("~/").or_else(|| safe.strip_prefix("~\\")) {
        let Some(home) = home_dir else {
            return Vec::new();
        };
        home.join(rest)
    } else {
        let p = Path::new(safe);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            ssh_dir.join(p)
        }
    };

    let Some(file_name) = expanded.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    if !file_name.contains('*') && !file_name.contains('?') {
        if let Some(safe_file) = resolve_safe_local_path_no_unc(&expanded, 8) {
            if safe_file.is_file() {
                return vec![safe_file];
            }
        }
        return Vec::new();
    }

    let Some(parent) = expanded.parent().and_then(|p| resolve_safe_local_path_no_unc(p, 8)) else {
        return Vec::new();
    };
    let Ok(read_dir) = fs::read_dir(&parent) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for entry in read_dir.flatten() {
        let Some(safe_path) = resolve_safe_local_path_no_unc(&entry.path(), 8) else {
            continue;
        };
        if !safe_path.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if glob_match_simple(file_name, name_str) {
            matches.push(safe_path);
        }
    }
    matches.sort();
    matches
}

fn collect_config_blocks(
    file_path: &Path,
    ssh_dir: &Path,
    home_dir: Option<&Path>,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    out_blocks: &mut Vec<HostBlock>,
) {
    if depth > MAX_INCLUDE_DEPTH {
        return;
    }
    let Some(safe_file) = resolve_safe_local_path_no_unc(file_path, 8) else {
        return;
    };
    let Some(path_str) = safe_file.to_str() else {
        return;
    };
    let canonical = match fs::canonicalize(&safe_file) {
        Ok(c) => c,
        Err(_) => return,
    };
    if !visited.insert(canonical) {
        return;
    }
    let Ok(content) = fs::read_to_string(&safe_file) else {
        return;
    };

    let source_label = file_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.to_string());
    let items = parse_raw_ssh_config(&content, &source_label);

    for item in items {
        match item {
            ConfigItem::Block(block) => out_blocks.push(block),
            ConfigItem::Include(include) => {
                for inc_path in expand_include_paths(&include, ssh_dir, home_dir) {
                    collect_config_blocks(
                        &inc_path,
                        ssh_dir,
                        home_dir,
                        depth + 1,
                        visited,
                        out_blocks,
                    );
                }
            }
        }
    }
}

pub fn load_ssh_config_from_dir(ssh_dir: &Path) -> Vec<SshConfigEntry> {
    let config_file = ssh_dir.join("config");
    if !config_file.is_file() {
        return Vec::new();
    }
    let home_dir = ssh_dir.parent();
    let mut visited = HashSet::new();
    let mut blocks = Vec::new();
    collect_config_blocks(&config_file, ssh_dir, home_dir, 0, &mut visited, &mut blocks);
    finalize_entries(&blocks)
}

pub fn default_ssh_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().join(".ssh"))
}

pub fn resolve_ssh_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(windows)]
    {
        let sys_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let candidate = sys_root.join("System32").join("OpenSSH").join("ssh.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    #[cfg(not(windows))]
    {
        let candidate = PathBuf::from("/usr/bin/ssh");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

/// Splits user-provided SSH extra arguments with single/double quote awareness
/// while rejecting unclosed quotes and ASCII control characters.
pub fn split_extra_args(raw: &str) -> AppResult<Vec<String>> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(AppError::InvalidInput("附加参数包含非法控制字符".to_string()));
    }

    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut token_started = false;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if q == '"' && ch == '\\' && chars.peek() == Some(&'"') {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    token_started = true;
                } else if ch.is_whitespace() {
                    if token_started {
                        args.push(std::mem::take(&mut cur));
                        token_started = false;
                    }
                } else {
                    cur.push(ch);
                    token_started = true;
                }
            }
        }
    }

    if quote.is_some() {
        return Err(AppError::InvalidInput("附加参数存在未闭合的引号".to_string()));
    }
    if token_started {
        args.push(cur);
    }

    validate_ssh_extra_args(&args)?;
    Ok(args)
}

/// Strict allowlist of safe OpenSSH `-o` configuration option keys.
/// Excludes command-execution, DLL-loading, socket-hijack, and config-redirect directives.
const ALLOWED_SSH_OPTIONS: &[&str] = &[
    "addressfamily",
    "batchmode",
    "bindaddress",
    "bindinterface",
    "canonicalizehostname",
    "ciphers",
    "clearallforwardings",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "controlmaster",
    "controlpersist",
    "enablesshkeysign",
    "escapechar",
    "exitonforwardfailure",
    "fingerprinthash",
    "forwardagent",
    "forwardx11",
    "forwardx11timeout",
    "forwardx11trusted",
    "gatewayports",
    "hashknownhosts",
    "hostbasedauthentication",
    "hostkeyalgorithms",
    "identitiesonly",
    "ipqos",
    "kbdinteractiveauthentication",
    "kexalgorithms",
    "loglevel",
    "macs",
    "nohostauthenticationforlocalhost",
    "numberofpasswordprompts",
    "passwordauthentication",
    "preferredauthentications",
    "pubkeyacceptedalgorithms",
    "pubkeyauthentication",
    "requesttty",
    "sendenv",
    "serveralivecountmax",
    "serveraliveinterval",
    "setenv",
    "stricthostkeychecking",
    "tcpkeepalive",
    "tunnel",
    "tunneldevice",
    "updatehostkeys",
    "verifyhostkeydns",
    "visualhostkey",
];

/// OpenSSH short flags that take no argument (safe subset).
const SAFE_SHORT_FLAGS_NO_ARG: &[char] = &['4', '6', 'A', 'a', 'C', 'g', 'K', 'k', 'N', 'n', 'q', 's', 'T', 't', 'v', 'X', 'x', 'Y', 'y'];
/// OpenSSH short flags that take an argument (safe subset, validated individually where needed).
const SAFE_SHORT_FLAGS_WITH_ARG: &[char] = &['B', 'b', 'c', 'D', 'e', 'i', 'J', 'L', 'l', 'm', 'O', 'o', 'p', 'Q', 'R', 'W', 'w'];

fn extract_ssh_option_key(spec: &str) -> &str {
    let trimmed = spec.trim();
    let end = trimmed
        .find(|c: char| c == '=' || c.is_whitespace())
        .unwrap_or(trimmed.len());
    &trimmed[..end]
}

fn validate_ssh_option_spec(spec: &str) -> AppResult<()> {
    let key = extract_ssh_option_key(spec).to_ascii_lowercase();
    if key.is_empty() || !ALLOWED_SSH_OPTIONS.contains(&key.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "附加参数不允许使用 SSH 选项：{key}"
        )));
    }
    Ok(())
}

/// `getopt`-aware validator for user-provided SSH `extra_args`:
/// - Walks bundled short flags character-by-character (blocks `-voProxyCommand=...`, `-4o...`, `-vF...`).
/// - Tracks option-argument consumption so `-l -- -oProxyCommand=...` cannot prematurely end validation.
/// - Blocks `--`, positional arguments, `-F`, `-I`, `-E`, `-S`, and any `-o` key outside `ALLOWED_SSH_OPTIONS`.
/// - Validates `-i` via `validate_safe_local_path` and `-J` via `validate_ssh_token`.
fn validate_ssh_extra_args(args: &[String]) -> AppResult<()> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return Err(AppError::InvalidInput(
                "附加参数不允许包含 '--'".to_string(),
            ));
        }
        if !arg.starts_with('-') || arg == "-" {
            return Err(AppError::InvalidInput(format!(
                "附加参数不允许包含位置参数：{arg}"
            )));
        }
        if arg.starts_with("--") {
            return Err(AppError::InvalidInput(format!(
                "附加参数不支持长选项：{arg}"
            )));
        }

        let chars: Vec<char> = arg[1..].chars().collect();
        let mut ci = 0;
        while ci < chars.len() {
            let flag = chars[ci];
            if SAFE_SHORT_FLAGS_NO_ARG.contains(&flag) {
                ci += 1;
                continue;
            }
            if !SAFE_SHORT_FLAGS_WITH_ARG.contains(&flag) {
                return Err(AppError::InvalidInput(format!(
                    "附加参数不允许使用选项：-{flag}"
                )));
            }

            let remainder: String = chars[ci + 1..].iter().collect();
            let value = if !remainder.is_empty() {
                remainder
            } else {
                i += 1;
                args.get(i).cloned().ok_or_else(|| {
                    AppError::InvalidInput(format!("附加参数 -{flag} 缺少值"))
                })?
            };

            match flag {
                'o' => validate_ssh_option_spec(&value)?,
                'i' => {
                    validate_safe_local_path(&value)?;
                }
                'J' => {
                    validate_ssh_token(&value, "跳板机")?;
                }
                _ => {}
            }
            break;
        }
        i += 1;
    }
    Ok(())
}

pub fn build_ssh_launch_profile(
    target: &SshConnectTarget,
    store: &SshHostsStore,
    ssh_bin: &Path,
) -> AppResult<(ShellProfile, Option<i64>)> {
    let command = ssh_bin.to_string_lossy().into_owned();
    let mut args: Vec<String> = Vec::new();
    let mut saved_id: Option<i64> = None;
    let display_name: String;

    match target {
        SshConnectTarget::Saved { id } => {
            let record = store
                .get(*id)?
                .ok_or_else(|| AppError::NotFound(format!("找不到 SSH 主机记录: {id}")))?;
            let host = validate_ssh_token(&record.host, "主机地址")?;
            if record.port == 0 {
                return Err(AppError::InvalidInput("端口必须在 1–65535 之间".to_string()));
            }
            if record.port != 22 {
                args.push("-p".to_string());
                args.push(record.port.to_string());
            }
            if let Some(ref key_path) = record.identity_file {
                let safe_key = validate_safe_local_path(key_path)?;
                args.push("-i".to_string());
                args.push(safe_key.to_string());
            }
            if let Some(ref jump) = record.proxy_jump {
                let safe_jump = validate_ssh_token(jump, "跳板机")?;
                args.push("-J".to_string());
                args.push(safe_jump);
            }
            if let Some(ref extra) = record.extra_args {
                args.extend(split_extra_args(extra)?);
            }
            let destination = if let Some(ref user) = record.user {
                let safe_user = validate_ssh_token(user, "用户名")?;
                format!("{safe_user}@{host}")
            } else {
                host
            };
            args.push("--".to_string());
            args.push(destination);
            display_name = format!("ssh:{}", record.name);
            saved_id = record.id;
        }
        SshConnectTarget::ConfigAlias { alias } => {
            let safe_alias = validate_ssh_token(alias, "SSH 别名")?;
            args.push("--".to_string());
            args.push(safe_alias.clone());
            display_name = format!("ssh:{safe_alias}");
        }
        SshConnectTarget::Quick { host, port, user } => {
            let safe_host = validate_ssh_token(host, "主机地址")?;
            if let Some(p) = port {
                if *p == 0 {
                    return Err(AppError::InvalidInput("端口必须在 1–65535 之间".to_string()));
                }
                if *p != 22 {
                    args.push("-p".to_string());
                    args.push(p.to_string());
                }
            }
            let destination = if let Some(u) = user.as_deref().filter(|s| !s.trim().is_empty()) {
                let safe_user = validate_ssh_token(u, "用户名")?;
                format!("{safe_user}@{safe_host}")
            } else {
                safe_host.clone()
            };
            args.push("--".to_string());
            args.push(destination);
            display_name = format!("ssh:{safe_host}");
        }
    }

    Ok((
        ShellProfile {
            name: display_name,
            command,
            args,
            shell_integration: false,
        },
        saved_id,
    ))
}

pub fn load_ssh_overview(store: &SshHostsStore) -> AppResult<SshOverview> {
    let saved = store.list()?;
    let ssh_dir = default_ssh_dir();
    let config_path = ssh_dir
        .as_ref()
        .map(|d| d.join("config"))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());
    let config_hosts = ssh_dir
        .as_deref()
        .map(load_ssh_config_from_dir)
        .unwrap_or_default();
    let ssh_bin = resolve_ssh_binary();

    Ok(SshOverview {
        saved,
        config_hosts,
        ssh_available: ssh_bin.is_some(),
        ssh_path: ssh_bin.map(|p| p.to_string_lossy().into_owned()),
        config_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Db;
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
    fn parse_ssh_config_handles_multi_alias_wildcards_equals_and_comments() {
        let content = r#"
# host-specific blocks first (OpenSSH first-match-wins semantics)
Host prod-web prod-api
    HostName 192.168.10.20
    Port=2222
    ProxyJump bastion

Host bastion
    HostName=jump.example.com
    User admin

Host *.internal !skip.internal
    User ops

# global fallback defaults
Host *
    User default_user
    IdentityFile "~/.ssh/id_ed25519"
"#;
        let entries = parse_ssh_config_str(content, "config");
        assert_eq!(entries.len(), 3);

        assert_eq!(entries[0].alias, "prod-web");
        assert_eq!(entries[0].host_name.as_deref(), Some("192.168.10.20"));
        assert_eq!(entries[0].port, Some(2222));
        assert_eq!(entries[0].user.as_deref(), Some("default_user"));
        assert_eq!(entries[0].identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
        assert_eq!(entries[0].proxy_jump.as_deref(), Some("bastion"));

        assert_eq!(entries[1].alias, "prod-api");
        assert_eq!(entries[2].alias, "bastion");
        assert_eq!(entries[2].user.as_deref(), Some("admin"));
        assert_eq!(entries[2].host_name.as_deref(), Some("jump.example.com"));
        assert_eq!(entries[2].identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
    }

    #[test]
    fn load_ssh_config_follows_include_with_cycle_guard() {
        let root = TempDir::new("zysecmd-ssh-cfg");
        let ssh_dir = root.path.join(".ssh");
        let conf_d = ssh_dir.join("conf.d");
        fs::create_dir_all(&conf_d).unwrap();

        fs::write(
            ssh_dir.join("config"),
            "Include conf.d/*.conf\n\nHost main-box\n  HostName 10.1.1.1\n",
        )
        .unwrap();
        // Self-including cycle must terminate safely.
        fs::write(
            conf_d.join("a.conf"),
            "Include config\nHost inc-box\n  HostName 10.1.1.2\n  User deploy\n",
        )
        .unwrap();

        let entries = load_ssh_config_from_dir(&ssh_dir);
        let aliases: Vec<&str> = entries.iter().map(|e| e.alias.as_str()).collect();
        assert_eq!(aliases, vec!["inc-box", "main-box"]);
        assert_eq!(entries[0].user.as_deref(), Some("deploy"));
        assert_eq!(entries[0].source_file, "a.conf");
    }

    #[test]
    fn split_extra_args_handles_quotes_and_rejects_unclosed_or_control_chars() {
        assert_eq!(
            split_extra_args(r#"-A -L 8080:127.0.0.1:80 -o "ServerAliveInterval=30" -i 'C:\my key'"#).unwrap(),
            vec!["-A", "-L", "8080:127.0.0.1:80", "-o", "ServerAliveInterval=30", "-i", r"C:\my key"]
        );
        assert!(split_extra_args("-o \"unclosed").is_err());
        assert!(split_extra_args("-A\n-v").is_err());
        assert!(split_extra_args("-o ProxyCommand=calc").is_err());
        assert!(split_extra_args("-oLocalCommand=calc").is_err());
        assert!(split_extra_args("-o permitlocalcommand=yes").is_err());
        assert!(split_extra_args("-o KnownHostsCommand=/bin/sh").is_err());
        assert!(split_extra_args("-o RemoteCommand=id").is_err());
        assert!(split_extra_args("-o Include=/tmp/evil").is_err());
        assert!(split_extra_args("-o Match=all").is_err());
        assert!(split_extra_args("-F /tmp/evil").is_err());
        assert!(split_extra_args("-F/tmp/evil").is_err());
        assert!(split_extra_args("-voProxyCommand=calc.exe").is_err());
        assert!(split_extra_args("-4oProxyCommand=calc.exe").is_err());
        assert!(split_extra_args("-vo ProxyCommand=calc.exe").is_err());
        assert!(split_extra_args("-vF/tmp/evil.conf").is_err());
        assert!(split_extra_args("-l -- -oProxyCommand=calc.exe").is_err());
        assert!(split_extra_args("-I evil.dll").is_err());
        assert!(split_extra_args("-o PKCS11Provider=evil.dll").is_err());
        assert!(split_extra_args("-o SecurityKeyProvider=evil.dll").is_err());
        assert!(split_extra_args("-E /tmp/log").is_err());
        assert!(split_extra_args("-S \\\\evil\\share\\sock").is_err());
        assert!(split_extra_args("-i \\\\evil\\share\\key").is_err());
        assert!(split_extra_args("extra-positional-host").is_err());
        assert!(split_extra_args("-- -oProxyCommand=calc").is_err());
        assert!(split_extra_args("-L 8080:127.0.0.1:80 -A -o ServerAliveInterval=30").is_ok());
    }

    #[test]
    fn build_ssh_launch_profile_builds_safe_argv_and_blocks_option_injection() {
        let store = SshHostsStore::new(Db::open_in_memory().unwrap());
        let saved = store
            .upsert(SshHost {
                id: None,
                name: "Prod".to_string(),
                host: "example.com".to_string(),
                port: 2222,
                user: Some("alice".to_string()),
                identity_file: Some("~/.ssh/id_ed25519".to_string()),
                proxy_jump: Some("bastion".to_string()),
                extra_args: Some("-A -o ForwardAgent=yes".to_string()),
                group_name: None,
                tags: None,
                notes: None,
                last_connected_at: None,
                sort_order: 0,
            })
            .unwrap();

        let ssh_bin = Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
        let (profile, saved_id) = build_ssh_launch_profile(
            &SshConnectTarget::Saved { id: saved.id.unwrap() },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(saved_id, saved.id);
        assert!(!profile.shell_integration);
        assert_eq!(
            profile.args,
            vec![
                "-p",
                "2222",
                "-i",
                "~/.ssh/id_ed25519",
                "-J",
                "bastion",
                "-A",
                "-o",
                "ForwardAgent=yes",
                "--",
                "alice@example.com"
            ]
        );

        let (alias_profile, alias_id) = build_ssh_launch_profile(
            &SshConnectTarget::ConfigAlias {
                alias: "prod-web".to_string(),
            },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(alias_id, None);
        assert_eq!(alias_profile.args, vec!["--", "prod-web"]);

        let (quick_profile, _) = build_ssh_launch_profile(
            &SshConnectTarget::Quick {
                host: "10.0.0.9".to_string(),
                port: Some(2200),
                user: Some("bob".to_string()),
            },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(quick_profile.args, vec!["-p", "2200", "--", "bob@10.0.0.9"]);

        // Option injection must fail.
        assert!(build_ssh_launch_profile(
            &SshConnectTarget::ConfigAlias {
                alias: "-oProxyCommand=calc".to_string(),
            },
            &store,
            ssh_bin,
        )
        .is_err());
        assert!(build_ssh_launch_profile(
            &SshConnectTarget::Quick {
                host: "-V".to_string(),
                port: None,
                user: None,
            },
            &store,
            ssh_bin,
        )
        .is_err());
    }
}
