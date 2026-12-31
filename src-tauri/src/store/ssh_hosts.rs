use crate::error::{AppError, AppResult};
use crate::fs_browse::validate_safe_local_path;
use crate::store::Db;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshHost {
    pub id: Option<i64>,
    pub name: String,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub proxy_jump: Option<String>,
    #[serde(default)]
    pub extra_args: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub tags: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub last_connected_at: Option<i64>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub has_password: bool,
}

#[derive(Clone)]
pub struct SshHostsStore {
    db: Db,
}

fn has_control_char(s: &str, allow_newlines: bool) -> bool {
    s.bytes().any(|b| {
        if allow_newlines && (b == b'\n' || b == b'\r') {
            return false;
        }
        b < 0x20 || b == 0x7f
    })
}

fn normalize_opt(value: Option<&str>, allow_newlines: bool, label: &str) -> AppResult<Option<String>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if has_control_char(raw, allow_newlines) {
        return Err(AppError::InvalidInput(format!("{label} 包含非法控制字符")));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

pub fn validate_ssh_token(value: &str, label: &str) -> AppResult<String> {
    if has_control_char(value, false) {
        return Err(AppError::InvalidInput(format!("{label} 包含非法控制字符")));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(format!("{label} 不能为空")));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(AppError::InvalidInput(format!("{label} 不能包含空白字符")));
    }
    if trimmed.starts_with('-') {
        return Err(AppError::InvalidInput(format!("{label} 不能以 '-' 开头")));
    }
    Ok(trimmed.to_string())
}

pub fn validate_ssh_port_str(value: &str, label: &str) -> AppResult<u16> {
    if has_control_char(value, false) {
        return Err(AppError::InvalidInput(format!("{label} 包含非法控制字符")));
    }
    if value.trim() != value || value.is_empty() {
        return Err(AppError::InvalidInput(format!("{label} 格式无效")));
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::InvalidInput(format!("{label} 必须是 1–65535 的数字")));
    }
    let port = value
        .parse::<u16>()
        .map_err(|_| AppError::InvalidInput(format!("{label} 必须在 1–65535 之间")))?;
    if port == 0 {
        return Err(AppError::InvalidInput(format!("{label} 必须在 1–65535 之间")));
    }
    Ok(port)
}

fn validate_ssh_simple_user(value: &str, label: &str) -> AppResult<String> {
    let trimmed = validate_ssh_token(value, label)?;
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
    {
        return Err(AppError::InvalidInput(format!(
            "{label} 包含不支持的字符：{trimmed}"
        )));
    }
    Ok(trimmed)
}

pub fn validate_ssh_user(value: &str, label: &str) -> AppResult<String> {
    let trimmed = validate_ssh_token(value, label)?;
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@'))
    {
        return Err(AppError::InvalidInput(format!(
            "{label} 包含不支持的字符：{trimmed}"
        )));
    }
    Ok(trimmed)
}

pub fn validate_ssh_alias(value: &str, label: &str) -> AppResult<String> {
    let trimmed = validate_ssh_token(value, label)?;
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(AppError::InvalidInput(format!(
            "{label} 包含不支持的字符：{trimmed}"
        )));
    }
    Ok(trimmed)
}

fn is_valid_ipv6_inner(inner: &str) -> bool {
    !inner.is_empty()
        && inner.contains(':')
        && inner
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
}

pub fn validate_ssh_host_addr(value: &str, label: &str) -> AppResult<String> {
    let trimmed = validate_ssh_token(value, label)?;
    if trimmed.contains('%') || trimmed.contains('@') {
        return Err(AppError::InvalidInput(format!(
            "{label} 不能包含 '%' 或 '@'"
        )));
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some(inner) = rest.strip_suffix(']') else {
            return Err(AppError::InvalidInput(format!("{label} IPv6 地址格式无效")));
        };
        if !is_valid_ipv6_inner(inner) {
            return Err(AppError::InvalidInput(format!("{label} IPv6 地址格式无效")));
        }
        return Ok(trimmed);
    }
    if trimmed.contains(':') {
        if is_valid_ipv6_inner(&trimmed) {
            return Ok(trimmed);
        }
        return Err(AppError::InvalidInput(format!("{label} IPv6 地址格式无效")));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(AppError::InvalidInput(format!(
            "{label} 包含不支持的字符：{trimmed}"
        )));
    }
    Ok(trimmed)
}

