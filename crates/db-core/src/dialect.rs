//! SQL generation is independent of connection and authentication support.
use crate::{metadata, sql, Driver, MetadataSql, Result, Structure, Table};
use serde::{Deserialize, Serialize};

const MAX_PAGE_SIZE: u32 = 500;

// Keep the arithmetic independent of the wire format. In particular, never
// emit an OFFSET that cannot be represented by a signed 64-bit SQL integer.
fn page_offset(page: u64, size: u32) -> Result<u64> {
    if page == 0 || !(1..=MAX_PAGE_SIZE).contains(&size) {
        return Err("页码或分页大小无效".into());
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

/// Protocol family for the selected compatibility mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Mysql,
    Postgres,
    Sqlite,
    Dm,
}

impl From<Driver> for DatabaseKind {
    fn from(driver: Driver) -> Self {
        match driver {
            Driver::Mysql => Self::Mysql,
            Driver::Postgres => Self::Postgres,
            Driver::Sqlite => Self::Sqlite,
        }
    }
}

impl Driver {
    pub fn dialect(self) -> &'static dyn Dialect {
        DatabaseKind::from(self).dialect()
    }
}

impl DatabaseKind {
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
    /// Suggested port for a new connection. Never overrides a configured endpoint.
    fn default_port(&self) -> Option<u16>;
    fn metadata_sql(&self) -> &'static MetadataSql;
    /// Display hints for mapping native types to the text/NULL grid.
    fn type_notes(&self) -> &'static str;

    fn quote_char(&self) -> char {
        '"'
    }

    /// Quote one component, doubling any embedded delimiter. Reject blank
    /// names, control characters, dots, wildcards, semicolons and SQL comments.
    fn quote_identifier(&self, name: &str) -> Result<String> {
        sql::validate_identifier(name)?;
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

    /// Render the suffix for an already validated page.
    fn pagination_clause(&self, size: u32, offset: u64) -> String {
        format!("LIMIT {size} OFFSET {offset}")
    }

    /// One-based page, 1–500 rows. A table without a known primary key has
    /// no guaranteed cross-page ordering. An unqualified SQLite table refers
    /// to main, just like the metadata queries, even if temp shadows its name.
    fn page_sql(
        &self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        let offset = page_offset(u64::from(page), size)?;
        let table = if self.protocol() == Protocol::Sqlite && table.schema.is_empty() {
            format!(r#""main".{}"#, self.quote_identifier(&table.name)?)
        } else {
            self.qualified(table)?
        };
        let keys = structure
            .keys()
            .into_iter()
            .map(|c| self.quote_identifier(&c.name))
            .collect::<Result<Vec<_>>>()?;
        let mut sql = format!("SELECT * FROM {table}");
        if !keys.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&keys.join(", "));
        }
        sql.push(' ');
        sql.push_str(&self.pagination_clause(size, offset));
        Ok(sql)
    }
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
macro_rules! pg_visible_tables {
    ($scope:literal) => {
        concat!(
            "SELECT n.nspname::text, t.relname::text,
                CASE WHEN t.relkind = 'v' THEN 'VIEW' ELSE 'BASE TABLE' END
            FROM pg_catalog.pg_class t
            JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
            WHERE t.relkind IN ('r', 'p', 'v')
              AND n.nspname NOT IN ('pg_catalog', 'information_schema')
              AND n.nspname NOT LIKE 'pg_toast%'
              AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
              AND pg_catalog.has_table_privilege(t.oid, 'SELECT') ",
            $scope,
            "ORDER BY n.nspname, t.relname"
        )
    };
}

impl dyn Dialect + '_ {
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
            (Protocol::Postgres, None) => (all, Some("SELECT current_database()::text")),
            (Protocol::Postgres, Some(_)) => (
                "SELECT datname::text FROM pg_catalog.pg_database
                 WHERE datallowconn AND NOT datistemplate
                   AND has_database_privilege(datname, 'CONNECT') AND datname::text = $1",
                Some("SELECT current_database()::text WHERE current_database()::text = $1"),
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
            (Protocol::Mysql, None) => (all, Some("SHOW FULL TABLES")),
            (Protocol::Mysql, Some(_)) => (
                "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_SCHEMA = ?
                   AND TABLE_TYPE IN ('BASE TABLE', 'VIEW', 'SYSTEM VIEW') ORDER BY TABLE_NAME",
                Some("SHOW FULL TABLES WHERE DATABASE() = ?"),
            ),
            (Protocol::Postgres, None) => (all, Some(pg_visible_tables!(""))),
            (Protocol::Postgres, Some(_)) => (
                "SELECT table_schema::text, table_name::text, table_type
                 FROM information_schema.tables
                 WHERE table_schema::text = $1 AND table_type IN ('BASE TABLE', 'VIEW')
                   AND table_schema NOT IN ('pg_catalog', 'information_schema')
                   AND table_schema NOT LIKE 'pg_toast%' ORDER BY table_schema, table_name",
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
            sql::validate_identifier(name)?;
            if self.protocol() == Protocol::Sqlite && name != "main" {
                return Err("SQLite 仅支持 main".into());
            }
        }
        Ok(filter.into_iter().collect())
    }

    /// The fallback omits key/constraint joins. Zero means no *known* key.
    pub fn columns_query<'a>(&self, table: &'a Table) -> Result<MetadataQuery<'a>> {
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
        let catalog = self.metadata_sql();
        let on_permission_denied = match self.protocol() {
            Protocol::Mysql => Some(
                "SELECT u.CONSTRAINT_NAME, 0, u.COLUMN_NAME, u.ORDINAL_POSITION
                 FROM information_schema.KEY_COLUMN_USAGE u
                 JOIN information_schema.TABLE_CONSTRAINTS c
                   ON c.CONSTRAINT_SCHEMA = u.CONSTRAINT_SCHEMA AND c.CONSTRAINT_NAME = u.CONSTRAINT_NAME
                  AND c.TABLE_SCHEMA = u.TABLE_SCHEMA AND c.TABLE_NAME = u.TABLE_NAME
                 WHERE u.TABLE_SCHEMA = DATABASE() AND u.TABLE_NAME = ?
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
                 FROM USER_INDEXES i LEFT JOIN USER_IND_COLUMNS c ON c.INDEX_NAME = i.INDEX_NAME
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

    /// Decode only known table kinds. In particular, a new catalog object
    /// kind must never silently become an editable base table.
    pub fn table_from_metadata(&self, schema: &str, name: &str, kind: &str) -> Result<Table> {
        let view = match kind.trim().to_ascii_uppercase().as_str() {
            "BASE TABLE" | "TABLE" => false,
            "VIEW" | "SYSTEM VIEW" | "MATERIALIZED VIEW" => true,
            _ => return Err("不支持的目录对象类型".into()),
        };
        let table = Table {
            schema: schema.into(),
            name: name.into(),
            view,
        };
        self.metadata_sql().table_params(&table)?;
        Ok(table)
    }

    /// Display label after native type mapping. Pass None for an unmapped
    /// type. This fallback never grants editability or changes a NULL cell.
    pub fn column_type_or_text<'a>(&self, mapped: Option<&'a str>) -> &'a str {
        mapped.filter(|s| !s.trim().is_empty()).unwrap_or("TEXT")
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
        &metadata::MYSQL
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
        &metadata::POSTGRES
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
        &metadata::DM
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
