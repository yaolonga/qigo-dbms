use super::*;
use bytes::BytesMut;
use futures_util::TryStreamExt;
use postgres_native_tls::MakeTlsConnector;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use tokio::runtime::{Builder, Runtime};
use tokio_postgres::{
    config::SslMode,
    types::{Format, FromSql, IsNull, ToSql, Type},
    Client, Config, Row, SimpleQueryMessage,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const TIMED_OUT: &str = "PostgreSQL 连接超时";
const CLOSED: &str = "PostgreSQL 连接已关闭";
const NAME_BYTES: usize = 63;
// Match the text value budget in the JSON and XML adapters. This applies to
// the wire spelling of a cell, never to the separate connection password.
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;
const FIELD_TOO_LONG: &str = "PostgreSQL 单个文本字段不能超过 8 MiB";
const INVALID_CATALOG: &str = "PostgreSQL 返回的目录字段无效";
const DECODE_ERROR: &str = "PostgreSQL 通信或数据解码失败";
type PgResult<T> = std::result::Result<T, tokio_postgres::Error>;

pub struct Pg {
    client: Client,
    runtime: Runtime,
}

// Server messages and error sources may contain credentials, SQL or values.
// Only return local text, even for unknown SQLSTATEs from compatible servers.
fn server_error(code: &str) -> &'static str {
    match code {
        "08P01" => "PostgreSQL 协议错误",
        "28P01" | "28000" => "PostgreSQL 认证失败，请检查用户名、密码和访问权限",
        "3D000" => "PostgreSQL 数据库不存在",
        "3F000" => "PostgreSQL 模式不存在",
        "42501" => "PostgreSQL 权限不足",
        "42P01" => "PostgreSQL 表或视图不存在",
        "42703" => "PostgreSQL 列不存在",
        "42601" => "PostgreSQL SQL 语法错误",
        "42P02" => "PostgreSQL 参数未定义",
        "42P08" => "PostgreSQL 参数类型有歧义",
        "42P18" => "PostgreSQL 无法确定参数类型",
        "42804" => "PostgreSQL 数据类型不匹配",
        "428C9" => "PostgreSQL 不能直接写入生成列或自动生成的标识列",
        "22001" => "PostgreSQL 输入值超过列长度限制",
        "22003" => "PostgreSQL 数值超出范围",
        "22007" | "22008" => "PostgreSQL 日期或时间格式错误或超出范围",
        "22021" | "22P05" => "PostgreSQL 字符编码无效或无法转换",
        "22023" => "PostgreSQL 参数值无效",
        "22026" => "PostgreSQL 字符串长度不匹配",
        "22P02" => "PostgreSQL 输入值格式错误",
        "22P03" => "PostgreSQL 二进制数据格式错误",
        "23502" => "PostgreSQL 违反非空约束",
        "23503" => "PostgreSQL 违反外键约束",
        "23505" => "PostgreSQL 违反唯一约束",
        "23514" => "PostgreSQL 违反检查约束",
        "53300" => "PostgreSQL 连接数已达上限",
        "54000" => "PostgreSQL 超出服务器处理上限",
        "57014" => "PostgreSQL 语句已取消或超时",
        "57P03" => "PostgreSQL 暂时无法接受连接",
        _ => "PostgreSQL 服务器返回错误",
    }
}

fn pg_error(e: tokio_postgres::Error) -> String {
    if e.is_closed() {
        CLOSED.into()
    } else if let Some(code) = e.code() {
        server_error(code.code()).into()
    } else {
        DECODE_ERROR.into()
    }
}

// The per-socket timeout can fire just before the overall deadline.
fn connect_error(error: &(dyn std::error::Error + 'static)) -> &'static str {
    let mut source = Some(error);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<io::Error>() {
            match io.kind() {
                io::ErrorKind::TimedOut => return TIMED_OUT,
                io::ErrorKind::ConnectionRefused => return "PostgreSQL 连接被拒绝",
                _ => (),
            }
        }
        source = cause.source();
    }
    "PostgreSQL 连接失败，请检查地址、端口和 TLS 设置"
}

// Match db-core's Unicode 16.0 Default_Ignorable_Code_Point and Format sets.
// Only inspect these characters. Do not rewrite legitimate joined names.
fn invisible(c: char) -> bool {
    matches!(
        c,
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

fn blank_char(c: char) -> bool {
    c.is_whitespace() || invisible(c)
}

// Include bidi controls, deprecated format controls and Unicode line separators.
fn connection_control(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{206f}'
        )
}

// Direct run() callers bypass Registry's single-host check. Config::host
// expects an IPv6 address without the brackets used in a URI.
fn pg_host(host: &str) -> Result<&str> {
    const INVALID: &str = "主机仅填写单个地址，端口请单独填写";
    if host.len() > 254
        || host.contains(['@', '/', '\\', '?', '#', ',', ';', '='])
        || host.chars().any(|c| blank_char(c) || connection_control(c))
    {
        return Err(INVALID.into());
    }
    if host.contains([':', '[', ']']) {
        let address = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        let ip = match address.split_once('%') {
            Some((ip, zone)) if !zone.is_empty() && !zone.contains(['%', ':', '[', ']']) => ip,
            Some(_) => return Err(INVALID.into()),
            None => address,
        };
        ip.parse::<Ipv6Addr>().map_err(|_| INVALID)?;
        return Ok(address);
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    // tokio-postgres passes the raw host to the resolver. Count UTF-8 bytes
    // without a possible root dot. Never truncate a label to fit.
    if name.len() > 253
        || name.contains('%')
        || name.split('.').any(|s| !(1..=63).contains(&s.len()))
    {
        return Err(INVALID.into());
    }
    // Some system resolvers accept decimal integers, abbreviated IPv4 and
    // hex or octal components. Require an unambiguous dotted decimal address.
    if name.split('.').all(|part| {
        part.bytes().all(|b| b.is_ascii_digit())
            || part
                .strip_prefix("0x")
                .or_else(|| part.strip_prefix("0X"))
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }) {
        name.parse::<Ipv4Addr>().map_err(|_| INVALID)?;
    }
    Ok(host)
}

// Match a complete option before '='. Invisible characters can separate
// options or interrupt a key. Real whitespace must not join unrelated words.
fn password_option(left: &str) -> bool {
    const KEYS: &[&str] = &["password", "sslpassword", "pgpassword", "pwd", "oauth_client_secret"];
    let left = left.trim_end_matches(blank_char);
    KEYS.iter().any(|key| {
        let mut prefix = left.chars();
        for expected in key.chars().rev() {
            let Some(c) = prefix.rfind(|&c| !invisible(c)) else {
                return false;
            };
            if !c.eq_ignore_ascii_case(&expected) {
                return false;
            }
        }
        let prefix = prefix.as_str();
        let prefix = prefix
            .strip_suffix('-')
            .and_then(|s| s.trim_end_matches(invisible).strip_suffix('-'))
            .unwrap_or(prefix);
        prefix
            .chars()
            .next_back()
            .is_none_or(|c| blank_char(c) || matches!(c, ';' | ',' | '?' | '&'))
    })
}

fn looks_like_credentials(name: &str) -> bool {
    // Check the scheme separator without normalizing the actual startup field.
    if name.split(':').skip(1).any(|tail| {
        tail.chars().filter(|&c| !invisible(c)).take(2).eq(['/', '/'])
    }) {
        return true;
    }
    // A pasted authority can lack a scheme or end at '@'. Keep user@tenant.
    if let Some((info, _)) = name.rsplit_once('@') {
        if info.split_once(':').is_some_and(|(_, value)| !value.is_empty()) {
            return true;
        }
    }
    // Recognize standalone libpq options and pasted query parameters without
    // banning '=' or matching the tail of an ordinary name like app_password.
    name.rsplit('=').skip(1).any(password_option)
}

fn percent_byte(bytes: &[u8]) -> Option<u8> {
    let [b'%', high, low, ..] = bytes else { return None };
    let high = char::from(*high).to_digit(16)?;
    let low = char::from(*low).to_digit(16)?;
    Some((high * 16 + low) as u8)
}

// Apply the 63-byte startup budget to the original spelling. Inspect a single
// layer of URI escapes only for pasted credentials, never for the actual
// startup fields. A bad escape must not hide a later well-formed one.
fn valid_startup_name(name: &str) -> bool {
    if name.len() > NAME_BYTES
        || name.chars().any(connection_control)
        || name.chars().all(blank_char)
        || looks_like_credentials(name)
    {
        return false;
    }
    if !name.contains('%') {
        return true;
    }
    let mut bytes = name.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    while let [first, tail @ ..] = bytes {
        if let Some(byte) = percent_byte(bytes) {
            decoded.push(byte);
            bytes = &bytes[3..];
        } else {
            decoded.push(*first);
            bytes = tail;
        }
    }
    !looks_like_credentials(&String::from_utf8_lossy(&decoded))
}

fn pg_config(p: &Profile, password: Option<&str>, db: &str) -> Result<Config> {
    p.validate()?;
    if p.user.contains('\0') || db.contains('\0') || password.is_some_and(|s| s.contains('\0')) {
        return Err("PostgreSQL 连接参数不能包含空字符".into());
    }
    let db = if db.is_empty() { "postgres" } else { db };
    if !valid_startup_name(&p.user) {
        return Err("PostgreSQL 用户名无效".into());
    }
    if !valid_startup_name(db) {
        return Err("PostgreSQL 数据库名无效".into());
    }
    let mut config = Config::new();
    config
        .host(pg_host(&p.host)?)
        .port(p.port)
        .user(&p.user)
        .dbname(db)
        .connect_timeout(CONNECT_TIMEOUT)
        .ssl_mode(if p.tls {
            SslMode::Require
        } else {
            SslMode::Disable
        });
    if let Some(value) = password {
        config.password(value);
    }
    Ok(config)
}

async fn connect_with_timeout<T>(
    limit: Duration,
    connect: impl std::future::Future<Output = PgResult<T>>,
) -> Result<T> {
    tokio::time::timeout(limit, connect)
        .await
        .map_err(|_| TIMED_OUT)?
        .map_err(|e| match e.code() {
            Some(code) => server_error(code.code()).into(),
            None => connect_error(&e).into(),
        })
}

impl Pg {
    pub fn open(p: &Profile, password: Option<&str>, db: &str) -> Result<Self> {
        let config = pg_config(p, password, db)?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "PostgreSQL 运行时初始化失败")?;
        let tls = native_tls::TlsConnector::new().map_err(|_| "PostgreSQL TLS 初始化失败")?;
        let connect = config.connect(MakeTlsConnector::new(tls));
        let result = runtime.block_on(connect_with_timeout(CONNECT_TIMEOUT, connect));
        let (client, connection) = match result {
            Ok(connected) => connected,
            Err(message) => {
                // A blocking DNS lookup may outlive the cancelled future.
                runtime.shutdown_background();
                return Err(message);
            }
        };
        runtime.spawn(connection);
        Ok(Self { client, runtime })
    }

    fn catalog(&self, sql: &str, names: &[&str], types: &[Type]) -> Result<Vec<Row>> {
        self.runtime.block_on(async {
            // The fixed catalog queries compare names as TEXT. Check both
            // directions before Bind, even when the result would be empty.
            let statement = self.client.prepare(sql).await.map_err(pg_error)?;
            let columns = statement.columns();
            let params = statement.params();
            if params.len() != names.len() || columns.len() != types.len() {
                return Err(INVALID_CATALOG.into());
            }
            if params.iter().any(|ty| *ty != Type::TEXT)
                || columns.iter().zip(types).any(|(col, ty)| col.type_() != ty)
            {
                return Err(DECODE_ERROR.into());
            }
            let args: Vec<_> = names.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
            let rows = self.client.query(&statement, &args).await.map_err(pg_error)?;
            if rows.iter().any(|row| row.len() != types.len()) {
                return Err(INVALID_CATALOG.into());
            }
            Ok(rows)
        })
    }
}

// Validate borrowed text before cloning it into a result or bind buffer.
// Newlines, tabs, direction marks etc. are data here, not connection options.
fn check_field(value: &str) -> std::result::Result<(), &'static str> {
    if value.len() > MAX_FIELD_BYTES {
        return Err(FIELD_TOO_LONG);
    }
    if value.contains('\0') {
        return Err("PostgreSQL 文本字段不能包含空字符");
    }
    Ok(())
}

// Borrow the binary TEXT payload so a corrupt, oversized field can be
// rejected by byte count before UTF-8 validation or a display copy.
struct CatalogText<'a>(&'a [u8]);

