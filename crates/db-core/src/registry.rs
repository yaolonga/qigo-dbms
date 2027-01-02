use crate::{Driver, Profile, Result};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    net::{Ipv4Addr, Ipv6Addr},
    path::PathBuf,
};

/// Extension point for an OS keychain. No secret is part of the profile JSON.
pub trait SecretStore {
    fn get(&self, id: &str) -> Result<Option<String>>;
    /// Replace or clear one password. On error, leave the old value intact.
    fn set(&mut self, id: &str, password: Option<String>) -> Result<()>;
}

#[derive(Default)]
pub struct SessionSecrets(HashMap<String, String>);

impl SecretStore for SessionSecrets {
    fn get(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.get(id).cloned())
    }

    fn set(&mut self, id: &str, password: Option<String>) -> Result<()> {
        self.0.remove(id);
        if let Some(value) = password {
            self.0.insert(id.to_string(), value);
        }
        Ok(())
    }
}

const NETWORK_PORT_ERROR: &str = "网络连接端口必须是 1 到 65535 之间的整数";

// Decode named fields directly so duplicate keys cannot silently overwrite each
// other. Check driver and port separately to report the field without its value.
#[derive(Deserialize)]
struct StoredProfile {
    id: String,
    name: String,
    #[serde(default)]
    driver: Value,
    host: String,
    #[serde(default)]
    port: Value,
    user: String,
    database: String,
    tls: bool,
    #[serde(default)]
    db_index: u32,
    #[serde(default)]
    redis: crate::RedisMode,
    #[serde(default, rename = "authSource", alias = "auth_source")]
    auth_source: String,
    #[serde(default)]
    timeout_ms: u32,
    #[serde(flatten)]
    extra: HashMap<String, IgnoredAny>,
}

impl StoredProfile {
    fn into_profile(self) -> Result<Profile> {
        if self
            .extra
            .keys()
            .any(|key| key.trim().eq_ignore_ascii_case("password"))
        {
            return Err("连接文件格式错误，不能存储密码字段".into());
        }
        let driver = match self.driver {
            Value::String(_) => serde_json::from_value(self.driver).ok(),
            _ => None,
        }
        .ok_or("未知连接驱动，仅支持 mysql、postgres、sqlite、redis 和 mongodb")?;
        let port = self
            .port
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or(match driver {
                Driver::Sqlite => "SQLite 端口字段必须是 0 到 65535 之间的整数",
                _ => NETWORK_PORT_ERROR,
            })?;
        let profile = Profile {
            id: self.id,
            name: self.name,
            driver,
            host: self.host,
            port,
            user: self.user,
            database: self.database,
            tls: self.tls,
            db_index: self.db_index,
            redis: self.redis,
            auth_source: self.auth_source,
            timeout_ms: self.timeout_ms,
        };
        validate_profile(&profile)?;
        Ok(profile)
    }
}

fn validate_profile(profile: &Profile) -> Result<()> {
    if profile.driver != Driver::Sqlite && profile.port == 0 {
        return Err(NETWORK_PORT_ERROR.into());
    }
    profile.validate()?;
    if profile.driver != Driver::Sqlite && !is_single_host(&profile.host) {
        return Err("主机仅填写单个地址，端口请单独填写".into());
    }
    Ok(())
}

// Profile::validate already rejects empty hosts, '/' and '@'. Reject pasted
// connection strings without resolving names or rewriting the endpoint.
pub(crate) fn is_single_host(host: &str) -> bool {
    if host.contains(['\\', '?', '#', ',', ';', '='])
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    if !host.contains([':', '[', ']']) {
        // Keep absolute names (one trailing dot) and local aliases. Only
        // interpret four purely decimal labels as an IPv4 address.
        let name = host.strip_suffix('.').unwrap_or(host);
        if name.contains('%') || name.split('.').any(str::is_empty) {
            return false;
        }
        let dotted_quad = name.split('.').count() == 4
            && name.bytes().all(|b| b == b'.' || b.is_ascii_digit());
        return !dotted_quad || name.parse::<Ipv4Addr>().is_ok();
    }
    // Colons belong to an IPv6 literal, never a separate port.
    let address = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let address = match address.split_once('%') {
        Some((ip, zone)) if !zone.is_empty() && !zone.contains(['%', ':', '[', ']']) => ip,
        Some(_) => return false,
        None => address,
    };
    address.parse::<Ipv6Addr>().is_ok()
}

fn decode_profiles(data: &[u8]) -> Result<Vec<Profile>> {
    let entries: Vec<StoredProfile> = serde_json::from_slice(data).map_err(|e| {
        // Serde errors can include arbitrary input, including misplaced secrets.
        format!("连接文件格式错误（第 {} 行，第 {} 列）", e.line(), e.column())
    })?;
    let profiles = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            entry
                .into_profile()
                .map_err(|e| format!("第 {} 个连接：{e}", index + 1))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut ids = HashSet::with_capacity(profiles.len());
    for (index, profile) in profiles.iter().enumerate() {
        if !ids.insert(&profile.id) {
            return Err(format!("第 {} 个连接的 ID 重复", index + 1));
        }
    }
    Ok(profiles)
}

/// IDs are unique and case-sensitive. Display names may repeat.
/// Share one instance behind a mutex for concurrent edits to the same file.
/// Hosts managing MCP grants must revoke them on edits (including password
/// changes) and deletions. Passwords are invisible to profile comparisons.
pub struct Registry<S = SessionSecrets> {
    path: PathBuf,
    profiles: Vec<Profile>,
    secrets: S,
    // A failed rollback may leave a replacement password for the wrong host.
    blocked_secrets: HashSet<String>,
}

