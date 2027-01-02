use super::*;
use mysql::{
    prelude::{FromRow, Queryable},
    Conn, DriverError, Opts, OptsBuilder, SslOpts, TxOpts, Value,
};
use std::net::{Ipv4Addr, Ipv6Addr};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(300);
// Local guard for the whole login including tenant/cluster suffixes.
// Individual servers may impose shorter account limits.
const MAX_LOGIN_CHARS: usize = 256;
// Allow multibyte U-labels before IDNA. Scoped IPv6 goes to the resolver raw.
const MAX_HOST_BYTES: usize = 254;
const INVALID_HOST: &str = "请填写单个有效的 MySQL 主机地址，端口请单独填写";
const DISCONNECTED: &str = "MySQL 连接已断开";
const TIMED_OUT: &str = "MySQL 连接超时";
const INVALID_ROW: &str = "MySQL 返回的目录字段格式不正确";
const INVALID_RESULT: &str = "MySQL 返回的结果行与列数不匹配";
const INVALID_TYPE: &str = "MySQL 返回的值与列类型不匹配";
const INVALID_INTEGER: &str = "MySQL 返回的整数超出列类型范围";
const INVALID_TEMPORAL: &str = "MySQL 返回的日期或时间格式不正确";
const INVALID_FLOAT: &str = "MySQL 返回的浮点数不是有限值";
// Limit each actual value independently of declared width and max_allowed_packet.
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;
const FIELD_TOO_LONG: &str = "MySQL 单个字段不能超过 8 MiB";

fn check_field_len(bytes: usize) -> Result<()> {
    if bytes > MAX_FIELD_BYTES {
        return Err(FIELD_TOO_LONG.into());
    }
    Ok(())
}

fn check_bindings(params: &[Cell]) -> Result<()> {
    for value in params.iter().flatten() {
        check_field_len(value.len())?;
    }
    Ok(())
}

fn layout_control(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}'
        )
}

// Same Unicode 16 Default_Ignorable_Code_Point and Format ranges as
// db-core's private is_blank. Check hosts before IDNA normalization.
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

fn has_password_option(name: &str) -> bool {
    const KEYS: &[&str] = &[
        "password", "pwd", "password1", "password2", "password3",
        "mysql_pwd", "mysql_password", "mysql_root_password",
    ];
    let space = |c: char| c.is_whitespace() || invisible(c);
    name.match_indices(['=', ':']).any(|(at, separator)| {
        // Invisible characters can both separate options and interrupt a
        // key in the same input. Keep the original boundary while matching.
        let left = name[..at].trim_end_matches(space);
        // Also recognize quoted keys in pasted connection objects. A bare
        // colon is common in real names, so require quotes for that form.
        let quote = left.chars().next_back().filter(|&c| matches!(c, '\'' | '"'));
        if separator == ":" && quote.is_none() {
            return false;
        }
        KEYS.iter().any(|key| {
            let mut prefix = left.chars();
            if quote.is_some() {
                prefix.next_back();
            }
            for expected in key.chars().rev() {
                let Some(c) = prefix.rfind(|&c| !invisible(c)) else {
                    return false;
                };
                if !c.eq_ignore_ascii_case(&expected) {
                    return false;
                }
            }
            if quote.is_some() && prefix.rfind(|&c| !invisible(c)) != quote {
                return false;
            }
            let mut before = prefix.next_back();
            if before == Some('-') && prefix.rfind(|&c| !invisible(c)) == Some('-') {
                before = prefix.next_back();
            }
            before.is_none_or(|c| space(c) || matches!(c, '?' | '&' | ';' | ',' | '=' | '(' | '{'))
        })
    })
}

// Only inspect a bounded copy for pasted credentials. Keep the actual spelling
// of legitimate accounts (including joiners, tenant and cluster suffixes).
fn invalid_login_field(name: &str) -> bool {
    if name.chars().any(layout_control) || has_password_option(name) {
        return true;
    }
    let visible = if name.chars().any(invisible) {
        Cow::Owned(name.chars().filter(|&c| !invisible(c)).collect::<String>())
    } else {
        Cow::Borrowed(name)
    };
    visible.trim().is_empty()
        || visible.contains("://")
        // Pasting just the user info can leave an empty host after '@'.
        || name.rsplit_once('@').is_some_and(|(info, _)| {
            info.split_once(':').is_some_and(|(_, value)| !value.is_empty())
        })
}

// run() can receive a Profile directly, bypassing the registry's host checks.
fn mysql_host(host: &str) -> Result<Cow<'_, str>> {
    // Check the original spelling before IDNA can discard format characters.
    if host.len() > MAX_HOST_BYTES * 4
        || (host.len() > MAX_HOST_BYTES && (host.is_ascii() || host.contains(':')))
        || host.chars().any(|c| c.is_whitespace() || layout_control(c) || invisible(c))
        || host.contains(['@', '/', '\\', '?', '#', ',', ';', '='])
    {
        return Err(INVALID_HOST.into());
    }
    if host.contains(':') {
        let address = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        // mysql expects brackets for IPv6. Scoped addresses must instead
        // reach the system resolver as bare address%zone strings.
        if let Some((ip, zone)) = address.split_once('%') {
            if ip.parse::<Ipv6Addr>().is_err()
                || zone.is_empty()
                || zone.contains(['%', ':', '[', ']'])
            {
                return Err(INVALID_HOST.into());
            }
            return Ok(Cow::Borrowed(address));
        }
        let ip = address.parse::<Ipv6Addr>().map_err(|_| INVALID_HOST)?;
        return Ok(Cow::Owned(format!("[{ip}]")));
    }
    if host.contains(['[', ']', '%']) {
        return Err(INVALID_HOST.into());
    }
    Ok(Cow::Borrowed(host))
}

fn valid_hostname(input: &str, parsed: &str) -> bool {
    // Check DNS lengths after IDNA conversion. For numeric hosts require a
    // dotted quad in the input too: URL parsing accepts e.g. 127.1 and hex.
    let name = parsed.strip_suffix('.').unwrap_or(parsed);
    // On URL parse failure mysql may keep the original host. Do not let
    // overflowing hexadecimal components fall through to the DNS branch.
    if name.split('.').all(|part| {
        part.bytes().all(|b| b.is_ascii_digit())
            || part.strip_prefix("0x").or_else(|| part.strip_prefix("0X"))
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }) {
        return input.strip_suffix('.').unwrap_or(input).parse::<Ipv4Addr>().is_ok();
    }
    name.len() <= 253 && name.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn connection_options(
    p: &Profile,
    password: Option<&str>,
    db: &str,
    timeout: Duration,
) -> Result<Opts> {
    p.validate()?;
    let host = mysql_host(&p.host)?;
    if timeout.is_zero() || timeout > MAX_CONNECT_TIMEOUT {
        return Err("MySQL 连接超时必须大于零且不超过 300 秒".into());
    }
    // Keep tenant suffixes and punctuation verbatim, but don't accept a URL
    // pasted into the user field or a NUL-terminated password prefix.
    if p.user.chars().nth(MAX_LOGIN_CHARS).is_some() {
        return Err(format!("MySQL 用户名不能超过 {MAX_LOGIN_CHARS} 个字符"));
    }
    if invalid_login_field(&p.user) {
        return Err("MySQL 用户名无效".into());
    }
    if let Some(password) = password {
        check_field_len(password.len())?;
        if password.contains('\0') {
            return Err("MySQL 密码不能包含空字符".into());
        }
    }
    if !db.is_empty() {
        // Use the same limits as SQL generation, but the handshake takes the raw name.
        Driver::Mysql.dialect().quote_identifier(db)?;
        if db.contains(['/', '\\']) || invalid_login_field(db) {
            return Err("MySQL 数据库标识符无效".into());
        }
    }
    let opts: Opts = OptsBuilder::new()
        .ip_or_hostname(Some(host.as_ref()))
        .tcp_port(p.port)
        .user(Some(&p.user))
        .pass(password)
        .db_name((!db.is_empty()).then_some(db))
        .prefer_socket(false)
        .additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS)
        .tcp_connect_timeout(Some(timeout))
        .ssl_opts(p.tls.then(SslOpts::default))
        .into();
    if !host.contains(':') && !valid_hostname(&host, &opts.get_ip_or_hostname()) {
        return Err(INVALID_HOST.into());
    }
    Ok(opts)
}

// Server text, SQLSTATE, driver diagnostics and row values can all contain
// user input. Only expose a numeric server code and messages we control.
fn mysql_error(err: mysql::Error) -> String {
    use mysql::Error;
    use std::io::ErrorKind;
    match err {
        Error::MySqlError(e) => {
            let reason = match e.code {
                1040 | 1203 => "连接数已达上限",
                1043 => "连接握手失败",
                1044 | 1142 | 1143 => "权限不足",
                1045 | 1698 | 1873 => "认证失败，请检查用户名和密码",
                1046 => "请先选择数据库",
                1048 => "字段不允许为空",
                1049 => "数据库不存在",
                1059 => "标识符过长",
                1062 => "唯一键冲突",
                1064 => "SQL 语法错误",
                1071 => "索引键过长",
                1074 => "列定义长度超限",
                1115 => "未知字符集",
                1118 => "行长度超限",
                1129 => "主机已被服务器阻止",
                1130 => "服务器不允许该主机连接",
                1146 => "表不存在",
                1153 => "数据包过大",
                1251 => "客户端不支持服务器要求的认证方式",
                1253 | 1267 | 1270 | 1271 => "字符集或排序规则不兼容",
                1264 | 1690 => "数值超出范围",
                1265 => "字段值被截断",
                1273 => "未知排序规则",
                1292 | 1366 | 1525 => "字段值格式错误或无法转换",
                1300 | 3854 => "字符编码无效或无法转换",
                1364 => "字段没有默认值",
                1406 => "字段值过长",
                1524 => "服务器插件未加载",
                1819 => "密码不符合服务器策略",
                1820 | 1862 => "请先重置已过期的密码",
                1827 => "密码格式无效",
                3118 => "账号已锁定",
                3140 | 3141 => "JSON 文本格式无效",
                3159 => "服务器要求使用安全连接",
                _ => "服务器返回错误",
            };
            return format!("MySQL {reason}（错误码 {}）", e.code);
        }
        Error::IoError(e) => match e.kind() {
            ErrorKind::TimedOut => TIMED_OUT,
            ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
            | ErrorKind::NotConnected
            | ErrorKind::ConnectionRefused => DISCONNECTED,
            _ => "MySQL 网络读写失败",
        },
        Error::DriverError(DriverError::ConnectTimeout | DriverError::Timeout) => TIMED_OUT,
        Error::DriverError(DriverError::PacketTooLarge) => "MySQL 数据包过大",
        Error::DriverError(DriverError::UnknownAuthPlugin(_)) => "MySQL 不支持服务器要求的认证插件",
        Error::DriverError(DriverError::CouldNotConnect(_)) => "无法连接 MySQL，请检查主机和端口",
        Error::TlsError(_) | Error::DriverError(DriverError::TlsNotSupported) => {
            "MySQL TLS 连接失败，请检查证书和服务器设置"
        }
        Error::FromRowError(_) | Error::FromValueError(_) => INVALID_ROW,
        Error::UrlError(_) => "MySQL 连接参数无效",
        Error::CodecError(_) | Error::DriverError(_) => "MySQL 协议或驱动错误",
    }
    .into()
}