impl<'a> FromSql<'a> for CatalogText<'a> {
    fn from_sql(
        _: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self(raw))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::TEXT
    }
}

impl<'a> CatalogText<'a> {
    fn get(row: &'a Row, index: usize) -> Result<Self> {
        row.try_get(index).map_err(pg_error)
    }

    fn name(self) -> Result<String> {
        if self.0.is_empty() || self.0.len() > NAME_BYTES || self.0.contains(&0) {
            return Err(INVALID_CATALOG.into());
        }
        Ok(self.utf8()?.to_owned())
    }

    fn text(self) -> Result<String> {
        if self.0.len() > MAX_FIELD_BYTES {
            return Err(FIELD_TOO_LONG.into());
        }
        checked_text(self.utf8()?)
    }

    fn utf8(self) -> Result<&'a str> {
        std::str::from_utf8(self.0).map_err(|_| DECODE_ERROR.into())
    }
}

fn checked_text(value: &str) -> Result<String> {
    check_field(value)?;
    Ok(value.to_owned())
}

// Only canonical binary bool values may decide editability or uniqueness.
// In particular, an arbitrary nonzero byte must not imply nullable = true.
struct CatalogBool(bool);

impl<'a> FromSql<'a> for CatalogBool {
    fn from_sql(
        _: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        match raw {
            [0] => Ok(Self(false)),
            [1] => Ok(Self(true)),
            _ => Err(INVALID_CATALOG.into()),
        }
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::BOOL
    }
}

fn catalog_bool(row: &Row, index: usize) -> Result<bool> {
    let CatalogBool(value) = row.try_get(index).map_err(pg_error)?;
    Ok(value)
}

// Send the value in PostgreSQL text format. The server infers the actual type
// from the SET or WHERE clause, including dates, numerics and UUIDs.
struct Text(Cell);

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Text(<redacted>)")
    }
}

impl ToSql for Text {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        match &self.0 {
            Some(value) => {
                check_field(value)?;
                out.extend_from_slice(value.as_bytes());
                Ok(IsNull::No)
            }
            None => Ok(IsNull::Yes),
        }
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }
    tokio_postgres::types::to_sql_checked!();
}

// RowDescription identifies a result set even with zero fields or zero rows.
#[derive(Default)]
struct QueryOutput {
    grid: Grid,
    in_rows: bool,
}

impl QueryOutput {
    fn start_rows(&mut self, columns: Vec<String>) {
        self.grid = Grid {
            columns,
            ..Grid::default()
        };
        self.in_rows = true;
    }

    fn row<'a>(
        &mut self,
        cells: impl ExactSizeIterator<Item = PgResult<Option<&'a str>>>,
    ) -> Result<()> {
        if !self.in_rows || cells.len() != self.grid.columns.len() {
            return Err("PostgreSQL 结果行与列描述不匹配".into());
        }
        let keep = self.grid.rows.len() < MAX_ROWS;
        let mut row = Vec::with_capacity(if keep { cells.len() } else { 0 });
        // The iterator is lazy. Keep checking the wire data after truncation
        // without retaining copies of any further rows.
        for cell in cells {
            let value = cell.map_err(pg_error)?;
            if let Some(text) = value {
                check_field(text)?;
            }
            if keep {
                row.push(value.map(str::to_owned));
            }
        }
        if keep {
            self.grid.rows.push(row);
        } else {
            self.grid.truncated = true;
        }
        Ok(())
    }

    fn complete(&mut self, count: u64) {
        if !self.in_rows {
            self.grid = Grid {
                affected: Some(count),
                ..Grid::default()
            };
        }
        self.in_rows = false;
    }
}

// Identity keys are already protected by their key position. Marking them
// read_only would also prevent using them in WHERE to edit other columns.
// Follow domains to the base OID while keeping format_type for display.
// UNION stops cycles. A missing base leaves a NULL OID (decoding fails)
// instead of silently removing a column, possibly part of the primary key.
const COLUMNS: &str = "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod),
        NOT (a.attnotnull OR base.typnotnull), COALESCE(k.ord, 0)::int,
        a.attgenerated <> '' OR (a.attidentity = 'a' AND k.ord IS NULL)
            OR t.relkind IN ('v', 'm'),
        base.oid
    FROM pg_catalog.pg_class t
    JOIN pg_catalog.pg_namespace n ON t.relnamespace = n.oid
    JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid
    LEFT JOIN LATERAL (
        WITH RECURSIVE chain AS (
            SELECT ty.oid, ty.typtype, ty.typbasetype, ty.typnotnull
            FROM pg_catalog.pg_type ty WHERE ty.oid = a.atttypid
            UNION
            SELECT ty.oid, ty.typtype, ty.typbasetype, c.typnotnull OR ty.typnotnull
            FROM chain c JOIN pg_catalog.pg_type ty ON ty.oid = c.typbasetype
            WHERE c.typtype = 'd'
        )
        SELECT oid, typnotnull FROM chain WHERE typtype <> 'd'
    ) base ON true
    LEFT JOIN pg_catalog.pg_index i ON i.indrelid = t.oid AND i.indisprimary
    LEFT JOIN LATERAL pg_catalog.unnest(i.indkey) WITH ORDINALITY k(num, ord)
        ON k.num = a.attnum AND k.ord <= i.indnkeyatts
    WHERE n.nspname::text = $1 AND t.relname::text = $2
        AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum";

fn map_column(
    name: String,
    data_type: String,
    nullable: bool,
    position: i32,
    read_only: bool,
    type_oid: u32,
) -> Result<Column> {
    if type_oid == 0 || data_type.chars().all(blank_char) {
        return Err(INVALID_CATALOG.into());
    }
    let pk = usize::try_from(position).map_err(|_| "PostgreSQL 主键序号无效")?;
    // A quoted user-defined type may contain line or direction controls.
    // Keep the server spelling for display, but don't edit under a misleading label.
    let ambiguous_label = data_type.chars().any(connection_control);
    Ok(Column {
        name,
        data_type,
        nullable,
        pk,
        read_only: read_only
            || ambiguous_label
            || type_oid == Type::BYTEA.oid()
            || type_oid == Type::BYTEA_ARRAY.oid(),
    })
}

