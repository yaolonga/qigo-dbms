//! Framework-independent connection registry, wire models and SQL generation.
mod ddl;
mod dialect;
mod meta_cache;
mod metadata;
mod mongo;
mod monitor;
pub use monitor::*;
mod redis;
mod redis_topology;
pub use redis_topology::*;
mod registry;
mod relations;
mod select;
pub use select::{PreparedSelect, SelectPlan};
mod sql;
pub mod sql_policy;
pub mod sync;

pub use ddl::{DdlColumn, DdlDefault, DdlType};
pub use dialect::{DatabaseKind, Dialect, Protocol};
pub use meta_cache::{MetaCache, MetaCacheStats};
pub use metadata::MetadataSql;
pub use mongo::*;
pub use redis::{dangerous_redis_command, is_read_only_redis_command, pack_resp_command,
    parse_redis_command, parse_resp_value, RespValue};
pub use registry::*;
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, String>;
pub const MAX_ROWS: usize = 1000;

/// Connection backends implemented by db-drivers. See [DatabaseKind] for SQL strategies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    Mysql,
    Postgres,
    Sqlite,
    Redis,
    Mongodb,
}

/// Only non-secret fields belong in the serialized profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub driver: Driver,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// SQLite file path, otherwise the initial database (optional).
    pub database: String,
    pub tls: bool,
    #[serde(default, skip_serializing_if = "RedisMode::standalone")]
    pub redis: RedisMode,
    /// Redis logical database number. Ignored by SQL drivers.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub db_index: u32,
    /// MongoDB authentication database, independent of the database being browsed.
    #[serde(default, rename = "authSource", alias = "auth_source", skip_serializing_if = "String::is_empty")]
    pub auth_source: String,
    /// Redis / MongoDB connect and command timeout in milliseconds. Zero uses the default.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub timeout_ms: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("连接名称和 ID 不能为空".into());
        }
        if self.driver == Driver::Sqlite {
            if self.database.trim().is_empty() || self.database == ":memory:" {
                return Err("请提供 SQLite 文件路径".into());
            }
        } else if self.host.contains(['@', '/']) {
            return Err("主机仅填写地址，账号和密码请单独填写".into());
        } else if self.host.trim().is_empty() || self.port == 0 {
            return Err("主机和端口不能为空".into());
        } else if self.driver == Driver::Mongodb {
            self.validate_mongo()?;
        } else if self.driver != Driver::Redis && self.user.trim().is_empty() {
            return Err("用户名不能为空".into());
        }
        if self.driver == Driver::Redis {
            self.redis.validate(self.db_index)?;
            if self.redis.standalone() {
                redis_address(&redis_endpoint(&self.host, self.port))?;
            }
        } else if !self.redis.standalone() {
            return Err("非 Redis 连接不能指定 Redis 节点".into());
        }
        if self.driver == Driver::Redis && self.timeout_ms > 120_000 {
            return Err("Redis 超时不能超过 120000 毫秒".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub view: bool,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// One-based position in the primary key, or zero.
    pub pk: usize,
    pub read_only: bool,
}

#[derive(Debug, Serialize, Clone)]
pub struct Index {
    pub name: String,
    pub unique: bool,
    pub definition: String,
}

#[derive(Debug, Serialize, Default)]
pub struct Structure {
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
}

pub type Cell = Option<String>;

/// Positional rows preserve duplicate column labels and 64-bit integer precision.
#[derive(Debug, Default, Serialize)]
pub struct Grid {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub total: Option<u64>,
    pub affected: Option<u64>,
    pub truncated: bool,
    pub structure: Option<Structure>,
}

#[derive(Debug, Deserialize)]
pub struct Edit {
    pub column: String,
    pub value: Cell,
    pub keys: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Request {
    Databases,
    Tables,
    ForeignKeys { offset: u32 },
    PreviewSelect { plan: SelectPlan },
    RunSelect { plan: SelectPlan },
    Describe { table: Table },
    Browse { table: Table, page: u32, size: u32 },
    Update { table: Table, edit: Edit },
    Query { sql: String },
    Mongo { database: String, operation: MongoOperation },
    Monitor,
    StopSession { target: StopTarget },
    RedisTopology,
    RedisScan {
        cursor: RedisCursor,
        pattern: String,
        count: u32,
    },
    RedisGetKey {
        key: String,
        #[serde(deserialize_with = "value_cursor")]
        cursor: u64,
        limit: u32,
    },
    RedisDeleteKey { key: String },
    RedisExpireKey { key: String, ttl_seconds: i64 },
    RedisCommand { command: String },
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Response {
    Databases(Vec<String>),
    Tables(Vec<Table>),
    Structure(Structure),
    Grid(Grid),
    Prepared(PreparedSelect),
    Updated,
    MongoCollections(Vec<MongoStats>),
    MongoStats(MongoStats),
    MongoIndexes(Vec<MongoIndex>),
    MongoDocuments(MongoPage),
    Monitor(MonitorReport),
    RedisTopology(RedisTopology),
    RedisKeys(RedisKeyPage),
    RedisValue(RedisValue),
    RedisReply(RedisReply),
}

#[derive(Debug, Serialize, Clone)]
pub struct RedisKey {
    pub node: String,
    pub key: String,
    pub kind: String,
    pub ttl_ms: i64,
}

#[derive(Debug, Serialize, Clone)]
pub struct RedisKeyPage {
    pub cursor: RedisCursor,
    pub keys: Vec<RedisKey>,
}

#[derive(Debug, Serialize, Clone)]
pub struct RedisValue {
    pub key: String,
    pub kind: String,
    pub ttl_ms: i64,
    pub value: String,
    pub cursor: RedisCursor,
    pub truncated: bool,
}

fn value_cursor<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    RedisCursor::deserialize(deserializer)?.value_cursor().map_err(serde::de::Error::custom)
}

#[derive(Debug, Serialize, Clone)]
pub struct RedisReply {
    pub output: String,
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ipc_edit_and_grid_keep_null_and_exact_keys() {
        let request = json!({
            "kind": "update",
            "table": {"schema": "public", "name": "t", "view": false},
            "edit": {"column": "label", "value": null, "keys": {"id": "9223372036854775807"}}
        });
        let Request::Update { edit, .. } = serde_json::from_value(request).unwrap() else {
            panic!("expected update");
        };
        assert_eq!(edit.keys["id"], "9223372036854775807");
        assert_eq!(edit.value, None);
        let response = Response::Grid(Grid {
            columns: vec!["id".into(), "label".into()],
            rows: vec![vec![Some(edit.keys["id"].clone()), None]],
            ..Grid::default()
        });
        let value = serde_json::to_value(response).unwrap();
        assert_eq!(value["rows"][0], json!(["9223372036854775807", null]));
        assert!(serde_json::to_value(Response::Updated).unwrap().is_null());
    }
}
