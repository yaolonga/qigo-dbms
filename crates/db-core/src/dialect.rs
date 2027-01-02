//! SQL generation is independent of connection and authentication support.
use crate::{metadata, sql, Driver, MetadataSql, Result, Structure, Table};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashSet;

const MAX_PAGE_SIZE: u32 = 500;
const INVALID_PAGE: &str = "页码或分页大小无效";
const MAX_KIND_ID_BYTES: usize = "kingbasees".len();
// The largest accepted raw name across the built-in protocols. MySQL's
// 64 BMP characters need at most 192 UTF-8 bytes.
const MAX_IDENTIFIER_BYTES: usize = 256;

// Keep the arithmetic independent of the wire format. In particular, never
// emit an OFFSET that cannot be represented by a signed 64-bit SQL integer.
fn page_offset(page: u64, size: u32) -> Result<u64> {
    if page == 0 || !(1..=MAX_PAGE_SIZE).contains(&size) {
        return Err(INVALID_PAGE.into());
    }
    (page - 1)
        .checked_mul(u64::from(size))
        .filter(|&offset| offset <= i64::MAX as u64)
        .ok_or_else(|| "分页偏移超出范围".into())
}

/// SQL targets. Only the original three have a corresponding [Driver] today.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseKind {
    Mysql,
    Postgres,
    Sqlite,
    Dm,
    KingbaseEs,
    OpenGauss,
    GaussDb,
    OceanBase,
    TiDb,
}

/// Parse the same exact lowercase IDs as Serde. An unknown target has no
/// implicit protocol or SQL fallback. For a known driver use `driver.into()`.
impl std::str::FromStr for DatabaseKind {
    type Err = String;

    fn from_str(id: &str) -> Result<Self> {
        use serde::de::value::{Error, StrDeserializer};

        // Serde's unknown-variant error would copy the entire input before
        // we replace the message. Bound it by the longest canonical ID.
        const UNSUPPORTED: &str = "不支持的数据库方言";
        if id.len() > MAX_KIND_ID_BYTES {
            return Err(UNSUPPORTED.into());
        }
        Self::deserialize(StrDeserializer::<Error>::new(id))
            .map_err(|_| UNSUPPORTED.into())
    }
}

/// Protocol family for the selected compatibility mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Mysql,
    Postgres,
    Sqlite,
    Dm,
}

// Unicode 16.0: Default_Ignorable_Code_Point and General_Category=Format.
// Test the whole label. Stripping these characters could change a real name,
// e.g. a CJK ideograph followed by a variation selector.
fn is_blank(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace()
            || matches!(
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
    })
}

// Unicode line and paragraph separators are not covered by char::is_control.
const LINE_SEPARATORS: [char; 2] = ['\u{2028}', '\u{2029}'];

fn is_control_or_separator(c: char) -> bool {
    c.is_control() || LINE_SEPARATORS.contains(&c)
}

