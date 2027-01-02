use crate::{rpc::RpcError, sql, Access, Executor, Server};
use db_core::{
    dangerous_redis_command, is_read_only_redis_command, parse_redis_command, Driver,
    MongoDenial, MongoOperation, MONGO_MAX_PAGE,
    RedisKeyPage, RedisReply, RedisValue, Request, Response, Table, MAX_ROWS,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::{
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_NAME: usize = 128;
const MAX_SQL_BYTES: usize = 64 * 1024;

pub(crate) fn valid_name(text: &str) -> bool {
    check_name(text, "connection_id").is_ok()
}

// Unicode 16.0 Default_Ignorable_Code_Point or General_Category=Format,
// matching db-core's dialect checks. Use the same set for audit escaping.
// Never strip these scalars from visible names or grant keys.
fn ignorable_or_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn blank_char(ch: char) -> bool {
    ch.is_whitespace() || ignorable_or_format(ch)
}

fn check_name(text: &str, field: &'static str) -> Result<(), ParamError> {
    // Stop at the first excess Unicode scalar, even for a frame-sized input.
    if text.chars().nth(MAX_NAME).is_some() {
        return Err(ParamError::TooLong(field));
    }
    // Unicode line and paragraph separators are not covered by is_control().
    if text.chars().all(blank_char)
        || text.contains(|ch: char| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        return Err(ParamError::InvalidValue(field));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Tool {
    ListConnections,
    ListTables,
    DescribeTable,
    RunQuery,
    ListKeys,
    GetKey,
    DeleteKey,
    ExpireKey,
    RunRedisCommand,
    ListDatabases,
    ListCollections,
    CollectionStats,
    ListIndexes,
    FindDocuments,
    Aggregate,
}

impl Tool {
    const ALL: [Self; 15] = [
        Self::ListConnections, Self::ListTables, Self::DescribeTable, Self::RunQuery,
        Self::ListKeys, Self::GetKey, Self::DeleteKey, Self::ExpireKey, Self::RunRedisCommand,
        Self::ListDatabases, Self::ListCollections, Self::CollectionStats,
        Self::ListIndexes, Self::FindDocuments, Self::Aggregate,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::ListConnections => "list_connections",
            Self::ListTables => "list_tables",
            Self::DescribeTable => "describe_table",
            Self::RunQuery => "run_query",
            Self::ListKeys => "list_keys",
            Self::GetKey => "get_key",
            Self::DeleteKey => "delete_key",
            Self::ExpireKey => "expire_key",
            Self::RunRedisCommand => "run_redis_command",
            Self::ListDatabases => "list_databases",
            Self::ListCollections => "list_collections",
            Self::CollectionStats => "collection_stats",
            Self::ListIndexes => "list_indexes",
            Self::FindDocuments => "find_documents",
            Self::Aggregate => "aggregate",
        }
    }

    fn definition(self) -> Value {
        let name_rules = format!(
            "最多 {MAX_NAME} 个 Unicode 标量值，不能含控制字符、行分隔符或段落分隔符，不能仅含空白、Unicode 16.0 默认可忽略字符和格式字符"
        );
        let name = |label: &str| json!({
            "type":"string", "minLength":1, "maxLength":MAX_NAME,
            "description":format!("{label}，{name_rules}")
        });
        let mut properties = json!({});
        let mut required = Vec::new();
        if !matches!(self, Self::ListConnections) {
            properties["connection_id"] = name("list_connections 返回的已授权连接 ID");
            required.push("connection_id");
        }
        if matches!(self, Self::ListCollections | Self::CollectionStats | Self::ListIndexes
            | Self::FindDocuments | Self::Aggregate)
        {
            properties["database"] = name("MongoDB 数据库名");
            required.push("database");
            if !matches!(self, Self::ListCollections) {
                properties["collection"] = name("MongoDB 集合名");
                required.push("collection");
            }
        }
        if matches!(self, Self::FindDocuments | Self::Aggregate) {
            properties["skip"] = json!({"type":"integer","minimum":0,"maximum":u32::MAX,"default":0,"description":"跳过的结果数"});
            properties["limit"] = json!({"type":"integer","minimum":1,"maximum":MONGO_MAX_PAGE,"default":50,"description":"每页文档数"});
        }
        let usage = match self {
            Self::ListDatabases => "列出此 MongoDB 连接可访问的数据库",
            Self::ListCollections => "列出 MongoDB 集合和可用的统计信息",
            Self::CollectionStats => "读取 MongoDB 集合的文档数、数据和索引大小",
            Self::ListIndexes => "查看 MongoDB 索引键、唯一性和 TTL",
            Self::FindDocuments => {
                properties["filter"] = json!({"type":"object","default":{},"description":"MongoDB 扩展 JSON 过滤条件"});
                properties["sort"] = json!({"type":"object","default":{},"additionalProperties":{"enum":[1,-1]},"description":"排序字段与方向，1 升序、-1 降序"});
                properties["projection"] = json!({"type":"object","default":{},"description":"字段投影"});
                "只读分页查询 MongoDB 文档，大文档会截断"
            }
            Self::Aggregate => {
                properties["pipeline"] = json!({"type":"array","maxItems":998,"items":{"type":"object","minProperties":1,"maxProperties":1},"description":"只读 MongoDB 聚合管道，禁用 $out、$merge 和服务器脚本"});
                required.push("pipeline");
                "按管道顺序执行 MongoDB 聚合并分页返回结果"
            }
            Self::ListConnections => "列出当前已授权连接和权限，无需参数，可省略 arguments 或传空对象",
            Self::ListTables => "列出已授权连接默认数据库中的表和视图",
            Self::DescribeTable => {
                properties["table"] = name("表或视图名");
                properties["schema"] = json!({
                    "type":"string", "maxLength":MAX_NAME,
                    "description":format!("PostgreSQL 必填，{name_rules}。MySQL 和 SQLite 省略或传空字符串")
                });
                properties["view"] = json!({
                    "type":"boolean", "default":false, "description":"查看视图时传 true，默认按表处理"
                });
                required.push("table");
                "读取表或视图的字段和索引"
            }
            Self::RunQuery => {
                // JSON Schema maxLength counts characters. Enforce the byte cap separately.
                properties["sql"] = json!({
                    "type":"string", "minLength":1, "maxLength":MAX_SQL_BYTES,
                    "description":format!("单条非空白 SQL，不含 NUL，最多 {MAX_SQL_BYTES} 个 UTF-8 字节")
                });
                required.push("sql");
                "按连接权限执行单条查询或受限写入"
            }
            Self::ListKeys => {
                properties["cursor"] = json!({"oneOf":[{"type":"integer","minimum":0},{"type":"string","maxLength":300}], "description":"原样传回上一页的 SCAN 游标，默认从 0 开始"});
                properties["pattern"] = json!({"type":"string", "maxLength":512, "default":"*", "description":"Redis glob 搜索模式，默认匹配全部键"});
                properties["count"] = json!({"type":"integer", "minimum":1, "maximum":200, "default":50, "description":"本页期望返回的键数量"});
                "使用 SCAN 跨主节点分页列出 Redis 键、节点、类型和 TTL"
            }
            Self::GetKey => {
                properties["key"] = name("Redis 键");
                properties["cursor"] = json!({"oneOf":[{"type":"integer","minimum":0},{"type":"string","pattern":"^[0-9]+$","maxLength":20}], "description":"原样传回值的分页游标，默认从 0 开始"});
                properties["limit"] = json!({"type":"integer", "minimum":1, "maximum":200, "default":50, "description":"本页期望返回的值数量"});
                required.push("key");
                "分页读取一个 Redis 键的值，不执行 KEYS"
            }
            Self::DeleteKey => {
                properties["key"] = name("Redis 键");
                required.push("key");
                "删除一个 Redis 键，需连接授予读写权限"
            }
            Self::ExpireKey => {
                properties["key"] = name("Redis 键");
                properties["ttl_seconds"] = json!({"type":"integer", "minimum":-1, "description":"过期秒数，-1 表示取消过期"});
                required.extend(["key", "ttl_seconds"]);
                "修改一个 Redis 键的 TTL，-1 表示取消过期时间"
            }
            Self::RunRedisCommand => {
                properties["command"] = json!({"type":"string", "minLength":1, "maxLength":MAX_SQL_BYTES, "description":format!("单条 Redis 命令，最多 {MAX_SQL_BYTES} 个 UTF-8 字节，危险命令会被拦截")});
                required.push("command");
                "执行受安全策略限制的 Redis 命令"
            }
        };
        let mut description = usage.to_owned();
        if !required.is_empty() {
            description.push_str("，必填 ");
            description.push_str(&required.join(" 和 "));
        }
        if matches!(self, Self::DescribeTable) {
            description.push_str("，PostgreSQL 还需 schema，view 可选");
        }
        json!({
            "name":self.name(), "description":description,
            "inputSchema":{
                "type":"object", "properties":properties,
                "required":required, "additionalProperties":false
            }
        })
    }
}

pub(crate) fn list() -> Value {
    json!({"tools":Tool::ALL.map(Tool::definition)})
}

// Only fixed categories and known field names enter the audit log. All of these
// map to the same JSON-RPC Invalid params response, including unknown tools.
#[derive(Clone, Copy, Serialize)]
#[serde(tag = "reason", content = "field", rename_all = "snake_case")]
enum ParamError {
    Missing(&'static str),
    Unexpected,
    WrongType(&'static str),
    InvalidValue(&'static str),
    TooLong(&'static str),
    UnknownTool,
}

type Arguments = Map<String, Value>;

fn take_string(args: &mut Arguments, field: &'static str) -> Result<String, ParamError> {
    match args.remove(field) {
        None => Err(ParamError::Missing(field)),
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(ParamError::WrongType(field)),
    }
}

fn take_name(args: &mut Arguments, field: &'static str) -> Result<String, ParamError> {
    let name = take_string(args, field)?;
    check_name(&name, field)?;
    Ok(name)
}

fn parse_call(params: Value) -> Result<(Tool, Arguments), ParamError> {
    let Value::Object(mut params) = params else {
        return Err(ParamError::WrongType("params"));
    };
    let name = take_string(&mut params, "name")?;
    let tool = Tool::ALL.into_iter()
        .find(|tool| tool.name() == name)
        .ok_or(ParamError::UnknownTool)?;
    let args = match params.remove("arguments") {
        None => Arguments::new(),
        Some(Value::Object(args)) => args,
        Some(_) => return Err(ParamError::WrongType("arguments")),
    };
    if !params.is_empty() {
        return Err(ParamError::Unexpected);
    }
    Ok((tool, args))
}

// Only list_connections has no host request. Consume declared fields and
// apply defaults to absent keys, never JSON null.
fn parse_request(tool: Tool, mut args: Arguments) -> Result<Option<(String, Request)>, ParamError> {
    let request = match tool {
        Tool::ListConnections => None,
        Tool::ListDatabases => Some((take_name(&mut args, "connection_id")?, Request::Databases)),
        Tool::ListCollections | Tool::CollectionStats | Tool::ListIndexes
        | Tool::FindDocuments | Tool::Aggregate => {
            let id = take_name(&mut args, "connection_id")?;
            let database = take_name(&mut args, "database")?;
            let operation = match tool {
                Tool::ListCollections => MongoOperation::Collections,
                Tool::CollectionStats => MongoOperation::Stats { collection: take_name(&mut args, "collection")? },
                Tool::ListIndexes => MongoOperation::Indexes { collection: take_name(&mut args, "collection")? },
                Tool::FindDocuments | Tool::Aggregate => {
                    let collection = take_name(&mut args, "collection")?;
                    let skip = u32::try_from(take_u64(&mut args, "skip", 0)?)
                        .map_err(|_| ParamError::InvalidValue("skip"))?;
                    let limit = u32::try_from(take_u64(&mut args, "limit", 50)?)
                        .map_err(|_| ParamError::InvalidValue("limit"))?;
                    if matches!(tool, Tool::FindDocuments) {
                        MongoOperation::Find {
                            collection, skip, limit,
                            filter: args.remove("filter").unwrap_or_else(||json!({})),
                            sort: args.remove("sort").unwrap_or_else(||json!({})),
                            projection: args.remove("projection").unwrap_or_else(||json!({})),
                        }
                    } else {
                        let pipeline = args.remove("pipeline").ok_or(ParamError::Missing("pipeline"))?;
                        MongoOperation::Aggregate { collection, pipeline, skip, limit }
                    }
                }
                _ => unreachable!(),
            };
            Some((id, Request::Mongo { database, operation }))
        }
        Tool::ListTables => Some((take_name(&mut args, "connection_id")?, Request::Tables)),
        Tool::DescribeTable => {
            let id = take_name(&mut args, "connection_id")?;
            let name = take_name(&mut args, "table")?;
            let schema = match args.remove("schema") {
                None => String::new(),
                Some(Value::String(value)) => value,
                Some(_) => return Err(ParamError::WrongType("schema")),
            };
            if !schema.is_empty() {
                check_name(&schema, "schema")?;
            }
            let view = match args.remove("view") {
                None => false,
                Some(Value::Bool(value)) => value,
                Some(_) => return Err(ParamError::WrongType("view")),
            };
            let table = Table { name, schema, view };
            Some((id, Request::Describe { table }))
        }
        Tool::RunQuery => {
            let id = take_name(&mut args, "connection_id")?;
            let sql = take_string(&mut args, "sql")?;
            if sql.len() > MAX_SQL_BYTES {
                return Err(ParamError::TooLong("sql"));
            }
            if sql.trim().is_empty() || sql.contains('\0') {
                return Err(ParamError::InvalidValue("sql"));
            }
            Some((id, Request::Query { sql }))
        }
        Tool::ListKeys => {
            let id = take_name(&mut args, "connection_id")?;
            let cursor: db_core::RedisCursor = serde_json::from_value(args.remove("cursor").unwrap_or(json!(0)))
                .map_err(|_| ParamError::InvalidValue("cursor"))?;
            cursor.parts().map_err(|_| ParamError::InvalidValue("cursor"))?;
            let pattern = take_optional_string(&mut args, "pattern", "*")?;
            if pattern.len() > 512 || pattern.contains(['\0', '\r', '\n']) {
                return Err(ParamError::InvalidValue("pattern"));
            }
            let count = take_u64(&mut args, "count", 50)?.clamp(1, 200) as u32;
            Some((id, Request::RedisScan { cursor, pattern, count }))
        }
        Tool::GetKey => {
            let id = take_name(&mut args, "connection_id")?;
            let key = take_name(&mut args, "key")?;
            let cursor = serde_json::from_value::<db_core::RedisCursor>(args.remove("cursor").unwrap_or(json!(0)))
                .map_err(|_| ParamError::InvalidValue("cursor"))?
                .value_cursor().map_err(|_| ParamError::InvalidValue("cursor"))?;
            let limit = take_u64(&mut args, "limit", 50)?.clamp(1, 200) as u32;
            Some((id, Request::RedisGetKey { key, cursor, limit }))
        }
        Tool::DeleteKey => {
            let id = take_name(&mut args, "connection_id")?;
            let key = take_name(&mut args, "key")?;
            Some((id, Request::RedisDeleteKey { key }))
        }
        Tool::ExpireKey => {
            let id = take_name(&mut args, "connection_id")?;
            let key = take_name(&mut args, "key")?;
            let ttl_seconds = take_i64(&mut args, "ttl_seconds")?;
            if ttl_seconds < -1 { return Err(ParamError::InvalidValue("ttl_seconds")); }
            Some((id, Request::RedisExpireKey { key, ttl_seconds }))
        }
        Tool::RunRedisCommand => {
            let id = take_name(&mut args, "connection_id")?;
            let command = take_string(&mut args, "command")?;
            if command.len() > MAX_SQL_BYTES || command.trim().is_empty() {
                return Err(ParamError::InvalidValue("command"));
            }
            parse_redis_command(&command).map_err(|_| ParamError::InvalidValue("command"))?;
            Some((id, Request::RedisCommand { command }))
        }
    };
    if !args.is_empty() {
        return Err(ParamError::Unexpected);
    }
    Ok(request)
}

fn take_u64(args: &mut Arguments, field: &'static str, default: u64) -> Result<u64, ParamError> {
    match args.remove(field) {
        None => Ok(default),
        Some(Value::Number(value)) => value.as_u64().ok_or(ParamError::InvalidValue(field)),
        Some(_) => Err(ParamError::WrongType(field)),
    }
}

fn take_i64(args: &mut Arguments, field: &'static str) -> Result<i64, ParamError> {
    match args.remove(field) {
        None => Err(ParamError::Missing(field)),
        Some(Value::Number(value)) => value.as_i64().ok_or(ParamError::InvalidValue(field)),
        Some(_) => Err(ParamError::WrongType(field)),
    }
}

fn take_optional_string(args: &mut Arguments, field: &'static str, default: &str) -> Result<String, ParamError> {
    match args.remove(field) {
        None => Ok(default.to_owned()),
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(ParamError::WrongType(field)),
    }
}

#[derive(Clone, Copy)]
enum Failure {
    InvalidParams(ParamError),
    Unauthorized,
    Denied(sql::Denial),
    Execution,
    Internal,
    MongoDangerous,
    RedisDangerous,
    RedisReadOnly,
}

impl Failure {
    fn code(self) -> &'static str {
        use sql::Denial::*;
        match self {
            Self::InvalidParams(_) => "invalid_params",
            Self::Unauthorized => "unauthorized",
            Self::Denied(Unsupported) => "unsupported_sql",
            Self::Denied(MultipleStatements) => "multiple_statements",
            Self::Denied(Destructive) => "destructive_sql",
            Self::Denied(MissingWhere) => "missing_where",
            Self::Denied(ReadOnly) => "read_only",
            Self::Execution => "execution_failed",
            Self::Internal => "internal_error",
            Self::MongoDangerous => "dangerous_mongodb_operation",
            Self::RedisDangerous => "dangerous_redis_command",
            Self::RedisReadOnly => "read_only",
        }
    }
}

// A format character can separate a key from the previous word and another
// can occur inside that same key. A bare colon is common in ordinary IDs.
fn password_option(left: &str, separator: &str) -> bool {
    const KEYS: &[&str] = &[
        "password", "passwd", "pwd", "pgpassword", "sslpassword",
        "mysql_pwd", "mysql_password", "mysql_root_password",
        "password1", "password2", "password3", "oauth_client_secret",
    ];
    let left = left.trim_end_matches(blank_char);
    let quote = left.chars().next_back().filter(|&ch| matches!(ch, '\'' | '"'));
    if separator == ":" && quote.is_none() {
        return false;
    }
    KEYS.iter().any(|key| {
        let mut prefix = left.chars();
        if quote.is_some() {
            prefix.next_back();
        }
        for expected in key.chars().rev() {
            let Some(ch) = prefix.rfind(|&ch| !ignorable_or_format(ch)) else {
                return false;
            };
            if !ch.eq_ignore_ascii_case(&expected) {
                return false;
            }
        }
        if quote.is_some() && prefix.rfind(|&ch| !ignorable_or_format(ch)) != quote {
            return false;
        }
        prefix.next_back().is_none_or(|ch| {
            ignorable_or_format(ch) || (!ch.is_alphanumeric() && ch != '_')
        })
    })
}

fn looks_like_credentials(id: &str) -> bool {
    id.rsplit_once('@').is_some_and(|(prefix, _)| prefix.contains(':'))
        || id.match_indices(['=', ':']).any(|(at, separator)| {
            password_option(&id[..at], separator)
        })
}

fn percent_byte(bytes: &[u8]) -> Option<(u8, &[u8])> {
    let [b'%', hi, lo, rest @ ..] = bytes else { return None };
    let hi = char::from(*hi).to_digit(16)?;
    let lo = char::from(*lo).to_digit(16)?;
    Some(((hi * 16 + lo) as u8, rest))
}

// Hosts must supply non-secret IDs. Check both spellings before either audit
// write. Decode one layer only, on a copy bounded by the validated ID length.
fn audit_connection_id(id: String) -> Option<String> {
    if looks_like_credentials(&id) {
        return None;
    }
    if id.contains('%') {
        let mut bytes = id.as_bytes();
        let mut decoded = Vec::with_capacity(bytes.len());
        while let [first, tail @ ..] = bytes {
            if let Some((byte, rest)) = percent_byte(bytes) {
                decoded.push(byte);
                bytes = rest;
            } else {
                // A malformed escape must not hide a later valid one.
                decoded.push(*first);
                bytes = tail;
            }
        }
        if looks_like_credentials(&String::from_utf8_lossy(&decoded)) {
            return None;
        }
    }
    Some(id)
}

// No arbitrary client-supplied fields, SQL, raw driver errors or result data.
#[derive(Default, Serialize)]
struct Audit {
    tool: Option<&'static str>,
    connection_id: Option<String>,
    access: Option<Access>,
    #[serde(flatten)]
    invalid: Option<ParamError>,
}

// Keep non-ASCII spaces distinct from ASCII spaces in raw logs and prevent
// bidi controls from reordering nearby fields. JSON decoding restores the ID.
struct AuditFormatter;

impl serde_json::ser::Formatter for AuditFormatter {
    fn write_string_fragment<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        text: &str,
    ) -> io::Result<()> {
        if text.is_ascii() {
            return writer.write_all(text.as_bytes());
        }
        let mut start = 0;
        for (i, ch) in text.char_indices() {
            if !ch.is_ascii() && blank_char(ch) {
                writer.write_all(&text.as_bytes()[start..i])?;
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(writer, "\\u{unit:04x}")?;
                }
                start = i + ch.len_utf8();
            }
        }
        writer.write_all(&text.as_bytes()[start..])
    }
}

impl Audit {
    fn record(&self, writer: &mut impl Write, outcome: &'static str) -> io::Result<()> {
        let mut entry = serde_json::to_value(self)?;
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        entry["timestamp_ms"] = json!(elapsed.as_millis() as u64);
        entry["outcome"] = json!(outcome);
        entry.serialize(&mut serde_json::Serializer::with_formatter(&mut *writer, AuditFormatter))?;
        writer.write_all(b"\n")?;
        writer.flush()
    }
}

fn content(text: String, failed: bool) -> Value {
    json!({"content":[{"type":"text","text":text}],"isError":failed})
}

impl<E: Executor, W: Write> Server<E, W> {
    pub(crate) fn call(&mut self, params: Value) -> io::Result<Result<Value, RpcError>> {
        let mut audit = Audit::default();
        let result = self.invoke(params, &mut audit);
        if let Err(Failure::InvalidParams(detail)) = &result {
            audit.invalid = Some(*detail);
        }
        let outcome = match &result {
            Ok(_) => "ok",
            Err(failure) => failure.code(),
        };
        // The host may log serve() errors. Sink details can contain credentials.
        audit.record(&mut self.audit, outcome)
            .map_err(|err| io::Error::new(err.kind(), "MCP audit write failed"))?;
        Ok(match result {
            Ok(data) => Ok(content(data.to_string(), false)),
            Err(Failure::InvalidParams(_)) => Err(RpcError::InvalidParams),
            Err(Failure::Internal) => Err(RpcError::Internal),
            Err(failure) => Ok(content(failure.code().into(), true)),
        })
    }

    fn invoke(&mut self, params: Value, audit: &mut Audit) -> Result<Value, Failure> {
        self.refresh_grants();
        let (tool, args) = parse_call(params).map_err(Failure::InvalidParams)?;
        audit.tool = Some(tool.name());
        let Some((id, request)) = parse_request(tool, args).map_err(Failure::InvalidParams)? else {
            let connections: Vec<_> = self.grants.values().map(|g| json!({
                "id": g.profile.id, "name":g.profile.name,
                "driver":g.profile.driver, "access":g.access,
            })).collect();
            return Ok(Value::Array(connections));
        };
        let grant = self.grants.get(&id).ok_or(Failure::Unauthorized)?;
        audit.connection_id = audit_connection_id(id);
        let mongo = matches!(&request, Request::Databases | Request::Mongo { .. });
        audit.access = Some(grant.access);
        if mongo != (grant.profile.driver == Driver::Mongodb) {
            return Err(Failure::InvalidParams(ParamError::InvalidValue("connection_id")));
        }
        let mut page_limit = None;
        match &request {
            Request::Describe { table } => {
                let needs_schema = grant.profile.driver == Driver::Postgres;
                let has_schema = !table.schema.is_empty();
                if needs_schema && !has_schema {
                    return Err(Failure::InvalidParams(ParamError::Missing("schema")));
                }
                if !needs_schema && has_schema {
                    return Err(Failure::InvalidParams(ParamError::InvalidValue("schema")));
                }
            }
            Request::Query { sql } => {
                sql::check(sql, grant.profile.driver, grant.access == Access::ReadOnly)
                    .map_err(Failure::Denied)?;
            }
            Request::Tables | Request::Databases => {}
            Request::Mongo { database, operation } => {
                operation.validate(database).map_err(|reason| match reason {
                    MongoDenial::Dangerous => Failure::MongoDangerous,
                    MongoDenial::Invalid(field) => Failure::InvalidParams(ParamError::InvalidValue(field)),
                })?;
                if let MongoOperation::Find { limit, .. } | MongoOperation::Aggregate { limit, .. } = operation {
                    page_limit = Some(*limit as usize);
                }
            }
            Request::RedisScan { .. }
            | Request::RedisGetKey { .. }
            | Request::RedisDeleteKey { .. }
            | Request::RedisExpireKey { .. }
            | Request::RedisCommand { .. } => {
                if grant.profile.driver != Driver::Redis {
                    return Err(Failure::InvalidParams(ParamError::InvalidValue("connection_id")));
                }
                if matches!(request, Request::RedisDeleteKey { .. } | Request::RedisExpireKey { .. })
                    && grant.access == Access::ReadOnly
                {
                    return Err(Failure::RedisReadOnly);
                }
                if let Request::RedisCommand { command } = &request {
                    let args = parse_redis_command(command)
                        .map_err(|_| Failure::InvalidParams(ParamError::InvalidValue("command")))?;
                    if dangerous_redis_command(&args) {
                        return Err(Failure::RedisDangerous);
                    }
                    if grant.access == Access::ReadOnly && !is_read_only_redis_command(&args) {
                        return Err(Failure::RedisReadOnly);
                    }
                }
            }
            _ => return Err(Failure::Internal),
        }

        // Do not start a database operation if the audit sink is unavailable.
        audit.record(&mut self.audit, "executing").map_err(|_| Failure::Internal)?;
        let mut response = self
            .executor
            .execute(&grant.profile, grant.access, request)
            .map_err(|_| Failure::Execution)?;
        match (tool, &mut response) {
            (Tool::ListDatabases, Response::Databases(_))
            | (Tool::ListCollections, Response::MongoCollections(_))
            | (Tool::CollectionStats, Response::MongoStats(_))
            | (Tool::ListIndexes, Response::MongoIndexes(_)) => {}
            (Tool::FindDocuments | Tool::Aggregate, Response::MongoDocuments(page)) => {
                let limit = page_limit.ok_or(Failure::Internal)?;
                if page.documents.len() > limit {
                    page.documents.truncate(limit);
                    page.has_more = true;
                }
            }
            (Tool::ListTables, Response::Tables(_))
            | (Tool::DescribeTable, Response::Structure(_)) => {}
            (Tool::RunQuery, Response::Grid(grid)) => {
                if grid.rows.len() > MAX_ROWS {
                    grid.rows.truncate(MAX_ROWS);
                    grid.truncated = true;
                }
            }
            (Tool::ListKeys, Response::RedisKeys(RedisKeyPage { .. }))
            | (Tool::GetKey, Response::RedisValue(RedisValue { .. }))
            | (Tool::RunRedisCommand, Response::RedisReply(RedisReply { .. }))
            | (Tool::DeleteKey, Response::Updated)
            | (Tool::ExpireKey, Response::Updated) => {}
            _ => return Err(Failure::Internal),
        }
        serde_json::to_value(response).map_err(|_| Failure::Internal)
    }
}