fn read_structure(
    table: &Table,
    mut catalog: impl FnMut(&str, &[&str], &[Type]) -> Result<Vec<Row>>,
) -> Result<Structure> {
    if table.schema.is_empty() {
        return Err("缺少 PostgreSQL 模式名".into());
    }
    // Both catalog queries bind the same validated, unquoted names.
    let query = Driver::Postgres.dialect().indexes_query(table)?;
    let column_types = [Type::TEXT, Type::TEXT, Type::BOOL, Type::INT4, Type::BOOL, Type::OID];
    let columns = catalog(COLUMNS, &query.params, &column_types)?
        .into_iter()
        .map(|r| {
            map_column(
                CatalogText::get(&r, 0)?.name()?,
                CatalogText::get(&r, 1)?.text()?,
                catalog_bool(&r, 2)?,
                r.try_get(3).map_err(pg_error)?,
                catalog_bool(&r, 4)?,
                r.try_get(5).map_err(pg_error)?,
            )
        })
        .collect::<Result<_>>()?;
    let indexes = catalog(query.sql, &query.params, &[Type::TEXT, Type::BOOL, Type::TEXT])?
        .into_iter()
        .map(|r| {
            Ok(Index {
                name: CatalogText::get(&r, 0)?.name()?,
                unique: catalog_bool(&r, 1)?,
                definition: CatalogText::get(&r, 2)?.text()?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Structure { columns, indexes })
}

impl Session for Pg {
    fn databases(&mut self) -> Result<Vec<String>> {
        let sql = Driver::Postgres.dialect().metadata_sql().databases;
        self.catalog(sql, &[], &[Type::TEXT])?
            .into_iter()
            .map(|r| CatalogText::get(&r, 0)?.name())
            .collect()
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        let sql = "SELECT table_schema::text, table_name::text, table_type = 'VIEW'
            FROM information_schema.tables
            WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
              AND table_schema NOT LIKE 'pg!_toast%' ESCAPE '!'
            ORDER BY table_schema, table_name";
        self.catalog(sql, &[], &[Type::TEXT, Type::TEXT, Type::BOOL])?
            .into_iter()
            .map(|r| {
                Ok(Table {
                    schema: CatalogText::get(&r, 0)?.name()?,
                    name: CatalogText::get(&r, 1)?.name()?,
                    view: catalog_bool(&r, 2)?,
                })
            })
            .collect()
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        read_structure(table, |sql, names, types| self.catalog(sql, names, types))
    }

    fn select(&mut self, query: PreparedSelect) -> Result<Grid> {
        self.runtime.block_on(async {
            let stmt = self.client.prepare(&query.sql).await.map_err(pg_error)?;
            let mut output = QueryOutput::default();
            let columns = stmt.columns().iter().map(|c| checked_text(c.name()));
            output.start_rows(columns.collect::<Result<_>>()?);
            let params = query.params.into_iter().map(|value| Text(Some(value)));
            let mut stream = Box::pin(self.client.query_raw(&stmt, params).await.map_err(pg_error)?);
            while let Some(row) = stream.try_next().await.map_err(pg_error)? {
                output.row((0..row.len()).map(|i| row.try_get(i)))?;
            }
            Ok(output.grid)
        })
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        self.runtime.block_on(async {
            let mut stream = Box::pin(self.client.simple_query_raw(sql).await.map_err(pg_error)?);
            let mut output = QueryOutput::default();
            while let Some(message) = stream.try_next().await.map_err(pg_error)? {
                match message {
                    SimpleQueryMessage::RowDescription(columns) => {
                        // Aliases are result text, not catalog identifiers.
                        let labels = columns
                            .iter()
                            .map(|c| checked_text(c.name()))
                            .collect::<Result<_>>()?;
                        output.start_rows(labels);
                    }
                    SimpleQueryMessage::Row(row) => {
                        output.row((0..row.len()).map(|i| row.try_get(i)))?;
                    }
                    SimpleQueryMessage::CommandComplete(count) => output.complete(count),
                    _ => (),
                }
            }
            Ok(output.grid)
        })
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        // Reject the entire edit (including the last key) before BEGIN.
        // A ToSql error during execution would hide the specific local hint.
        for value in params.iter().flatten() {
            check_field(value)?;
        }
        self.runtime.block_on(async {
            let tx = self.client.transaction().await.map_err(pg_error)?;
            let count = tx
                .execute_raw(sql, params.into_iter().map(Text))
                .await
                .map_err(pg_error)?;
            check_count(count)?;
            tx.commit().await.map_err(pg_error)
        })
    }

    fn is_connection_error(&self, message: &str) -> bool {
        message == CLOSED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use tokio_postgres::config::Host;

    fn profile() -> Profile {
        Profile {
            id: "fake".into(),
            name: "离线".into(),
            driver: Driver::Postgres,
            host: "fake.invalid".into(),
            port: 5432,
            user: "用户".into(),
            database: String::new(),
            tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        }
    }

    #[test]
    fn config_keeps_database_tls_and_password_separate() {
        let mut p = profile();
        let plain = pg_config(&p, None, "").unwrap();
        assert_eq!(plain.get_dbname(), Some("postgres"));
        assert_eq!(plain.get_user(), Some("用户"));
        assert_eq!(plain.get_ssl_mode(), SslMode::Disable);
        assert!(plain.get_password().is_none());
        assert_eq!(plain.get_connect_timeout(), Some(&Duration::from_secs(8)));

        p.tls = true;
        p.port = 54321;
        let fake = ["fake", "@:/", "口令"].concat();
        let tls = pg_config(&p, Some(&fake), "库\"名").unwrap();
        assert_eq!(tls.get_dbname(), Some("库\"名"));
        assert_eq!(tls.get_ports(), &[54321]);
        assert_eq!(tls.get_ssl_mode(), SslMode::Require);
        assert!(tls.get_password() == Some(fake.as_bytes()));
        assert!(pg_config(&p, Some(""), "").unwrap().get_password() == Some(&[]));
    }

    #[test]
    fn startup_names_are_raw_fields_and_passwords_are_not_identifiers() {
        let mut p = profile();
        p.user = " User.Name@租户 ".into();
        let db = " 库.名\" \u{200b}";
        let password = ["fake", " \n\t", &"密".repeat(40)].concat();
        let config = pg_config(&p, Some(&password), db).unwrap();
        assert_eq!(config.get_user(), Some(p.user.as_str()));
        assert_eq!(config.get_dbname(), Some(db));
        assert!(config.get_password() == Some(password.as_bytes()));
    }

    #[test]
    fn valid_hosts_and_extreme_ports_are_configured_without_resolving() {
        let mut p = profile();
        for (host, expected) in [
            ("local_alias", "local_alias"),
            ("测试.invalid.", "测试.invalid."),
            ("192.0.2.1", "192.0.2.1"),
            ("2001:db8::1", "2001:db8::1"),
            ("[2001:db8::1]", "2001:db8::1"),
            ("[fe80::1%test0]", "fe80::1%test0"),
        ] {
            p.host = host.into();
            for port in [1, u16::MAX] {
                p.port = port;
                let config = pg_config(&p, None, "").unwrap();
                assert!(matches!(config.get_hosts(), [Host::Tcp(s)] if s == expected));
                assert_eq!(config.get_ports(), &[port]);
            }
        }
    }

    #[test]
    fn host_budgets_count_raw_labels_and_allow_one_root_dot() {
        let label = "数".repeat(21);
        let name = format!("{label}.{label}.{label}.{}", "x".repeat(61));
        assert_eq!(name.len(), 253);
        for valid in [name.clone(), format!("{name}."), "123.local_alias".into()] {
            assert_eq!(pg_host(&valid).unwrap(), valid);
        }
        for invalid in [
            format!("{label}a.invalid"),
            format!("{name}x"),
            format!("{name}x."),
            "域".repeat(32_768),
        ] {
            assert!(pg_host(&invalid).is_err());
        }
    }

    #[test]
    fn ambiguous_numeric_and_invisible_hosts_stop_at_config() {
        let mut p = profile();
        for host in [
            "192.1", "192.0.1.", "3221225985", "0xc0000201", "0XC0.0.2.1", "0192.0.2.1",
            "db.\u{200b}invalid", "\u{feff}db", "db\u{202e}.invalid", "[fe80::1%\u{2067}]",
        ] {
            p.host = host.into();
            assert!(pg_config(&p, None, "").is_err());
        }
        for host in ["192.0.2.1.", "0xA.example", "192.0.2.1.example", "2001:db8::2"] {
            p.host = host.into();
            assert!(pg_config(&p, None, "").is_ok());
        }
    }

    #[test]
    fn startup_name_filters_do_not_rewrite_credentials_or_joined_text() {
        let mut p = profile();
        p.user = "开发者👩\u{200d}💻".into();
        let db = "e\u{301} 团队\u{200c}名";
        let secret = ["fake", "\u{202e}\u{2029}", "sslpassword", "=", "口令"].concat();
        let config = pg_config(&p, Some(&secret), db).unwrap();
        assert_eq!(config.get_user(), Some(p.user.as_str()));
        assert_eq!(config.get_dbname(), Some(db));
        assert!(config.get_password() == Some(secret.as_bytes()));
    }

    #[test]
    fn inspecting_percent_escapes_never_changes_the_startup_bytes() -> Result<()> {
        let mut p = profile();
        p.user = "部门%40租户%2F%FF".into();
        let db = "表%20名%25%2";
        let secret = ["fake", "%3A", "oauth_client_secret", "=", "%40", "\n"].concat();
        let config = pg_config(&p, Some(&secret), db)?;
        assert_eq!(config.get_user(), Some(p.user.as_str()));
        assert_eq!(config.get_dbname(), Some(db));
        assert!(config.get_password() == Some(secret.as_bytes()));
        Ok(())
    }

    #[test]
    fn host_and_scope_reject_ignorables_that_visible_names_can_keep() -> Result<()> {
        let mut p = profile();
        for c in ['\u{ad}', '\u{34f}', '\u{180e}', '\u{2063}', '\u{fe0f}', '\u{e0100}'] {
            for host in [
                format!("db{c}.invalid"),
                format!("fe80::1%en{c}0"),
                format!("[fe80::1%{c}zone]"),
            ] {
                assert!(pg_host(&host).is_err());
            }
            p.user = format!("用户{c}组");
            let db = format!("库{c}");
            let secret = ["fake", "-private", &db, "\u{206a}"].concat();
            let config = pg_config(&p, Some(&secret), &db)?;
            assert_eq!(config.get_user(), Some(p.user.as_str()));
            assert_eq!(config.get_dbname(), Some(db.as_str()));
            assert!(config.get_password() == Some(secret.as_bytes()));
        }
        Ok(())
    }

    #[test]
    fn format_characters_cannot_hide_in_hosts_but_keep_their_original_bytes() -> Result<()> {
        let mut p = profile();
        for c in ['\u{600}', '\u{6dd}', '\u{891}', '\u{fff9}', '\u{110cd}', '\u{1343f}'] {
            for host in [format!("db{c}.invalid"), format!("[fe80::1%en{c}0]")] {
                assert!(pg_host(&host).is_err());
            }
            p.user = format!("用户{c}名");
            let db = format!("{c}库");
            let fake = ["fake", "-私有", &db, "\u{2029}"].concat();
            let config = pg_config(&p, Some(&fake), &db)?;
            assert_eq!(config.get_user(), Some(p.user.as_str()));
            assert_eq!(config.get_dbname(), Some(db.as_str()));
            assert!(config.get_password() == Some(fake.as_bytes()));
        }
        Ok(())
    }

    #[test]
    fn deadline_accepts_ready_results_and_stops_pending_work() {
        let runtime = Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(async {
            let result = connect_with_timeout(Duration::ZERO, ready(Ok(7))).await;
            assert_eq!(result, Ok(7));
            let timeout = connect_with_timeout::<()>(Duration::ZERO, pending()).await;
            assert_eq!(timeout.unwrap_err(), TIMED_OUT);
            let error = ["bad_option=", "fake-only"].concat().parse::<Config>().unwrap_err();
            let failed = connect_with_timeout::<()>(CONNECT_TIMEOUT, ready(Err(error))).await;
            let message = failed.unwrap_err();
            assert_ne!(message, TIMED_OUT);
            assert!(!message.contains("fake-only") && !message.contains("bad_option"));
        });
    }

    #[test]
    fn socket_errors_use_the_kind_without_disclosing_details() {
        let detail = ["password=", "fake-only"].concat();
        let timeout = io::Error::new(io::ErrorKind::TimedOut, detail.clone());
        assert_eq!(connect_error(&timeout), TIMED_OUT);
        let refused = io::Error::new(io::ErrorKind::ConnectionRefused, detail.clone());
        assert_eq!(connect_error(&refused), "PostgreSQL 连接被拒绝");
        let other = io::Error::other(format!("timed out: {detail}"));
        assert_ne!(connect_error(&other), TIMED_OUT);
        assert!(!connect_error(&other).contains("fake-only"));
    }

    #[test]
    fn server_errors_only_expose_local_messages() {
        assert!(server_error("28P01").contains("认证失败"));
        assert!(server_error("42501").contains("权限不足"));
        assert!(server_error("23505").contains("唯一约束"));
        assert!(server_error("57014").contains("超时"));
        assert_ne!(server_error("57014"), CLOSED);
        let fake = ["28P01 password=", "fake-only"].concat();
        for code in ["", "FAKE!", &fake, "connection reset"] {
            assert_eq!(server_error(code), "PostgreSQL 服务器返回错误");
        }
    }

    #[test]
    fn text_parameters_preserve_precision_and_type_specific_spelling() {
        for (ty, raw) in [
            (Type::INT8, "-9223372036854775808"),
            (Type::NUMERIC, "1234567890123456789012345678.000000000001"),
            (Type::FLOAT8, "-Infinity"),
            (Type::NUMERIC, "NaN"),
            (Type::TIMESTAMPTZ, "2024-02-29 23:59:59.123456+05:30"),
            (Type::UUID, "00000000-0000-0000-0000-000000000001"),
            (Type::TEXT_ARRAY, r#"{NULL,"NULL","","名,称"}"#),
            (Type::JSONB, r#"{"x":9007199254740993,"y":null}"#),
            (Type::UNKNOWN, "未识别类型"),
            (Type::TEXT, ""),
        ] {
            let mut buffer = BytesMut::new();
            let value = Text(Some(raw.into()));
            assert!(matches!(value.encode_format(&ty), Format::Text));
            assert!(matches!(value.to_sql_checked(&ty, &mut buffer), Ok(IsNull::No)));
            assert_eq!(&buffer[..], raw.as_bytes());
            buffer.clear();
            assert!(matches!(Text(None).to_sql_checked(&ty, &mut buffer), Ok(IsNull::Yes)));
            assert!(buffer.is_empty());
        }
    }

    #[test]
    fn invalid_text_cannot_leak_through_debug_or_a_partial_bind() {
        let detail = ["password=", "fake-only"].concat();
        let value = Text(Some(format!("{detail}\0tail")));
        let mut buffer = BytesMut::from("prefix");
        assert!(!format!("{value:?}").contains(&detail));
        let err = value.to_sql_checked(&Type::TEXT, &mut buffer).err().unwrap();
        assert!(!err.to_string().contains(&detail));
        assert_eq!(&buffer[..], b"prefix");
    }

    #[test]
    fn multibyte_field_limit_is_inclusive_for_both_results_and_binds() -> Result<()> {
        let mut value = "🚆".repeat(MAX_FIELD_BYTES / 4);
        let mut output = QueryOutput::default();
        output.start_rows(vec!["id".into(), "value".into()]);
        output.row([Ok(None), Ok(Some(value.as_str()))].into_iter())?;
        assert!(output.grid.rows[0][1].as_deref() == Some(value.as_str()));
        let mut buffer = BytesMut::new();
        let text = Text(Some(value));
        assert!(matches!(text.to_sql_checked(&Type::TEXT, &mut buffer), Ok(IsNull::No)));
        assert_eq!(buffer.len(), MAX_FIELD_BYTES);
        value = text.0.unwrap();
        value.push('x');
        let cells = [Ok(Some("next")), Ok(Some(value.as_str()))];
        assert_eq!(output.row(cells.into_iter()).unwrap_err(), FIELD_TOO_LONG);
        assert_eq!(output.grid.rows.len(), 1);
        let error = Text(Some(value)).to_sql_checked(&Type::TEXT, &mut buffer).err().unwrap();
        assert!(error.to_string() == FIELD_TOO_LONG);
        assert_eq!(buffer.len(), MAX_FIELD_BYTES);
        Ok(())
    }

    #[test]
    fn catalog_identifiers_and_resolved_types_have_separate_limits() -> Result<()> {
        let name = "表".repeat(21);
        let secret = ["fake", "-detail"].concat();
        for bad in [String::new(), format!("{name}x"), format!("col\0{secret}")] {
            assert!(CatalogText(bad.as_bytes()).name().unwrap_err() == INVALID_CATALOG);
        }
        let label = format!(r#""{}"."{}""#, "模".repeat(21), "域".repeat(21));
        let column = |ty: &str, oid| {
            map_column(CatalogText(name.as_bytes()).name()?, ty.into(), false, 0, false, oid)
        };
        for (ty, oid) in [("", 1), ("　 ", 1), (&secret[..], 0)] {
            assert!(column(ty, oid).unwrap_err() == INVALID_CATALOG);
        }
        let c = column(&label, u32::MAX)?;
        assert_eq!((c.name, c.data_type), (name.clone(), label.clone()));
        assert!(!c.read_only);
        assert!(column(&label, Type::BYTEA_ARRAY.oid())?.read_only);
        Ok(())
    }

    #[test]
    fn native_type_labels_do_not_decide_editability() -> Result<()> {
        for (label, oid, protected, expected) in [
            ("bytea[]", Type::BYTEA_ARRAY.oid(), false, true),
            ("文件域", Type::BYTEA.oid(), false, true),
            ("bytea", Type::BYTEA.oid(), false, true),
            ("bytea", 123_456, false, false),
            ("numeric(64,19)", Type::NUMERIC.oid(), true, true),
            ("timestamp(6) with time zone", Type::TIMESTAMPTZ.oid(), false, false),
            ("integer[]", Type::INT4_ARRAY.oid(), false, false),
            (r#""业务"."自定义""#, 123_457, false, false),
        ] {
            let column = map_column("a".into(), label.into(), true, 0, protected, oid)?;
            assert_eq!(column.data_type, label);
            assert_eq!(column.read_only, expected);
            assert!(column.nullable && column.pk == 0);
        }
        Ok(())
    }

    #[test]
    fn invalid_key_ordinal_does_not_wrap_or_expose_metadata() -> Result<()> {
        let key = |position| {
            map_column("key".into(), "bigint".into(), false, position, false, Type::INT8.oid())
        };
        for bad in [-1, i32::MIN] {
            assert_eq!(key(bad).unwrap_err(), "PostgreSQL 主键序号无效");
        }
        let column = key(2)?;
        assert_eq!(column.pk, 2);
        assert!(!column.nullable && !column.read_only);
        Ok(())
    }

    #[test]
    fn type_and_schema_failures_use_exact_local_messages() {
        for (code, hint) in [
            ("3F000", "模式不存在"),
            ("22001", "长度"),
            ("22003", "数值"),
            ("22007", "日期或时间"),
            ("22008", "日期或时间"),
            ("42804", "类型"),
            ("428C9", "生成列"),
        ] {
            let message = server_error(code);
            assert!(message.contains(hint));
            assert_ne!(message, CLOSED);
            let detail = [code, " password=", "fake-only"].concat();
            assert_eq!(server_error(&detail), "PostgreSQL 服务器返回错误");
        }
    }

    #[test]
    fn driver_error_fields_cannot_override_sqlstate_or_trigger_replay() {
        use tokio::io::{duplex, AsyncWriteExt};

        // Feed an ErrorResponse directly to the protocol decoder. Neither
        // endpoint of the in-memory stream can resolve or dial an address.
        let runtime = Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(async {
            let config = pg_config(&profile(), None, "").unwrap();
            for (code, expected) in [
                ("22003", "PostgreSQL 数值超出范围"),
                ("22021", "PostgreSQL 字符编码无效或无法转换"),
                ("22P05", "PostgreSQL 字符编码无效或无法转换"),
                ("22P03", "PostgreSQL 二进制数据格式错误"),
                ("ZZ999", "PostgreSQL 服务器返回错误"),
            ] {
                let (client, mut peer) = duplex(1024);
                let secret = ["fake", "-only"].concat();
                let detail = ["postgresql", "://reader:", &secret, "@db.invalid/db"].concat();
                let fields = format!(
                    "SFATAL\0C{code}\0Mconnection closed\0D{detail}\0H{detail}\0q{detail}\0\0"
                );
                peer.write_u8(b'E').await.unwrap();
                peer.write_u32(4 + fields.len() as u32).await.unwrap();
                peer.write_all(fields.as_bytes()).await.unwrap();
                let error = tokio::time::timeout(
                    Duration::from_secs(1),
                    config.connect_raw(client, tokio_postgres::NoTls),
                )
                .await
                .unwrap()
                .err()
                .unwrap();
                assert!(error.as_db_error().unwrap().detail() == Some(detail.as_str()));
                let message = pg_error(error);
                assert!(message == expected);
                assert_ne!(message, CLOSED);
                assert!(!message.contains(&secret));
            }
        });
    }

    #[test]
    fn startup_errors_drop_private_details_and_untrusted_codes() {
        use tokio::io::{duplex, AsyncWriteExt};

        let runtime = Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(async {
            let fake = ["fake", "-startup", "-密"].concat();
            let detail = ["postgresql", "://reader:", &fake, "@db.invalid/demo"].concat();
            let config = pg_config(&profile(), Some(&fake), "").unwrap();
            for (code, expected) in [
                ("08P01", "PostgreSQL 协议错误"),
                ("53300", "PostgreSQL 连接数已达上限"),
                ("57P03", "PostgreSQL 暂时无法接受连接"),
                (&fake[..], "PostgreSQL 服务器返回错误"),
            ] {
                let (client, mut peer) = duplex(1024);
                let body = format!("SFATAL\0C{code}\0M{CLOSED} {detail}\0D{detail}\0\0");
                peer.write_u8(b'E').await.unwrap();
                peer.write_u32(4 + body.len() as u32).await.unwrap();
                peer.write_all(body.as_bytes()).await.unwrap();
                let connect = config.connect_raw(client, tokio_postgres::NoTls);
                let result = connect_with_timeout(CONNECT_TIMEOUT, connect).await;
                assert!(result.is_err_and(|e| e == expected));
            }
        });
    }

    #[test]
    fn empty_catalog_binds_raw_names_twice_without_fallback() {
        let table = Table {
            schema: "模\"式".into(),
            name: "表\"🚆".into(),
            view: false,
        };
        let mut calls = 0;
        let structure = read_structure(&table, |sql, names, _| {
            assert_eq!(names, ["模\"式", "表\"🚆"]);
            assert!(sql.contains("n.nspname::text = $1 AND t.relname::text = $2"));
            assert!(!sql.contains(&table.schema) && !sql.contains(&table.name));
            match calls {
                0 => {
                    assert!(sql.contains("a.attgenerated"));
                    assert!(sql.contains("a.attidentity = 'a' AND k.ord IS NULL"));
                    assert!(sql.contains("t.relkind IN ('v', 'm')"));
                    assert!(sql.contains("a.attnotnull OR base.typnotnull"));
                    assert!(sql.contains("WITH RECURSIVE chain AS"));
                    assert!(sql.contains("ty.oid = a.atttypid"));
                    assert!(sql.contains("c.typnotnull OR ty.typnotnull"));
                    assert!(sql.contains("ty.oid = c.typbasetype"));
                    assert!(sql.contains("WHERE c.typtype = 'd'"));
                    assert!(sql.contains("FROM chain WHERE typtype <> 'd'"));
                }
                1 => assert!(sql.contains("pg_catalog.pg_get_indexdef")),
                _ => panic!("unexpected catalog fallback"),
            }
            calls += 1;
            Ok(vec![])
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert!(structure.columns.is_empty() && structure.indexes.is_empty());
    }

    #[test]
    fn invalid_names_and_catalog_errors_stop_structure_lookup() {
        let mut table = Table {
            schema: "public".into(),
            name: "示例".into(),
            view: false,
        };
        for fail_at in [1, 2] {
            let mut calls = 0;
            let error = read_structure(&table, |_, _, _| {
                calls += 1;
                if calls == fail_at {
                    return Err(TIMED_OUT.into());
                }
                Ok(vec![])
            })
            .unwrap_err();
            assert_eq!(error, TIMED_OUT);
            assert_eq!(calls, fail_at);
        }
        for (schema, name) in [("", "表"), ("　", "表"), ("模式", ""), ("模式", "a.b")] {
            table.schema = schema.into();
            table.name = name.into();
            assert!(read_structure(&table, |_, _, _| panic!("unexpected catalog call")).is_err());
        }
    }

    #[test]
    fn invisible_or_prequalified_components_never_reach_either_catalog() {
        for invalid in ["\u{feff}　\u{200b}", "a.*", r#""a"."b""#, "a--b", "a;b"] {
            for (schema, name) in [(invalid, "t"), ("s", invalid)] {
                let table = Table {
                    schema: schema.into(),
                    name: name.into(),
                    view: true,
                };
                let message = read_structure(&table, |_, _, _| panic!("unexpected lookup"))
                    .unwrap_err();
                assert!(!message.contains(invalid));
            }
        }
    }

    #[test]
    fn empty_rows_preserve_headers_and_zero_commands_report_counts() {
        let mut output = QueryOutput::default();
        assert!(output.grid.rows.is_empty() && output.grid.affected.is_none());
        output.start_rows(vec!["列\"名".into(), "列\"名".into()]);
        output.complete(0);
        assert_eq!(output.grid.columns, ["列\"名", "列\"名"]);
        assert!(output.grid.rows.is_empty() && output.grid.affected.is_none());
        assert!(!output.grid.truncated);

        output.complete(0);
        assert!(output.grid.columns.is_empty() && output.grid.rows.is_empty());
        assert_eq!(output.grid.affected, Some(0));
        output.complete(2);
        assert_eq!(output.grid.affected, Some(2));
        output.start_rows(vec![]);
        output.row(std::iter::empty()).unwrap();
        output.complete(1);
        assert_eq!(output.grid.rows, [Vec::<Cell>::new()]);
        assert!(output.grid.affected.is_none());
    }

    #[test]
    fn zero_field_empty_result_discards_counts_and_previous_rows() {
        let mut output = QueryOutput::default();
        output.start_rows(vec!["old".into()]);
        output.row([Ok(Some("stale"))].into_iter()).unwrap();
        output.complete(1);
        output.complete(u64::MAX);
        output.start_rows(vec![]);
        output.complete(0);
        assert!(output.grid.columns.is_empty() && output.grid.rows.is_empty());
        assert!(output.grid.affected.is_none() && !output.grid.truncated);
        assert!(output.grid.total.is_none() && output.grid.structure.is_none());
    }

    #[test]
    fn rows_must_match_the_active_description_even_when_empty() {
        let mut output = QueryOutput::default();
        assert!(output.row(std::iter::empty()).is_err());
        output.start_rows(vec!["a".into()]);
        assert!(output.row(std::iter::empty()).is_err());
        assert!(output.row([Ok(None), Ok(None)].into_iter()).is_err());
        assert!(output.grid.rows.is_empty());
        output.complete(0);
        assert!(output.row([Ok(None)].into_iter()).is_err());
    }

    #[test]
    fn failed_cell_does_not_expose_an_error_source_or_append_a_partial_row() {
        let mut output = QueryOutput::default();
        output.start_rows(vec!["a".into(), "b".into()]);
        let error = ["bad_option=", "fake-only"].concat().parse::<Config>().unwrap_err();
        let cells = [Ok(Some("first")), Err(error)];
        let message = output.row(cells.into_iter()).unwrap_err();
        assert_eq!(message, "PostgreSQL 通信或数据解码失败");
        assert!(output.grid.rows.is_empty());
    }

    // Exercise tokio-postgres' decoders using only an in-process transport.
    // Each reply waits for the corresponding frontend message before writing.
    fn scripted_pg(replies: Vec<(u8, Vec<u8>)>) -> Pg {
        use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};

        let runtime = Builder::new_current_thread().enable_time().build().unwrap();
        let client = runtime.block_on(async {
            let (stream, mut peer) = duplex(4096);
            tokio::spawn(async move {
                let respond = async {
                    let size = peer.read_u32().await.unwrap();
                    peer.read_exact(&mut vec![0; size as usize - 4]).await.unwrap();
                    // AuthenticationOk, ReadyForQuery
                    peer.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").await.unwrap();
                    for (until, reply) in replies {
                        loop {
                            let tag = peer.read_u8().await.unwrap();
                            let size = peer.read_u32().await.unwrap();
                            peer.read_exact(&mut vec![0; size as usize - 4]).await.unwrap();
                            if tag == until {
                                break;
                            }
                        }
                        peer.write_all(&reply).await.unwrap();
                    }
                    pending::<()>().await
                };
                let _ = tokio::time::timeout(Duration::from_secs(5), respond).await;
            });
            let config = pg_config(&profile(), None, "").unwrap();
            let (client, connection) = config.connect_raw(stream, tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(connection);
            client
        });
        Pg { client, runtime }
    }

    // A text RowDescription and DataRow for simple queries, or a prepared
    // statement description followed by a binary DataRow for the catalog.
    fn result_script(fields: &[(&str, Type, Option<&[u8]>)], binary: bool, prior: usize) -> Pg {
        scripted_pg(result_replies(fields, binary.then_some(&[]), prior))
    }

    fn result_replies(
        fields: &[(&str, Type, Option<&[u8]>)],
        params: Option<&[Type]>,
        prior: usize,
    ) -> Vec<(u8, Vec<u8>)> {
        use bytes::BufMut;

        fn frame(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
            out.put_u8(tag);
            out.put_u32(4 + body.len() as u32);
            out.extend_from_slice(body);
        }
        let mut desc = Vec::new();
        let mut row = Vec::new();
        desc.put_u16(fields.len() as u16);
        row.put_u16(fields.len() as u16);
        for (name, ty, value) in fields {
            desc.extend_from_slice(name.as_bytes());
            desc.extend_from_slice(&[0; 7]); // terminator, table OID, attribute number
            desc.put_u32(ty.oid());
            desc.put_i16(-1);
            desc.put_i32(-1);
            desc.put_i16(0);
            match value {
                Some(bytes) => {
                    row.put_i32(bytes.len() as i32);
                    row.extend_from_slice(bytes);
                }
                None => row.put_i32(-1),
            }
        }
        let mut replies = Vec::new();
        let mut out = Vec::new();
        if let Some(params) = params {
            frame(&mut out, b'1', b""); // ParseComplete
            let mut description = Vec::new();
            description.put_u16(params.len() as u16);
            for ty in params {
                description.put_u32(ty.oid());
            }
            frame(&mut out, b't', &description);
        }
        frame(&mut out, b'T', &desc);
        if params.is_some() {
            frame(&mut out, b'Z', b"I");
            replies.push((b'S', std::mem::take(&mut out)));
            frame(&mut out, b'2', b""); // BindComplete
        }
        for _ in 0..prior {
            assert_eq!(fields.len(), 1);
            frame(&mut out, b'D', b"\0\x01\xff\xff\xff\xff"); // one NULL
        }
        frame(&mut out, b'D', &row);
        frame(&mut out, b'C', format!("SELECT {}\0", prior + 1).as_bytes());
        frame(&mut out, b'Z', b"I");
        replies.push((if params.is_some() { b'S' } else { b'Q' }, out));
        replies
    }

    #[test]
    fn query_errors_hide_all_server_fields_and_never_request_a_retry() {
        use bytes::BufMut;

        let secret = ["fake", "-query", "-口令"].concat();
        let detail = ["postgresql", "://reader:", &secret, "@db.invalid/demo"].concat();
        for (code, expected) in [
            ("22023", "PostgreSQL 参数值无效"),
            ("22026", "PostgreSQL 字符串长度不匹配"),
            ("42P02", "PostgreSQL 参数未定义"),
            ("42P08", "PostgreSQL 参数类型有歧义"),
            ("42P18", "PostgreSQL 无法确定参数类型"),
            ("54000", "PostgreSQL 超出服务器处理上限"),
            ("XX999", "PostgreSQL 服务器返回错误"),
        ] {
            let fields = format!(
                "SERROR\0C{code}\0M{CLOSED} {detail}\0D{detail}\0H{detail}\0\
                 q{detail}\0W{detail}\0s{detail}\0t{detail}\0c{detail}\0\0"
            );
            let mut reply = vec![b'E'];
            reply.put_u32(4 + fields.len() as u32);
            reply.extend_from_slice(fields.as_bytes());
            reply.extend_from_slice(b"Z\0\0\0\x05I");
            let mut pg = scripted_pg(vec![(b'Q', reply)]);
            let message = pg.query("SELECT 1").err().unwrap();
            assert!(message == expected);
            assert!(!pg.is_connection_error(&message));
        }
    }

    #[test]
    fn query_alias_limit_counts_wire_bytes_without_restricting_data_controls() -> Result<()> {
        let mut name = "数".repeat((MAX_FIELD_BYTES - 2) / 3);
        name.push_str("\r\n");
        assert_eq!(name.len(), MAX_FIELD_BYTES);
        let text = "真\u{206a}\u{ad}\u{e0100}\n";
        {
            let fields = [(name.as_str(), Type::TEXT, Some(text.as_bytes()))];
            let grid = result_script(&fields, false, 0).query("SELECT 1")?;
            assert!(grid.columns[0] == name);
            assert_eq!(grid.rows[0][0].as_deref(), Some(text));
        }
        name.push('x');
        let fields = [(name.as_str(), Type::TEXT, None)];
        let result = result_script(&fields, false, 0).query("SELECT 1");
        assert!(result.is_err_and(|e| e == FIELD_TOO_LONG));
        Ok(())
    }

    #[test]
    fn binary_catalog_flags_are_strict_but_query_bools_stay_text() -> Result<()> {
        let tables = |ty: Type, bytes: Option<&[u8]>| {
            let fields: &[(&str, Type, Option<&[u8]>)] = &[
                ("schema", Type::TEXT, Some(b"public")),
                ("table", Type::TEXT, Some("表".as_bytes())),
                ("view", ty, bytes),
            ];
            result_script(fields, true, 0).tables()
        };
        for (byte, view) in [(0, false), (1, true)] {
            assert_eq!(tables(Type::BOOL, Some(&[byte]))?[0].view, view);
        }
        let private = ["fake", "-flag"].concat();
        for (ty, bytes) in [
            (Type::BOOL, Some(&[2][..])),
            (Type::BOOL, Some(&[255])),
            (Type::BOOL, Some(b"t")),
            (Type::BOOL, Some(b"")),
            (Type::BOOL, Some(&[0, 1])),
            (Type::BOOL, Some(private.as_bytes())),
            (Type::BOOL, None),
            (Type::CHAR, Some(&[1])),
        ] {
            assert!(tables(ty, bytes).is_err_and(|e| e == "PostgreSQL 通信或数据解码失败"));
        }
        let fields: &[(&str, Type, Option<&[u8]>)] = &[
            ("标志", Type::BOOL, Some(b"t")),
            ("标志", Type::BOOL, Some(b"f")),
            ("标志", Type::BOOL, None),
            ("", Type::BOOL_ARRAY, Some(b"{t,NULL,f}")),
        ];
        let grid = result_script(fields, false, 0).query("SELECT 1")?;
        let row: Vec<_> = grid.rows[0].iter().map(Option::as_deref).collect();
        assert_eq!(row, [Some("t"), Some("f"), None, Some("{t,NULL,f}")]);
        Ok(())
    }

    #[test]
    fn simple_protocol_preserves_spelling_controls_and_distinct_nulls() -> Result<()> {
        let label = "列".repeat(40);
        let text = "👩\u{200d}💻e\u{301}\r\n\t\u{7f}\u{85}\u{2029}";
        let fields: &[(&str, Type, Option<&[u8]>)] = &[
            (&label, Type::INT8, Some(b"9223372036854775807")),
            (&label, Type::NUMERIC, Some(b"-0.00000000000000000000100")),
            ("", Type::BYTEA, Some(br"\x00ff")),
            ("", Type::TIMESTAMPTZ, Some(b"infinity")),
            ("空", Type::TEXT, Some(b"")),
            ("空", Type::TEXT, None),
            ("值", Type::UNKNOWN, Some(text.as_bytes())),
        ];
        let grid = result_script(fields, false, 0).query("SELECT 1")?;
        assert_eq!(grid.rows.len(), 1);
        for (i, (name, _, value)) in fields.iter().enumerate() {
            assert_eq!(grid.columns[i], *name);
            assert_eq!(grid.rows[0][i].as_deref().map(str::as_bytes), *value);
        }
        Ok(())
    }

    #[test]
    fn damaged_text_cannot_hide_after_the_last_retained_row() {
        let private = ["fake", "-detail"].concat();
        for (suffix, expected) in [
            (0xff, "PostgreSQL 通信或数据解码失败"),
            (0, "PostgreSQL 文本字段不能包含空字符"),
        ] {
            let mut bytes = private.as_bytes().to_vec();
            bytes.push(suffix);
            for prior in [0, MAX_ROWS] {
                let fields = [("值", Type::TEXT, Some(bytes.as_slice()))];
                let result = result_script(&fields, false, prior).query("SELECT 1");
                assert!(result.is_err_and(|message| message == expected));
            }
        }
    }

    #[test]
    fn hex_bytea_budget_includes_the_prefix_after_truncation() -> Result<()> {
        let mut hex = br"\x".to_vec();
        hex.resize(MAX_FIELD_BYTES, b'f');
        let fields = [("data", Type::BYTEA, Some(hex.as_slice()))];
        let grid = result_script(&fields, false, MAX_ROWS).query("SELECT 1")?;
        assert!(grid.truncated && grid.rows.len() == MAX_ROWS);
        assert!(grid.rows.iter().all(|r| r[0].is_none()));

        hex.extend_from_slice(b"00"); // one more source byte
        let fields = [("data", Type::BYTEA, Some(hex.as_slice()))];
        let result = result_script(&fields, false, MAX_ROWS).query("SELECT 1");
        assert!(result.is_err_and(|e| e == FIELD_TOO_LONG));
        Ok(())
    }

    #[test]
    fn invalid_edits_leave_the_first_wire_reply_for_the_next_query() -> Result<()> {
        let fields = [("ok", Type::INT4, Some(&b"1"[..]))];
        let mut pg = result_script(&fields, false, 0);
        let sql = "UPDATE t SET v = $1 WHERE a = $2 AND b = $3";
        let fake = ["fake", "-update", "-私有"].concat();
        for i in 0..3 {
            let mut params = vec![None, Some("甲".into()), Some("乙".into())];
            params[i] = Some([&fake[..], "\0", "tail"].concat());
            let result = pg.update(sql, params);
            assert!(result.is_err_and(|e| e == "PostgreSQL 文本字段不能包含空字符"));
        }
        let mut full = "🚆".repeat(MAX_FIELD_BYTES / 4);
        full.push('x');
        let result = pg.update(sql, vec![None, Some(fake), Some(full)]);
        assert!(result.is_err_and(|e| e == FIELD_TOO_LONG));
        // No BEGIN, parse, bind or rollback should have consumed the response.
        let grid = pg.query("SELECT 1")?;
        assert_eq!(grid.rows[0][0].as_deref(), Some("1"));
        Ok(())
    }

    fn scripted_structure(
        columns: &[(&str, Type, Option<&[u8]>)],
        indexes: &[(&str, Type, Option<&[u8]>)],
    ) -> Result<Structure> {
        let table = Table { schema: "s".into(), name: "t".into(), view: false };
        read_structure(&table, |sql, _, types| {
            let fields = if sql == COLUMNS { columns } else { indexes };
            if fields.is_empty() {
                return Ok(vec![]);
            }
            result_script(fields, true, 0).catalog("SELECT 1", &[], types)
        })
    }

    #[test]
    fn binary_catalog_checks_the_actual_wire_type_nullability_and_oid() -> Result<()> {
        let read = |ty: Type, bytes: Option<&[u8]>| {
            let fields: &[(&str, Type, Option<&[u8]>)] = &[
                ("name", Type::TEXT, Some("主键".as_bytes())),
                ("type", Type::TEXT, Some("自定义域".as_bytes())),
                ("nullable", Type::BOOL, Some(&[0])),
                ("position", Type::INT4, Some(&1_i32.to_be_bytes())),
                ("protected", Type::BOOL, Some(&[0])),
                ("oid", ty, bytes),
            ];
            scripted_structure(fields, &[])
        };
        let oid = Type::BYTEA.oid().to_be_bytes();
        let structure = read(Type::OID, Some(&oid))?;
        let column = &structure.columns[0];
        assert!(column.read_only && !column.nullable && column.pk == 1);
        assert_eq!(column.data_type, "自定义域");
        for (ty, value) in [
            (Type::INT4, Some(&oid[..])),
            (Type::OID, None),
            (Type::OID, Some(&oid[..3])),
        ] {
            assert_eq!(read(ty, value).unwrap_err(), "PostgreSQL 通信或数据解码失败");
        }
        assert_eq!(read(Type::OID, Some(&[0; 4])).unwrap_err(), INVALID_CATALOG);
        Ok(())
    }

    #[test]
    fn catalog_projections_reject_extra_or_missing_fields() {
        let fields: &[(&str, Type, Option<&[u8]>)] = &[
            ("name", Type::TEXT, Some(b"db")),
            ("flag", Type::BOOL, Some(&[1])),
            ("def", Type::TEXT, Some(b"index")),
            ("extra", Type::TEXT, Some(b"extra")),
        ];
        let databases = result_script(&fields[..2], true, 0).databases();
        assert!(databases.is_err_and(|e| e == INVALID_CATALOG));
        let tables = result_script(&fields[..2], true, 0).tables();
        assert!(tables.is_err_and(|e| e == INVALID_CATALOG));
        assert!(scripted_structure(fields, &[]).is_err_and(|e| e == INVALID_CATALOG));
        assert!(scripted_structure(&[], fields).is_err_and(|e| e == INVALID_CATALOG));
    }

    #[test]
    fn empty_catalog_still_requires_the_declared_text_projection() -> Result<()> {
        let empty = |ty| {
            let mut replies = result_replies(&[("db", ty, None)], Some(&[]), 0);
            // BindComplete, CommandComplete (SELECT 0), ReadyForQuery. No DataRow.
            replies[1].1 = b"2\0\0\0\x04C\0\0\0\x0dSELECT 0\0Z\0\0\0\x05I".to_vec();
            scripted_pg(replies).databases()
        };
        assert!(empty(Type::TEXT)?.is_empty());
        for ty in [Type::NAME, Type::VARCHAR, Type::BPCHAR, Type::UNKNOWN] {
            assert!(empty(ty).is_err_and(|e| e == DECODE_ERROR));
        }
        Ok(())
    }

    #[test]
    fn catalog_parameter_description_must_match_both_text_names() -> Result<()> {
        let fields = [("db", Type::TEXT, Some(&b"ok"[..]))];
        let read = |params: &[Type], names: &[&str]| {
            let replies = result_replies(&fields, Some(params), 0);
            scripted_pg(replies).catalog("SELECT $1::text || $2::text", names, &[Type::TEXT])
        };
        let names = ["模\"式", "表🚆"];
        let pair = [Type::TEXT, Type::TEXT];
        let rows = read(&pair, &names)?;
        assert_eq!(rows[0].try_get::<_, &str>(0).unwrap(), "ok");
        for params in [&[][..], &[Type::TEXT], &[Type::TEXT, Type::TEXT, Type::TEXT]] {
            assert!(read(params, &names).is_err_and(|e| e == INVALID_CATALOG));
        }
        assert!(read(&pair, &[]).is_err_and(|e| e == INVALID_CATALOG));
        for ty in [Type::NAME, Type::VARCHAR, Type::BPCHAR, Type::UNKNOWN, Type::BYTEA] {
            for params in [[ty.clone(), Type::TEXT], [Type::TEXT, ty]] {
                assert!(read(&params, &names).is_err_and(|e| e == DECODE_ERROR));
            }
        }
        Ok(())
    }

    #[test]
    fn string_compatible_types_cannot_replace_catalog_text() {
        let fake = ["fake", "-catalog", "-字段"].concat();
        let tables: &[(&str, Type, Option<&[u8]>)] = &[
            ("schema", Type::NAME, Some(fake.as_bytes())),
            ("table", Type::TEXT, Some(b"t")),
            ("view", Type::BOOL, Some(&[0])),
        ];
        let result = result_script(tables, true, 0).tables();
        assert!(result.is_err_and(|e| e == DECODE_ERROR));
        let indexes: &[(&str, Type, Option<&[u8]>)] = &[
            ("name", Type::TEXT, Some(b"idx")),
            ("unique", Type::BOOL, Some(&[1])),
            ("def", Type::VARCHAR, Some(fake.as_bytes())),
        ];
        assert!(scripted_structure(&[], indexes).is_err_and(|e| e == DECODE_ERROR));
    }

    #[test]
    fn catalog_name_budget_precedes_utf8_validation_and_drops_private_bytes() -> Result<()> {
        let read = |value: Option<&[u8]>| {
            result_script(&[("db", Type::TEXT, value)], true, 0).databases()
        };
        let exact = "名".repeat(21);
        assert_eq!(read(Some(exact.as_bytes()))?, [exact]);
        let mut raw = ["fake", "-private", "-字段"].concat().into_bytes();
        raw.resize(NAME_BYTES - 1, b'x');
        raw.push(0xff);
        assert!(read(Some(&raw)).is_err_and(|e| e == DECODE_ERROR));
        raw.push(b'x');
        assert!(read(Some(&raw)).is_err_and(|e| e == INVALID_CATALOG));
        assert!(read(None).is_err_and(|e| e == DECODE_ERROR));
        Ok(())
    }

    #[test]
    fn oversized_catalog_text_with_a_broken_tail_returns_the_length_error() {
        let mut raw = ["password", "=", "fake", "-字段"].concat().into_bytes();
        raw.resize(MAX_FIELD_BYTES - 1, b'x');
        raw.push(0xf0); // incomplete four-byte character
        let read = |bytes: &[u8]| {
            let fields: &[(&str, Type, Option<&[u8]>)] = &[
                ("name", Type::TEXT, Some(b"idx")),
                ("unique", Type::BOOL, Some(&[0])),
                ("def", Type::TEXT, Some(bytes)),
            ];
            scripted_structure(&[], fields)
        };
        assert!(read(&raw).is_err_and(|e| e == DECODE_ERROR));
        raw.push(0x9a);
        assert!(read(&raw).is_err_and(|e| e == FIELD_TOO_LONG));
    }

    #[test]
    fn type_label_controls_are_preserved_but_cannot_authorize_an_edit() -> Result<()> {
        let read = |label: &str| {
            let fields: &[(&str, Type, Option<&[u8]>)] = &[
                ("name", Type::TEXT, Some(b"value")),
                ("type", Type::TEXT, Some(label.as_bytes())),
                ("nullable", Type::BOOL, Some(&[1])),
                ("position", Type::INT4, Some(&[0; 4])),
                ("protected", Type::BOOL, Some(&[0])),
                ("oid", Type::OID, Some(&u32::MAX.to_be_bytes())),
            ];
            scripted_structure(fields, &[])
        };
        for control in [
            '\t', '\r', '\n', '\u{7f}', '\u{85}', '\u{9f}', '\u{61c}', '\u{200f}',
            '\u{2028}', '\u{2029}', '\u{202e}', '\u{2067}', '\u{206f}',
        ] {
            let label = format!("\"域{control}名\"");
            let column = &read(&label)?.columns[0];
            assert!(column.read_only && column.data_type == label);
        }
        let label = "\"e\u{301}字\u{e0100}👩\u{200d}💻\"";
        let column = &read(label)?.columns[0];
        assert!(!column.read_only && column.data_type == label);
        let mut tail = "x".repeat(MAX_FIELD_BYTES - 3);
        tail.push('\u{2066}');
        assert!(read(&tail)?.columns[0].read_only);
        Ok(())
    }

    #[test]
    fn a_control_in_either_type_label_blocks_keyed_updates() -> Result<()> {
        let table = Table { schema: "s".into(), name: "t".into(), view: false };
        let edit = Edit {
            column: "v".into(),
            value: Some("文本".into()),
            keys: [("id".into(), "1".into())].into(),
        };
        let update = |key: &str, value: &str| {
            let columns = vec![
                map_column("id".into(), key.into(), false, 1, false, Type::INT4.oid())?,
                map_column("v".into(), value.into(), true, 0, false, Type::TEXT.oid())?,
            ];
            let structure = Structure { columns, indexes: vec![] };
            Driver::Postgres.update_sql(&table, &structure, &edit)
        };
        assert!(update("integer", "域\u{e0100}").is_ok());
        assert!(update("integer", "域\u{2067}名").is_err_and(|e| e.contains("不可编辑")));
        assert!(update("域\u{2028}名", "text").is_err_and(|e| e.contains("无法用该类型的主键定位")));
        Ok(())
    }

    #[test]
    fn catalog_type_labels_and_index_definitions_have_independent_byte_limits() -> Result<()> {
        let read = |text: &str, is_type: bool| {
            let columns: &[(&str, Type, Option<&[u8]>)] = &[
                ("name", Type::TEXT, Some(b"c")),
                ("type", Type::TEXT, Some(text.as_bytes())),
                ("nullable", Type::BOOL, Some(&[1])),
                ("position", Type::INT4, Some(&[0; 4])),
                ("protected", Type::BOOL, Some(&[0])),
                ("oid", Type::OID, Some(&Type::TEXT.oid().to_be_bytes())),
            ];
            let indexes: &[(&str, Type, Option<&[u8]>)] = &[
                ("name", Type::TEXT, Some(b"idx")),
                ("unique", Type::BOOL, Some(&[1])),
                ("def", Type::TEXT, Some(text.as_bytes())),
            ];
            if is_type {
                scripted_structure(columns, &[])
            } else {
                scripted_structure(&[], indexes)
            }
        };
        let hidden = "　\u{6dd}\u{fff9}\u{1343f}";
        assert!(read(hidden, true).is_err_and(|e| e == INVALID_CATALOG));
        let mut full = "🚆".repeat(MAX_FIELD_BYTES / 4);
        assert!(read(&full, true)?.columns[0].data_type == full);
        assert!(read(&full, false)?.indexes[0].definition == full);
        full.push('x');
        for is_type in [true, false] {
            assert!(read(&full, is_type).is_err_and(|e| e == FIELD_TOO_LONG));
        }
        Ok(())
    }

    #[test]
    fn malformed_flags_types_and_ordinals_never_return_a_partial_structure() -> Result<()> {
        let private = ["fake", "-catalog"].concat();
        let ty = "字\u{e0100}域";
        let columns: &[(&str, Type, Option<&[u8]>)] = &[
            ("name", Type::TEXT, Some(b"col")),
            ("type", Type::TEXT, Some(ty.as_bytes())),
            ("nullable", Type::BOOL, Some(&[1])),
            ("position", Type::INT4, Some(&0_i32.to_be_bytes())),
            ("protected", Type::BOOL, Some(&[0])),
            ("oid", Type::OID, Some(&Type::TEXT.oid().to_be_bytes())),
        ];
        let indexes: &[(&str, Type, Option<&[u8]>)] = &[
            ("name", Type::TEXT, Some(b"idx")),
            ("unique", Type::BOOL, Some(&[1])),
            ("def", Type::TEXT, Some(private.as_bytes())),
        ];
        let structure = scripted_structure(columns, indexes)?;
        let c = &structure.columns[0];
        assert!(c.nullable && !c.read_only && c.data_type == ty);
        assert!(structure.indexes[0].unique);

        let decode = "PostgreSQL 通信或数据解码失败";
        let mut wrong = columns.to_vec();
        wrong[1].1 = Type::BPCHAR;
        assert!(scripted_structure(&wrong, indexes).is_err_and(|e| e == decode));
        let hidden = "　\u{ad}\u{2063}\u{e0100}".as_bytes();
        for (i, raw, expected) in [
            (1, hidden, INVALID_CATALOG),
            (1, &b"\xff"[..], decode),
            (2, &[2], decode),
            (3, &[0, 1], decode),
            (3, &[0; 5], decode),
            (4, &[255], decode),
        ] {
            let mut bad = columns.to_vec();
            bad[i].2 = Some(raw);
            assert!(scripted_structure(&bad, indexes).is_err_and(|e| e == expected));
        }
        let mut bad = indexes.to_vec();
        bad[1].2 = Some(&[2]);
        assert!(scripted_structure(columns, &bad).is_err_and(|e| e == decode));
        let nul = [&private[..], "\0", "tail"].concat();
        bad[1].2 = Some(&[0]);
        bad[2].2 = Some(nul.as_bytes());
        assert!(scripted_structure(columns, &bad)
            .is_err_and(|e| e == "PostgreSQL 文本字段不能包含空字符"));
        Ok(())
    }

    #[test]
    fn last_result_resets_rows_and_truncation_only_after_limit() {
        let mut output = QueryOutput::default();
        output.start_rows(vec!["a".into(), "b".into()]);
        for _ in 0..MAX_ROWS {
            output.row([Ok(None), Ok(Some(""))].into_iter()).unwrap();
        }
        assert_eq!(output.grid.rows[0], [None, Some(String::new())]);
        assert!(!output.grid.truncated);
        output.row([Ok(Some("超限")), Ok(None)].into_iter()).unwrap();
        output.complete(MAX_ROWS as u64 + 1);
        assert!(output.grid.truncated);
        assert_eq!(output.grid.rows.len(), MAX_ROWS);

        output.start_rows(vec!["新列".into()]);
        output.complete(0);
        assert_eq!(output.grid.columns, ["新列"]);
        assert!(output.grid.rows.is_empty() && !output.grid.truncated);
        assert!(output.grid.affected.is_none());
    }
}

// Use server deparsers for types, expressions, constraints and indexes.
// Owned serial sequences are restored as identity columns in a fresh schema.
const DUMP_DDL: &str = r#"
WITH rel AS (
 SELECT c.oid, format('%I.%I', n.nspname,c.relname) AS target
 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON c.relnamespace=n.oid
 WHERE n.nspname::text=$1 AND c.relname::text=$2 AND c.relkind='r'
), cols AS (
 SELECT r.*, a.attnum, a.attname, format_type(a.atttypid,a.atttypmod) AS ty,
        a.attgenerated, a.attidentity, a.attnotnull, pg_get_expr(d.adbin,d.adrelid) AS expr,
        pg_get_serial_sequence(r.target,a.attname) IS NOT NULL AS owned
 FROM rel r JOIN pg_catalog.pg_attribute a ON a.attrelid=r.oid
 LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum
 WHERE a.attnum>0 AND NOT a.attisdropped
)
SELECT 0 AS stage, attnum::int AS pos,
 format('%I %s%s%s',attname,ty,
   CASE WHEN attgenerated<>'' THEN ' GENERATED ALWAYS AS ('||expr||') '||
        CASE WHEN attgenerated='v' THEN 'VIRTUAL' ELSE 'STORED' END
        WHEN attidentity='a' THEN ' GENERATED ALWAYS AS IDENTITY'
        WHEN owned THEN ' GENERATED BY DEFAULT AS IDENTITY'
        WHEN expr IS NOT NULL THEN ' DEFAULT '||expr ELSE '' END,
   CASE WHEN attnotnull THEN ' NOT NULL' ELSE '' END) AS definition
 FROM cols
UNION ALL
 SELECT CASE WHEN k.contype='f' THEN 3 ELSE 1 END,0,
        format('ALTER TABLE %s ADD CONSTRAINT %I %s',target,k.conname,pg_get_constraintdef(k.oid))
 FROM rel r JOIN pg_catalog.pg_constraint k ON k.conrelid=r.oid WHERE k.contype IN ('p','u','c','f','x')
UNION ALL
 SELECT 2,0,pg_get_indexdef(i.indexrelid)
 FROM rel r JOIN pg_catalog.pg_index i ON i.indrelid=r.oid
 WHERE NOT EXISTS (SELECT FROM pg_catalog.pg_constraint k WHERE k.conindid=i.indexrelid AND k.conrelid=r.oid)
UNION ALL
 SELECT 2,0,format('SELECT setval(pg_get_serial_sequence(%L,%L), max(%I), true) FROM %s HAVING max(%I) > 0',
    target,attname,attname,target,attname)
 FROM cols WHERE owned
ORDER BY 1,2"#;

impl transfer::Transfer for Pg {
    fn stream(&mut self, sql: &str, emit: &mut transfer::Emit<'_>) -> Result<()> {
        self.runtime.block_on(async {
            let mut stream = Box::pin(self.client.simple_query_raw(sql).await.map_err(pg_error)?);
            while let Some(message) = stream.try_next().await.map_err(pg_error)? {
                if let SimpleQueryMessage::Row(row) = message {
                    let values = (0..row.len())
                        .map(|i| {
                            row.try_get(i)
                                .map_err(pg_error)?
                                .map(checked_text)
                                .transpose()
                        })
                        .collect::<Result<_>>()?;
                    emit(values, &[])?;
                }
            }
            Ok(())
        })
    }

    fn ddl(&mut self, table: &Table) -> Result<transfer::Ddl> {
        let rows = self.catalog(
            DUMP_DDL,
            &[&table.schema, &table.name],
            &[Type::INT4, Type::INT4, Type::TEXT],
        )?;
        let mut columns = Vec::new();
        let mut after = Vec::new();
        for row in rows {
            let text = CatalogText::get(&row, 2)?.text()?;
            let stage: i32 = row.try_get(0).map_err(pg_error)?;
            if stage == 0 {
                columns.push(text);
            } else {
                after.push((stage, text));
            }
        }
        if columns.is_empty() {
            return Err("仅支持 PostgreSQL 普通表的结构转储".into());
        }
        let create = format!(
            "CREATE TABLE {} (\n  {}\n)",
            Driver::Postgres.qualified(table),
            columns.join(",\n  ")
        );
        Ok(transfer::Ddl { create, after })
    }

    fn generated(&mut self, table: &Table) -> Result<Vec<String>> {
        self.catalog("SELECT a.attname::text FROM pg_catalog.pg_attribute a
            JOIN pg_catalog.pg_class c ON c.oid=a.attrelid
            JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
            WHERE n.nspname::text=$1 AND c.relname::text=$2 AND a.attgenerated<>'' AND NOT a.attisdropped",
            &[&table.schema,&table.name], &[Type::TEXT])?.iter().map(|row|CatalogText::get(row,0)?.name()).collect()
    }

    fn insert(
        &mut self,
        sql: &str,
        params: Vec<Cell>,
    ) -> std::result::Result<u64, transfer::InsertFailure> {
        self.runtime
            .block_on(self.client.execute_raw(sql, params.into_iter().map(Text)))
            .map_err(|err| {
                if err.code().is_some_and(|code| {
                    code.code().starts_with("22") || code.code().starts_with("23")
                }) {
                    transfer::InsertFailure::Row(pg_error(err))
                } else {
                    transfer::InsertFailure::Fatal(pg_error(err))
                }
            })
    }
}
