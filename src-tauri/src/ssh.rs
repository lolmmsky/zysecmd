use crate::error::{AppError, AppResult};
use crate::fs_browse::{resolve_safe_local_path_no_unc, validate_safe_local_path};
use crate::shell::ShellProfile;
use crate::store::{
    validate_ssh_alias, validate_ssh_host_addr, validate_ssh_port_str, validate_ssh_proxy_jump,
    validate_ssh_user, SshHost, SshHostsStore,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_INCLUDE_DEPTH: usize = 4;
const MAX_INCLUDE_FILES: usize = 64;
const MAX_SSH_KEY_BYTES: usize = 128 * 1024;
const MAX_SSH_KEY_FILES: usize = 64;
const MAX_KEY_FILENAME_LEN: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyUploadResult {
    pub status: String,
    pub path: String,
    pub file_name: String,
    pub suggested_name: Option<String>,
    pub permission_warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SshLaunchDetails {
    pub profile: ShellProfile,
    pub saved_id: Option<i64>,
    pub target_host: Option<String>,
    pub has_proxy_jump: bool,
    pub has_password: bool,
}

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
    pub ssh_keys: Vec<String>,
    pub ssh_available: bool,
    pub ssh_path: Option<String>,
    pub config_path: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct HostBlock {
    patterns: Vec<String>,
    scope_patterns: Vec<Vec<String>>,
    host_name: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_file: Option<String>,
    proxy_jump: Option<String>,
    source_file: String,
}

impl HostBlock {
    fn has_directives(&self) -> bool {
        self.host_name.is_some()
            || self.user.is_some()
            || self.port.is_some()
            || self.identity_file.is_some()
            || self.proxy_jump.is_some()
    }
}

#[derive(Debug)]
enum ConfigItem {
    Block(HostBlock),
    Include {
        pattern: String,
        enclosing_patterns: Option<Vec<String>>,
    },
}

#[derive(Debug, Clone)]
enum SectionState {
    TopLevel,
    Host(Vec<String>),
    Match,
}

fn is_wildcard_pattern(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?') || pattern.starts_with('!')
}

fn glob_match_simple(pattern: &str, text: &str, case_insensitive: bool) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        let eq = pi < p.len()
            && if case_insensitive {
                p[pi].eq_ignore_ascii_case(&t[ti])
            } else {
                p[pi] == t[ti]
            };
        if pi < p.len() && (p[pi] == '?' || eq) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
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
    while pi < p.len() && p[pi] == '*' {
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
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut items = Vec::new();
    let mut section = SectionState::TopLevel;
    let mut current: Option<HostBlock> = Some(HostBlock {
        patterns: vec!["*".to_string()],
        source_file: source_file.to_string(),
        ..HostBlock::default()
    });

    let flush_current = |items: &mut Vec<ConfigItem>, cur: &mut Option<HostBlock>, sec: &SectionState| {
        if let Some(block) = cur.take() {
            match sec {
                SectionState::TopLevel => {
                    if block.has_directives() {
                        items.push(ConfigItem::Block(block));
                    }
                }
                SectionState::Host(_) => {
                    items.push(ConfigItem::Block(block));
                }
                SectionState::Match => {}
            }
        }
    };

    for line in content.lines() {
        let Some((key, value)) = parse_directive_line(line) else {
            continue;
        };

        if key == "include" {
            if matches!(section, SectionState::Match) {
                continue;
            }
            let enclosing = match &section {
                SectionState::TopLevel => None,
                SectionState::Host(pats) => Some(pats.clone()),
                SectionState::Match => unreachable!(),
            };
            flush_current(&mut items, &mut current, &section);
            for pattern in split_pattern_tokens(&value) {
                items.push(ConfigItem::Include {
                    pattern,
                    enclosing_patterns: enclosing.clone(),
                });
            }
            // Resume current scope after Include so subsequent directives are preserved.
            current = match &section {
                SectionState::TopLevel => Some(HostBlock {
                    patterns: vec!["*".to_string()],
                    source_file: source_file.to_string(),
                    ..HostBlock::default()
                }),
                SectionState::Host(pats) => Some(HostBlock {
                    patterns: pats.clone(),
                    source_file: source_file.to_string(),
                    ..HostBlock::default()
                }),
                SectionState::Match => None,
            };
            continue;
        }

        if key == "host" {
            flush_current(&mut items, &mut current, &section);
            let patterns = split_pattern_tokens(&value);
            if !patterns.is_empty() {
                section = SectionState::Host(patterns.clone());
                current = Some(HostBlock {
                    patterns,
                    source_file: source_file.to_string(),
                    ..HostBlock::default()
                });
            } else {
                section = SectionState::Match;
            }
            continue;
        }

        if key == "match" {
            flush_current(&mut items, &mut current, &section);
            section = SectionState::Match;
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

    flush_current(&mut items, &mut current, &section);

    items
}

fn patterns_match_alias(patterns: &[String], alias: &str) -> bool {
    let mut positive_match = false;
    for pattern in patterns {
        if let Some(neg) = pattern.strip_prefix('!') {
            if !neg.is_empty() && glob_match_simple(neg, alias, false) {
                return false;
            }
        } else if glob_match_simple(pattern, alias, false) {
            positive_match = true;
        }
    }
    positive_match
}

fn block_matches_alias(block: &HostBlock, alias: &str) -> bool {
    if !patterns_match_alias(&block.patterns, alias) {
        return false;
    }
    block
        .scope_patterns
        .iter()
        .all(|scope| patterns_match_alias(scope, alias))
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
            if !block
                .scope_patterns
                .iter()
                .all(|scope| patterns_match_alias(scope, pattern))
            {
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
            ConfigItem::Include { .. } => None,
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

    let mut base = PathBuf::new();
    let mut segments: Vec<std::ffi::OsString> = Vec::new();
    let mut has_root = false;
    let mut normal_depth = 0usize;
    for comp in expanded.components() {
        match comp {
            std::path::Component::Prefix(p) => base.push(p.as_os_str()),
            std::path::Component::RootDir => {
                base.push(comp.as_os_str());
                has_root = true;
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if normal_depth > 0 {
                    segments.pop();
                    normal_depth -= 1;
                } else if !has_root {
                    segments.push(comp.as_os_str().to_os_string());
                }
            }
            std::path::Component::Normal(part) => {
                segments.push(part.to_os_string());
                normal_depth += 1;
            }
        }
    }
    if segments.is_empty() {
        return Vec::new();
    }

    let Some(safe_base) = resolve_safe_local_path_no_unc(&base, 8) else {
        return Vec::new();
    };
    let mut candidates = vec![safe_base];
    let last_idx = segments.len() - 1;

    for (idx, seg) in segments.iter().enumerate() {
        let is_last = idx == last_idx;
        let Some(seg_str) = seg.to_str() else {
            return Vec::new();
        };
        let is_glob = seg_str.contains('*') || seg_str.contains('?');
        let mut next_candidates = Vec::new();

        for dir in &candidates {
            if !is_glob {
                let candidate = dir.join(seg);
                let Some(safe_cand) = resolve_safe_local_path_no_unc(&candidate, 8) else {
                    continue;
                };
                if (is_last && safe_cand.is_file()) || (!is_last && safe_cand.is_dir()) {
                    next_candidates.push(safe_cand);
                }
            } else {
                let Ok(read_dir) = fs::read_dir(dir) else {
                    continue;
                };
                let mut entries: Vec<_> = read_dir.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    let name = entry.file_name();
                    let Some(name_str) = name.to_str() else {
                        continue;
                    };
                    if !glob_match_simple(seg_str, name_str, cfg!(windows)) {
                        continue;
                    }
                    let Some(safe_path) = resolve_safe_local_path_no_unc(&entry.path(), 8) else {
                        continue;
                    };
                    if (is_last && safe_path.is_file()) || (!is_last && safe_path.is_dir()) {
                        next_candidates.push(safe_path);
                        if next_candidates.len() >= MAX_INCLUDE_FILES {
                            break;
                        }
                    }
                }
            }
            if next_candidates.len() >= MAX_INCLUDE_FILES {
                break;
            }
        }

        candidates = next_candidates;
        if candidates.is_empty() {
            return Vec::new();
        }
    }

    candidates.sort();
    candidates.dedup();
    candidates.truncate(MAX_INCLUDE_FILES);
    candidates
}

struct IncludeWalkCtx<'a> {
    ssh_dir: &'a Path,
    home_dir: Option<&'a Path>,
    active_stack: HashSet<PathBuf>,
    remaining_files: usize,
    out_blocks: Vec<HostBlock>,
}

fn collect_config_blocks(
    file_path: &Path,
    depth: usize,
    enclosing_scopes: &[Vec<String>],
    ctx: &mut IncludeWalkCtx<'_>,
) {
    if depth > MAX_INCLUDE_DEPTH || ctx.remaining_files == 0 {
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
    if !ctx.active_stack.insert(canonical.clone()) {
        return;
    }
    ctx.remaining_files = ctx.remaining_files.saturating_sub(1);

    if let Ok(content) = fs::read_to_string(&safe_file) {
        let source_label = file_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_str.to_string());
        let items = parse_raw_ssh_config(&content, &source_label);

        for item in items {
            match item {
                ConfigItem::Block(mut block) => {
                    if !enclosing_scopes.is_empty() {
                        let mut merged = enclosing_scopes.to_vec();
                        merged.extend(block.scope_patterns);
                        block.scope_patterns = merged;
                    }
                    ctx.out_blocks.push(block);
                }
                ConfigItem::Include {
                    pattern,
                    enclosing_patterns,
                } => {
                    let mut next_scopes = enclosing_scopes.to_vec();
                    if let Some(pats) = enclosing_patterns {
                        next_scopes.push(pats);
                    }
                    for inc_path in expand_include_paths(&pattern, ctx.ssh_dir, ctx.home_dir) {
                        collect_config_blocks(&inc_path, depth + 1, &next_scopes, ctx);
                    }
                }
            }
        }
    }

    ctx.active_stack.remove(&canonical);
}

pub fn load_ssh_config_from_dir(ssh_dir: &Path) -> Vec<SshConfigEntry> {
    let config_file = ssh_dir.join("config");
    if !config_file.is_file() {
        return Vec::new();
    }
    let mut ctx = IncludeWalkCtx {
        ssh_dir,
        home_dir: ssh_dir.parent(),
        active_stack: HashSet::new(),
        remaining_files: MAX_INCLUDE_FILES,
        out_blocks: Vec::new(),
    };
    collect_config_blocks(&config_file, 0, &[], &mut ctx);
    finalize_entries(&ctx.out_blocks)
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
    if spec.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(AppError::InvalidInput("附加参数 -o 包含非法控制字符".to_string()));
    }
    let key = extract_ssh_option_key(spec).to_ascii_lowercase();
    if key.is_empty() || !ALLOWED_SSH_OPTIONS.contains(&key.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "附加参数不允许使用 SSH 选项：{key}"
        )));
    }
    Ok(())
}

