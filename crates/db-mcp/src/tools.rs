use crate::{rpc::RpcError, sql, Access, Executor, Server};
use db_core::{Driver, Request, Response, Table, MAX_ROWS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_NAME: usize = 128;
const MAX_SQL: usize = 64 * 1024;

pub(crate) fn valid_name(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= MAX_NAME && !text.contains(char::is_control)
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Tool {
    ListConnections,
    ListTables,
    DescribeTable,
    RunQuery,
}

impl Tool {
    fn definition(self) -> Value {
        let name = json!({"type":"string", "minLength":1, "maxLength":MAX_NAME});
        let mut properties = json!({});
        let mut required = Vec::new();
        if !matches!(self, Self::ListConnections) {
            properties["connection_id"] = name.clone();
            required.push("connection_id");
        }
        let description = match self {
            Self::ListConnections => "列出当前已授权连接和权限",
            Self::ListTables => "列出连接默认数据库中的表和视图",
            Self::DescribeTable => {
                properties["table"] = name;
                properties["schema"] = json!({
                    "type":"string", "maxLength":MAX_NAME,
                    "description":"PostgreSQL 必填，MySQL 和 SQLite 留空"
                });
                properties["view"] = json!({"type":"boolean", "default":false});
                required.push("table");
                "读取表或视图的字段和索引"
            }
            Self::RunQuery => {
                properties["sql"] = json!({
                    "type":"string", "minLength":1, "maxLength":MAX_SQL,
                    "description":"一条 SQL，最长 65536 个 UTF-8 字节"
                });
                required.push("sql");
                "按连接权限执行单条查询或受限写入"
            }
        };
        json!({
            "name":self, "description":description,
            "inputSchema":{
                "type":"object", "properties":properties,
                "required":required, "additionalProperties":false
            }
        })
    }
}

pub(crate) fn list() -> Value {
    use Tool::*;
    let tools = [ListConnections, ListTables, DescribeTable, RunQuery].map(Tool::definition);
    json!({"tools":tools})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: Tool,
    #[serde(default)]
    arguments: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tables {
    connection_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Describe {
    connection_id: String,
    table: String,
    #[serde(default)]
    schema: String,
    #[serde(default)]
    view: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    connection_id: String,
    sql: String,
}

impl Call {
    fn request(self) -> Result<(String, Request), Failure> {
        let args = Value::Object(self.arguments);
        let (id, request): (String, Request) = match self.name {
            Tool::ListConnections => return Err(Failure::InvalidParams),
            Tool::ListTables => {
                let p: Tables = serde_json::from_value(args).map_err(|_| Failure::InvalidParams)?;
                (p.connection_id, Request::Tables)
            }
            Tool::DescribeTable => {
                let p: Describe = serde_json::from_value(args).map_err(|_| Failure::InvalidParams)?;
                if !valid_name(&p.table) || (!p.schema.is_empty() && !valid_name(&p.schema)) {
                    return Err(Failure::InvalidParams);
                }
                let table = Table {
                    name: p.table,
                    schema: p.schema,
                    view: p.view,
                };
                (p.connection_id, Request::Describe { table })
            }
            Tool::RunQuery => {
                let p: Query = serde_json::from_value(args).map_err(|_| Failure::InvalidParams)?;
                if p.sql.trim().is_empty() || p.sql.len() > MAX_SQL || p.sql.contains('\0') {
                    return Err(Failure::InvalidParams);
                }
                (p.connection_id, Request::Query { sql: p.sql })
            }
        };
        if !valid_name(&id) {
            return Err(Failure::InvalidParams);
        }
        Ok((id, request))
    }
}

#[derive(Clone, Copy)]
enum Failure {
    InvalidParams,
    Unauthorized,
    Denied(sql::Denial),
    Execution,
    Internal,
}

impl Failure {
    fn code(self) -> &'static str {
        use sql::Denial::*;
        match self {
            Self::InvalidParams => "invalid_params",
            Self::Unauthorized => "unauthorized",
            Self::Denied(Unsupported) => "unsupported_sql",
            Self::Denied(MultipleStatements) => "multiple_statements",
            Self::Denied(Destructive) => "destructive_sql",
            Self::Denied(MissingWhere) => "missing_where",
            Self::Denied(ReadOnly) => "read_only",
            Self::Execution => "execution_failed",
            Self::Internal => "internal_error",
        }
    }
}

// No arbitrary client-supplied fields, SQL, raw driver errors or result data.
#[derive(Default, Serialize)]
struct Audit {
    tool: Option<Tool>,
    connection_id: Option<String>,
    access: Option<Access>,
}

impl Audit {
    fn record(&self, writer: &mut impl Write, outcome: &'static str) -> io::Result<()> {
        let mut entry = serde_json::to_value(self)?;
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        entry["timestamp_ms"] = json!(elapsed.as_millis() as u64);
        entry["outcome"] = json!(outcome);
        serde_json::to_writer(&mut *writer, &entry)?;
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
        let outcome = match &result {
            Ok(_) => "ok",
            Err(failure) => failure.code(),
        };
        audit.record(&mut self.audit, outcome)?;
        Ok(match result {
            Ok(data) => Ok(content(data.to_string(), false)),
            Err(Failure::InvalidParams) => Err(RpcError::InvalidParams),
            Err(Failure::Internal) => Err(RpcError::Internal),
            Err(failure) => Ok(content(failure.code().into(), true)),
        })
    }

    fn invoke(&mut self, params: Value, audit: &mut Audit) -> Result<Value, Failure> {
        self.refresh_grants();
        if !params["name"].is_string()
            || params.get("arguments").is_some_and(|args| !args.is_object())
        {
            return Err(Failure::InvalidParams);
        }
        let call: Call = serde_json::from_value(params).map_err(|_| Failure::InvalidParams)?;
        audit.tool = Some(call.name);
        if matches!(call.name, Tool::ListConnections) {
            if !call.arguments.is_empty() {
                return Err(Failure::InvalidParams);
            }
            let connections: Vec<_> = self.grants.values().map(|g| json!({
                "id": g.profile.id, "name":g.profile.name,
                "driver":g.profile.driver, "access":g.access,
            })).collect();
            return Ok(Value::Array(connections));
        }

        let tool = call.name;
        let (id, request) = call.request()?;
        let grant = self.grants.get(&id).ok_or(Failure::Unauthorized)?;
        audit.connection_id = Some(id);
        audit.access = Some(grant.access);
        match &request {
            Request::Describe { table } => {
                let needs_schema = grant.profile.driver == Driver::Postgres;
                let has_schema = !table.schema.is_empty();
                if needs_schema != has_schema {
                    return Err(Failure::InvalidParams);
                }
            }
            Request::Query { sql } => {
                sql::check(sql, grant.profile.driver, grant.access == Access::ReadOnly)
                    .map_err(Failure::Denied)?;
            }
            Request::Tables => {}
            _ => return Err(Failure::Internal),
        }

        // Do not start a database operation if the audit sink is unavailable.
        audit.record(&mut self.audit, "executing").map_err(|_| Failure::Internal)?;
        let mut response = self
            .executor
            .execute(&grant.profile, grant.access, request)
            .map_err(|_| Failure::Execution)?;
        match (tool, &mut response) {
            (Tool::ListTables, Response::Tables(_))
            | (Tool::DescribeTable, Response::Structure(_)) => {}
            (Tool::RunQuery, Response::Grid(grid)) => {
                if grid.rows.len() > MAX_ROWS {
                    grid.rows.truncate(MAX_ROWS);
                    grid.truncated = true;
                }
            }
            _ => return Err(Failure::Internal),
        }
        serde_json::to_value(response).map_err(|_| Failure::Internal)
    }
}