impl Protocol {
    // Apply the project's DDL limits to the unescaped component. The SQLite
    // budget follows db-io's structure exchange policy.
    // Check before quoting or copying even a very large catalog name.
    fn check_name_limits(self, name: &str) -> Result<()> {
        let check_bytes = |max_bytes: usize| {
            if name.len() > max_bytes {
                Err(format!("标识符不能超过 {max_bytes} 字节"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::Postgres => check_bytes(63)?,
            Self::Dm => check_bytes(128)?,
            Self::Sqlite => check_bytes(MAX_IDENTIFIER_BYTES)?,
            Self::Mysql => {
                if name.chars().nth(64).is_some() || name.ends_with(' ') {
                    return Err("标识符不能超过 64 个字符或以空格结尾".into());
                }
                if name.chars().any(|c| c > '\u{ffff}') {
                    return Err("标识符只能使用 Unicode 基本多文种平面内的字符".into());
                }
            }
        }

        if is_blank(name) {
            return Err("标识符不能为空或仅含空白、格式字符和默认可忽略字符".into());
        }
        if name.contains(LINE_SEPARATORS) {
            return Err("标识符不能含有行分隔符或段落分隔符".into());
        }
        Ok(())
    }

    fn validate_identifier(self, name: &str) -> Result<()> {
        self.check_name_limits(name)?;
        sql::validate_identifier(name)
    }

    // Follow DDL's comparison rules without altering the quoted spelling.
    fn ordering_name(self, name: &str) -> Cow<'_, str> {
        match self {
            Self::Mysql if !name.is_ascii() => Cow::Owned(name.to_lowercase()),
            Self::Mysql | Self::Sqlite if name.bytes().any(|b| b.is_ascii_uppercase()) => {
                Cow::Owned(name.to_ascii_lowercase())
            }
            _ => Cow::Borrowed(name),
        }
    }

    // MetadataSql::table_params handles syntax and required/forbidden schemas.
    fn check_table_limits(self, schema: &str, name: &str) -> Result<()> {
        if !schema.is_empty() {
            self.check_name_limits(schema)?;
        }
        self.check_name_limits(name)
    }
}

impl From<Driver> for DatabaseKind {
    fn from(driver: Driver) -> Self {
        match driver {
            Driver::Mysql => Self::Mysql,
            Driver::Postgres => Self::Postgres,
            Driver::Sqlite => Self::Sqlite,
            // Redis and MongoDB do not use SQL dialect generation. Keep this conversion
            // total for shared callers that only need a placeholder dialect.
            Driver::Redis | Driver::Mongodb => Self::Sqlite,
        }
    }
}

impl Driver {
    pub fn dialect(self) -> &'static dyn Dialect {
        DatabaseKind::from(self).dialect()
    }
}

impl DatabaseKind {
    /// Resolve a display label using canonical IDs, ignoring outer Unicode
    /// whitespace and ASCII case. Empty or unknown labels use the caller's
    /// explicit fallback. Does not infer aliases, protocols or tenant modes.
    /// For persisted IDs use strict `parse` or Serde instead.
    ///
    /// ```
    /// use db_core::DatabaseKind::{self, Dm, TiDb};
    /// assert_eq!(DatabaseKind::from_label_or(" TiDB ", Dm), TiDb);
    /// assert_eq!(DatabaseKind::from_label_or("unknown", Dm), Dm);
    /// assert!(" TiDB ".parse::<DatabaseKind>().is_err());
    /// ```
    pub fn from_label_or(label: &str, fallback: Self) -> Self {
        let id = label.trim();
        // Bound the case conversion as well as Serde's diagnostics.
        if id.is_empty() || id.len() > MAX_KIND_ID_BYTES || !id.is_ascii() {
            return fallback;
        }
        id.to_ascii_lowercase().parse().unwrap_or(fallback)
    }

    /// KingbaseES and Gauss target PG compatibility. OceanBase targets a MySQL
    /// tenant directly on OBServer.
    ///
    /// ```
    /// use db_core::{DatabaseKind, Structure, Table};
    ///
    /// let dialect = DatabaseKind::KingbaseEs.dialect();
    /// let table = Table { schema: "业务".into(), name: "订单".into(), view: false };
    /// let catalog = dialect.metadata_sql();
    /// // Bind these values to catalog.columns or catalog.indexes.
    /// assert_eq!(catalog.table_params(&table)?, ["业务", "订单"]);
    /// let sql = dialect.page_sql(&table, &Structure::default(), 2, 10)?;
    /// assert_eq!(sql, r#"SELECT * FROM "业务"."订单" LIMIT 10 OFFSET 10"#);
    /// # Ok::<(), String>(())
    /// ```
    pub fn dialect(self) -> &'static dyn Dialect {
        match self {
            Self::Mysql => &MysqlFamily(3306),
            Self::Postgres => &PgFamily(5432),
            Self::Sqlite => &Sqlite,
            Self::Dm => &Dm,
            Self::KingbaseEs => &PgFamily(54321),
            Self::OpenGauss => &PgFamily(5432),
            Self::GaussDb => &PgFamily(8000),
            Self::OceanBase => &MysqlFamily(2881),
            Self::TiDb => &MysqlFamily(4000),
        }
    }
}

