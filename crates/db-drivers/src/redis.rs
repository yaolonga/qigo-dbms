mod monitor;
mod routing;
use db_core::{
    dangerous_redis_command, parse_redis_command, redis_endpoint, RedisCursor, RedisKey,
    RedisKeyPage, RedisMode, RedisReply, RedisTopology, RedisValue, Result, SlotMap,
};
use redis::{cmd, Connection, RedisConnectionInfo, Value};
use std::collections::HashMap;
use std::time::Duration;

const DEFAULT_TIMEOUT_MS: u32 = 8_000;
const MAX_TIMEOUT_MS: u32 = 120_000;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_PAGE: u32 = 200;

pub struct Redis {
    connections: HashMap<String, Connection>,
    primary: String,
    mode: RedisMode,
    slots: SlotMap,
    auth: RedisConnectionInfo,
    tls: bool,
    timeout: Duration,
    db_index: u32,
}

impl Redis {
    pub fn open(
        profile: &db_core::Profile,
        password: Option<&str>,
        database: &str,
    ) -> Result<Self> {
        let db = if database.trim().is_empty() {
            profile.db_index
        } else {
            database
                .parse::<u32>()
                .map_err(|_| "Redis 数据库索引必须是非负整数".to_owned())?
        };
        profile.redis.validate(db)?;
        let timeout_ms = if profile.timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            profile.timeout_ms
        };
        if timeout_ms > MAX_TIMEOUT_MS {
            return Err("Redis 超时不能超过 120000 毫秒".into());
        }
        Ok(Self {
            connections: HashMap::new(),
            primary: redis_endpoint(&profile.host, profile.port),
            mode: profile.redis.clone(),
            slots: SlotMap::default(),
            auth: RedisConnectionInfo {
                username: (!profile.user.trim().is_empty()).then(|| profile.user.clone()),
                password: password.filter(|p| !p.is_empty()).map(str::to_owned),
                ..Default::default()
            },
            tls: profile.tls,
            timeout: Duration::from_millis(u64::from(timeout_ms)),
            db_index: db,
        })
    }

    // SCAN batches are grouped by primary. Fetch type and TTL in one round
    // trip per batch. During resharding retry only read-only metadata via
    // the normal slot router so ASKING is paired with exactly one request.
    fn key_metadata(&mut self, keys: &[(String, String)]) -> Result<Vec<RedisKey>> {
        let mut rows = Vec::with_capacity(keys.len());
        for group in keys.chunk_by(|a, b| a.1 == b.1) {
            let node = &group[0].1;
            for batch in group.chunks(MAX_PAGE as usize) {
                let mut pipe = redis::pipe();
                for (key, _) in batch {
                    pipe.cmd("TYPE").arg(key).cmd("PTTL").arg(key);
                }
                let reply = pipe.query::<Vec<Value>>(self.connection(node)?);
                match reply {
                    Ok(values) if values.len() == batch.len() * 2 => {
                        for ((key, _), pair) in batch.iter().zip(values.chunks_exact(2)) {
                            rows.push(RedisKey {
                                node: node.clone(),
                                key: key.clone(),
                                kind: redis::from_redis_value(&pair[0]).map_err(redis_error)?,
                                ttl_ms: redis::from_redis_value(&pair[1]).map_err(redis_error)?,
                            });
                        }
                    }
                    Err(e)
                        if matches!(e.kind(), redis::ErrorKind::Moved | redis::ErrorKind::Ask) =>
                    {
                        for (key, _) in batch {
                            rows.push(RedisKey {
                                node: node.clone(),
                                key: key.clone(),
                                kind: self.routed(key, cmd("TYPE").arg(key))?,
                                ttl_ms: self.routed(key, cmd("PTTL").arg(key))?,
                            });
                        }
                    }
                    Err(e) => return Err(redis_error(e)),
                    Ok(_) => return Err("Redis 键信息不完整，请重新搜索".into()),
                }
            }
        }
        Ok(rows)
    }

    fn text(bytes: &[u8]) -> (String, bool) {
        let truncated = bytes.len() > MAX_VALUE_BYTES;
        let bytes = &bytes[..bytes.len().min(MAX_VALUE_BYTES)];
        let value = String::from_utf8_lossy(bytes).into_owned();
        (value, truncated)
    }

    fn value_text(value: &Value, depth: usize, budget: &mut usize) -> (String, bool) {
        if depth > 8 || *budget == 0 {
            return ("…".into(), true);
        }
        match value {
            Value::Nil => ("(nil)".into(), false),
            Value::Int(v) => (v.to_string(), false),
            Value::Double(v) => (v.to_string(), false),
            Value::Boolean(v) => (v.to_string(), false),
            Value::Okay => ("OK".into(), false),
            Value::SimpleString(v) | Value::VerbatimString { text: v, .. } => {
                let (out, truncated) = Self::text(v.as_bytes());
                *budget = budget.saturating_sub(out.len());
                (out, truncated)
            }
            Value::BulkString(v) => {
                let (out, truncated) = Self::text(v);
                *budget = budget.saturating_sub(out.len());
                (out, truncated)
            }
            Value::Array(values) | Value::Set(values) => {
                let mut out = String::from("[");
                let mut truncated = false;
                for (i, item) in values.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let (text, cut) = Self::value_text(item, depth + 1, budget);
                    out.push_str(&text);
                    truncated |= cut;
                    if out.len() >= MAX_VALUE_BYTES {
                        truncated = true;
                        break;
                    }
                }
                out.push(']');
                (out, truncated)
            }
            Value::Map(values) => {
                let mut out = String::from("{");
                let mut truncated = false;
                for (i, (key, item)) in values.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let (k, kc) = Self::value_text(key, depth + 1, budget);
                    let (v, vc) = Self::value_text(item, depth + 1, budget);
                    out.push_str(&k);
                    out.push_str(": ");
                    out.push_str(&v);
                    truncated |= kc || vc;
                }
                out.push('}');
                (out, truncated)
            }
            Value::Attribute { data, .. } => Self::value_text(data, depth + 1, budget),
            Value::Push { data, .. } => {
                Self::value_text(&Value::Array(data.clone()), depth + 1, budget)
            }
            Value::BigNumber(v) => (format!("{v:?}"), false),
            Value::ServerError(error) => (format!("Redis 错误：{error:?}"), false),
        }
    }

    fn finish_value(
        &mut self,
        key: &str,
        kind: String,
        ttl_ms: i64,
        value: String,
        cursor: u64,
        truncated: bool,
    ) -> RedisValue {
        RedisValue {
            key: key.to_owned(),
            kind,
            ttl_ms,
            value,
            cursor: RedisCursor::numeric(cursor),
            truncated,
        }
    }
}