pub fn validate_ssh_proxy_jump(value: &str, label: &str) -> AppResult<String> {
    let trimmed = validate_ssh_token(value, label)?;
    if trimmed.contains('%') || trimmed.contains('"') || trimmed.contains('\'') {
        return Err(AppError::InvalidInput(format!(
            "{label} 包含不支持的字符"
        )));
    }
    let hops: Vec<&str> = trimmed.split(',').collect();
    if hops.is_empty() || hops.len() > 8 {
        return Err(AppError::InvalidInput(format!(
            "{label} 跳数必须在 1–8 之间"
        )));
    }
    for hop in hops {
        if hop.is_empty() {
            return Err(AppError::InvalidInput(format!("{label} 不能包含空的跳板节点")));
        }
        if hop.starts_with('-') {
            return Err(AppError::InvalidInput(format!("{label} 节点不能以 '-' 开头")));
        }
        let host_port = if let Some((user, rest)) = hop.split_once('@') {
            if rest.contains('@') || rest.is_empty() || rest.starts_with('-') {
                return Err(AppError::InvalidInput(format!("{label} 节点格式无效：{hop}")));
            }
            validate_ssh_simple_user(user, label)?;
            rest
        } else {
            hop
        };

        if let Some(after_open) = host_port.strip_prefix('[') {
            let Some((inner, suffix)) = after_open.split_once(']') else {
                return Err(AppError::InvalidInput(format!(
                    "{label} IPv6 节点格式无效：{hop}"
                )));
            };
            if !is_valid_ipv6_inner(inner) {
                return Err(AppError::InvalidInput(format!(
                    "{label} IPv6 节点格式无效：{hop}"
                )));
            }
            if !suffix.is_empty() {
                let Some(port_str) = suffix.strip_prefix(':') else {
                    return Err(AppError::InvalidInput(format!(
                        "{label} 节点端口格式无效：{hop}"
                    )));
                };
                validate_ssh_port_str(port_str, label)?;
            }
        } else if let Some((host, port_str)) = host_port.split_once(':') {
            if port_str.contains(':') || host.is_empty() || host.starts_with('-') {
                return Err(AppError::InvalidInput(format!(
                    "{label} 节点格式无效：{hop}"
                )));
            }
            if !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            {
                return Err(AppError::InvalidInput(format!(
                    "{label} 节点主机包含不支持的字符：{hop}"
                )));
            }
            validate_ssh_port_str(port_str, label)?;
        } else if !host_port
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(AppError::InvalidInput(format!(
                "{label} 节点主机包含不支持的字符：{hop}"
            )));
        }
    }
    Ok(trimmed)
}

pub fn validate_ssh_host(item: &SshHost) -> AppResult<SshHost> {
    if has_control_char(&item.name, false) {
        return Err(AppError::InvalidInput("主机名称包含非法控制字符".to_string()));
    }
    let name = item.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::InvalidInput("主机名称不能为空".to_string()));
    }

    let host = validate_ssh_host_addr(&item.host, "主机地址")?;
    if item.port == 0 {
        return Err(AppError::InvalidInput("端口必须在 1–65535 之间".to_string()));
    }

    let user = match normalize_opt(item.user.as_deref(), false, "用户名")? {
        Some(v) => Some(validate_ssh_user(&v, "用户名")?),
        None => None,
    };

    let identity_file = match normalize_opt(item.identity_file.as_deref(), false, "私钥路径")? {
        Some(v) => {
            validate_safe_local_path(&v)?;
            Some(v)
        }
        None => None,
    };

    let proxy_jump = match normalize_opt(item.proxy_jump.as_deref(), false, "跳板机")? {
        Some(v) => Some(validate_ssh_proxy_jump(&v, "跳板机")?),
        None => None,
    };

    let extra_args = normalize_opt(item.extra_args.as_deref(), false, "附加参数")?;
    if let Some(ref args) = extra_args {
        crate::ssh::split_extra_args(args)?;
    }

    let group_name = normalize_opt(item.group_name.as_deref(), false, "分组")?;
    let tags = normalize_opt(item.tags.as_deref(), false, "标签")?;
    let notes = normalize_opt(item.notes.as_deref(), true, "备注")?;

    Ok(SshHost {
        id: item.id,
        name,
        host,
        port: item.port,
        user,
        identity_file,
        proxy_jump,
        extra_args,
        group_name,
        tags,
        notes,
        last_connected_at: item.last_connected_at,
        sort_order: item.sort_order,
        has_password: item.has_password,
    })
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SshHost> {
    let port_raw: i64 = row.get(3)?;
    let port = u16::try_from(port_raw).unwrap_or(22).max(1);
    let has_pw_raw: i64 = row.get(13)?;
    Ok(SshHost {
        id: Some(row.get(0)?),
        name: row.get(1)?,
        host: row.get(2)?,
        port,
        user: row.get(4)?,
        identity_file: row.get(5)?,
        proxy_jump: row.get(6)?,
        extra_args: row.get(7)?,
        group_name: row.get(8)?,
        tags: row.get(9)?,
        notes: row.get(10)?,
        last_connected_at: row.get(11)?,
        sort_order: row.get(12)?,
        has_password: has_pw_raw != 0,
    })
}