/// Stateless SQL strategy. All identifiers are single components of a name.
pub trait Dialect: Sync {
    fn protocol(&self) -> Protocol;
    fn monitor_sql(&self, section: crate::MonitorQuery) -> Result<&'static str> {
        crate::monitor::sql(self.protocol(), section)
    }
    fn stop_sql(&self, action: crate::StopAction, id: u32) -> Result<String> {
        crate::monitor::stop_sql(self.protocol(), action, id)
    }
    /// Suggested port for a new connection. Never overrides a configured endpoint.
    fn default_port(&self) -> Option<u16>;
    fn metadata_sql(&self) -> &'static MetadataSql;
    /// Ordered component rows: source schema/table, constraint id, source column,
    /// target schema/table/column, unique source key (0/1). One extra row for truncation.
    fn foreign_keys_sql(&self, offset: u32) -> String {
        crate::relations::foreign_keys(self.protocol(), offset)
    }
    /// Display hints for mapping native types to the text/NULL grid.
    fn type_notes(&self) -> &'static str;

    fn quote_char(&self) -> char {
        '"'
    }

    /// Quote one component, doubling any embedded delimiter. The raw name
    /// must fit 63 UTF-8 bytes for PG, 128 for DM or 256 for SQLite. MySQL
    /// accepts up to 64 BMP characters and no trailing ASCII space.
    /// Reject blank names (only whitespace, format characters or default ignorables),
    /// controls, line and paragraph separators, dots, asterisks, semicolons and `--`.
    fn quote_identifier(&self, name: &str) -> Result<String> {
        self.protocol().validate_identifier(name)?;
        Ok(sql::quote(self.quote_char(), name))
    }

    fn qualified(&self, table: &Table) -> Result<String> {
        let name = self.quote_identifier(&table.name)?;
        if table.schema.is_empty() {
            Ok(name)
        } else {
            Ok(format!("{}.{name}", self.quote_identifier(&table.schema)?))
        }
    }

    /// Render the suffix for an already validated page. Use [Self::page_sql]
    /// or [Self::page_sql_signed] for caller-supplied page numbers and sizes.
    fn pagination_clause(&self, size: u32, offset: u64) -> String {
        format!("LIMIT {size} OFFSET {offset}")
    }

    /// Accept signed inputs without wrapping a negative or narrowing a large
    /// page into a different, valid u32 page. Keep the same bounds as Browse.
    fn page_sql_signed(
        &self,
        table: &Table,
        structure: &Structure,
        page: i64,
        size: i64,
    ) -> Result<String> {
        let (Ok(page), Ok(size)) = (u32::try_from(page), u32::try_from(size)) else {
            return Err(INVALID_PAGE.into());
        };
        self.page_sql(table, structure, page, size)
    }

    /// One-based page, 1–500 rows. Each ordering name must identify a single
    /// column. Key positions must be consecutive starting at one. Without a known
    /// key, cross-page order is unspecified. An unqualified SQLite table refers
    /// to main, just like the metadata queries, even if temp shadows its name.
    fn page_sql(
        &self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        render_page(self, table, structure, page, size, |offset| {
            self.pagination_clause(size, offset)
        })
    }
}

// Both spellings share validation and ordering. Build the suffix separately
// since even a complete pagination clause can occur inside a quoted name.
fn render_page<D: Dialect + ?Sized>(
    dialect: &D,
    table: &Table,
    structure: &Structure,
    page: u32,
    size: u32,
    clause: impl FnOnce(u64) -> String,
) -> Result<String> {
    let offset = page_offset(u64::from(page), size)?;
    let protocol = dialect.protocol();
    let table = if protocol == Protocol::Sqlite && table.schema.is_empty() {
        format!(r#""main".{}"#, dialect.quote_identifier(&table.name)?)
    } else {
        dialect.qualified(table)?
    };
    let mut sql = format!("SELECT * FROM {table}");
    let keys = structure.keys();
    let mut seen = HashSet::new();
    for (index, key) in keys.iter().enumerate() {
        if key.pk != index + 1 {
            return Err("分页主键序号必须从 1 开始且连续、唯一".into());
        }
        let quoted = dialect.quote_identifier(&key.name)?;
        if structure.columns.len() > 1 && !seen.insert(protocol.ordering_name(&key.name)) {
            return Err("分页主键列名重复".into());
        }
        sql.push_str(if index == 0 { " ORDER BY " } else { ", " });
        sql.push_str(&quoted);
    }
    // A snapshot can contain the same label on both a key and a non-key.
    // Ignore unrelated labels and never case-convert an unbounded field.
    if !seen.is_empty() && keys.len() < structure.columns.len() {
        for column in &structure.columns {
            if column.pk == 0
                && column.name.len() <= MAX_IDENTIFIER_BYTES
                && seen.contains(&protocol.ordering_name(&column.name))
            {
                return Err("分页主键列名重复".into());
            }
        }
    }
    sql.push(' ');
    sql.push_str(&clause(offset));
    Ok(sql)
}

/// A driver binds the same parameters to both statements. Retry just once,
/// only on a confirmed catalog permission error, never on an empty result.
/// Reduced metadata is for browsing, not for authorizing edits.
#[derive(Debug)]
pub struct MetadataQuery<'a> {
    pub sql: &'static str,
    pub params: Vec<&'a str>,
    pub on_permission_denied: Option<&'static str>,
}