fn validate_bind_address(addr: &str, label: &str) -> AppResult<()> {
    if addr.is_empty() || addr == "*" {
        return Ok(());
    }
    validate_ssh_host_addr(addr, label)?;
    Ok(())
}

fn split_colon_tokens_bracket_aware(spec: &str) -> AppResult<Vec<String>> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_brackets = false;
    for ch in spec.chars() {
        match ch {
            '[' if !in_brackets && cur.is_empty() => {
                in_brackets = true;
                cur.push(ch);
            }
            ']' if in_brackets => {
                in_brackets = false;
                cur.push(ch);
            }
            ':' if !in_brackets => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if in_brackets {
        return Err(AppError::InvalidInput(format!("转发规则括号未闭合：{spec}")));
    }
    parts.push(cur);
    Ok(parts)
}

fn validate_ssh_dynamic_forward(spec: &str) -> AppResult<()> {
    if spec.bytes().any(|b| b < 0x20 || b == 0x7f)
        || spec.chars().any(char::is_whitespace)
        || spec.contains('%')
    {
        return Err(AppError::InvalidInput(format!("无效的 -D 转发参数：{spec}")));
    }
    let parts = split_colon_tokens_bracket_aware(spec)?;
    match parts.as_slice() {
        [port] => {
            validate_ssh_port_str(port, "-D 端口")?;
            Ok(())
        }
        [bind_addr, port] => {
            validate_bind_address(bind_addr, "-D 绑定地址")?;
            validate_ssh_port_str(port, "-D 端口")?;
            Ok(())
        }
        _ => Err(AppError::InvalidInput(format!("无效的 -D 转发参数：{spec}"))),
    }
}

fn validate_ssh_tcp_forward(spec: &str, allow_zero_bind_port: bool) -> AppResult<()> {
    if spec.bytes().any(|b| b < 0x20 || b == 0x7f)
        || spec.chars().any(char::is_whitespace)
        || spec.contains('%')
        || spec.contains('/')
        || spec.contains('\\')
    {
        return Err(AppError::InvalidInput(format!("无效的端口转发参数：{spec}")));
    }
    let parts = split_colon_tokens_bracket_aware(spec)?;
    let (bind_addr, bind_port, host, host_port) = match parts.as_slice() {
        [bp, h, hp] => (None, bp.as_str(), h.as_str(), hp.as_str()),
        [ba, bp, h, hp] => (Some(ba.as_str()), bp.as_str(), h.as_str(), hp.as_str()),
        _ => {
            return Err(AppError::InvalidInput(format!(
                "无效的端口转发参数（仅支持 TCP 转发）：{spec}"
            )));
        }
    };
    if let Some(ba) = bind_addr {
        validate_bind_address(ba, "转发绑定地址")?;
    }
    if allow_zero_bind_port && bind_port == "0" {
        // Remote forward `-R 0:host:port` requests dynamic port allocation.
    } else {
        validate_ssh_port_str(bind_port, "转发源端口")?;
    }
    validate_ssh_host_addr(host, "转发目标主机")?;
    validate_ssh_port_str(host_port, "转发目标端口")?;
    Ok(())
}

fn validate_ssh_stdio_forward(spec: &str) -> AppResult<()> {
    if spec.bytes().any(|b| b < 0x20 || b == 0x7f)
        || spec.chars().any(char::is_whitespace)
        || spec.contains('%')
    {
        return Err(AppError::InvalidInput(format!("无效的 -W 转发参数：{spec}")));
    }
    let parts = split_colon_tokens_bracket_aware(spec)?;
    match parts.as_slice() {
        [host, port] => {
            validate_ssh_host_addr(host, "-W 目标主机")?;
            validate_ssh_port_str(port, "-W 目标端口")?;
            Ok(())
        }
        _ => Err(AppError::InvalidInput(format!("无效的 -W 转发参数：{spec}"))),
    }
}

fn validate_ssh_algo_list(spec: &str, label: &str) -> AppResult<()> {
    if spec.is_empty()
        || spec.bytes().any(|b| b < 0x20 || b == 0x7f)
        || spec.chars().any(char::is_whitespace)
        || spec.contains('%')
    {
        return Err(AppError::InvalidInput(format!("无效的 {label} 参数：{spec}")));
    }
    for token in spec.split(',') {
        if token.is_empty()
            || token.starts_with('-')
            || !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '+' | '-'))
        {
            return Err(AppError::InvalidInput(format!("无效的 {label} 参数：{spec}")));
        }
    }
    Ok(())
}

