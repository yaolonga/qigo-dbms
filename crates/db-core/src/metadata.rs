use crate::{sql::validate_identifier, Column, Index, Result, Structure, Table};
use serde::{Deserialize, Deserializer};

/// Read-only catalog templates. Databases and tables take no arguments.
/// Bind [Self::table_params] in order for both columns and indexes.
/// Native fields are intentionally retained for each driver's row decoder.
#[derive(Debug)]
pub struct MetadataSql {
    pub databases: &'static str,
    pub tables: &'static str,
    pub columns: &'static str,
    pub indexes: &'static str,
    pub requires_schema: bool,
}

impl MetadataSql {
    /// Values are bound verbatim, never interpolated as SQL or pre-quoted.
    /// This checks syntax and scope. Use the dialect's `columns_query` or
    /// `indexes_query` to enforce its identifier length and character limits.
    pub fn table_params<'a>(&self, table: &'a Table) -> Result<Vec<&'a str>> {
        validate_identifier(&table.name)?;
        if self.requires_schema {
            validate_identifier(&table.schema)?;
            Ok(vec![&table.schema, &table.name])
        } else if table.schema.is_empty() {
            Ok(vec![&table.name])
        } else {
            Err("请先切换数据库，表名不带模式".into())
        }
    }
}

pub(super) const MYSQL: MetadataSql = MetadataSql {
    requires_schema: false,
    databases: "SHOW DATABASES",
    tables: "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
        WHERE TABLE_SCHEMA = DATABASE() ORDER BY TABLE_NAME",
    columns: "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE,
            COALESCE(k.ORDINAL_POSITION, 0), c.EXTRA, c.DATA_TYPE
        FROM information_schema.COLUMNS c
        LEFT JOIN information_schema.KEY_COLUMN_USAGE k
          ON k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME
         AND k.COLUMN_NAME = c.COLUMN_NAME AND k.CONSTRAINT_NAME = 'PRIMARY'
        WHERE c.TABLE_SCHEMA = DATABASE() AND c.TABLE_NAME = ?
        ORDER BY c.ORDINAL_POSITION",
    // One row per index component, in key order (including composite indexes).
    indexes: "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, SEQ_IN_INDEX
        FROM information_schema.STATISTICS
        WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ?
        ORDER BY INDEX_NAME, SEQ_IN_INDEX",
};

// Older PG-compatible catalogs need not have attgenerated or indnkeyatts.
// Obtain PK order from standard views, including the table in the constraint
// join since separate tables can reuse the same constraint name.
pub(super) const POSTGRES: MetadataSql = MetadataSql {
    requires_schema: true,
    databases: "SELECT datname::text FROM pg_catalog.pg_database
        WHERE datallowconn AND NOT datistemplate
          AND has_database_privilege(datname, 'CONNECT') ORDER BY datname",
    tables: "SELECT table_schema::text, table_name::text, table_type
        FROM information_schema.tables
        WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
          AND table_schema NOT LIKE 'pg_toast%' ORDER BY table_schema, table_name",
    columns: "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod),
            NOT a.attnotnull, COALESCE(k.ordinal_position, 0)::int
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
          AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
    indexes: "SELECT idx.relname::text, i.indisunique, pg_catalog.pg_get_indexdef(idx.oid)
        FROM pg_catalog.pg_index i
        JOIN pg_catalog.pg_class idx ON idx.oid = i.indexrelid
        JOIN pg_catalog.pg_class t ON t.oid = i.indrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
        WHERE n.nspname::text = $1 AND t.relname::text = $2 ORDER BY idx.relname",
};