// The only variable SQL here is a compile-time predicate. A catalog name
// supplied by a caller always travels in MetadataQuery::params.
// Keep the two catalogs and both scopes within the decoder's supported kinds.
macro_rules! mysql_table_kinds {
    () => {
        "TABLE_TYPE IN ('BASE TABLE', 'VIEW', 'SYSTEM VIEW')"
    };
}

macro_rules! mysql_tables {
    ($scope:literal) => {
        concat!(
            "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
             WHERE TABLE_SCHEMA = DATABASE() AND ",
            $scope,
            mysql_table_kinds!(),
            " ORDER BY TABLE_NAME"
        )
    };
}

// Keep the privilege check independent of the session's search_path, just
// like the schema and table checks in pg_visible_tables.
macro_rules! pg_databases {
    ($suffix:literal) => {
        concat!(
            "SELECT datname::text FROM pg_catalog.pg_database
             WHERE datallowconn AND NOT datistemplate
               AND pg_catalog.has_database_privilege(datname, 'CONNECT') ",
            $suffix
        )
    };
}

// Escape the underscore explicitly in both catalogs so pgXtoast stays visible
// regardless of the session's backslash string settings.
macro_rules! pg_tables {
    ($scope:literal) => {
        concat!(
            "SELECT table_schema::text, table_name::text, table_type
             FROM information_schema.tables
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
               AND table_type IN ('BASE TABLE', 'VIEW')
               AND table_schema NOT LIKE 'pg!_toast%' ESCAPE '!' ",
            $scope,
            "ORDER BY table_schema, table_name"
        )
    };
}

// relkind alone cannot distinguish a temporary table from a permanent one.
macro_rules! pg_visible_tables {
    ($scope:literal) => {
        concat!(
            "SELECT n.nspname::text, t.relname::text,
                CASE WHEN t.relkind = 'v' THEN 'VIEW' ELSE 'BASE TABLE' END
            FROM pg_catalog.pg_class t
            JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
            WHERE t.relkind IN ('r', 'p', 'v')
              AND t.relpersistence <> 't'
              AND n.nspname NOT IN ('pg_catalog', 'information_schema')
              AND n.nspname NOT LIKE 'pg!_toast%' ESCAPE '!'
              AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
              AND pg_catalog.has_table_privilege(t.oid, 'SELECT') ",
            $scope,
            "ORDER BY n.nspname, t.relname"
        )
    };
}