fn validate_ssh_escape_char(spec: &str) -> AppResult<()> {
    if spec == "none" {
        return Ok(());
    }
    let bytes = spec.as_bytes();
    if bytes.len() == 1 && (0x21..=0x7e).contains(&bytes[0]) {
        return Ok(());
    }
    if bytes.len() == 2 && bytes[0] == b'^' && (0x21..=0x7e).contains(&bytes[1]) {
        return Ok(());
    }
    Err(AppError::InvalidInput(format!("无效的 -e 转义字符：{spec}")))
}

fn validate_ssh_tunnel_arg(spec: &str) -> AppResult<()> {
    let valid_tun = |s: &str| {
        s == "any"
            || (!s.is_empty()
                && s.len() <= 3
                && s.bytes().all(|b| b.is_ascii_digit()))
    };
    let parts: Vec<&str> = spec.split(':').collect();
    match parts.as_slice() {
        [local] if valid_tun(local) => Ok(()),
        [local, remote] if valid_tun(local) && valid_tun(remote) => Ok(()),
        _ => Err(AppError::InvalidInput(format!("无效的 -w 隧道参数：{spec}"))),
    }
}

/// `getopt`-aware validator for user-provided SSH `extra_args`:
/// - Walks bundled short flags character-by-character (blocks `-voProxyCommand=...`, `-4o...`, `-vF...`).
/// - Tracks option-argument consumption so `-l -- -oProxyCommand=...` cannot prematurely end validation.
/// - Blocks `--`, positional arguments, `-F`, `-I`, `-E`, `-S`, and any `-o` key outside `ALLOWED_SSH_OPTIONS`.
/// - Strictly validates every flag in `SAFE_SHORT_FLAGS_WITH_ARG` with no catch-all branch.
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
                    validate_ssh_proxy_jump(&value, "跳板机")?;
                }
                'l' => {
                    validate_ssh_user(&value, "用户名")?;
                }
                'p' => {
                    validate_ssh_port_str(&value, "端口")?;
                }
                'D' => validate_ssh_dynamic_forward(&value)?,
                'L' => validate_ssh_tcp_forward(&value, false)?,
                'R' => validate_ssh_tcp_forward(&value, true)?,
                'W' => validate_ssh_stdio_forward(&value)?,
                'b' | 'B' => {
                    validate_ssh_host_addr(&value, "绑定地址/网卡")?;
                }
                'c' | 'm' => validate_ssh_algo_list(&value, &format!("-{flag}"))?,
                'e' => validate_ssh_escape_char(&value)?,
                'O' => {
                    if !matches!(value.as_str(), "check" | "forward" | "cancel" | "exit" | "stop") {
                        return Err(AppError::InvalidInput(format!(
                            "无效的 -O 控制命令：{value}"
                        )));
                    }
                }
                'Q' => {
                    if value.is_empty()
                        || !value
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
                    {
                        return Err(AppError::InvalidInput(format!("无效的 -Q 查询项：{value}")));
                    }
                }
                'w' => validate_ssh_tunnel_arg(&value)?,
                _ => {
                    return Err(AppError::InvalidInput(format!(
                        "附加参数不允许使用选项：-{flag}"
                    )));
                }
            }
            break;
        }
        i += 1;
    }
    Ok(())
}