impl super::Session for Redis {
    fn monitor(&mut self) -> Result<db_core::MonitorReport> {
        self.statistics()
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        self.prepare(false, false)?;
        Ok(vec![self.db_index.to_string()])
    }

    fn tables(&mut self) -> Result<Vec<db_core::Table>> {
        Ok(Vec::new())
    }

    fn describe(&mut self, _table: &db_core::Table) -> Result<db_core::Structure> {
        Err("Redis 不使用表结构".into())
    }

    fn query(&mut self, _sql: &str) -> Result<db_core::Grid> {
        Err("Redis 请使用命令输入框".into())
    }

    fn update(&mut self, _sql: &str, _params: Vec<db_core::Cell>) -> Result<()> {
        Err("Redis 请使用命令输入框".into())
    }

    fn redis_topology(&mut self) -> Result<RedisTopology> {
        self.prepare(true, true)?;
        Ok(self.slots.topology.clone())
    }

    fn is_connection_error(&self, message: &str) -> bool {
        message.contains("Redis 网络连接失败")
    }

    fn redis_scan(
        &mut self,
        cursor: &RedisCursor,
        pattern: &str,
        count: u32,
    ) -> Result<RedisKeyPage> {
        let pattern = if pattern.is_empty() { "*" } else { pattern };
        if pattern.len() > 512 || pattern.contains(['\0', '\r', '\n']) {
            return Err("Redis 搜索模式无效或过长".into());
        }
        let count = count.clamp(1, MAX_PAGE);
        self.prepare(false, *cursor == RedisCursor::Number(0))?;
        let (next, keys) = self.scan_page(cursor, pattern, count)?;
        Ok(RedisKeyPage {
            cursor: next,
            keys: self.key_metadata(&keys)?,
        })
    }