pub(super) const SQLITE: MetadataSql = MetadataSql {
    requires_schema: false,
    databases: "SELECT name FROM pragma_database_list WHERE name = 'main'",
    tables: "SELECT name, type FROM main.sqlite_schema
        WHERE type IN ('table', 'view') AND name NOT GLOB 'sqlite_*' ORDER BY name",
    columns: r#"SELECT name, type, "notnull", pk, hidden
        FROM pragma_table_xinfo(?, 'main') WHERE hidden != 1 ORDER BY cid"#,
    indexes: r#"SELECT i.name, i."unique", s.sql, c.name, c.seqno
        FROM pragma_index_list(?, 'main') i
        LEFT JOIN main.sqlite_schema s ON s.name = i.name AND s.type = 'index'
        LEFT JOIN pragma_index_info(i.name, 'main') c
        ORDER BY i.name, c.seqno"#,
};

// DM exposes the current database here; object owners are schemas.
// '?' denotes positional binding by a future DM client.
pub(super) const DM: MetadataSql = MetadataSql {
    requires_schema: true,
    databases: "SELECT NAME FROM V$DATABASE",
    tables: "SELECT OWNER, OBJECT_NAME, OBJECT_TYPE FROM ALL_OBJECTS
        WHERE OBJECT_TYPE IN ('TABLE', 'VIEW') ORDER BY OWNER, OBJECT_NAME",
    columns: "SELECT t.COLUMN_NAME, t.DATA_TYPE, t.DATA_LENGTH, t.DATA_PRECISION,
            t.DATA_SCALE, t.NULLABLE, COALESCE(k.POSITION, 0)
        FROM ALL_TAB_COLUMNS t
        LEFT JOIN (
            SELECT u.OWNER, u.TABLE_NAME, u.COLUMN_NAME, u.POSITION
            FROM ALL_CONS_COLUMNS u JOIN ALL_CONSTRAINTS c
              ON c.OWNER = u.OWNER AND c.CONSTRAINT_NAME = u.CONSTRAINT_NAME
             AND c.TABLE_NAME = u.TABLE_NAME
            WHERE c.CONSTRAINT_TYPE = 'P'
        ) k ON k.OWNER = t.OWNER AND k.TABLE_NAME = t.TABLE_NAME AND k.COLUMN_NAME = t.COLUMN_NAME
        WHERE t.OWNER = ? AND t.TABLE_NAME = ? ORDER BY t.COLUMN_ID",
    indexes: "SELECT i.INDEX_NAME, i.UNIQUENESS, c.COLUMN_NAME, c.COLUMN_POSITION
        FROM ALL_INDEXES i LEFT JOIN ALL_IND_COLUMNS c
          ON c.INDEX_OWNER = i.OWNER AND c.INDEX_NAME = i.INDEX_NAME
        WHERE i.TABLE_OWNER = ? AND i.TABLE_NAME = ? ORDER BY i.INDEX_NAME, c.COLUMN_POSITION",
};

// Serde's remote derives construct the public models in lib.rs directly.
// Match their Serialize implementations and keep every field required, as
// on Table. In particular an absent readOnly must never imply writability.

/// Preserve the native type label and flags without inferring editability.
impl<'de> Deserialize<'de> for Column {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(remote = "Column", rename = "Column", rename_all = "camelCase")]
        struct ColumnDef {
            name: String,
            data_type: String,
            nullable: bool,
            pk: usize,
            read_only: bool,
        }

        ColumnDef::deserialize(deserializer)
    }
}

/// The definition is opaque catalog text and may be explicitly empty.
impl<'de> Deserialize<'de> for Index {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(remote = "Index", rename = "Index")]
        struct IndexDef {
            name: String,
            unique: bool,
            definition: String,
        }

        IndexDef::deserialize(deserializer)
    }
}

/// Both lists are required. Preserve empty lists, order and duplicate names.
/// A decoded snapshot cannot replace fresh driver metadata for edits.
impl<'de> Deserialize<'de> for Structure {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(remote = "Structure", rename = "Structure")]
        struct StructureDef {
            columns: Vec<Column>,
            indexes: Vec<Index>,
        }

        StructureDef::deserialize(deserializer)
    }
}