pub fn build_ssh_launch_details(
    target: &SshConnectTarget,
    store: &SshHostsStore,
    ssh_bin: &Path,
) -> AppResult<SshLaunchDetails> {
    let command = ssh_bin.to_string_lossy().into_owned();
    let mut args: Vec<String> = Vec::new();
    let mut saved_id: Option<i64> = None;
    let mut target_host: Option<String> = None;
    let mut has_proxy_jump = false;
    let mut has_password = false;
    let display_name: String;

    match target {
        SshConnectTarget::Saved { id } => {
            let record = store
                .get(*id)?
                .ok_or_else(|| AppError::NotFound(format!("找不到 SSH 主机记录: {id}")))?;
            let host = validate_ssh_host_addr(&record.host, "主机地址")?;
            if record.port == 0 {
                return Err(AppError::InvalidInput("端口必须在 1–65535 之间".to_string()));
            }
            // Always pass explicit -p (including 22) so ~/.ssh/config Port cannot override it.
            args.push("-p".to_string());
            args.push(record.port.to_string());
            if let Some(ref key_path) = record.identity_file {
                let safe_key = validate_safe_local_path(key_path)?;
                args.push("-i".to_string());
                args.push(safe_key.to_string());
            }
            if let Some(ref jump) = record.proxy_jump {
                let safe_jump = validate_ssh_proxy_jump(jump, "跳板机")?;
                args.push("-J".to_string());
                args.push(safe_jump);
                has_proxy_jump = true;
            }
            if let Some(ref extra) = record.extra_args {
                let extra_tokens = split_extra_args(extra)?;
                if extra_tokens.iter().any(|t| t == "-J" || t.starts_with("-J")) {
                    has_proxy_jump = true;
                }
                args.extend(extra_tokens);
            }
            target_host = Some(host.clone());
            has_password = record.has_password;
            let destination = if let Some(ref user) = record.user {
                let safe_user = validate_ssh_user(user, "用户名")?;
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
            let safe_alias = validate_ssh_alias(alias, "SSH 别名")?;
            args.push("--".to_string());
            args.push(safe_alias.clone());
            display_name = format!("ssh:{safe_alias}");
        }
        SshConnectTarget::Quick { host, port, user } => {
            let safe_host = validate_ssh_host_addr(host, "主机地址")?;
            if let Some(p) = port {
                if *p == 0 {
                    return Err(AppError::InvalidInput("端口必须在 1–65535 之间".to_string()));
                }
                args.push("-p".to_string());
                args.push(p.to_string());
            }
            target_host = Some(safe_host.clone());
            let destination = if let Some(u) = user.as_deref().filter(|s| !s.trim().is_empty()) {
                let safe_user = validate_ssh_user(u, "用户名")?;
                format!("{safe_user}@{safe_host}")
            } else {
                safe_host.clone()
            };
            args.push("--".to_string());
            args.push(destination);
            display_name = format!("ssh:{safe_host}");
        }
    }

    Ok(SshLaunchDetails {
        profile: ShellProfile {
            name: display_name,
            command,
            args,
            shell_integration: false,
        },
        saved_id,
        target_host,
        has_proxy_jump,
        has_password,
    })
}

pub fn build_ssh_launch_profile(
    target: &SshConnectTarget,
    store: &SshHostsStore,
    ssh_bin: &Path,
) -> AppResult<(ShellProfile, Option<i64>)> {
    let details = build_ssh_launch_details(target, store, ssh_bin)?;
    Ok((details.profile, details.saved_id))
}

fn is_reserved_ssh_key_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".pub")
        || matches!(
            lower.as_str(),
            "config"
                | "known_hosts"
                | "known_hosts.old"
                | "authorized_keys"
                | "authorized_keys2"
                | "rc"
                | "environment"
        )
    {
        return true;
    }
    let stem = lower.split('.').next().unwrap_or(&lower);
    matches!(
        stem,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

pub fn validate_ssh_key_filename(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("密钥文件名不能为空".to_string()));
    }
    if trimmed.len() > MAX_KEY_FILENAME_LEN {
        return Err(AppError::InvalidInput(format!(
            "密钥文件名过长（最多 {MAX_KEY_FILENAME_LEN} 字符）"
        )));
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(AppError::InvalidInput("密钥文件名包含非法控制字符".to_string()));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err(AppError::InvalidInput(
            "密钥文件名不能包含路径分隔符或 '..'".to_string(),
        ));
    }
    if trimmed.starts_with('.') || trimmed.starts_with('-') {
        return Err(AppError::InvalidInput(
            "密钥文件名不能以 '.' 或 '-' 开头".to_string(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(AppError::InvalidInput(
            "密钥文件名仅支持字母、数字、'.'、'_' 和 '-'".to_string(),
        ));
    }
    if is_reserved_ssh_key_filename(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "不允许使用保留文件名或公钥后缀：{trimmed}"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn validate_and_normalize_private_key(content: &str) -> AppResult<String> {
    if content.len() > MAX_SSH_KEY_BYTES {
        return Err(AppError::InvalidInput(
            "私钥文件过大（最大支持 128 KB）".to_string(),
        ));
    }
    if content.bytes().any(|b| b == 0) {
        return Err(AppError::InvalidInput("私钥内容包含非法二进制空字节".to_string()));
    }

    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("私钥内容不能为空".to_string()));
    }

    if trimmed.starts_with("ssh-rsa ")
        || trimmed.starts_with("ssh-ed25519 ")
        || trimmed.starts_with("ecdsa-sha2-")
        || trimmed.starts_with("sk-ssh-")
        || trimmed.starts_with("sk-ecdsa-")
        || trimmed.contains("-----BEGIN PUBLIC KEY-----")
        || trimmed.contains("-----BEGIN SSH2 PUBLIC KEY-----")
    {
        return Err(AppError::InvalidInput(
            "检测到这是公钥文件，请上传私钥文件（例如 id_ed25519 或 *.pem）".to_string(),
        ));
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    let mut begin_idx: Option<usize> = None;
    let mut begin_label = String::new();
    for (idx, line) in lines.iter().enumerate() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("-----BEGIN ") {
            if let Some(label) = rest.strip_suffix("-----") {
                let valid_label = (label == "PRIVATE KEY" || label.ends_with(" PRIVATE KEY"))
                    && label
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ' || c == '-');
                if valid_label {
                    begin_idx = Some(idx);
                    begin_label = label.to_string();
                    break;
                }
            }
        }
    }

    let Some(start) = begin_idx else {
        return Err(AppError::InvalidInput(
            "未识别到有效的 SSH 私钥头（需为 OpenSSH / PEM 格式，如 -----BEGIN OPENSSH PRIVATE KEY-----）"
                .to_string(),
        ));
    };

    let expected_end = format!("-----END {begin_label}-----");
    let end_idx = lines[start + 1..]
        .iter()
        .position(|line| line.trim() == expected_end)
        .map(|rel| start + 1 + rel);

    let Some(end) = end_idx else {
        return Err(AppError::InvalidInput(format!(
            "私钥内容不完整，缺少结束标记：{expected_end}"
        )));
    };

    let has_body = lines[start + 1..end]
        .iter()
        .any(|line| !line.trim().is_empty());
    if !has_body {
        return Err(AppError::InvalidInput("私钥正文内容为空".to_string()));
    }

    let mut out = String::with_capacity(trimmed.len() + 1);
    out.push_str(trimmed);
    out.push('\n');
    Ok(out)
}

fn suggest_non_conflicting_key_name(ssh_dir: &Path, clean_name: &str) -> String {
    let (stem, ext) = match clean_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (clean_name, None),
    };
    for n in 2..=999 {
        let candidate = match ext {
            Some(e) => format!("{stem}_{n}.{e}"),
            None => format!("{stem}_{n}"),
        };
        if fs::symlink_metadata(ssh_dir.join(&candidate)).is_err() {
            return candidate;
        }
    }
    format!("{stem}_{}", uuid::Uuid::new_v4().simple())
}

#[cfg(unix)]
fn set_unix_dir_mode_700(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(unix)]
fn write_key_file_atomic(dest: &Path, content: &str, overwrite: bool) -> AppResult<Option<String>> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let parent = dest
        .parent()
        .ok_or_else(|| AppError::InvalidInput("无效的私钥目标路径".to_string()))?;
    let tmp_name = format!(".zysecmd-key-{}.tmp", uuid::Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)?;
    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    drop(file);

    if !overwrite {
        if let Err(err) = fs::hard_link(&tmp_path, dest) {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::Io(err));
        }
        let _ = fs::remove_file(&tmp_path);
    } else if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    Ok(None)
}