impl dyn Dialect + '_ {
    /// Alternate spelling of [Dialect::page_sql] for the built-in protocols.
    /// Omit the first page's zero offset (DM8 `FETCH FIRST`, otherwise
    /// `LIMIT`). Later MySQL-family pages use `LIMIT offset, size`.
    /// Other later pages use the dialect's usual pagination clause.
    ///
    /// ```
    /// use db_core::{DatabaseKind, Structure, Table};
    /// let d = DatabaseKind::OceanBase.dialect();
    /// let t = Table { schema: String::new(), name: "A".into(), view: false };
    /// let s = Structure::default();
    /// assert_eq!(d.page_sql_compact(&t, &s, 3, 10)?, "SELECT * FROM `A` LIMIT 20, 10");
    /// assert_eq!(d.page_sql(&t, &s, 3, 10)?, "SELECT * FROM `A` LIMIT 10 OFFSET 20");
    /// # Ok::<(), String>(())
    /// ```
    pub fn page_sql_compact(
        &self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        render_page(self, table, structure, page, size, |offset| {
            match (self.protocol(), offset) {
                (Protocol::Dm, 0) => format!("FETCH FIRST {size} ROWS ONLY"),
                (_, 0) => format!("LIMIT {size}"),
                (Protocol::Mysql, _) => format!("LIMIT {offset}, {size}"),
                _ => self.pagination_clause(size, offset),
            }
        })
    }

    /// Optional exact database name, never a LIKE pattern or a USE target.
    /// A denied database listing can at most report the current database.
    pub fn databases_query<'a>(&self, database: Option<&'a str>) -> Result<MetadataQuery<'a>> {
        let params = self.catalog_filter(database)?;
        let all = self.metadata_sql().databases;
        let (sql, on_permission_denied) = match (self.protocol(), database) {
            (Protocol::Mysql, None) => (
                all,
                Some("SELECT DATABASE() WHERE DATABASE() IS NOT NULL"),
            ),
            (Protocol::Mysql, Some(_)) => (
                "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
                Some("SELECT DATABASE() WHERE DATABASE() = ?"),
            ),
            (Protocol::Postgres, None) => (all, Some("SELECT pg_catalog.current_database()::text")),
            (Protocol::Postgres, Some(_)) => (
                pg_databases!("AND datname::text = $1"),
                Some("SELECT pg_catalog.current_database()::text
                      WHERE pg_catalog.current_database()::text = $1"),
            ),
            (Protocol::Dm, None) => (
                all,
                Some("SELECT SYS_CONTEXT('USERENV', 'DB_NAME') FROM DUAL"),
            ),
            (Protocol::Dm, Some(_)) => (
                "SELECT NAME FROM V$DATABASE WHERE NAME = ?",
                Some("SELECT SYS_CONTEXT('USERENV', 'DB_NAME') FROM DUAL
                      WHERE SYS_CONTEXT('USERENV', 'DB_NAME') = ?"),
            ),
            (Protocol::Sqlite, None) => (all, None),
            (Protocol::Sqlite, Some(_)) => (
                "SELECT name FROM pragma_database_list WHERE name = 'main' AND name = ?",
                None,
            ),
        };
        Ok(MetadataQuery { sql, params, on_permission_denied })
    }

    /// Filter by schema (PG), owner (DM), or selected database (MySQL/main).
    /// This never switches databases. With no filter the original catalog
    /// statement and its zero-parameter contract are retained.
    ///
    /// ```
    /// use db_core::DatabaseKind;
    /// let d = DatabaseKind::OpenGauss.dialect();
    /// let q = d.tables_query(Some("财务"))?;
    /// assert!(q.sql.contains("table_schema::text = $1"));
    /// assert_eq!(q.params, ["财务"]);
    /// assert!(q.on_permission_denied.unwrap().contains("n.nspname::text = $1"));
    /// # Ok::<(), String>(())
    /// ```
    pub fn tables_query<'a>(&self, scope: Option<&'a str>) -> Result<MetadataQuery<'a>> {
        let params = self.catalog_filter(scope)?;
        let all = self.metadata_sql().tables;
        let (sql, on_permission_denied) = match (self.protocol(), scope) {
            (Protocol::Mysql, None) => (
                all,
                Some(concat!("SHOW FULL TABLES WHERE ", mysql_table_kinds!())),
            ),
            (Protocol::Mysql, Some(_)) => (
                mysql_tables!("TABLE_SCHEMA = ? AND "),
                Some(concat!(
                    "SHOW FULL TABLES WHERE DATABASE() = ? AND ",
                    mysql_table_kinds!()
                )),
            ),
            (Protocol::Postgres, None) => (all, Some(pg_visible_tables!(""))),
            (Protocol::Postgres, Some(_)) => (
                pg_tables!("AND table_schema::text = $1 "),
                Some(pg_visible_tables!("AND n.nspname::text = $1 ")),
            ),
            (Protocol::Dm, None) => (
                all,
                Some("SELECT USER, OBJECT_NAME, OBJECT_TYPE FROM USER_OBJECTS
                      WHERE OBJECT_TYPE IN ('TABLE', 'VIEW') ORDER BY OBJECT_NAME"),
            ),
            (Protocol::Dm, Some(_)) => (
                "SELECT OWNER, OBJECT_NAME, OBJECT_TYPE FROM ALL_OBJECTS
                 WHERE OWNER = ? AND OBJECT_TYPE IN ('TABLE', 'VIEW') ORDER BY OBJECT_NAME",
                Some("SELECT USER, OBJECT_NAME, OBJECT_TYPE FROM USER_OBJECTS
                      WHERE USER = ? AND OBJECT_TYPE IN ('TABLE', 'VIEW') ORDER BY OBJECT_NAME"),
            ),
            (Protocol::Sqlite, None) => (all, None),
            (Protocol::Sqlite, Some(_)) => (
                "SELECT name, type FROM main.sqlite_schema
                 WHERE 'main' = ? AND type IN ('table', 'view')
                   AND name NOT GLOB 'sqlite_*' ORDER BY name",
                None,
            ),
        };
        Ok(MetadataQuery { sql, params, on_permission_denied })
    }

    fn catalog_filter<'a>(&self, filter: Option<&'a str>) -> Result<Vec<&'a str>> {
        if let Some(name) = filter {
            self.protocol().validate_identifier(name)?;
            if self.protocol() == Protocol::Sqlite && name != "main" {
                return Err("SQLite 仅支持 main".into());
            }
        }
        Ok(filter.into_iter().collect())
    }

    /// The fallback omits key/constraint joins. Zero means no *known* key.
    pub fn columns_query<'a>(&self, table: &'a Table) -> Result<MetadataQuery<'a>> {
        self.protocol().check_table_limits(&table.schema, &table.name)?;
        let catalog = self.metadata_sql();
        let on_permission_denied = match self.protocol() {
            Protocol::Mysql => Some(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, 0, EXTRA, DATA_TYPE
                 FROM information_schema.COLUMNS
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            ),
            Protocol::Postgres => Some(
                "SELECT column_name::text, data_type::text, is_nullable = 'YES', 0::int
                 FROM information_schema.columns
                 WHERE table_schema::text = $1 AND table_name::text = $2 ORDER BY ordinal_position",
            ),
            Protocol::Dm => Some(
                "SELECT COLUMN_NAME, DATA_TYPE, DATA_LENGTH, DATA_PRECISION, DATA_SCALE, NULLABLE, 0
                 FROM USER_TAB_COLUMNS
                 WHERE USER = ? AND TABLE_NAME = ? ORDER BY COLUMN_ID",
            ),
            Protocol::Sqlite => None,
        };
        Ok(MetadataQuery {
            sql: catalog.columns,
            params: catalog.table_params(table)?,
            on_permission_denied,
        })
    }

    /// MySQL and PG fallback rows cover only visible PRIMARY KEY and UNIQUE
    /// constraints. PG leaves the unavailable index definition empty.
    pub fn indexes_query<'a>(&self, table: &'a Table) -> Result<MetadataQuery<'a>> {
        self.protocol().check_table_limits(&table.schema, &table.name)?;
        let catalog = self.metadata_sql();
        let on_permission_denied = match self.protocol() {
            // A foreign key can share a name with a unique constraint on
            // the same table. Filtering only the TABLE_CONSTRAINTS side
            // would still join both sets of key columns.
            Protocol::Mysql => Some(
                "SELECT u.CONSTRAINT_NAME, 0, u.COLUMN_NAME, u.ORDINAL_POSITION
                 FROM information_schema.KEY_COLUMN_USAGE u
                 JOIN information_schema.TABLE_CONSTRAINTS c
                   ON c.CONSTRAINT_SCHEMA = u.CONSTRAINT_SCHEMA AND c.CONSTRAINT_NAME = u.CONSTRAINT_NAME
                  AND c.TABLE_SCHEMA = u.TABLE_SCHEMA AND c.TABLE_NAME = u.TABLE_NAME
                 WHERE u.TABLE_SCHEMA = DATABASE() AND u.TABLE_NAME = ?
                   AND u.REFERENCED_TABLE_NAME IS NULL
                   AND c.CONSTRAINT_TYPE IN ('PRIMARY KEY', 'UNIQUE')
                 ORDER BY u.CONSTRAINT_NAME, u.ORDINAL_POSITION",
            ),
            Protocol::Postgres => Some(
                "SELECT constraint_name::text, TRUE, ''::text FROM information_schema.table_constraints
                 WHERE table_schema::text = $1 AND table_name::text = $2
                   AND constraint_type IN ('PRIMARY KEY', 'UNIQUE') ORDER BY constraint_name",
            ),
            Protocol::Dm => Some(
                "SELECT i.INDEX_NAME, i.UNIQUENESS, c.COLUMN_NAME, c.COLUMN_POSITION
                 FROM USER_INDEXES i LEFT JOIN USER_IND_COLUMNS c
                   ON c.INDEX_NAME = i.INDEX_NAME AND c.TABLE_NAME = i.TABLE_NAME
                 WHERE i.TABLE_OWNER = USER AND i.TABLE_OWNER = ? AND i.TABLE_NAME = ?
                 ORDER BY i.INDEX_NAME, c.COLUMN_POSITION",
            ),
            Protocol::Sqlite => None,
        };
        Ok(MetadataQuery {
            sql: catalog.indexes,
            params: catalog.table_params(table)?,
            on_permission_denied,
        })
    }

    /// Decode only known table kinds with optional horizontal padding.
    /// A new catalog object kind must never silently become an editable base table.
    pub fn table_from_metadata(&self, schema: &str, name: &str, kind: &str) -> Result<Table> {
        self.protocol().check_table_limits(schema, name)?;
        // Compare in place, even for a malformed, very large catalog field.
        let kind = kind.trim_matches(|c: char| {
            c == '\t' || (c.is_whitespace() && !is_control_or_separator(c))
        });
        let view = [
            ("BASE TABLE", false),
            ("TABLE", false),
            ("VIEW", true),
            ("SYSTEM VIEW", true),
            ("MATERIALIZED VIEW", true),
        ]
        .into_iter()
        .find_map(|(label, view)| kind.eq_ignore_ascii_case(label).then_some(view))
        .ok_or("不支持的目录对象类型")?;
        let table = Table {
            schema: schema.into(),
            name: name.into(),
            view,
        };
        self.metadata_sql().table_params(&table)?;
        Ok(table)
    }

    /// Display label after native type mapping. Missing, blank, control-bearing
    /// or multiline labels fall back to TEXT. Preserve other labels verbatim.
    /// This fallback never grants editability or changes a NULL cell.
    pub fn column_type_or_text<'a>(&self, mapped: Option<&'a str>) -> &'a str {
        mapped
            .filter(|s| !is_blank(s) && !s.chars().any(is_control_or_separator))
            .unwrap_or("TEXT")
    }
}