    fn redis_get_key(&mut self, key: &str, cursor: u64, limit: u32) -> Result<RedisValue> {
        validate_key(key)?;
        self.prepare(false, false)?;
        let limit = limit.clamp(1, MAX_PAGE) as usize;
        let kind: String = self.routed(key, cmd("TYPE").arg(key))?;
        let ttl_ms: i64 = self.routed(key, cmd("PTTL").arg(key))?;
        match kind.as_str() {
            "string" => {
                let length: usize = self.routed(key, cmd("STRLEN").arg(key))?;
                let start = cursor as usize;
                if start >= length {
                    return Ok(self.finish_value(key, kind, ttl_ms, String::new(), 0, false));
                }
                let end = start
                    .saturating_add(MAX_VALUE_BYTES)
                    .min(length)
                    .saturating_sub(1);
                let bytes: Vec<u8> =
                    self.routed(key, cmd("GETRANGE").arg(key).arg(start).arg(end))?;
                let (value, cut) = Self::text(&bytes);
                let next = if end + 1 < length {
                    (end + 1) as u64
                } else {
                    0
                };
                Ok(self.finish_value(key, kind, ttl_ms, value, next, cut || next != 0))
            }
            "hash" => {
                let (next, pairs): (u64, Vec<String>) = self.routed(
                    key,
                    cmd("HSCAN").arg(key).arg(cursor).arg("COUNT").arg(limit),
                )?;
                let mut value = String::new();
                let mut truncated = false;
                for pair in pairs.chunks(2) {
                    if pair.len() < 2 {
                        break;
                    }
                    if !value.is_empty() {
                        value.push('\n');
                    }
                    value.push_str(&pair[0]);
                    value.push_str(" = ");
                    value.push_str(&pair[1]);
                    if value.len() >= MAX_VALUE_BYTES {
                        value.truncate(value.floor_char_boundary(MAX_VALUE_BYTES));
                        truncated = true;
                        break;
                    }
                }
                Ok(self.finish_value(key, kind, ttl_ms, value, next, truncated || next != 0))
            }
            "set" => {
                let (next, values): (u64, Vec<String>) = self.routed(
                    key,
                    cmd("SSCAN").arg(key).arg(cursor).arg("COUNT").arg(limit),
                )?;
                let value = values.join("\n");
                Ok(self.finish_value(key, kind, ttl_ms, value, next, next != 0))
            }
            "list" => {
                let total: usize = self.routed(key, cmd("LLEN").arg(key))?;
                let start = cursor as usize;
                let end = start.saturating_add(limit).saturating_sub(1);
                let values: Vec<String> = if start < total {
                    self.routed(key, cmd("LRANGE").arg(key).arg(start).arg(end))?
                } else {
                    Vec::new()
                };
                let next = if start + values.len() < total {
                    (start + values.len()) as u64
                } else {
                    0
                };
                Ok(self.finish_value(key, kind, ttl_ms, values.join("\n"), next, next != 0))
            }
            "zset" => {
                let total: usize = self.routed(key, cmd("ZCARD").arg(key))?;
                let start = cursor as usize;
                let end = start.saturating_add(limit).saturating_sub(1);
                let values: Vec<String> = if start < total {
                    self.routed(
                        key,
                        cmd("ZRANGE").arg(key).arg(start).arg(end).arg("WITHSCORES"),
                    )?
                } else {
                    Vec::new()
                };
                let next = if start + values.len() / 2 < total {
                    (start + values.len() / 2) as u64
                } else {
                    0
                };
                Ok(self.finish_value(
                    key,
                    kind,
                    ttl_ms,
                    values
                        .chunks(2)
                        .map(|p| p.join(" = "))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    next,
                    next != 0,
                ))
            }
            "stream" => {
                let value: Value = self.routed(
                    key,
                    cmd("XRANGE")
                        .arg(key)
                        .arg("-")
                        .arg("+")
                        .arg("COUNT")
                        .arg(limit),
                )?;
                let mut budget = MAX_VALUE_BYTES;
                let (value, truncated) = Self::value_text(&value, 0, &mut budget);
                Ok(self.finish_value(key, kind, ttl_ms, value, 0, truncated))
            }
            _ => Ok(self.finish_value(key, kind, ttl_ms, "(不支持的 Redis 类型)".into(), 0, false)),
        }
    }