#[cfg(windows)]
fn current_windows_user_sid() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let whoami = sys_root.join("System32").join("whoami.exe");
    let out = std::process::Command::new(whoami)
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let sid = text
        .trim()
        .rsplit(',')
        .next()?
        .trim()
        .trim_matches('"')
        .to_string();
    if sid.starts_with("S-1-") && sid.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S') {
        Some(sid)
    } else {
        None
    }
}

#[cfg(windows)]
fn harden_windows_key_permissions(path: &Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Some(sid) = current_windows_user_sid() else {
        return Some("已保存密钥，但未能获取当前用户 SID，请手动检查文件权限".to_string());
    };
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let icacls = sys_root.join("System32").join("icacls.exe");
    let user_grant = format!("*{sid}:F");
    let out = std::process::Command::new(icacls)
        .arg(path)
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:F",
            "*S-1-5-32-544:F",
            &user_grant,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) if o.status.success() => None,
        Ok(o) => {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Some(format!(
                "已保存密钥，但收紧 NTFS 权限未完全成功（{msg}），若 OpenSSH 提示权限过宽请手动调整"
            ))
        }
        Err(err) => Some(format!(
            "已保存密钥，但执行 icacls 失败（{err}），若 OpenSSH 提示权限过宽请手动调整"
        )),
    }
}