struct MysqlFamily(u16);

impl Dialect for MysqlFamily {
    fn protocol(&self) -> Protocol {
        Protocol::Mysql
    }

    fn default_port(&self) -> Option<u16> {
        Some(self.0)
    }

    fn metadata_sql(&self) -> &'static MetadataSql {
        &MetadataSql {
            tables: mysql_tables!(""),
            // Filter the key side of the outer join so a column used only
            // by a foreign key still appears, with position zero.
            columns: "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE,
                        COALESCE(k.ORDINAL_POSITION, 0), c.EXTRA, c.DATA_TYPE
                    FROM information_schema.COLUMNS c
                    LEFT JOIN information_schema.KEY_COLUMN_USAGE k
                      ON k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME
                     AND k.COLUMN_NAME = c.COLUMN_NAME AND k.CONSTRAINT_NAME = 'PRIMARY'
                     AND k.REFERENCED_TABLE_NAME IS NULL
                    WHERE c.TABLE_SCHEMA = DATABASE() AND c.TABLE_NAME = ?
                    ORDER BY c.ORDINAL_POSITION",
            ..metadata::MYSQL
        }
    }

    fn type_notes(&self) -> &'static str {
        "保留 COLUMN_TYPE（含 UNSIGNED）。BIGINT、DECIMAL 按文本保精度，BIT、BINARY、BLOB 只读。"
    }

    fn quote_char(&self) -> char {
        '`'
    }
}