impl Profile {
    pub fn same_account(&self, other: &Self) -> bool {
        self.driver == other.driver
            && self.redis == other.redis
            && self.host == other.host
            && self.port == other.port
            && self.user == other.user
            && self.tls == other.tls
            && (self.driver != Driver::Mongodb || self.mongo_auth_source() == other.mongo_auth_source())
    }
}

impl<S: SecretStore> Registry<S> {
    pub fn open(path: PathBuf, secrets: S) -> Result<Self> {
        let profiles = match fs::read(&path) {
            Ok(data) => decode_profiles(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            path,
            profiles,
            secrets,
            blocked_secrets: HashSet::new(),
        })
    }

    pub fn list(&self) -> &[Profile] {
        &self.profiles
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.profiles.iter().position(|p| p.id == id)
    }

    pub fn resolve(&self, id: &str) -> Result<(Profile, Option<String>)> {
        let index = self.position(id).ok_or("连接不存在")?;
        if self.blocked_secrets.contains(id) {
            return Err("密码恢复失败，请重新设置或清空密码".into());
        }
        let password = self.secrets.get(id).map_err(|_| "读取连接密码失败")?;
        Ok((self.profiles[index].clone(), password))
    }

    fn restore_secret(&mut self, id: &str, previous: Option<String>, cause: &str) -> Result<()> {
        if self.secrets.set(id, previous).is_err() {
            self.blocked_secrets.insert(id.to_owned());
            return Err(format!("{cause}，密码恢复失败，请重新设置或清空密码"));
        }
        Ok(())
    }

    // No change keeps the password. A change with no value clears it.
    fn persist(&mut self, next: Vec<Profile>, change: Option<(&str, Option<String>)>) -> Result<()> {
        let dir = self.path.parent().ok_or("无效的连接文件路径")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut tmp, &next).map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;

        // Stage the file first. Never publish a changed endpoint if the store
        // refused to drop the old password. Undo the change if the rename fails.
        let undo = if let Some((id, password)) = change {
            let previous = self.secrets.get(id).map_err(|_| "读取连接密码失败")?;
            if self.secrets.set(id, password).is_err() {
                // A store may report an error after applying the write. Avoid
                // another write if we can confirm the previous value is intact.
                if !matches!(self.secrets.get(id), Ok(current) if current == previous) {
                    self.restore_secret(id, previous, "保存连接密码失败")?;
                }
                return Err("保存连接密码失败".into());
            }
            Some((id, previous))
        } else {
            None
        };
        if let Err(error) = tmp.persist(&self.path) {
            if let Some((id, previous)) = undo {
                self.restore_secret(id, previous, "连接文件写入失败")?;
            }
            return Err(error.to_string());
        }
        if let Some((id, _)) = undo {
            self.blocked_secrets.remove(id);
        }
        self.profiles = next;
        Ok(())
    }

    /// Append a new ID or replace the matching profile in place.
    /// An omitted password is retained only for the same endpoint and account.
    /// An explicit empty password clears the stored one.
    pub fn save(&mut self, profile: Profile, password: Option<String>) -> Result<()> {
        let index = self.position(&profile.id);
        self.write_profile(index, profile, password)
    }

    /// Like [Self::save], but never recreate a deleted connection from a stale edit.
    pub fn update(&mut self, profile: Profile, password: Option<String>) -> Result<()> {
        let index = self.position(&profile.id).ok_or("连接不存在")?;
        self.write_profile(Some(index), profile, password)
    }

    fn write_profile(
        &mut self,
        index: Option<usize>,
        profile: Profile,
        password: Option<String>,
    ) -> Result<()> {
        validate_profile(&profile)?;
        let keep = password.is_none()
            && index.is_some_and(|i| self.profiles[i].same_account(&profile));
        let id = profile.id.clone();
        let mut next = self.profiles.clone();
        match index {
            Some(i) => next[i] = profile,
            None => next.push(profile),
        }
        let change = (!keep).then_some((id.as_str(), password.filter(|s| !s.is_empty())));
        self.persist(next, change)
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let index = self.position(id).ok_or("连接不存在")?;
        let mut next = self.profiles.clone();
        next.remove(index);
        self.persist(next, Some((id, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_session_only_and_endpoint_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app/connections.json");
        let open = || Registry::open(path.clone(), SessionSecrets::default()).unwrap();
        let mut registry = open();
        let mut p = Profile {
            id: "1".into(),
            name: "测试".into(),
            driver: crate::Driver::Mysql,
            host: "localhost".into(),
            port: 3306,
            user: "test".into(),
            database: "".into(),
            tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        };
        registry
            .save(p.clone(), Some("仅内存占位文本".into()))
            .unwrap();
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.contains("password") && !json.contains("占位"));
        assert!(open().resolve("1").unwrap().1.is_none());
        p.name = "新名称".into();
        registry.save(p.clone(), None).unwrap();
        assert!(registry.resolve("1").unwrap().1.is_some());
        assert_eq!(open().list(), &[p.clone()]);
        p.host = "other".into();
        registry.save(p, None).unwrap();
        assert!(registry.resolve("1").unwrap().1.is_none());
        registry.delete("1").unwrap();
        assert!(open().list().is_empty());
    }

    #[test]
    fn corrupt_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        fs::write(&path, "{").unwrap();
        assert!(Registry::open(path.clone(), SessionSecrets::default()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "{");
    }
}
