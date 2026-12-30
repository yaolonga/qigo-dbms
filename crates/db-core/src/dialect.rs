//! SQL generation is independent of connection and authentication support.
use crate::{metadata, sql, Driver, MetadataSql, Result, Structure, Table};
use serde::{Deserialize, Serialize};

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
    /// no guaranteed cross-page ordering.
    fn page_sql(
        &self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        if page == 0 || !(1..=500).contains(&size) {
            return Err("页码或分页大小无效".into());
        }
        let table = self.qualified(table)?;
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
        let offset = u64::from(page - 1) * u64::from(size);
        sql.push(' ');
        sql.push_str(&self.pagination_clause(size, offset));
        Ok(sql)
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