struct PgFamily(u16);

impl Dialect for PgFamily {
    fn protocol(&self) -> Protocol {
        Protocol::Postgres
    }

    fn default_port(&self) -> Option<u16> {
        Some(self.0)
    }

    fn metadata_sql(&self) -> &'static MetadataSql {
        &MetadataSql {
            databases: pg_databases!("ORDER BY datname"),
            tables: pg_tables!(""),
            // pg_attribute also describes indexes and other non-table objects.
            // Follow domain bases only for nullability. UNION terminates even
            // on a repeated type, and arrays do not inherit element constraints.
            columns: "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod),
                        NOT a.attnotnull AND NOT EXISTS (
                            WITH RECURSIVE domains AS (
                                SELECT ty.oid, ty.typbasetype, ty.typnotnull
                                FROM pg_catalog.pg_type ty
                                WHERE ty.oid = a.atttypid AND ty.typtype = 'd'
                                UNION
                                SELECT base.oid, base.typbasetype, base.typnotnull
                                FROM domains d
                                JOIN pg_catalog.pg_type base ON base.oid = d.typbasetype
                                WHERE base.typtype = 'd'
                            )
                            SELECT 1 FROM domains WHERE typnotnull
                        ), COALESCE(k.ordinal_position, 0)::int
                    FROM pg_catalog.pg_class t
                    JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
                    JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid
                    LEFT JOIN (
                        SELECT u.table_schema, u.table_name, u.column_name, u.ordinal_position
                        FROM information_schema.key_column_usage u
                        JOIN information_schema.table_constraints c
                          ON c.constraint_schema = u.constraint_schema AND c.constraint_name = u.constraint_name
                         AND c.table_schema = u.table_schema AND c.table_name = u.table_name
                        WHERE c.constraint_type = 'PRIMARY KEY'
                    ) k ON k.table_schema = n.nspname AND k.table_name = t.relname AND k.column_name = a.attname
                    WHERE n.nspname::text = $1 AND t.relname::text = $2
                      AND t.relkind IN ('r', 'p', 'v', 'm', 'f')
                      AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            ..metadata::POSTGRES
        }
    }

    fn type_notes(&self) -> &'static str {
        "按 format_type 显示原生类型。int8、numeric、UUID、数组按文本读取，bytea 只读。"
    }
}