#[cfg(windows)]
fn write_key_file_atomic(dest: &Path, content: &str, overwrite: bool) -> AppResult<Option<String>> {
    use std::io::Write;

    let parent = dest
        .parent()
        .ok_or_else(|| AppError::InvalidInput("无效的私钥目标路径".to_string()))?;
    let tmp_name = format!(".zysecmd-key-{}.tmp", uuid::Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    drop(file);

    // Harden permissions before moving into place so the key is never exposed with open ACLs.
    let warn = harden_windows_key_permissions(&tmp_path);

    if overwrite && fs::symlink_metadata(dest).is_ok() {
        let meta = fs::symlink_metadata(dest)?;
        if meta.file_type().is_symlink() || meta.is_dir() {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::InvalidInput(
                "目标路径不是普通文件，拒绝覆盖".to_string(),
            ));
        }
        fs::remove_file(dest)?;
    }

    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::Io(err));
    }
    Ok(warn)
}

pub fn upload_ssh_key_to_dir(
    ssh_dir: &Path,
    file_name: &str,
    content: &str,
    overwrite: bool,
) -> AppResult<SshKeyUploadResult> {
    let clean_name = validate_ssh_key_filename(file_name)?;
    let normalized = validate_and_normalize_private_key(content)?;

    if !ssh_dir.exists() {
        fs::create_dir_all(ssh_dir)?;
        #[cfg(unix)]
        let _ = set_unix_dir_mode_700(ssh_dir);
    }

    let safe_dir = resolve_safe_local_path_no_unc(ssh_dir, 8)
        .ok_or_else(|| AppError::InvalidInput("~/.ssh 目录路径不安全或无法访问".to_string()))?;
    if !safe_dir.is_dir() {
        return Err(AppError::InvalidInput("~/.ssh 不是有效目录".to_string()));
    }

    let dest = safe_dir.join(&clean_name);
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.file_type().is_symlink() {
            return Err(AppError::InvalidInput(
                "目标文件是符号链接，出于安全考虑拒绝覆盖".to_string(),
            ));
        }
        if meta.is_dir() {
            return Err(AppError::InvalidInput(format!(
                "~/.ssh/{clean_name} 是目录，无法覆盖"
            )));
        }
        if !overwrite {
            let suggested = suggest_non_conflicting_key_name(&safe_dir, &clean_name);
            return Ok(SshKeyUploadResult {
                status: "exists".to_string(),
                path: format!("~/.ssh/{clean_name}"),
                file_name: clean_name,
                suggested_name: Some(suggested),
                permission_warning: None,
            });
        }
    }

    let permission_warning = write_key_file_atomic(&dest, &normalized, overwrite)?;
    Ok(SshKeyUploadResult {
        status: "saved".to_string(),
        path: format!("~/.ssh/{clean_name}"),
        file_name: clean_name,
        suggested_name: None,
        permission_warning,
    })
}

pub fn upload_ssh_key(
    file_name: &str,
    content: &str,
    overwrite: bool,
) -> AppResult<SshKeyUploadResult> {
    let ssh_dir = default_ssh_dir()
        .ok_or_else(|| AppError::NotFound("无法定位当前用户的 ~/.ssh 目录".to_string()))?;
    upload_ssh_key_to_dir(&ssh_dir, file_name, content, overwrite)
}

fn file_looks_like_private_key(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 256];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    let trimmed = head.trim_start();
    trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----")
}