impl SshHostsStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn list(&self) -> AppResult<Vec<SshHost>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, host, port, user, identity_file, proxy_jump, extra_args,
                            group_name, tags, notes, last_connected_at, sort_order, has_password
                     FROM ssh_hosts
                     ORDER BY sort_order ASC, COALESCE(last_connected_at, 0) DESC, id ASC",
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            let rows = stmt
                .query_map([], map_row)
                .map_err(|e| AppError::Db(e.to_string()))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| AppError::Db(e.to_string()))?);
            }
            Ok(out)
        })
    }

    pub fn get(&self, id: i64) -> AppResult<Option<SshHost>> {
        self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT id, name, host, port, user, identity_file, proxy_jump, extra_args,
                        group_name, tags, notes, last_connected_at, sort_order, has_password
                 FROM ssh_hosts
                 WHERE id = ?1",
                [id],
                map_row,
            )
            .optional()
            .map_err(|e| AppError::Db(e.to_string()))
        })
    }

    pub fn upsert(&self, item: SshHost) -> AppResult<SshHost> {
        let valid = validate_ssh_host(&item)?;
        self.db.with_conn(|conn| {
            if let Some(id) = valid.id {
                let changes = conn
                    .execute(
                        "UPDATE ssh_hosts
                         SET name = ?1, host = ?2, port = ?3, user = ?4,
                             identity_file = ?5, proxy_jump = ?6, extra_args = ?7,
                             group_name = ?8, tags = ?9, notes = ?10, sort_order = ?11
                         WHERE id = ?12",
                        rusqlite::params![
                            valid.name,
                            valid.host,
                            i64::from(valid.port),
                            valid.user,
                            valid.identity_file,
                            valid.proxy_jump,
                            valid.extra_args,
                            valid.group_name,
                            valid.tags,
                            valid.notes,
                            valid.sort_order,
                            id
                        ],
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                if changes == 0 {
                    return Err(AppError::NotFound(format!("ssh host not found: {id}")));
                }
                let (last_connected_at, has_pw_raw): (Option<i64>, i64) = conn
                    .query_row(
                        "SELECT last_connected_at, has_password FROM ssh_hosts WHERE id = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(|e| AppError::Db(e.to_string()))?;
                Ok(SshHost {
                    id: Some(id),
                    last_connected_at,
                    has_password: has_pw_raw != 0,
                    ..valid
                })
            } else {
                conn.execute(
                    "INSERT INTO ssh_hosts
                     (name, host, port, user, identity_file, proxy_jump, extra_args,
                      group_name, tags, notes, last_connected_at, sort_order, has_password)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0)",
                    rusqlite::params![
                        valid.name,
                        valid.host,
                        i64::from(valid.port),
                        valid.user,
                        valid.identity_file,
                        valid.proxy_jump,
                        valid.extra_args,
                        valid.group_name,
                        valid.tags,
                        valid.notes,
                        valid.last_connected_at,
                        valid.sort_order
                    ],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
                let id = conn.last_insert_rowid();
                Ok(SshHost {
                    id: Some(id),
                    has_password: false,
                    ..valid
                })
            }
        })
    }

    pub fn set_has_password(&self, id: i64, has_password: bool) -> AppResult<()> {
        self.db.with_conn(|conn| {
            let changes = conn
                .execute(
                    "UPDATE ssh_hosts SET has_password = ?1 WHERE id = ?2",
                    rusqlite::params![i64::from(has_password), id],
                )
                .map_err(|e| AppError::Db(e.to_string()))?;
            if changes == 0 {
                return Err(AppError::NotFound(format!("ssh host not found: {id}")));
            }
            Ok(())
        })
    }

    pub fn touch_connected(&self, id: i64, now_ms: i64) -> AppResult<()> {
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE ssh_hosts SET last_connected_at = ?1 WHERE id = ?2",
                rusqlite::params![now_ms, id],
            )
            .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }

    pub fn delete(&self, id: i64) -> AppResult<()> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM ssh_hosts WHERE id = ?1", [id])
                .map_err(|e| AppError::Db(e.to_string()))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_host(name: &str, host: &str) -> SshHost {
        SshHost {
            id: None,
            name: name.to_string(),
            host: host.to_string(),
            port: 22,
            user: Some("root".to_string()),
            identity_file: None,
            proxy_jump: None,
            extra_args: None,
            group_name: Some("prod".to_string()),
            tags: Some("web,linux".to_string()),
            notes: Some("line1\nline2".to_string()),
            last_connected_at: None,
            sort_order: 0,
            has_password: false,
        }
    }

    #[test]
    fn crud_ordering_and_touch_connected() {
        let store = SshHostsStore::new(Db::open_in_memory().unwrap());
        let a = store.upsert(sample_host("Alpha", "10.0.0.1")).unwrap();
        let mut b_in = sample_host("Beta", "10.0.0.2");
        b_in.sort_order = -1;
        let b = store.upsert(b_in).unwrap();
        let c = store.upsert(sample_host("Gamma", "10.0.0.3")).unwrap();

        store.touch_connected(c.id.unwrap(), 5000).unwrap();
        store.touch_connected(a.id.unwrap(), 1000).unwrap();

        let list = store.list().unwrap();
        assert_eq!(
            list.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            vec!["Beta", "Gamma", "Alpha"]
        );

        let mut updated = a;
        updated.name = "Alpha-2".to_string();
        updated.port = 2222;
        let saved = store.upsert(updated).unwrap();
        assert_eq!(saved.name, "Alpha-2");
        assert_eq!(saved.port, 2222);
        assert_eq!(saved.last_connected_at, Some(1000));

        assert_eq!(store.get(b.id.unwrap()).unwrap().unwrap().host, "10.0.0.2");
        store.delete(b.id.unwrap()).unwrap();
        assert!(store.get(b.id.unwrap()).unwrap().is_none());
    }

    #[test]
    fn rejects_option_injection_port_zero_unc_key_and_control_chars() {
        let mut bad_host = sample_host("Bad", "-oProxyCommand=calc");
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad", "10.0.0.1");
        bad_host.user = Some("-lroot".to_string());
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad", "10.0.0.1");
        bad_host.proxy_jump = Some("-oBad=1".to_string());
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad", "10.0.0.1");
        bad_host.port = 0;
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad", "10.0.0.1");
        bad_host.identity_file = Some(r"\\evil\share\id_ed25519".to_string());
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad\x1b", "10.0.0.1");
        assert!(validate_ssh_host(&bad_host).is_err());

        bad_host = sample_host("Bad", "10.0.0.1");
        bad_host.extra_args = Some("-L \"unclosed".to_string());
        assert!(validate_ssh_host(&bad_host).is_err());

        // Regression (#1): strict ProxyJump / user / host allowlists
        for bad_jump in [
            "%r",
            "%h",
            "good,-oProxyCommand=calc",
            "u@-oProxyCommand=calc",
            "good,,bastion",
            ",bastion",
            "jump:0",
            "jump:99999",
            "user@jump -oProxyCommand=calc",
            "a,b,c,d,e,f,g,h,i",
            "[::1]:bad",
        ] {
            let mut h = sample_host("Bad", "10.0.0.1");
            h.proxy_jump = Some(bad_jump.to_string());
            assert!(
                validate_ssh_host(&h).is_err(),
                "expected proxy_jump to be rejected: {bad_jump}"
            );
        }
        let mut ok_jump = sample_host("Ok", "10.0.0.1");
        ok_jump.proxy_jump = Some("alice@jump1:2222,bob@[2001:db8::1]:22".to_string());
        assert!(validate_ssh_host(&ok_jump).is_ok());
    }
}