pub struct Mysql(Conn);

impl Mysql {
    pub fn open(p: &Profile, password: Option<&str>, db: &str) -> Result<Self> {
        let options = connection_options(p, password, db, CONNECT_TIMEOUT)?;
        Conn::new(options).map(Self).map_err(mysql_error)
    }
}

// query_map/exec_map use the panicking from_row conversion. Catalog types
// can differ between MySQL-compatible servers, so decode each row fallibly.
fn catalog_rows<T: FromRow>(
    rows: impl Iterator<Item = mysql::Result<mysql::Row>>,
) -> impl Iterator<Item = Result<T>> {
    rows.map(|row| {
        let row = row.map_err(mysql_error)?;
        for i in 0..row.len() {
            validate_value(row.as_ref(i).ok_or(INVALID_ROW)?)?;
        }
        mysql::from_row_opt(row).map_err(|_| INVALID_ROW.into())
    })
}

// Catalog names are object identifiers, not arbitrary SELECT labels. Don't
// truncate them or apply the SQL builder's stricter syntax rules to discovery.
fn catalog_name(name: String) -> Result<String> {
    if name.chars().nth(64).is_some()
        || name.chars().any(layout_control)
        || name.chars().all(|c| c.is_whitespace() || invisible(c))
    {
        return Err(INVALID_ROW.into());
    }
    Ok(name)
}

// Allow horizontal padding without trimming away control characters.
fn catalog_flag(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() && !layout_control(c))
}

fn catalog_table((name, kind): (String, String)) -> Result<Table> {
    // Keep unfamiliar objects visible, but never treat them as editable tables.
    let kind = catalog_flag(&kind);
    Ok(Table {
        schema: String::new(),
        name: catalog_name(name)?,
        view: !(kind.eq_ignore_ascii_case("BASE TABLE") || kind.eq_ignore_ascii_case("TABLE")),
    })
}

type ColumnRow = (String, String, String, usize, String, String);

fn type_keyword(kind: &str) -> &str {
    kind.trim_start()
        .split(|c: char| c == '(' || c.is_whitespace())
        .next()
        .unwrap_or_default()
}

// Match the base type only. A binary collation or an ENUM member containing
// "binary" does not make the column a byte string.
fn binary_type(kind: &str) -> bool {
    let base = type_keyword(kind);
    // Do not allocate a lowercase copy of an arbitrarily long type token.
    [
        "bit", "binary", "varbinary", "tinyblob", "blob", "mediumblob", "longblob",
        "geometry", "point", "linestring", "polygon", "multipoint", "multilinestring",
        "multipolygon", "geometrycollection", "geomcollection", "vector",
    ]
    .iter()
    .any(|ty| base.eq_ignore_ascii_case(ty))
}

fn usable_type(label: &str) -> bool {
    // Reject hidden characters in type keywords. Variation selectors in
    // ENUM/SET members are ordinary data.
    let keyword = type_keyword(label);
    !keyword.is_empty() && !keyword.chars().any(invisible) && !label.chars().any(layout_control)
}

fn catalog_column((name, data_type, nullable, pk, extra, kind): ColumnRow) -> Result<Column> {
    let nullable = match catalog_flag(&nullable) {
        flag if flag.eq_ignore_ascii_case("YES") => true,
        flag if flag.eq_ignore_ascii_case("NO") => false,
        _ => return Err(INVALID_ROW.into()),
    };
    // EXTRA contains space-separated attributes. DEFAULT_GENERATED is not
    // itself a generated column. Ambiguous attributes cannot authorize edits.
    let protected_by_extra = extra.chars().any(|c| invisible(c) || layout_control(c))
        || extra.split_whitespace().any(|s| s.eq_ignore_ascii_case("GENERATED"));
    // A malformed label must never turn a binary or unknown field editable.
    let native = usable_type(&data_type);
    let base = usable_type(&kind);
    let read_only = protected_by_extra
        || (!native && !base)
        || (!native && !data_type.trim_matches(' ').is_empty())
        || (!base && !kind.trim_matches(' ').is_empty())
        || binary_type(&kind)
        || binary_type(&data_type);
    let data_type = if native {
        data_type
    } else if base {
        kind
    } else {
        "TEXT".into()
    };
    Ok(Column {
        name: catalog_name(name)?,
        data_type,
        pk,
        nullable,
        read_only,
    })
}

type IndexPart = (String, u64, Option<String>, u64);

// The dialect orders components by INDEX_NAME, SEQ_IN_INDEX. Avoid truncation
// by group_concat_max_len and retain NULL expression parts in mixed indexes.
fn catalog_indexes(rows: impl Iterator<Item = Result<IndexPart>>) -> Result<Vec<Index>> {
    let mut indexes: Vec<Index> = Vec::new();
    let mut previous = 0;
    for row in rows {
        let (name, non_unique, column, position) = row?;
        let name = catalog_name(name)?;
        let unique = match non_unique {
            0 => true,
            1 => false,
            _ => return Err(INVALID_ROW.into()),
        };
        let part = column
            .map(catalog_name)
            .transpose()?
            .unwrap_or_else(|| "表达式".into());
        if let Some(index) = indexes.last_mut().filter(|i| i.name == name) {
            if index.unique != unique || position != previous + 1 {
                return Err(INVALID_ROW.into());
            }
            check_field_len(index.definition.len() + 2 + part.len())?;
            index.definition.push_str(", ");
            index.definition.push_str(&part);
        } else {
            if position != 1 {
                return Err(INVALID_ROW.into());
            }
            indexes.push(Index {
                name,
                unique,
                definition: part,
            });
        }
        previous = position;
    }
    // The ordered catalog cannot restart an earlier index under a new group.
    let mut seen = std::collections::HashSet::new();
    if indexes.iter().any(|index| !seen.insert(index.name.as_str())) {
        return Err(INVALID_ROW.into());
    }
    Ok(indexes)
}

// Text protocol sends even numeric and temporal values as bytes, often with
// collation 63. Only string/blob types use that collation to signal raw bytes.
// A text collation ending in _bin is still text.
fn binary_result(column: &mysql::Column) -> bool {
    use mysql::consts::ColumnType::*;
    const BINARY_COLLATION: u16 = 63;
    match column.column_type() {
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR => true,
        MYSQL_TYPE_STRING | MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_VARCHAR | MYSQL_TYPE_ENUM
        | MYSQL_TYPE_SET | MYSQL_TYPE_BLOB
        | MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB => {
            column.character_set() == BINARY_COLLATION
        }
        _ => false,
    }
}