pub fn list_ssh_keys_in_dir(ssh_dir: &Path) -> AppResult<Vec<String>> {
    if !ssh_dir.exists() {
        return Ok(Vec::new());
    }
    let Some(safe_dir) = resolve_safe_local_path_no_unc(ssh_dir, 8) else {
        return Ok(Vec::new());
    };
    let Ok(read_dir) = fs::read_dir(&safe_dir) else {
        return Ok(Vec::new());
    };

    let mut keys = Vec::new();
    for entry in read_dir.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if name.starts_with('.') || is_reserved_ssh_key_filename(name) {
            continue;
        }
        let Some(safe_path) = resolve_safe_local_path_no_unc(&entry.path(), 8) else {
            continue;
        };
        if !safe_path.is_file() {
            continue;
        }
        if file_looks_like_private_key(&safe_path) {
            keys.push(format!("~/.ssh/{name}"));
            if keys.len() >= MAX_SSH_KEY_FILES {
                break;
            }
        }
    }

    keys.sort();
    Ok(keys)
}

pub fn list_ssh_keys() -> AppResult<Vec<String>> {
    let Some(ssh_dir) = default_ssh_dir() else {
        return Ok(Vec::new());
    };
    list_ssh_keys_in_dir(&ssh_dir)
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
    let ssh_keys = ssh_dir
        .as_deref()
        .and_then(|d| list_ssh_keys_in_dir(d).ok())
        .unwrap_or_default();
    let ssh_bin = resolve_ssh_binary();

    Ok(SshOverview {
        saved,
        config_hosts,
        ssh_keys,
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
    fn load_ssh_config_handles_include_in_host_top_level_dag_and_bom() {
        let root = TempDir::new("zysecmd-ssh-adv");
        let ssh_dir = root.path.join(".ssh");
        fs::create_dir_all(&ssh_dir).unwrap();

        fs::write(
            ssh_dir.join("shared.conf"),
            "Port 2222\nUser shared_user\n",
        )
        .unwrap();
        fs::write(
            ssh_dir.join("config"),
            "\u{feff}IdentityFile ~/.ssh/global_key\n\n\
             Host prod\n  HostName 10.0.0.1\n  Include shared.conf\n  ProxyJump bastion\n\n\
             Host staging\n  HostName 10.0.0.2\n  Include shared.conf\n\n\
             Host other\n  HostName 10.0.0.3\n",
        )
        .unwrap();

        let entries = load_ssh_config_from_dir(&ssh_dir);
        let find = |alias: &str| entries.iter().find(|e| e.alias == alias).unwrap();

        let prod = find("prod");
        assert_eq!(prod.host_name.as_deref(), Some("10.0.0.1"));
        assert_eq!(prod.port, Some(2222));
        assert_eq!(prod.user.as_deref(), Some("shared_user"));
        assert_eq!(prod.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(prod.identity_file.as_deref(), Some("~/.ssh/global_key"));

        let staging = find("staging");
        assert_eq!(staging.port, Some(2222));
        assert_eq!(staging.user.as_deref(), Some("shared_user"));
        assert_eq!(staging.identity_file.as_deref(), Some("~/.ssh/global_key"));

        let other = find("other");
        assert_eq!(other.port, None);
        assert_eq!(other.user, None);
        assert_eq!(other.identity_file.as_deref(), Some("~/.ssh/global_key"));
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

        // Regression (#1): RCE payloads via -J / -l / -p / -L / -R / -D / -W
        for bad in [
            r#"-J %r -l "127.0.0.1 -oProxyCommand=calc.exe""#,
            "-J good,-oProxyCommand=calc",
            "-J u@-oProxyCommand=calc",
            "-J %h",
            r#"-l "user -oProxyCommand=calc""#,
            r#"-p "22 -oProxyCommand=calc""#,
            "-p 0",
            "-W %h:%p",
            r#"-L "8080:127.0.0.1:80 -oProxyCommand=calc""#,
            "-L /tmp/sock:127.0.0.1:80",
            "-L 0:127.0.0.1:80",
            "-D bad",
            "-D 0",
            "-w invalid:tun",
            "-O unknown",
            "-e ab",
            "-c aes;calc",
        ] {
            assert!(
                split_extra_args(bad).is_err(),
                "expected extra_args to be rejected: {bad}"
            );
        }

        for good in [
            "-J alice@jump1:2222,bob@[2001:db8::1]:22",
            "-L 127.0.0.1:8080:10.0.0.1:80",
            "-L [::1]:8080:[::1]:80",
            "-R 0:127.0.0.1:3000",
            "-D 1080",
            "-D 127.0.0.1:1080",
            "-W 10.0.0.1:22",
            "-l deploy",
            "-p 2222",
            "-c aes256-gcm@openssh.com,chacha20-poly1305@openssh.com",
            "-e ^A",
            "-e none",
            "-O check",
            "-Q cipher",
            "-w any:0",
        ] {
            assert!(
                split_extra_args(good).is_ok(),
                "expected extra_args to be accepted: {good}"
            );
        }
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
                has_password: false,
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

        // Regression (#20): explicit port 22 must emit -p 22; None omits -p.
        let saved_22 = store
            .upsert(SshHost {
                id: None,
                name: "DefaultPort".to_string(),
                host: "default.example.com".to_string(),
                port: 22,
                user: None,
                identity_file: None,
                proxy_jump: None,
                extra_args: None,
                group_name: None,
                tags: None,
                notes: None,
                last_connected_at: None,
                sort_order: 0,
                has_password: false,
            })
            .unwrap();
        let (saved_22_prof, _) = build_ssh_launch_profile(
            &SshConnectTarget::Saved {
                id: saved_22.id.unwrap(),
            },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(saved_22_prof.args, vec!["-p", "22", "--", "default.example.com"]);

        let (quick_22_prof, _) = build_ssh_launch_profile(
            &SshConnectTarget::Quick {
                host: "10.0.0.2".to_string(),
                port: Some(22),
                user: None,
            },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(quick_22_prof.args, vec!["-p", "22", "--", "10.0.0.2"]);

        let (quick_none_prof, _) = build_ssh_launch_profile(
            &SshConnectTarget::Quick {
                host: "10.0.0.2".to_string(),
                port: None,
                user: None,
            },
            &store,
            ssh_bin,
        )
        .unwrap();
        assert_eq!(quick_none_prof.args, vec!["--", "10.0.0.2"]);

        // Regression (#21): Host patterns are case-sensitive and '?' matches Unicode chars.
        assert!(!glob_match_simple("Prod", "prod", false));
        assert!(glob_match_simple("host-?", "host-中", false));
        assert!(!glob_match_simple("host-?", "host-中文", false));

        // Regression (#34): intermediate directory globbing in Include.
        let root = TempDir::new("zysecmd-ssh-glob");
        let ssh_dir = root.path.join(".ssh");
        let sub_a = ssh_dir.join("conf.d").join("team-a");
        let sub_b = ssh_dir.join("conf.d").join("team-b");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();
        fs::write(sub_a.join("config"), "Host box-a\n  HostName 10.1.0.1\n").unwrap();
        fs::write(sub_b.join("config"), "Host box-b\n  HostName 10.1.0.2\n").unwrap();
        fs::write(ssh_dir.join("config"), "Include conf.d/*/config\n").unwrap();
        let glob_entries = load_ssh_config_from_dir(&ssh_dir);
        let aliases: Vec<&str> = glob_entries.iter().map(|e| e.alias.as_str()).collect();
        assert_eq!(aliases, vec!["box-a", "box-b"]);
    }

    #[test]
    fn upload_and_list_ssh_keys_validates_normalizes_and_handles_conflicts() {
        let root = TempDir::new("zysecmd-ssh-keys");
        let ssh_dir = root.path.join(".ssh");
        let sample_key = "-----BEGIN OPENSSH PRIVATE KEY-----\r\nb3BlbnNzaC1rZXktdjE=\r\n-----END OPENSSH PRIVATE KEY-----";

        // Reject invalid filenames & public keys
        for bad_name in [
            "",
            "../evil",
            "a/b.pem",
            r"a\b.pem",
            ".hidden",
            "-flag",
            "config",
            "known_hosts",
            "authorized_keys",
            "id_ed25519.pub",
            "CON.pem",
            "bad name.pem",
        ] {
            assert!(
                upload_ssh_key_to_dir(&ssh_dir, bad_name, sample_key, false).is_err(),
                "expected bad filename to be rejected: {bad_name:?}"
            );
        }

        assert!(upload_ssh_key_to_dir(
            &ssh_dir,
            "pub_key",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMock user@host",
            false
        )
        .is_err());
        assert!(upload_ssh_key_to_dir(&ssh_dir, "garbage", "not a key", false).is_err());
        assert!(upload_ssh_key_to_dir(
            &ssh_dir,
            "unclosed",
            "-----BEGIN RSA PRIVATE KEY-----\nabc",
            false
        )
        .is_err());

        // First upload succeeds and normalizes CRLF -> LF + trailing newline.
        let res = upload_ssh_key_to_dir(&ssh_dir, "prod.pem", sample_key, false).unwrap();
        assert_eq!(res.status, "saved");
        assert_eq!(res.path, "~/.ssh/prod.pem");
        let disk = fs::read_to_string(ssh_dir.join("prod.pem")).unwrap();
        assert!(!disk.contains('\r'));
        assert!(disk.ends_with('\n'));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(ssh_dir.join("prod.pem")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Uploading same name without overwrite returns `exists` with suggested_name.
        let conflict = upload_ssh_key_to_dir(&ssh_dir, "prod.pem", sample_key, false).unwrap();
        assert_eq!(conflict.status, "exists");
        assert_eq!(conflict.suggested_name.as_deref(), Some("prod_2.pem"));

        // Overwrite replaces file cleanly.
        let key2 = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\n";
        let overwritten = upload_ssh_key_to_dir(&ssh_dir, "prod.pem", key2, true).unwrap();
        assert_eq!(overwritten.status, "saved");
        assert!(fs::read_to_string(ssh_dir.join("prod.pem")).unwrap().contains("RSA PRIVATE KEY"));

        // Non-key files in ~/.ssh/ are ignored by list_ssh_keys_in_dir.
        fs::write(ssh_dir.join("config"), "Host foo\n").unwrap();
        fs::write(ssh_dir.join("prod.pem.pub"), "ssh-ed25519 AAAA").unwrap();
        fs::write(ssh_dir.join("notes.txt"), "hello").unwrap();
        let listed = list_ssh_keys_in_dir(&ssh_dir).unwrap();
        assert_eq!(listed, vec!["~/.ssh/prod.pem"]);
    }
}