    fn redis_delete_key(&mut self, key: &str) -> Result<bool> {
        validate_key(key)?;
        self.prepare(false, false)?;
        let deleted: i64 = self.routed(key, cmd("DEL").arg(key))?;
        Ok(deleted > 0)
    }

    fn redis_expire_key(&mut self, key: &str, ttl_seconds: i64) -> Result<bool> {
        validate_key(key)?;
        self.prepare(false, false)?;
        if ttl_seconds < -1 {
            return Err("TTL 必须是 -1 或不小于 0 的整数".into());
        }
        let changed: i64 = if ttl_seconds == -1 {
            self.routed(key, cmd("PERSIST").arg(key))?
        } else {
            self.routed(key, cmd("EXPIRE").arg(key).arg(ttl_seconds))?
        };
        Ok(changed > 0)
    }

    fn redis_command(&mut self, command: &str) -> Result<RedisReply> {
        let args = parse_redis_command(command)?;
        if dangerous_redis_command(&args) {
            return Err("危险 Redis 命令已拦截".into());
        }
        let mut request = cmd(&args[0]);
        for arg in &args[1..] {
            request.arg(arg);
        }
        self.prepare(false, false)?;
        let key = match args[0].to_ascii_uppercase().as_str() {
            "PING" | "INFO" | "SCAN" | "ECHO" | "TIME" | "DBSIZE" | "ROLE" => None,
            "XINFO" => args.get(2),
            _ => args.get(1),
        };
        let value: Value = if let Some(key) = key {
            self.routed(key, &request)?
        } else {
            request
                .query(self.connection(&self.primary.clone())?)
                .map_err(redis_error)?
        };
        let mut budget = MAX_VALUE_BYTES;
        let (output, truncated) = Self::value_text(&value, 0, &mut budget);
        Ok(RedisReply { output, truncated })
    }
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 16 * 1024 || key.contains(['\0', '\r', '\n']) {
        Err("Redis 键不能为空、不能过长或含换行".into())
    } else {
        Ok(())
    }
}

fn redis_error(error: redis::RedisError) -> String {
    if matches!(error.code(), Some("NOPERM" | "NOAUTH")) {
        return "Redis 权限不足，请检查账号、密码与 ACL 授权".into();
    }
    match error.kind() {
        redis::ErrorKind::IoError => "Redis 网络连接失败".into(),
        redis::ErrorKind::AuthenticationFailed => "Redis 认证失败".into(),
        redis::ErrorKind::TypeError => "Redis 键类型不匹配".into(),
        _ => "Redis 操作失败".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation_rejects_protocol_separators() {
        assert!(validate_key("normal:key").is_ok());
        assert!(validate_key("bad\nkey").is_err());
    }
}