// Check discarded rows too, without formatting them. Text-protocol numbers
// and dates are Bytes and carry their exact spelling, even for zero dates.
fn validate_value(value: &Value) -> Result<()> {
    match *value {
        Value::Bytes(ref bytes) => return check_field_len(bytes.len()),
        Value::Float(n) if !n.is_finite() => return Err(INVALID_FLOAT.into()),
        Value::Double(n) if !n.is_finite() => return Err(INVALID_FLOAT.into()),
        Value::Date(y, m, d, h, min, s, us) => {
            // MySQL permits zero and partial dates.
            if y > 9999 || m > 12 || d > 31 || h > 23 || min > 59 || s > 59 || us > 999_999 {
                return Err(INVALID_TEMPORAL.into());
            }
        }
        Value::Time(_, days, h, min, s, us) => {
            // The binary protocol encodes whole days separately.
            let hours = u64::from(days) * 24 + u64::from(h);
            if h > 23 || hours > 838 || min > 59 || s > 59 || us > 999_999 {
                return Err(INVALID_TEMPORAL.into());
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ResultKind {
    Null,
    Binary,
    ExactText,
    Integer { bits: u8, unsigned: bool },
    Year,
    Floating { double: bool, unsigned: bool },
    Date,
    DateTime,
    Time,
    Other,
}

struct ResultField {
    kind: ResultKind,
    decimals: u8,
}

impl ResultField {
    fn new(column: &mysql::Column) -> Self {
        use mysql::consts::ColumnType::*;
        use ResultKind::*;
        let unsigned = column.flags().contains(mysql::consts::ColumnFlags::UNSIGNED_FLAG);
        let integer = |bits| Integer { bits, unsigned };
        let kind = match column.column_type() {
            MYSQL_TYPE_NULL => Null,
            MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL | MYSQL_TYPE_JSON => ExactText,
            MYSQL_TYPE_TINY => integer(8),
            MYSQL_TYPE_SHORT => integer(16),
            MYSQL_TYPE_INT24 => integer(24),
            MYSQL_TYPE_LONG => integer(32),
            MYSQL_TYPE_LONGLONG => integer(64),
            MYSQL_TYPE_YEAR => Year,
            MYSQL_TYPE_FLOAT => Floating { double: false, unsigned },
            MYSQL_TYPE_DOUBLE => Floating { double: true, unsigned },
            MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => Date,
            MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => Time,
            MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2
            | MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => DateTime,
            _ if binary_result(column) => Binary,
            _ => Other,
        };
        Self { kind, decimals: column.decimals() }
    }

    fn validate(&self, value: &Value) -> Result<()> {
        use ResultKind::*;
        validate_value(value)?;
        match (self.kind, value) {
            (_, Value::NULL) => Ok(()),
            (Null, _) => Err(INVALID_TYPE.into()),
            // Text protocol carries even unsigned numbers and dates as bytes.
            (_, Value::Bytes(_)) => Ok(()),
            (Binary | ExactText, _) => Err(INVALID_TYPE.into()),
            (Year, Value::Int(0 | 1901..=2155) | Value::UInt(0 | 1901..=2155)) => Ok(()),
            (Year, Value::Int(_) | Value::UInt(_)) => Err(INVALID_INTEGER.into()),
            (Year, _) => Err(INVALID_TYPE.into()),
            // A single-precision value can be widened without rounding.
            // Preserve either sign of zero, including on unsigned columns.
            (Floating { unsigned, .. }, Value::Float(n)) if !unsigned || *n >= 0.0 => Ok(()),
            (Floating { double: true, unsigned }, Value::Double(n)) if !unsigned || *n >= 0.0 => {
                Ok(())
            }
            (Floating { .. }, _) => Err(INVALID_TYPE.into()),
            (Integer { bits, unsigned }, value) => {
                // The display width is not a bit count. Widen both signed and
                // unsigned protocol representations before checking the range.
                let n = match value {
                    Value::Int(n) => i128::from(*n),
                    Value::UInt(n) => i128::from(*n),
                    _ => return Err(INVALID_TYPE.into()),
                };
                let limit = 1_i128 << bits;
                let range = if unsigned { 0..limit } else { -(limit / 2)..limit / 2 };
                if !range.contains(&n) {
                    return Err(INVALID_INTEGER.into());
                }
                Ok(())
            }
            (Date, Value::Date(_, _, _, 0, 0, 0, 0))
            | (DateTime, Value::Date(..))
            | (Time, Value::Time(..)) => Ok(()),
            (Date | DateTime | Time, _) => Err(INVALID_TEMPORAL.into()),
            (Other, _) => Ok(()),
        }
    }

    // Text-protocol bytes already carry their exact spelling. For typed
    // values SQL literal rendering adds quotes and drops midnight and scale.
    fn decode(&self, value: Value) -> Result<Cell> {
        self.validate(&value)?;
        let (mut text, micros) = match value {
            Value::NULL => return Ok(None),
            Value::Bytes(bytes) if matches!(self.kind, ResultKind::Binary) => {
                return Ok(Some(binary(&bytes)));
            }
            Value::Bytes(bytes) => {
                let text = String::from_utf8(bytes).unwrap_or_else(|e| binary(e.as_bytes()));
                return Ok(Some(text));
            }
            Value::Int(0) | Value::UInt(0) if matches!(self.kind, ResultKind::Year) => {
                return Ok(Some("0000".into()));
            }
            Value::Int(n) => return Ok(Some(n.to_string())),
            Value::UInt(n) => return Ok(Some(n.to_string())),
            Value::Float(n) => return Ok(Some(n.to_string())),
            Value::Double(n) => return Ok(Some(n.to_string())),
            Value::Date(y, m, d, h, min, s, us) => {
                if !matches!(self.kind, ResultKind::DateTime) && (h, min, s, us) == (0, 0, 0, 0) {
                    return Ok(Some(format!("{y:04}-{m:02}-{d:02}")));
                }
                (format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"), us)
            }
            Value::Time(negative, days, h, min, s, us) => {
                let hours = u64::from(days) * 24 + u64::from(h);
                let sign = if negative { "-" } else { "" };
                (format!("{sign}{hours:02}:{min:02}:{s:02}"), us)
            }
        };
        if micros != 0 || (1..=6).contains(&self.decimals) {
            let digits = format!("{micros:06}");
            let scale = usize::from(self.decimals.min(6));
            // A missing or inconsistent scale must never discard real digits.
            let width = if digits[scale..].bytes().all(|b| b == b'0') { scale } else { 6 };
            text.push('.');
            text.push_str(&digits[..width]);
        }
        Ok(Some(text))
    }
}

// Retain only the header and decoding decisions before consuming the set.
// Repeated or empty labels cannot be used as keys.
struct ResultColumns {
    names: Vec<String>,
    fields: Vec<ResultField>,
}

impl ResultColumns {
    fn new(columns: &[mysql::Column]) -> Result<Self> {
        let mut names = Vec::with_capacity(columns.len());
        let mut fields = Vec::with_capacity(columns.len());
        for column in columns {
            check_field_len(column.name_ref().len())?;
            let name = std::str::from_utf8(column.name_ref())
                .map_err(|_| "MySQL 返回的列名不是有效的 UTF-8")?;
            names.push(name.to_owned());
            fields.push(ResultField::new(column));
        }
        Ok(Self { names, fields })
    }
}

fn collect_grid(
    columns: ResultColumns,
    affected: u64,
    rows: impl Iterator<Item = mysql::Result<Vec<Value>>>,
) -> Result<Grid> {
    let mut grid = Grid {
        affected: columns.names.is_empty().then_some(affected),
        columns: columns.names,
        ..Grid::default()
    };
    for row in rows {
        let row = row.map_err(mysql_error)?;
        if grid.columns.is_empty() || row.len() != grid.columns.len() {
            return Err(INVALID_RESULT.into());
        }
        if grid.rows.len() >= MAX_ROWS {
            for (field, value) in columns.fields.iter().zip(&row) {
                field.validate(value)?;
            }
            grid.truncated = true;
            continue;
        }
        grid.rows.push(
            row.into_iter()
                .zip(&columns.fields)
                .map(|(value, field)| field.decode(value))
                .collect::<Result<_>>()?,
        );
    }
    Ok(grid)
}

impl Session for Mysql {
    fn databases(&mut self) -> Result<Vec<String>> {
        let sql = Driver::Mysql.dialect().metadata_sql().databases;
        catalog_rows(self.0.query_iter(sql).map_err(mysql_error)?)
            .map(|row| row.and_then(catalog_name))
            .collect()
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        let sql = Driver::Mysql.dialect().metadata_sql().tables;
        catalog_rows(self.0.query_iter(sql).map_err(mysql_error)?)
            .map(|row| row.and_then(catalog_table))
            .collect()
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        let dialect = Driver::Mysql.dialect();
        let cols = dialect.columns_query(table)?;
        let keys = dialect.indexes_query(table)?;
        let columns = catalog_rows(self.0.exec_iter(cols.sql, cols.params).map_err(mysql_error)?)
            .map(|row| row.and_then(catalog_column))
            .collect::<Result<_>>()?;
        let indexes = catalog_indexes(catalog_rows(
            self.0.exec_iter(keys.sql, keys.params).map_err(mysql_error)?,
        ))?;
        Ok(Structure { columns, indexes })
    }

    fn select(&mut self, query: PreparedSelect) -> Result<Grid> {
        let mut result = self.0.exec_iter(query.sql, query.params).map_err(mysql_error)?;
        let set = result.iter().ok_or(INVALID_RESULT)?;
        let columns = ResultColumns::new(set.columns().as_ref())?;
        collect_grid(columns, 0, set.map(|row| row.map(mysql::Row::unwrap)))
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        let mut result = self.0.query_iter(sql).map_err(mysql_error)?;
        let mut grid = Grid::default();
        while let Some(set) = result.iter() {
            let columns = ResultColumns::new(set.columns().as_ref())?;
            grid = collect_grid(
                columns,
                set.affected_rows(),
                set.map(|row| row.map(mysql::Row::unwrap)),
            )?;
        }
        Ok(grid)
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        check_bindings(&params)?;
        let mut tx = self
            .0
            .start_transaction(TxOpts::default())
            .map_err(mysql_error)?;
        tx.exec_drop(sql, params).map_err(mysql_error)?;
        check_count(tx.affected_rows())?;
        tx.commit().map_err(mysql_error)
    }

    fn is_connection_error(&self, message: &str) -> bool {
        matches!(message, DISCONNECTED | TIMED_OUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mysql::consts::ColumnType::*;
    use std::io::{Error as IoError, ErrorKind};

    const FAKE: &str = concat!("fake-", "p@ss:/?#%", "假");

    fn text_column() -> mysql::Column {
        mysql::Column::new(MYSQL_TYPE_VAR_STRING)
            .with_character_set(mysql::consts::UTF8MB4_GENERAL_CI)
            .with_name("列".as_bytes())
    }

    fn result_grid(
        columns: &[mysql::Column],
        affected: u64,
        rows: impl Iterator<Item = mysql::Result<Vec<Value>>>,
    ) -> Result<Grid> {
        collect_grid(ResultColumns::new(columns)?, affected, rows)
    }

    fn profile() -> Profile {
        Profile {
            id: "test".into(),
            name: "测试".into(),
            driver: Driver::Mysql,
            host: "db.example.invalid".into(),
            port: 3306,
            user: "reader@tenant#cluster".into(),
            database: String::new(),
            tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        }
    }

    #[test]
    fn options_keep_raw_names_tcp_tls_and_matched_rows() -> Result<()> {
        let mut p = profile();
        for port in [1, 2881, 2883, 3306, 4000, 65535] {
            p.port = port;
            let opts = connection_options(&p, Some(FAKE), "数`据``库", CONNECT_TIMEOUT)?;
            assert_eq!(opts.get_tcp_port(), port);
            assert_eq!(opts.get_ip_or_hostname(), p.host);
            assert_eq!(opts.get_user(), Some(p.user.as_str()));
            assert!(opts.get_pass() == Some(FAKE));
            assert_eq!(opts.get_db_name(), Some("数`据``库"));
            assert!(!opts.get_prefer_socket());
            assert!(opts.get_socket().is_none());
            assert_eq!(opts.get_tcp_connect_timeout(), Some(Duration::from_secs(8)));
            assert!(opts.get_additional_capabilities()
                .contains(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS));
            let tls = opts.get_ssl_opts().unwrap();
            assert!(!tls.skip_domain_validation() && !tls.accept_invalid_certs());
        }
        p.tls = false;
        for password in [None, Some("")] {
            let opts = connection_options(&p, password, "", CONNECT_TIMEOUT)?;
            assert_eq!(opts.get_pass(), password);
            assert_eq!(opts.get_db_name(), None);
            assert!(opts.get_ssl_opts().is_none());
        }
        Ok(())
    }

    #[test]
    fn startup_keeps_tenant_syntax_whitespace_and_utf8_password_bytes() -> Result<()> {
        let mut p = profile();
        p.user = "示例 用户@租户#集群".into();
        let password = [" ", FAKE, "🌱\n "].concat();
        let db = "数`".repeat(32);
        let opts = connection_options(&p, Some(&password), &db, CONNECT_TIMEOUT)?;
        assert_eq!(opts.get_user(), Some(p.user.as_str()));
        assert!(opts.get_pass() == Some(password.as_str()));
        assert_eq!(opts.get_db_name(), Some(db.as_str()));
        Ok(())
    }

    #[test]
    fn accept_single_hosts_without_resolution() -> Result<()> {
        let mut p = profile();
        for (host, expected) in [
            ("db_local", "db_local"),
            ("Db.Example.invalid.", "db.example.invalid."),
            ("192.0.2.1", "192.0.2.1"),
            ("2001:db8::1", "[2001:db8::1]"),
            ("[2001:db8::1]", "[2001:db8::1]"),
            ("[fe80::1%test0]", "fe80::1%test0"),
            ("fe80::1%3", "fe80::1%3"),
        ] {
            p.host = host.into();
            let opts = connection_options(&p, None, "", CONNECT_TIMEOUT)?;
            assert_eq!(opts.get_ip_or_hostname(), expected);
        }
        p.host = "测试.invalid".into();
        let opts = connection_options(&p, None, "", CONNECT_TIMEOUT)?;
        assert!(opts.get_ip_or_hostname().starts_with("xn--"));
        Ok(())
    }

    #[test]
    fn reject_malformed_and_ambiguous_hosts() {
        let mut p = profile();
        for host in [
            "", " ", " db", "db ", "db\tname", "db\0name", "db\u{3000}name", "db:3306",
            "db,other", "db;port=3", "db?x", "db#x", "db\\path", "db%2Ename", "db!name",
            "user@db", concat!("mysql", "://db"), "-db", "db-", ".db", "db..", "db..invalid", "[db]",
            "256.0.0.1", "192.0.02.1", "127.1", "0x7f000001", "1234", ":::", "[::1",
            "[::1]:3306", "fe80::1%", "fe80::1%a%b", "[fe80::1%z:3]", &"a".repeat(64),
            &vec!["a".repeat(63); 4].join("."),
        ] {
            p.host = host.into();
            let err = connection_options(&p, Some(FAKE), "", CONNECT_TIMEOUT).err();
            assert!(err.is_some(), "accepted host {host:?}");
            assert!(!err.unwrap().contains(FAKE));
        }
    }

    #[test]
    fn timeout_is_bounded_before_building_tcp_options() -> Result<()> {
        for timeout in [Duration::ZERO, MAX_CONNECT_TIMEOUT + Duration::from_nanos(1), Duration::MAX] {
            let err = connection_options(&profile(), Some(FAKE), "", timeout).err().unwrap();
            assert!(err.contains("超时") && !err.contains(FAKE));
        }
        for timeout in [Duration::from_millis(1), MAX_CONNECT_TIMEOUT] {
            let opts = connection_options(&profile(), None, "", timeout)?;
            assert_eq!(opts.get_tcp_connect_timeout(), Some(timeout));
        }
        Ok(())
    }

    #[test]
    fn driver_and_server_errors_never_echo_external_text() {
        use mysql::Error;
        let server = |code| Error::MySqlError(mysql::MySqlError {
            code,
            state: FAKE.into(),
            message: format!("connection reset, {}", concat!("mysql", "://user:", "fake", "@db.invalid")),
        });
        let auth = mysql_error(server(1045));
        assert_eq!(auth, "MySQL 认证失败，请检查用户名和密码（错误码 1045）");
        for err in [
            server(1064),
            server(65535),
            Error::DriverError(DriverError::CouldNotConnect(Some((
                FAKE.into(), FAKE.into(), ErrorKind::Other,
            )))),
            Error::DriverError(DriverError::UnknownAuthPlugin(FAKE.into())),
            Error::FromValueError(Value::from(FAKE)),
            Error::IoError(IoError::other(FAKE)),
        ] {
            let message = mysql_error(err);
            assert!(!message.contains("fake") && !message.contains("假"));
            assert!(!matches!(message.as_str(), DISCONNECTED | TIMED_OUT));
        }
    }

    #[test]
    fn conversion_and_charset_errors_only_expose_local_messages_and_codes() {
        let external = ["mysql", "://", "sample:", FAKE, "@db.invalid", "\n", DISCONNECTED].concat();
        for (code, reason) in [
            (1059, "标识符过长"),
            (1115, "未知字符集"),
            (1253, "字符集或排序规则不兼容"),
            (1264, "数值超出范围"),
            (1267, "字符集或排序规则不兼容"),
            (1270, "字符集或排序规则不兼容"),
            (1271, "字符集或排序规则不兼容"),
            (1273, "未知排序规则"),
            (1292, "字段值格式错误或无法转换"),
            (1300, "字符编码无效或无法转换"),
            (1366, "字段值格式错误或无法转换"),
            (1406, "字段值过长"),
            (3854, "字符编码无效或无法转换"),
        ] {
            let error = mysql::Error::MySqlError(mysql::MySqlError {
                code,
                state: external.clone(),
                message: external.clone(),
            });
            let rows = [Err(error)].into_iter();
            assert_eq!(
                result_grid(&[], 0, rows).unwrap_err(),
                format!("MySQL {reason}（错误码 {code}）")
            );
        }
        let error = mysql::UrlError::InvalidValue(FAKE.into(), external);
        assert_eq!(mysql_error(error.into()), "MySQL 连接参数无效");
    }

    #[test]
    fn transport_failures_keep_fixed_pool_signals() {
        let io = |kind| mysql_error(IoError::new(kind, FAKE).into());
        assert_eq!(io(ErrorKind::TimedOut), TIMED_OUT);
        assert_eq!(mysql_error(DriverError::ConnectTimeout.into()), TIMED_OUT);
        for kind in [ErrorKind::ConnectionReset, ErrorKind::UnexpectedEof, ErrorKind::BrokenPipe] {
            assert_eq!(io(kind), DISCONNECTED);
        }
    }

    #[test]
    fn catalog_keeps_names_and_protects_views_and_generated_columns() {
        for (kind, view) in [
            ("BASE TABLE", false), ("table", false), ("View", true),
            ("SYSTEM VIEW", true), ("MATERIALIZED VIEW", true), ("unknown", true),
        ] {
            let table = catalog_table(("账`单".into(), kind.into())).unwrap();
            assert!(table.schema.is_empty());
            assert_eq!(table.name, "账`单");
            assert_eq!(table.view, view);
        }
        let column = |extra: &str, kind: &str| catalog_column((
            "列`名".into(), "bigint unsigned".into(), "NO".into(), 2,
            extra.into(), kind.into(),
        )).unwrap();
        let id = column("DEFAULT_GENERATED", "bigint");
        assert_eq!(id.name, "列`名");
        assert_eq!(id.data_type, "bigint unsigned");
        assert_eq!(id.pk, 2);
        assert!(!id.read_only && !id.nullable);
        for extra in ["VIRTUAL GENERATED", "stored generated", "GENERATED"] {
            assert!(column(extra, "int").read_only);
        }
        for kind in ["mediumblob", "BLOB", "VARBINARY", "binary", "Bit"] {
            assert!(column("", kind).read_only);
        }
    }

    fn column_row(name: &str, ty: &str, kind: &str) -> ColumnRow {
        (name.into(), ty.into(), " yEs ".into(), 0, String::new(), kind.into())
    }

    #[test]
    fn catalog_classifies_base_types_without_changing_native_declarations() -> Result<()> {
        for (ty, kind, read_only) in [
            ("bit(64)", "  BiT(64) ", true),
            ("VARBINARY(30)", "", true),
            ("longblob", "LongBlob", true),
            ("point", "POINT", true),
            ("geometrycollection", "GEOMCOLLECTION", true),
            ("vector(128)", "VECTOR", true),
            ("bigint unsigned", "bigint", false),
            ("decimal(65,30) unsigned", "decimal", false),
            ("enum('binary','blob')", "enum('binary','blob')", false),
            ("varchar(30) binary", "varchar binary", false),
            ("tinyint(1)", "tinyint", false),
            ("json", "json", false),
        ] {
            let column = catalog_column(column_row("值", ty, kind))?;
            assert_eq!(column.data_type, ty);
            assert_eq!(column.read_only, read_only, "{ty}");
            assert!(column.nullable);
        }
        Ok(())
    }

    #[test]
    fn missing_declarations_use_the_base_type_or_read_only_text() -> Result<()> {
        for (kind, expected, read_only) in [
            ("varchar", "varchar", false),
            ("BLOB", "BLOB", true),
            (" ", "TEXT", true),
        ] {
            let column = catalog_column(column_row("值", "  ", kind))?;
            assert_eq!(column.data_type, expected);
            assert_eq!(column.read_only, read_only);
        }
        Ok(())
    }

    #[test]
    fn binary_key_placeholders_cannot_locate_rows_for_editing() -> Result<()> {
        let table = catalog_table(("测试".into(), "TABLE".into()))?;
        let mut key = catalog_column(column_row("编号", "bit(64)", "BIT(64)"))?;
        key.pk = 1;
        let text = catalog_column(column_row("值", "text", "text"))?;
        let structure = Structure {
            columns: vec![key, text],
            indexes: vec![],
        };
        let edit = Edit {
            column: "值".into(),
            value: Some("新值".into()),
            keys: [("编号".into(), binary(&[1; 8]))].into(),
        };
        assert_eq!(
            Driver::Mysql.update_sql(&table, &structure, &edit).unwrap_err(),
            "无法用该类型的主键定位"
        );
        Ok(())
    }

    #[test]
    fn catalog_rejects_invalid_names_without_truncation_or_echo() -> Result<()> {
        let limit = "字`".repeat(32);
        assert_eq!(catalog_name(limit.clone())?, limit);
        assert_eq!(catalog_column(column_row(&limit, "int", "int"))?.name, limit);
        let part = |name: &str, column: &str| {
            catalog_indexes([Ok((name.into(), 0, Some(column.into()), 1))].into_iter())
        };
        assert_eq!(part(&limit, &limit)?[0].definition, limit);
        for bad in [String::new(), format!("{FAKE}\0"), format!("{limit}字"), "列".repeat(16_384)] {
            assert_eq!(catalog_name(bad.clone()).unwrap_err(), INVALID_ROW);
            assert_eq!(catalog_table((bad.clone(), "TABLE".into())).unwrap_err(), INVALID_ROW);
            assert_eq!(catalog_column(column_row(&bad, "int", "int")).unwrap_err(), INVALID_ROW);
            assert_eq!(part(&bad, "列").unwrap_err(), INVALID_ROW);
            assert_eq!(part("索引", &bad).unwrap_err(), INVALID_ROW);
        }
        Ok(())
    }

    #[test]
    fn ordered_index_parts_keep_expressions_and_unicode() -> Result<()> {
        let indexes = catalog_indexes([
            Ok(("主`键".into(), 0, Some("乙".into()), 1)),
            Ok(("主`键".into(), 0, Some("甲".into()), 2)),
            Ok(("次".into(), 1, None, 1)),
            Ok(("次".into(), 1, Some("列`".into()), 2)),
        ].into_iter())?;
        assert_eq!(indexes.len(), 2);
        assert_eq!(indexes[0].name, "主`键");
        assert!(indexes[0].unique);
        assert_eq!(indexes[0].definition, "乙, 甲");
        assert!(!indexes[1].unique);
        assert_eq!(indexes[1].definition, "表达式, 列`");
        Ok(())
    }

    #[test]
    fn empty_catalog_select_and_dml_remain_distinct() -> Result<()> {
        let dbs = catalog_rows::<String>(std::iter::empty()).collect::<Result<Vec<_>>>()?;
        assert!(dbs.is_empty());
        assert!(catalog_indexes(std::iter::empty())?.is_empty());
        let select = result_grid(&[text_column(), text_column()], 0, std::iter::empty())?;
        assert_eq!(select.columns, ["列", "列"]);
        assert!(select.rows.is_empty() && !select.truncated);
        assert_eq!(select.affected, None);
        for count in [0, 1, u64::MAX] {
            let dml = result_grid(&[], count, std::iter::empty())?;
            assert_eq!(dml.affected, Some(count));
            assert!(dml.columns.is_empty() && dml.rows.is_empty() && !dml.truncated);
        }
        Ok(())
    }

    #[test]
    fn query_preserves_null_empty_utf8_binary_and_integers() -> Result<()> {
        let row = vec![
            Value::NULL, Value::from(""), Value::from("中文"), Value::Bytes(vec![0xff]),
            Value::UInt(u64::MAX),
        ];
        let grid = result_grid(&vec![text_column(); row.len()], 0, std::iter::once(Ok(row)))?;
        assert_eq!(grid.rows[0], [
            None, Some("".into()), Some("中文".into()), Some("[二进制 · 1 字节]".into()),
            Some(u64::MAX.to_string()),
        ]);
        Ok(())
    }

    #[test]
    fn binary_metadata_wins_even_when_bytes_look_like_text() -> Result<()> {
        for ty in [
            MYSQL_TYPE_STRING, MYSQL_TYPE_VAR_STRING, MYSQL_TYPE_VARCHAR, MYSQL_TYPE_TINY_BLOB,
            MYSQL_TYPE_BLOB, MYSQL_TYPE_MEDIUM_BLOB, MYSQL_TYPE_LONG_BLOB, MYSQL_TYPE_BIT,
            MYSQL_TYPE_GEOMETRY, MYSQL_TYPE_VECTOR,
        ] {
            let column = mysql::Column::new(ty).with_character_set(63);
            let rows = [Value::from("abc"), Value::from(""), Value::NULL]
                .into_iter()
                .map(|v| Ok(vec![v]));
            let grid = result_grid(&[column], 0, rows)?;
            assert_eq!(grid.rows[0][0].as_deref(), Some("[二进制 · 3 字节]"), "{ty:?}");
            assert_eq!(grid.rows[1][0].as_deref(), Some("[二进制 · 0 字节]"));
            assert_eq!(grid.rows[2][0], None);
        }
        Ok(())
    }

    #[test]
    fn utf8_text_and_binary_collations_can_share_a_label() -> Result<()> {
        use mysql::consts::ColumnFlags;
        // utf8mb3_general_ci, utf8mb3_bin, utf8mb4_general_ci, utf8mb4_bin,
        // utf8mb4_unicode_ci, utf8mb4_0900_ai_ci and utf8mb4_0900_bin.
        for (id, text) in [
            (33, "中文"), (83, "组合e\u{301}"), (45, "🌱"), (46, "文\0字"),
            (224, "𠀀"), (255, "空 格"), (309, "🎨"),
        ] {
            let column = mysql::Column::new(MYSQL_TYPE_BLOB)
                .with_name(b"x")
                .with_flags(ColumnFlags::BINARY_FLAG)
                .with_character_set(id);
            let columns = [column.clone(), column.with_character_set(63)];
            let rows = [
                Ok(vec![Value::from(text); 2]),
                Ok(vec![Value::Bytes(vec![0xf0, 0x9f]); 2]),
            ];
            let grid = result_grid(&columns, 0, rows.into_iter())?;
            assert_eq!(grid.columns, ["x", "x"]);
            assert_eq!(grid.rows[0], [Some(text.into()), Some(binary(text.as_bytes()))]);
            assert_eq!(grid.rows[1], vec![Some("[二进制 · 2 字节]".into()); 2]);
        }
        Ok(())
    }

    #[test]
    fn non_utf8_bytes_are_not_decoded_lossily_or_guessed_from_a_collation() -> Result<()> {
        // latin1_swedish_ci, gbk_chinese_ci and an unknown collation.
        for (id, bytes) in [(8, vec![0xe9]), (28, vec![0xd6, 0xd0]), (u16::MAX, vec![0xff])] {
            let column = text_column().with_character_set(id);
            let expected = binary(&bytes);
            let rows = [Ok(vec![Value::Bytes(bytes)]), Ok(vec![Value::from("ASCII")])];
            let grid = result_grid(&[column], 0, rows.into_iter())?;
            assert_eq!(grid.rows[0][0], Some(expected));
            assert_eq!(grid.rows[1][0].as_deref(), Some("ASCII"));
        }
        Ok(())
    }

    #[test]
    fn non_string_fields_with_binary_collation_keep_exact_wire_text() -> Result<()> {
        for (ty, value) in [
            (MYSQL_TYPE_LONGLONG, "-9223372036854775808"),
            (MYSQL_TYPE_LONGLONG, "18446744073709551615"),
            (
                MYSQL_TYPE_NEWDECIMAL,
                "12345678901234567890123456789012345.000000000000000000000000000001",
            ),
            (MYSQL_TYPE_DATE, "0000-00-00"),
            (MYSQL_TYPE_DATETIME, "2024-02-29 00:00:00.000001"),
            (MYSQL_TYPE_TIME, "-838:59:59.000000"),
            (MYSQL_TYPE_JSON, r#"{"v":"🌱"}"#),
        ] {
            let col = mysql::Column::new(ty).with_character_set(63);
            let rows = [Ok(vec![Value::from(value)])].into_iter();
            let grid = result_grid(&[col], 0, rows)?;
            assert_eq!(grid.rows[0][0].as_deref(), Some(value));
        }
        Ok(())
    }

    #[test]
    fn empty_results_keep_long_aliases_but_reject_lossy_names() -> Result<()> {
        let alias = "类🌱".repeat(40);
        let columns = [text_column().with_name(b""), text_column().with_name(alias.as_bytes())];
        let grid = result_grid(&columns, 77, std::iter::empty())?;
        assert_eq!(grid.columns, ["", &alias]);
        assert!(grid.rows.is_empty() && !grid.truncated && grid.affected.is_none());

        let bad = [FAKE.as_bytes(), &[0xff]].concat();
        let column = text_column().with_name(&bad);
        assert_eq!(
            result_grid(&[column], 0, std::iter::empty()).unwrap_err(),
            "MySQL 返回的列名不是有效的 UTF-8"
        );
        Ok(())
    }

    #[test]
    fn malformed_rows_are_not_mistaken_for_empty_results_or_truncated() {
        for width in [0, 2] {
            let rows = [Ok(vec![Value::from(FAKE); width])].into_iter();
            assert_eq!(result_grid(&[text_column()], 0, rows).unwrap_err(), INVALID_RESULT);
        }
        let rows = [Ok(Vec::new())].into_iter();
        assert_eq!(result_grid(&[], 0, rows).unwrap_err(), INVALID_RESULT);
        let rows = (0..MAX_ROWS).map(|_| Ok(vec![Value::NULL])).chain([Ok(Vec::new())]);
        assert_eq!(result_grid(&[text_column()], 0, rows).unwrap_err(), INVALID_RESULT);
    }

    #[test]
    fn row_cap_still_propagates_late_errors() -> Result<()> {
        let rows = |n| (0..n).map(|_| Ok(vec![Value::NULL]));
        for n in [MAX_ROWS, MAX_ROWS + 1] {
            let grid = result_grid(&[text_column()], 0, rows(n))?;
            assert_eq!(grid.rows.len(), MAX_ROWS);
            assert_eq!(grid.truncated, n > MAX_ROWS);
        }
        let failure = Err(IoError::new(ErrorKind::BrokenPipe, FAKE).into());
        let all = rows(MAX_ROWS + 1).chain([failure]);
        assert_eq!(result_grid(&[text_column()], 0, all).unwrap_err(), DISCONNECTED);
        Ok(())
    }

    #[test]
    fn visible_joined_names_and_long_password_are_preserved_byte_for_byte() -> Result<()> {
        let mut p = profile();
        p.user = " 读\u{200d}者=e\u{301}@租户#集群 ".into();
        let db = "库\u{200c}名";
        let password = [FAKE, "\u{202e}\u{2028}\u{1b}", &"🌱".repeat(16_384), "尾"].concat();
        let opts = connection_options(&p, Some(&password), db, CONNECT_TIMEOUT)?;
        assert_eq!(opts.get_user(), Some(p.user.as_str()));
        assert_eq!(opts.get_db_name(), Some(db));
        assert!(opts.get_pass() == Some(password.as_str()));
        Ok(())
    }

    #[test]
    fn long_values_are_decoded_by_actual_bytes_without_rewriting_controls() -> Result<()> {
        let text = "字".repeat(21_845) + "🌱\0\r\n\u{1b}\u{85}\u{202e}e\u{301}尾";
        let mut broken = text.as_bytes().to_vec();
        broken.extend_from_slice(&[0xf0, 0x9f, 0x8c]);
        let expected = binary(&broken);
        let columns = [
            text_column().with_column_length(1),
            text_column().with_column_length(u32::MAX),
            text_column().with_character_set(63),
        ];
        let row = vec![Value::from(text.as_str()), Value::Bytes(broken), Value::from(&text[..])];
        let grid = result_grid(&columns, 0, std::iter::once(Ok(row)))?;
        assert!(grid.rows[0][0].as_deref() == Some(text.as_str()));
        assert_eq!(grid.rows[0][1].as_ref(), Some(&expected));
        assert_eq!(grid.rows[0][2], Some(binary(text.as_bytes())));
        assert!(!grid.truncated);
        Ok(())
    }

    #[test]
    fn enum_and_set_respect_their_character_set_even_for_printable_bytes() -> Result<()> {
        for ty in [MYSQL_TYPE_ENUM, MYSQL_TYPE_SET] {
            let column = mysql::Column::new(ty);
            let columns = [column.clone().with_character_set(46), column.with_character_set(63)];
            let text = "选项,e\u{301}";
            let row = vec![Value::from(text); 2];
            let grid = result_grid(&columns, 0, std::iter::once(Ok(row)))?;
            assert_eq!(grid.rows[0], [Some(text.into()), Some(binary(text.as_bytes()))]);
        }
        Ok(())
    }

    #[test]
    fn typed_temporal_values_are_cells_without_sql_quoting() -> Result<()> {
        for (kind, scale, value, expected) in [
            (MYSQL_TYPE_DATE, 0, Value::Date(0, 0, 0, 0, 0, 0, 0), "0000-00-00"),
            (MYSQL_TYPE_DATETIME, 0, Value::Date(2024, 2, 29, 0, 0, 0, 0), "2024-02-29 00:00:00"),
            (MYSQL_TYPE_TIMESTAMP2, 3, Value::Date(2038, 1, 1, 0, 0, 0, 0), "2038-01-01 00:00:00.000"),
            (MYSQL_TYPE_DATETIME2, 6, Value::Date(1, 1, 1, 23, 59, 59, 1), "0001-01-01 23:59:59.000001"),
            (MYSQL_TYPE_TIME, 0, Value::Time(false, 0, 7, 8, 9, 0), "07:08:09"),
            (MYSQL_TYPE_TIME2, 3, Value::Time(true, 1, 0, 0, 0, 123_000), "-24:00:00.123"),
            (MYSQL_TYPE_TIME, 6, Value::Time(true, 34, 22, 59, 59, 0), "-838:59:59.000000"),
            (MYSQL_TYPE_TIME, 0, Value::Time(false, 0, 0, 0, 0, 1), "00:00:00.000001"),
        ] {
            let column = mysql::Column::new(kind).with_decimals(scale);
            let grid = result_grid(&[column], 0, std::iter::once(Ok(vec![value])))?;
            assert_eq!(grid.rows[0][0].as_deref(), Some(expected), "{kind:?}");
        }
        Ok(())
    }

    #[test]
    fn malformed_temporal_components_fail_without_panics_or_partial_rows() {
        for value in [
            Value::Time(false, 0, 1, 60, 0, 0),
            Value::Time(true, u32::MAX, 0, 0, 0, 0),
            Value::Time(false, 34, 23, 0, 0, 0),
            Value::Date(2024, 1, 1, 24, 0, 0, 0),
            Value::Date(2024, 1, 1, 0, 0, 0, 1_000_000),
        ] {
            let row = vec![Value::from(FAKE), value];
            let columns = [text_column(), mysql::Column::new(MYSQL_TYPE_DATETIME)];
            let result = result_grid(&columns, 0, std::iter::once(Ok(row)));
            assert!(matches!(result, Err(ref e) if e == "MySQL 返回的日期或时间格式不正确"));
        }
    }

    #[test]
    fn size_errors_and_parameter_diagnostics_hide_even_long_external_fields() {
        let pasted = ["mysql", "://", "reader:", FAKE, "@db.invalid/", &"库".repeat(16_384)].concat();
        for (code, reason) in [
            (1074, "列定义长度超限"),
            (1118, "行长度超限"),
            (1153, "数据包过大"),
            (1265, "字段值被截断"),
        ] {
            let error = mysql::Error::MySqlError(mysql::MySqlError {
                code,
                state: pasted.clone(),
                message: [TIMED_OUT, "\n", &pasted].concat(),
            });
            assert!(mysql_error(error) == format!("MySQL {reason}（错误码 {code}）"));
        }
        assert!(mysql_error(DriverError::PacketTooLarge.into()) == "MySQL 数据包过大");
        let err = DriverError::MissingNamedParameter(pasted);
        assert!(mysql_error(err.into()) == "MySQL 协议或驱动错误");
    }

    #[test]
    fn raw_host_limits_do_not_replace_idna_and_dns_checks() -> Result<()> {
        let mut p = profile();
        let root = ["a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(61)].join(".");
        p.host = format!("{root}.");
        assert_eq!(connection_options(&p, None, "", CONNECT_TIMEOUT)?.get_ip_or_hostname(), p.host);
        p.host = format!("{root}e");
        assert!(connection_options(&p, None, "", CONNECT_TIMEOUT).is_err());
        // A U-label can occupy more than 63 bytes before punycode conversion.
        p.host = format!("{}.invalid", vec!["中".repeat(32); 3].join("."));
        assert!(p.host.len() > 254);
        let opts = connection_options(&p, None, "", CONNECT_TIMEOUT)?;
        assert!(opts.get_ip_or_hostname().starts_with("xn--"));
        p.host = format!("{}.invalid", "中".repeat(60));
        assert!(connection_options(&p, None, "", CONNECT_TIMEOUT).is_err());

        p.host = format!("fe80::1%{}", "区".repeat(82));
        assert_eq!(p.host.len(), 254);
        assert_eq!(connection_options(&p, None, "", CONNECT_TIMEOUT)?.get_ip_or_hostname(), p.host);
        p.host.push('x');
        assert!(connection_options(&p, None, "", CONNECT_TIMEOUT).is_err());
        Ok(())
    }

    #[test]
    fn invalid_numeric_addresses_cannot_fall_back_to_dns_names() -> Result<()> {
        let mut p = profile();
        for host in ["0x100000000", "0XFFFFFFFFF.", "0xff.0x100.0.1", "1.2.3.0x100"] {
            p.host = host.into();
            assert!(connection_options(&p, None, "", CONNECT_TIMEOUT).is_err());
        }
        for host in ["0xface.invalid", "192.0.2.1."] {
            p.host = host.into();
            connection_options(&p, None, "", CONNECT_TIMEOUT)?;
        }
        Ok(())
    }

    #[test]
    fn typed_floats_must_be_finite_and_wire_numbers_stay_verbatim() -> Result<()> {
        let column = mysql::Column::new(MYSQL_TYPE_DOUBLE).with_character_set(63);
        let fields = [column];
        for value in [
            Value::Float(f32::NAN), Value::Float(f32::INFINITY), Value::Float(f32::NEG_INFINITY),
            Value::Double(f64::NAN), Value::Double(f64::INFINITY), Value::Double(f64::NEG_INFINITY),
        ] {
            let result = result_grid(&fields, 0, std::iter::once(Ok(vec![value])));
            assert!(matches!(result, Err(ref e) if e == "MySQL 返回的浮点数不是有限值"));
        }
        let rows = [
            Value::Float(-0.0), Value::Double(f64::MAX), Value::Float(f32::from_bits(1)),
            Value::from("-1.2500e-310"), Value::from("NaN"),
        ].into_iter().map(|v| Ok(vec![v]));
        let grid = result_grid(&fields, 0, rows)?;
        assert_eq!(grid.rows[0][0].as_deref(), Some("-0"));
        assert_eq!(grid.rows[1][0], Some(f64::MAX.to_string()));
        assert_eq!(grid.rows[2][0], Some(f32::from_bits(1).to_string()));
        assert_eq!(grid.rows[3][0].as_deref(), Some("-1.2500e-310"));
        assert_eq!(grid.rows[4][0].as_deref(), Some("NaN"));
        Ok(())
    }

    #[test]
    fn invalid_typed_values_cannot_hide_after_the_row_cap() {
        for (value, expected) in [
            (Value::Double(f64::NAN), "MySQL 返回的浮点数不是有限值"),
            (Value::Time(false, 0, 24, 0, 0, 0), INVALID_TEMPORAL),
            (Value::Time(false, 1, 255, 0, 0, 0), INVALID_TEMPORAL),
            (Value::Time(true, 1, 0, 1, 2, u32::MAX), INVALID_TEMPORAL),
            (Value::Date(2026, 13, 1, 0, 0, 0, 0), INVALID_TEMPORAL),
        ] {
            for prior in [0, MAX_ROWS, MAX_ROWS + 1] {
                let rows = (0..prior).map(|_| Ok(vec![Value::NULL]))
                    .chain([Ok(vec![value.clone()])]);
                let result = result_grid(&[text_column()], 0, rows);
                assert!(matches!(result, Err(ref e) if e == expected));
            }
        }
    }

    fn full_field() -> String {
        let tail = "\0\u{1b}\u{202e}e\u{301}🌱";
        "x".repeat(MAX_FIELD_BYTES - tail.len()) + tail
    }

    #[test]
    fn byte_limit_includes_utf8_tail_and_applies_to_each_binding() -> Result<()> {
        let text = full_field();
        assert_eq!(text.len(), 8 * 1024 * 1024);
        let mut params = [Some(text), Some(String::new()), None, Some(full_field())];
        check_bindings(&params)?;
        for i in [0, 3] {
            params[i].as_mut().unwrap().push('x');
            assert!(matches!(check_bindings(&params), Err(ref e) if e == FIELD_TOO_LONG));
            params[i].as_mut().unwrap().pop();
        }
        let row = params.into_iter().map(Value::from).collect();
        let columns = [
            text_column().with_column_length(1), text_column(), text_column(),
            text_column().with_character_set(63),
        ];
        let grid = result_grid(&columns, 0, std::iter::once(Ok(row)))?;
        let first = grid.rows[0][0].as_deref().unwrap();
        assert!(first.len() == MAX_FIELD_BYTES && first.ends_with("\0\u{1b}\u{202e}e\u{301}🌱"));
        assert_eq!(grid.rows[0][1], Some(String::new()));
        assert_eq!(grid.rows[0][2], None);
        assert_eq!(grid.rows[0][3].as_deref(), Some("[二进制 · 8388608 字节]"));
        Ok(())
    }

    #[test]
    fn oversized_bytes_fail_even_for_summaries_and_discarded_rows() {
        for (column, last) in [
            (text_column(), b'x'),
            (text_column(), 0xff),
            (mysql::Column::new(MYSQL_TYPE_BIT), b'x'),
        ] {
            for prior in [0, MAX_ROWS, MAX_ROWS + 1] {
                let mut bytes = vec![0; MAX_FIELD_BYTES + 1];
                bytes[..FAKE.len()].copy_from_slice(FAKE.as_bytes());
                bytes[MAX_FIELD_BYTES] = last;
                let rows = (0..prior).map(|_| Ok(vec![Value::NULL]))
                    .chain([Ok(vec![Value::Bytes(bytes)])]);
                let result = result_grid(std::slice::from_ref(&column), 0, rows);
                assert!(matches!(result, Err(ref e) if e == FIELD_TOO_LONG));
            }
        }
    }

    #[test]
    fn alias_limit_is_measured_even_for_a_zero_row_select() -> Result<()> {
        let mut bytes = full_field().into_bytes();
        let column = text_column().with_name(&bytes);
        let grid = result_grid(&[column], 0, std::iter::empty())?;
        assert!(grid.columns[0].as_bytes() == bytes);
        bytes.push(0xff);
        let column = text_column().with_name(&bytes);
        let result = result_grid(&[column], 0, std::iter::empty());
        assert!(matches!(result, Err(ref e) if e == FIELD_TOO_LONG));
        Ok(())
    }

    #[test]
    fn composite_index_limit_counts_separators_and_utf8_bytes() -> Result<()> {
        let part = "字".repeat(64);
        let count = (MAX_FIELD_BYTES + 2) / (part.len() + 2);
        let tail_bytes = MAX_FIELD_BYTES - count * (part.len() + 2);
        let index = |extra: usize| {
            let rows = (0..count).map(|i| Ok(("i".into(), 0, Some(part.clone()), i as u64 + 1)));
            let tail = "a".repeat(tail_bytes + extra);
            catalog_indexes(rows.chain([Ok(("i".into(), 0, Some(tail), count as u64 + 1))]))
        };
        assert_eq!(index(0)?[0].definition.len(), MAX_FIELD_BYTES);
        assert!(matches!(index(1), Err(ref e) if e == FIELD_TOO_LONG));
        Ok(())
    }

    #[test]
    fn invisible_or_multiline_type_labels_do_not_enable_edits() -> Result<()> {
        for bad in [
            "\u{180b}\u{e0100}", "in\0t", "t\u{2028}ext", "bi\u{2066}t", "a\u{85}b",
            "b\u{200b}lob", "\r\n",
        ] {
            for (native, base, expected) in [
                (bad, "int", "int"), ("int", bad, "int"), (bad, " ", "TEXT"), (" ", bad, "TEXT"),
            ] {
                let column = catalog_column(column_row("值", native, base))?;
                assert!(column.read_only && column.data_type == expected);
            }
        }
        let native = "enum('字\u{e0100}','e\u{301}')";
        let column = catalog_column(column_row("值", native, "enum"))?;
        assert!(!column.read_only && column.data_type == native);
        Ok(())
    }

    #[test]
    fn login_and_conversion_errors_hide_server_text_and_pool_signals() {
        let pasted = ["reader", ":", FAKE, "@db.invalid", "\0\u{202e}", DISCONNECTED].concat();
        for (code, reason) in [
            (1040, "连接数已达上限"),
            (1203, "连接数已达上限"),
            (1048, "字段不允许为空"),
            (1130, "服务器不允许该主机连接"),
            (1525, "字段值格式错误或无法转换"),
            (1820, "请先重置已过期的密码"),
            (1862, "请先重置已过期的密码"),
            (3118, "账号已锁定"),
            (3140, "JSON 文本格式无效"),
            (3141, "JSON 文本格式无效"),
            (3159, "服务器要求使用安全连接"),
            (60000, "服务器返回错误"),
        ] {
            let error = mysql::Error::MySqlError(mysql::MySqlError {
                code,
                state: pasted.clone(),
                message: [TIMED_OUT, "\n", &pasted].concat(),
            });
            let rows = (0..=MAX_ROWS).map(|_| Ok(vec![Value::NULL])).chain([Err(error)]);
            let result = result_grid(&[text_column()], 0, rows);
            let fixed = format!("MySQL {reason}（错误码 {code}）");
            assert!(matches!(result, Err(ref e) if *e == fixed));
        }
    }

    #[test]
    fn option_checks_preserve_visible_formatting_and_private_password_bytes() -> Result<()> {
        let mut p = profile();
        p.user = "读\u{600}者@租户#集群".into();
        let db = "库\u{6dd}名";
        let password = [FAKE, "\u{206a}\u{206f}\u{13430}", "\n", "🌱"].concat();
        let opts = connection_options(&p, Some(&password), db, CONNECT_TIMEOUT)?;
        assert_eq!(opts.get_user(), Some(p.user.as_str()));
        assert_eq!(opts.get_db_name(), Some(db));
        assert!(opts.get_pass() == Some(password.as_str()));
        Ok(())
    }

    #[test]
    fn catalog_flags_cannot_silently_change_nullability_or_table_kind() -> Result<()> {
        for (flag, expected) in [("yes", true), ("　nO ", false)] {
            let mut row = column_row("列", "int", "int");
            row.2 = flag.into();
            assert_eq!(catalog_column(row)?.nullable, expected);
        }
        for flag in ["", "0", "Y", "YES\n", "N\u{200b}O", "YES\0", FAKE] {
            let mut row = column_row("列", "int", "int");
            row.2 = flag.into();
            assert!(matches!(catalog_column(row), Err(ref e) if e == INVALID_ROW));
        }
        for kind in ["\rTABLE", "BASE TABLE\u{2028}", "TABLE\u{85}"] {
            assert!(catalog_table(("表".into(), kind.into()))?.view);
        }
        assert!(!catalog_table(("表".into(), "　base table ".into()))?.view);
        Ok(())
    }

    #[test]
    fn generated_and_malformed_catalog_attributes_keep_columns_read_only() -> Result<()> {
        for extra in [
            "VIRTUAL　GENERATED", "STORED\u{a0}generated", "STORED GEN\u{600}ERATED",
            "VIRTUAL GEN\u{200d}ERATED", "GENERATED\0", "\u{206f}auto_increment",
        ] {
            let mut row = column_row("列", "int", "int");
            row.4 = extra.into();
            assert!(catalog_column(row)?.read_only);
        }
        for bad in ["b\u{600}lob", "v\u{13430}ector", "enum('a\u{206a}')"] {
            let column = catalog_column(column_row("列", bad, "int"))?;
            assert!(column.read_only && column.data_type == "int");
        }
        let mut row = column_row("列", "timestamp", "timestamp");
        row.4 = "DEFAULT_GENERATED on update CURRENT_TIMESTAMP".into();
        assert!(!catalog_column(row)?.read_only);
        Ok(())
    }

    #[test]
    fn catalog_attributes_check_the_utf8_tail_at_the_field_limit() -> Result<()> {
        for tail in ["　GENERATED", "\u{206a}", "\u{13430}"] {
            let mut row = column_row("列", "int", "int");
            row.4 = "x".repeat(MAX_FIELD_BYTES - tail.len()) + tail;
            let value = Value::from(row.4.as_str());
            validate_value(&value)?;
            assert!(catalog_column(row)?.read_only);
            let Value::Bytes(mut bytes) = value else { unreachable!() };
            bytes.push(0xff);
            let result = validate_value(&Value::Bytes(bytes));
            assert!(matches!(result, Err(ref e) if e == FIELD_TOO_LONG));
        }
        Ok(())
    }

    #[test]
    fn invalid_index_flags_and_ordinals_never_return_partial_definitions() -> Result<()> {
        let indexes = |parts: &[(&str, u64, u64)]| {
            catalog_indexes(parts.iter().map(|&(name, flag, seq)| {
                Ok((name.into(), flag, None, seq))
            }))
        };
        for parts in [
            vec![("i", 2, 1)],
            vec![("i", 0, 0)],
            vec![("i", 0, 2)],
            vec![("i", 0, 1), ("i", 1, 2)],
            vec![("i", 1, 1), ("i", 1, 1)],
            vec![("i", 1, 1), ("i", 1, 3)],
            vec![("i", 0, 1), (FAKE, u64::MAX, u64::MAX)],
            vec![("i", 0, 1), ("j", 1, 1), ("i", 0, 1)],
        ] {
            assert!(matches!(indexes(&parts), Err(ref e) if e == INVALID_ROW));
        }
        let valid = indexes(&[("i", 1, 1), ("i", 1, 2), ("j", 0, 1)])?;
        assert_eq!(valid.len(), 2);
        assert!(!valid[0].unique && valid[1].unique);
        Ok(())
    }

    #[track_caller]
    fn expect_invalid_cell(column: &mysql::Column, value: Value, expected: &str) {
        for prior in [0, MAX_ROWS, MAX_ROWS + 1] {
            let rows = (0..prior).map(|_| Ok(vec![Value::NULL]))
                .chain([Ok(vec![value.clone()])]);
            let result = result_grid(std::slice::from_ref(column), 0, rows);
            assert!(matches!(result, Err(ref e) if e == expected), "expected {expected}");
        }
    }

    #[test]
    fn typed_integers_respect_protocol_width_and_signedness() -> Result<()> {
        use mysql::consts::ColumnFlags;
        for (ty, bits) in [
            (MYSQL_TYPE_TINY, 8), (MYSQL_TYPE_SHORT, 16), (MYSQL_TYPE_INT24, 24),
            (MYSQL_TYPE_LONG, 32), (MYSQL_TYPE_LONGLONG, 64),
        ] {
            let signed = mysql::Column::new(ty).with_column_length(1);
            let unsigned = signed.clone().with_flags(ColumnFlags::UNSIGNED_FLAG);
            let top = 1_u64 << (bits - 1);
            let min = -(i128::from(top)) as i64;
            let max = (top - 1) as i64;
            let umax = u64::MAX >> (64 - bits);
            let s = ResultField::new(&signed);
            let u = ResultField::new(&unsigned);
            assert_eq!(s.decode(Value::Int(min))?, Some(min.to_string()));
            assert_eq!(s.decode(Value::Int(max))?, Some(max.to_string()));
            assert_eq!(u.decode(Value::UInt(umax))?, Some(umax.to_string()));
            assert_eq!(u.decode(Value::Int(0))?.as_deref(), Some("0"));
            assert_eq!(u.decode(Value::from("-0001"))?.as_deref(), Some("-0001"));
            let error = "MySQL 返回的整数超出列类型范围";
            expect_invalid_cell(&signed, Value::UInt(top), error);
            expect_invalid_cell(&unsigned, Value::Int(-1), error);
            expect_invalid_cell(&unsigned, Value::Double(1.0), INVALID_TYPE);
            if bits < 64 {
                expect_invalid_cell(&signed, Value::Int(min - 1), error);
                expect_invalid_cell(&unsigned, Value::UInt(umax + 1), error);
            }
        }
        Ok(())
    }

    #[test]
    fn typed_dates_and_times_must_match_the_column_even_after_truncation() -> Result<()> {
        let date = Value::Date(2025, 0, 1, 0, 0, 0, 0);
        let time = Value::Time(false, 0, 1, 2, 3, 4);
        for ty in [MYSQL_TYPE_DATE, MYSQL_TYPE_NEWDATE] {
            let column = mysql::Column::new(ty);
            let field = ResultField::new(&column);
            assert_eq!(field.decode(date.clone())?.as_deref(), Some("2025-00-01"));
            expect_invalid_cell(&column, Value::Date(2025, 1, 1, 0, 0, 0, 1), INVALID_TEMPORAL);
            expect_invalid_cell(&column, time.clone(), INVALID_TEMPORAL);
        }
        for ty in [MYSQL_TYPE_TIME, MYSQL_TYPE_TIME2] {
            expect_invalid_cell(&mysql::Column::new(ty), date.clone(), INVALID_TEMPORAL);
        }
        for ty in [
            MYSQL_TYPE_DATETIME, MYSQL_TYPE_DATETIME2, MYSQL_TYPE_TIMESTAMP, MYSQL_TYPE_TIMESTAMP2,
        ] {
            expect_invalid_cell(&mysql::Column::new(ty), time.clone(), INVALID_TEMPORAL);
        }
        Ok(())
    }

    #[test]
    fn null_columns_and_binary_fields_do_not_render_mismatched_values() -> Result<()> {
        let null = mysql::Column::new(MYSQL_TYPE_NULL);
        assert_eq!(ResultField::new(&null).decode(Value::NULL)?, None);
        let error = "MySQL 返回的值与列类型不匹配";
        expect_invalid_cell(&null, Value::from(FAKE), error);
        expect_invalid_cell(&null, Value::from(""), error);
        // Size errors take precedence even when the type is also invalid.
        let oversized = Value::Bytes(vec![0xff; MAX_FIELD_BYTES + 1]);
        let result = ResultField::new(&null).decode(oversized);
        assert!(matches!(result, Err(ref e) if e == FIELD_TOO_LONG));
        for ty in [MYSQL_TYPE_BIT, MYSQL_TYPE_BLOB, MYSQL_TYPE_VECTOR] {
            let binary = mysql::Column::new(ty).with_character_set(63);
            expect_invalid_cell(&binary, Value::UInt(1), error);
        }
        Ok(())
    }

    #[test]
    fn authentication_and_conversion_diagnostics_do_not_echo_external_bytes() {
        let message = [DISCONNECTED, "\0\u{206e}", "mysql", "://", "u:", FAKE, "@db.invalid"].concat();
        for (code, reason) in [
            (1129, "主机已被服务器阻止"),
            (1251, "客户端不支持服务器要求的认证方式"),
            (1364, "字段没有默认值"),
            (1690, "数值超出范围"),
            (1698, "认证失败，请检查用户名和密码"),
        ] {
            let error = mysql::Error::MySqlError(mysql::MySqlError {
                code, state: message.clone(), message: [TIMED_OUT, &message].concat(),
            });
            let rows = catalog_rows::<String>(std::iter::once(Err(error)));
            let fixed = format!("MySQL {reason}（错误码 {code}）");
            assert!(matches!(rows.last(), Some(Err(ref e)) if e == &fixed));
        }
        let error = DriverError::UnknownAuthPlugin(message);
        assert!(mysql_error(error.into()) == "MySQL 不支持服务器要求的认证插件");
    }

    #[test]
    fn catalog_names_reject_layout_controls_and_invisible_only_names() -> Result<()> {
        let name = "账\u{200d}单\u{fe0f} e\u{301}";
        assert_eq!(catalog_name(name.into())?, name);
        for bad in [
            "　\u{200c}\u{600}\u{e0100}", "甲\t乙", "换\n行", "甲\u{7f}乙", "列\u{85}",
            "\u{61c}列", "表\u{2028}名", "列\u{202e}名", "键\u{2067}名", "键\u{206f}",
        ] {
            assert!(matches!(catalog_name(bad.into()), Err(ref e) if e == INVALID_ROW));
            let column = catalog_column(column_row(bad, "int", "int"));
            assert!(matches!(column, Err(ref e) if e == INVALID_ROW));
            let rows = [
                Ok(("索引".into(), 0, Some("列".into()), 1)),
                Ok(("索引".into(), 0, Some(bad.into()), 2)),
            ];
            assert!(matches!(catalog_indexes(rows.into_iter()), Err(ref e) if e == INVALID_ROW));
        }
        Ok(())
    }

    #[test]
    fn typed_year_has_a_zero_sentinel_and_a_disjoint_range() -> Result<()> {
        let column = mysql::Column::new(MYSQL_TYPE_YEAR).with_column_length(4);
        let field = ResultField::new(&column);
        for (value, expected) in [
            (Value::Int(0), "0000"), (Value::UInt(0), "0000"),
            (Value::Int(1901), "1901"), (Value::UInt(2155), "2155"),
            (Value::from("01"), "01"), (Value::from("1900"), "1900"),
        ] {
            assert_eq!(field.decode(value)?.as_deref(), Some(expected));
        }
        assert_eq!(field.decode(Value::NULL)?, None);
        for value in [
            Value::Int(-1), Value::UInt(1), Value::Int(1900), Value::UInt(2156),
            Value::UInt(u64::MAX),
        ] {
            expect_invalid_cell(&column, value, INVALID_INTEGER);
        }
        expect_invalid_cell(&column, Value::Float(2000.0), INVALID_TYPE);
        expect_invalid_cell(&column, Value::Date(2000, 1, 1, 0, 0, 0, 0), INVALID_TYPE);
        Ok(())
    }

    #[test]
    fn typed_floats_respect_precision_and_unsigned_metadata() -> Result<()> {
        use mysql::consts::ColumnFlags;
        for ty in [MYSQL_TYPE_FLOAT, MYSQL_TYPE_DOUBLE] {
            let column = mysql::Column::new(ty);
            let unsigned = column.clone().with_flags(ColumnFlags::UNSIGNED_FLAG);
            let field = ResultField::new(&unsigned);
            assert_eq!(field.decode(Value::Float(-0.0))?.as_deref(), Some("-0"));
            assert_eq!(field.decode(Value::from("-1.00"))?.as_deref(), Some("-1.00"));
            assert_eq!(field.decode(Value::Float(f32::MAX))?, Some(f32::MAX.to_string()));
            assert_eq!(field.decode(Value::NULL)?, None);
            expect_invalid_cell(&column, Value::Int(0), INVALID_TYPE);
            expect_invalid_cell(&column, Value::Time(false, 0, 0, 0, 0, 0), INVALID_TYPE);
            expect_invalid_cell(&unsigned, Value::Float(-f32::from_bits(1)), INVALID_TYPE);
            if ty == MYSQL_TYPE_FLOAT {
                expect_invalid_cell(&column, Value::Double(f64::MAX), INVALID_TYPE);
            } else {
                expect_invalid_cell(&unsigned, Value::Double(-f64::from_bits(1)), INVALID_TYPE);
                assert_eq!(field.decode(Value::Double(-0.0))?.as_deref(), Some("-0"));
            }
        }
        Ok(())
    }

    #[test]
    fn decimal_and_json_require_exact_bytes_or_null() -> Result<()> {
        for ty in [MYSQL_TYPE_DECIMAL, MYSQL_TYPE_NEWDECIMAL, MYSQL_TYPE_JSON] {
            let column = mysql::Column::new(ty).with_character_set(63);
            let field = ResultField::new(&column);
            let text = if ty == MYSQL_TYPE_JSON { r#"{"字":"🌱\u0000"}"# } else { "-0.0000" };
            assert_eq!(field.decode(Value::from(text))?.as_deref(), Some(text));
            assert_eq!(field.decode(Value::NULL)?, None);
            expect_invalid_cell(&column, Value::Double(0.1), INVALID_TYPE);
            expect_invalid_cell(&column, Value::UInt(u64::MAX), INVALID_TYPE);
            expect_invalid_cell(&column, Value::Date(0, 0, 0, 0, 0, 0, 0), INVALID_TYPE);
        }
        Ok(())
    }

    #[test]
    fn json_size_is_checked_before_decoding_or_discarding_the_last_column() -> Result<()> {
        let tail = "e\u{301}🌱\"";
        let mut json = String::from("\"") + &"x".repeat(MAX_FIELD_BYTES - 1 - tail.len()) + tail;
        let columns = [text_column(), mysql::Column::new(MYSQL_TYPE_JSON).with_character_set(63)];
        let row = vec![Value::NULL, Value::from(json.as_str())];
        let grid = result_grid(&columns, 0, std::iter::once(Ok(row)))?;
        assert!(grid.rows[0][1].as_deref() == Some(json.as_str()));
        drop(grid);
        json.push(' ');
        for prior in [MAX_ROWS - 1, MAX_ROWS] {
            let rows = (0..prior).map(|_| Ok(vec![Value::NULL; 2]))
                .chain([Ok(vec![Value::from(FAKE), Value::from(json.as_str())])]);
            let result = result_grid(&columns, 0, rows);
            assert!(matches!(result, Err(ref e) if e == FIELD_TOO_LONG));
        }
        Ok(())
    }

    #[test]
    fn login_plugin_and_index_errors_ignore_pasted_fields_in_late_rows() {
        let external = [
            "mysql", "://", "读者:", FAKE, "@db.invalid", "\u{202e}\0", DISCONNECTED,
        ].concat();
        for (code, reason) in [
            (1043, "连接握手失败"),
            (1071, "索引键过长"),
            (1524, "服务器插件未加载"),
            (1819, "密码不符合服务器策略"),
            (1827, "密码格式无效"),
            (1873, "认证失败，请检查用户名和密码"),
        ] {
            let error = mysql::Error::MySqlError(mysql::MySqlError {
                code,
                state: external.clone(),
                message: [TIMED_OUT, "\n", &external].concat(),
            });
            let rows = (0..=MAX_ROWS).map(|_| Ok(vec![Value::NULL])).chain([Err(error)]);
            let result = result_grid(&[text_column()], 0, rows);
            let fixed = format!("MySQL {reason}（错误码 {code}）");
            assert!(matches!(result, Err(ref e) if e == &fixed), "code {code}");
        }
    }
}

impl transfer::Transfer for Mysql {
    fn stream(&mut self, sql: &str, emit: &mut transfer::Emit<'_>) -> Result<()> {
        let result = self.0.query_iter(sql).map_err(mysql_error)?;
        let columns = ResultColumns::new(result.columns().as_ref())?;
        for row in result {
            let values = row.map_err(mysql_error)?.unwrap();
            if values.len() != columns.fields.len() {
                return Err(INVALID_RESULT.into());
            }
            use db_io::SqlType::{Hex, Text};
            let mut types = vec![Text; values.len()];
            let row = values
                .into_iter()
                .zip(&columns.fields)
                .enumerate()
                .map(|(index, (v, field))| {
                    if let Value::Bytes(bytes) = &v {
                        if matches!(field.kind, ResultKind::Binary) {
                            check_field_len(bytes.len())?;
                            types[index] = Hex;
                            return Ok(Some(hex::encode(bytes)));
                        }
                        std::str::from_utf8(bytes).map_err(|_| "MySQL 文本包含无效 UTF-8")?;
                    }
                    field.decode(v)
                })
                .collect::<Result<_>>()?;
            emit(row, &types)?;
        }
        Ok(())
    }

    fn ddl(&mut self, table: &Table) -> Result<transfer::Ddl> {
        let sql = format!("SHOW CREATE TABLE {}", Driver::Mysql.qualified(table));
        let (_, create): (String, String) = self
            .0
            .query_first(sql)
            .map_err(mysql_error)?
            .ok_or(INVALID_ROW)?;
        Ok(transfer::Ddl {
            create,
            after: vec![],
        })
    }

    fn generated(&mut self, table: &Table) -> Result<Vec<String>> {
        self.0
            .exec(
                "SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE()
            AND TABLE_NAME=? AND GENERATION_EXPRESSION <> ''",
                (&table.name,),
            )
            .map_err(mysql_error)
    }

    fn prepare_import(&mut self, table: &Table) -> Result<()> {
        let ok: Option<u8> = self
            .0
            .exec_first(
                "SELECT ENGINE='InnoDB' FROM information_schema.TABLES
            WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?",
                (&table.name,),
            )
            .map_err(mysql_error)?;
        if ok != Some(1) {
            return Err("仅支持向 InnoDB 表事务导入".into());
        }
        self.0
            .query_drop(
                "SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@sql_mode,''), 'STRICT_ALL_TABLES')",
            )
            .map_err(mysql_error)
    }

    fn insert(
        &mut self,
        sql: &str,
        params: Vec<Cell>,
    ) -> std::result::Result<u64, transfer::InsertFailure> {
        use transfer::InsertFailure::*;
        check_bindings(&params)?;
        self.0.exec_drop(sql, params).map_err(|err| match &err {
            mysql::Error::MySqlError(e)
                if matches!(
                    e.code,
                    1048 | 1062 | 1264 | 1265 | 1292 | 1364 | 1366 | 1406 | 1452 | 3140 | 3819
                ) =>
            {
                Row(mysql_error(err))
            }
            _ => Fatal(mysql_error(err)),
        })?;
        Ok(self.0.affected_rows())
    }
}