struct Sqlite;

impl Dialect for Sqlite {
    fn protocol(&self) -> Protocol {
        Protocol::Sqlite
    }

    fn default_port(&self) -> Option<u16> {
        None
    }

    fn metadata_sql(&self) -> &'static MetadataSql {
        &metadata::SQLITE
    }

    fn type_notes(&self) -> &'static str {
        "声明类型仅提示亲和性。按实际存储类型读取 INTEGER、REAL、TEXT、NULL，BLOB 只读。"
    }
}

struct Dm;

impl Dialect for Dm {
    fn protocol(&self) -> Protocol {
        Protocol::Dm
    }

    fn default_port(&self) -> Option<u16> {
        Some(5236)
    }

    fn metadata_sql(&self) -> &'static MetadataSql {
        &MetadataSql {
            // The index owner need not own the table. Match each pair on
            // its own side of the outer join, even for a partial catalog.
            indexes: "SELECT i.INDEX_NAME, i.UNIQUENESS, c.COLUMN_NAME, c.COLUMN_POSITION
                    FROM ALL_INDEXES i LEFT JOIN ALL_IND_COLUMNS c
                      ON c.INDEX_OWNER = i.OWNER AND c.INDEX_NAME = i.INDEX_NAME
                     AND c.TABLE_OWNER = i.TABLE_OWNER AND c.TABLE_NAME = i.TABLE_NAME
                    WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? ORDER BY i.INDEX_NAME, c.COLUMN_POSITION",
            ..metadata::DM
        }
    }

    fn type_notes(&self) -> &'static str {
        "NUMBER、DECIMAL 按文本保精度，VARCHAR2、CLOB 作为文本，日期时间保留原生精度，BLOB 只读。"
    }

    // Target DM8 with standard row limiting, preserving the SELECT * shape.
    fn pagination_clause(&self, size: u32, offset: u64) -> String {
        format!("OFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY")
    }
}

#[cfg(test)]
mod tests {
    use super::page_offset;

    #[test]
    fn page_offset_rejects_signed_sql_and_unsigned_multiplication_overflow() {
        let last = i64::MAX as u64;
        assert_eq!(page_offset(last + 1, 1).unwrap(), last);
        assert!(page_offset(last + 2, 1).is_err());
        assert!(page_offset(u64::MAX, 500).is_err());
    }
}
