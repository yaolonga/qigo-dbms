//! Typed CREATE TABLE and CREATE INDEX input. Native [crate::Column::data_type]
//! and [crate::Index::definition] are never interpolated into generated SQL.
use crate::{sql, Dialect, Protocol, Result, Table};
use std::collections::{hash_map::Entry, HashMap, HashSet};

/// Logical types accepted by the DDL generator. Lengths and precision are
/// checked even on SQLite, which does not enforce declared widths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DdlType {
    Integer,
    BigInt,
    Char(u32),
    VarChar(u32),
    Text,
    Decimal { precision: u32, scale: u32 },
    Date,
    Time,
    DateTime,
    Boolean,
    Binary,
}

/// Literal defaults only. Use Text for date/time strings and Decimal for
/// exact signed fixed-point values. There is no raw SQL expression variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DdlDefault {
    Null,
    Text(String),
    Integer(i64),
    Decimal(String),
    Boolean(bool),
}

/// A new column, separate from the read-only catalog model [crate::Column].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DdlColumn {
    pub name: String,
    pub data_type: DdlType,
    /// Primary keys and auto-increment columns always imply NOT NULL.
    pub nullable: bool,
    /// One-based position in the primary key, or zero for a non-key column.
    pub pk: usize,
    pub auto_increment: bool,
    /// None omits DEFAULT. Some(DdlDefault::Null) emits an explicit DEFAULT NULL.
    pub default: Option<DdlDefault>,
}

impl DdlColumn {
    /// A nullable, non-key column without a default.
    pub fn new(name: impl Into<String>, data_type: DdlType) -> Self {
        Self {
            name: name.into(),
            data_type,
            nullable: true,
            pk: 0,
            auto_increment: false,
            default: None,
        }
    }
}

impl dyn Dialect + '_ {
    /// Generate one CREATE TABLE statement without executing it. Pass each
    /// identifier unquoted and the optional schema separately, as for [Dialect::qualified].
    /// Column order follows the slice. Key order follows [DdlColumn::pk].
    /// For additional UNIQUE constraints use
    /// [`create_table_sql_with_unique_keys`](Dialect#method.create_table_sql_with_unique_keys).
    ///
    /// ```
    /// use db_core::{DatabaseKind, DdlColumn, DdlDefault, DdlType, Table};
    ///
    /// let table = Table { schema: String::new(), name: "订单".into(), view: false };
    /// let mut id = DdlColumn::new("序号", DdlType::BigInt);
    /// id.pk = 1;
    /// id.auto_increment = true;
    /// let mut label = DdlColumn::new("名称", DdlType::VarChar(50));
    /// label.default = Some(DdlDefault::Text("O'Brien".into()));
    /// let sql = DatabaseKind::TiDb.dialect().create_table_sql(&table, &[id, label])?;
    /// assert_eq!(sql, concat!(
    ///     "CREATE TABLE `订单` (`序号` BIGINT NOT NULL AUTO_INCREMENT, ",
    ///     "`名称` VARCHAR(50) DEFAULT 'O''Brien', PRIMARY KEY (`序号`))"
    /// ));
    /// # Ok::<(), String>(())
    /// ```
    pub fn create_table_sql(&self, table: &Table, columns: &[DdlColumn]) -> Result<String> {
        self.create_table_sql_with_unique_keys(table, columns, &[])
    }

    /// Generate a table with one UNIQUE constraint per nonempty list of column names.
    /// Names are unquoted and must resolve to declared columns. Both the order of
    /// constraints and the order within each key are preserved. UNIQUE alone does
    /// not imply NOT NULL. Repeated columns or identical ordered keys are errors.
    ///
    /// ```
    /// use db_core::{DatabaseKind, DdlColumn, DdlType, Table};
    ///
    /// let table = Table { schema: String::new(), name: "商品".into(), view: false };
    /// let columns = [
    ///     DdlColumn::new("code", DdlType::VarChar(12)),
    ///     DdlColumn::new("group", DdlType::Integer),
    /// ];
    /// let sql = DatabaseKind::KingbaseEs.dialect().create_table_sql_with_unique_keys(
    ///     &table, &columns, &[&["group", "code"]],
    /// )?;
    /// assert_eq!(sql, concat!(
    ///     r#"CREATE TABLE "商品" ("code" VARCHAR(12), "group" INTEGER, "#,
    ///     r#"UNIQUE ("group", "code"))"#
    /// ));
    /// # Ok::<(), String>(())
    /// ```
    pub fn create_table_sql_with_unique_keys(
        &self,
        table: &Table,
        columns: &[DdlColumn],
        unique_keys: &[&[&str]],
    ) -> Result<String> {
        self.create_table_sql_with_indexes(table, columns, unique_keys, &[])
            .map(|(sql, _)| sql)
    }

    /// Return the CREATE TABLE and a separate list of ordinary CREATE INDEX
    /// statements in input order, without trailing semicolons. Each index is
    /// (unquoted name, ordered column names). An error discards the whole batch.
    /// An ordered column list may appear only once across all keys and indexes.
    ///
    /// ```
    /// use db_core::{DatabaseKind, DdlColumn, DdlType, Table};
    ///
    /// let table = Table { schema: "main".into(), name: "商品".into(), view: false };
    /// let columns = [
    ///     DdlColumn::new("code", DdlType::Char(8)),
    ///     DdlColumn::new("group", DdlType::Integer),
    /// ];
    /// let (create, indexes) = DatabaseKind::Sqlite.dialect().create_table_sql_with_indexes(
    ///     &table, &columns, &[&["code"]], &[("分组", &["group", "code"])],
    /// )?;
    /// assert!(create.ends_with(r#"UNIQUE ("code"))"#));
    /// assert_eq!(indexes, [r#"CREATE INDEX "main"."分组" ON "商品" ("group", "code")"#]);
    /// # Ok::<(), String>(())
    /// ```
    pub fn create_table_sql_with_indexes(
        &self,
        table: &Table,
        columns: &[DdlColumn],
        unique_keys: &[&[&str]],
        indexes: &[(&str, &[&str])],
    ) -> Result<(String, Vec<String>)> {
        if table.view {
            return Err("不能用视图定义创建表".into());
        }
        if columns.is_empty() {
            return Err("建表至少需要一列".into());
        }
        let protocol = self.protocol();
        let target = self.qualified(table).map_err(|e| format!("表名或模式名无效，{e}"))?;
        if protocol == Protocol::Sqlite && sqlite_reserved(&table.name) {
            return Err("SQLite 表名不能使用保留前缀 sqlite_".into());
        }

        // Size by the number of keys, never by a caller-supplied position.
        let key_count = columns.iter().filter(|c| c.pk != 0).count();
        let mut primary_key = vec![String::new(); key_count];
        let mut names = HashMap::new();
        let mut definitions = Vec::with_capacity(columns.len());
        let mut has_auto = false;
        for (i, column) in columns.iter().enumerate() {
            let name = quote_column(self, &column.name)
                .map_err(|error| format!("第 {} 列名称无效，{error}", i + 1))?;
            let Entry::Vacant(entry) = names.entry(normalized_name(protocol, &column.name)) else {
                return Err(format!("第 {} 列名称重复", i + 1));
            };
            if column.pk != 0 {
                if column.pk > key_count || !primary_key[column.pk - 1].is_empty() {
                    return Err("主键序号必须从 1 开始连续且不重复".into());
                }
                primary_key[column.pk - 1] = name.clone();
            }
            if column.auto_increment && has_auto {
                return Err("每张表只支持一个自增列".into());
            }
            has_auto |= column.auto_increment;
            let definition = column
                .definition(protocol, key_count)
                .map_err(|error| format!("第 {} 列无效，{error}", i + 1))?;
            definitions.push(format!("{name} {definition}"));
            entry.insert((name, column.data_type));
        }
        // SQLite requires AUTOINCREMENT on the inline INTEGER PRIMARY KEY.
        if !primary_key.is_empty() && !(protocol == Protocol::Sqlite && has_auto) {
            definitions.push(format!("PRIMARY KEY ({})", primary_key.join(", ")));
        }
        let mut seen = HashSet::new();
        let mut key_list = |key: &[&str]| -> Result<String> {
            let members = key_columns(self, &names, key)?;
            let list = members.join(", ");
            if members == primary_key || !seen.insert(members) {
                return Err("与已有键或索引重复".into());
            }
            Ok(list)
        };
        for (i, key) in unique_keys.iter().enumerate() {
            let list = key_list(key)
                .map_err(|error| format!("第 {} 个唯一键无效，{error}", i + 1))?;
            definitions.push(format!("UNIQUE ({list})"));
        }
        let statements = self.index_statements(table, &target, indexes, key_list)?;
        let create = format!("CREATE TABLE {target} ({})", definitions.join(", "));
        Ok((create, statements))
    }

    fn index_statements(
        &self,
        table: &Table,
        target: &str,
        indexes: &[(&str, &[&str])],
        mut key_list: impl FnMut(&[&str]) -> Result<String>,
    ) -> Result<Vec<String>> {
        if indexes.is_empty() {
            return Ok(Vec::new());
        }
        // SQLite qualifies only the index. DM can qualify both names.
        // PostgreSQL and MySQL put the index in the table's schema.
        let protocol = self.protocol();
        let prefix = if !table.schema.is_empty()
            && matches!(protocol, Protocol::Sqlite | Protocol::Dm)
        {
            format!("{}.", self.quote_identifier(&table.schema)?)
        } else {
            String::new()
        };
        let target = if protocol == Protocol::Sqlite && !table.schema.is_empty() {
            self.quote_identifier(&table.name)?
        } else {
            target.to_owned()
        };
        let mut index_names = HashSet::new();
        let mut statements = Vec::with_capacity(indexes.len());
        for (i, &(name, key)) in indexes.iter().enumerate() {
            let quoted = self
                .quote_identifier(name)
                .map_err(|error| format!("第 {} 个索引名称无效，{error}", i + 1))?;
            if protocol == Protocol::Sqlite && sqlite_reserved(name) {
                return Err(format!("第 {} 个索引不能使用保留前缀 sqlite_", i + 1));
            }
            if protocol == Protocol::Mysql && name.eq_ignore_ascii_case("PRIMARY") {
                return Err(format!("第 {} 个索引不能使用保留名 PRIMARY", i + 1));
            }
            if (protocol == Protocol::Postgres && name == table.name)
                || (protocol == Protocol::Sqlite && name.eq_ignore_ascii_case(&table.name))
            {
                return Err(format!("第 {} 个索引与表同名", i + 1));
            }
            if !index_names.insert(normalized_name(protocol, name)) {
                return Err(format!("第 {} 个索引名称重复", i + 1));
            }
            let list = key_list(key)
                .map_err(|error| format!("第 {} 个索引无效，{error}", i + 1))?;
            statements.push(format!("CREATE INDEX {prefix}{quoted} ON {target} ({list})"));
        }
        Ok(statements)
    }
}

fn sqlite_reserved(name: &str) -> bool {
    const PREFIX: &str = "sqlite_";
    name.get(..PREFIX.len()).is_some_and(|s| s.eq_ignore_ascii_case(PREFIX))
}

fn quote_column(dialect: &dyn Dialect, name: &str) -> Result<String> {
    // Quoting preserves case, but cannot hide an existing PG system column.
    if dialect.protocol() == Protocol::Postgres
        && matches!(name, "tableoid" | "ctid" | "xmin" | "xmax" | "cmin" | "cmax")
    {
        return Err("标识符与 PostgreSQL 系统列冲突".into());
    }
    dialect.quote_identifier(name)
}

// Use the same comparison for duplicate declarations and key references.
fn normalized_name(protocol: Protocol, name: &str) -> String {
    match protocol {
        Protocol::Mysql => name.to_lowercase(),
        Protocol::Sqlite => name.to_ascii_lowercase(),
        Protocol::Postgres | Protocol::Dm => name.to_owned(),
    }
}

fn key_columns<'a>(
    dialect: &dyn Dialect,
    names: &'a HashMap<String, (String, DdlType)>,
    key: &[&str],
) -> Result<Vec<&'a str>> {
    if key.is_empty() {
        return Err("至少需要一列".into());
    }
    let protocol = dialect.protocol();
    let mut seen = HashSet::new();
    let mut members = Vec::new();
    for (i, name) in key.iter().enumerate() {
        quote_column(dialect, name)
            .map_err(|error| format!("第 {} 列名称无效，{error}", i + 1))?;
        // Emit only the validated declaration, never a caller's key fragment.
        let (quoted, ty) = names
            .get(&normalized_name(protocol, name))
            .ok_or_else(|| format!("第 {} 列未声明", i + 1))?;
        if !seen.insert(quoted) {
            return Err(format!("第 {} 列重复", i + 1));
        }
        if !ty.supports_key(protocol) {
            return Err(format!("第 {} 列不能直接使用大文本或二进制类型", i + 1));
        }
        members.push(quoted.as_str());
    }
    Ok(members)
}

impl DdlColumn {
    fn definition(&self, protocol: Protocol, key_count: usize) -> Result<String> {
        if self.auto_increment {
            if !matches!(self.data_type, DdlType::Integer | DdlType::BigInt) {
                return Err("自增列必须是整数或大整数".into());
            }
            if self.default.is_some() {
                return Err("自增列不能指定默认值".into());
            }
            return match protocol {
                Protocol::Mysql if self.pk == 1 => {
                    Ok(format!("{} NOT NULL AUTO_INCREMENT", self.data_type.sql(protocol)?))
                }
                Protocol::Mysql => Err("自增列必须是主键的第一列".into()),
                Protocol::Postgres if self.data_type == DdlType::BigInt => {
                    Ok("BIGSERIAL NOT NULL".into())
                }
                Protocol::Postgres => Ok("SERIAL NOT NULL".into()),
                Protocol::Sqlite if self.pk == 1 && key_count == 1 => {
                    Ok("INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL".into())
                }
                Protocol::Sqlite => Err("SQLite 自增列必须是单列整数主键".into()),
                Protocol::Dm => Err("暂不支持达梦自增列".into()),
            };
        }
        if self.pk != 0 && !self.data_type.supports_key(protocol) {
            return Err("该方言不支持直接用大文本或二进制列作为主键".into());
        }
        // Only the exact spelling INTEGER aliases SQLite's rowid. Do not
        // implicitly generate a value for an ordinary single-column key.
        let mut ty = if protocol == Protocol::Sqlite && self.pk == 1 && key_count == 1
            && matches!(self.data_type, DdlType::Integer | DdlType::BigInt | DdlType::Boolean)
        {
            "INT".into()
        } else {
            self.data_type.sql(protocol)?
        };
        let not_null = !self.nullable || self.pk != 0;
        if not_null {
            ty.push_str(" NOT NULL");
        }
        if let Some(value) = &self.default {
            ty.push_str(" DEFAULT ");
            ty.push_str(&value.sql(protocol, self.data_type, not_null)?);
        }
        Ok(ty)
    }
}

impl DdlType {
    /// Opt in to a conservative mapping of common catalog type names. Unknown
    /// types, unsupported modifiers and malformed arguments become [Self::Text].
    /// Explicit widths and precision still have to pass target DDL validation.
    /// This does not infer column attributes such as auto-increment or defaults.
    ///
    /// ```
    /// use db_core::DdlType;
    /// assert_eq!(DdlType::from_native_or_text("VARCHAR2(40)"), DdlType::VarChar(40));
    /// assert_eq!(DdlType::from_native_or_text("custom_array[]"), DdlType::Text);
    /// ```
    pub fn from_native_or_text(native: &str) -> Self {
        Self::map_native(native.trim()).unwrap_or(Self::Text)
    }

    fn map_native(native: &str) -> Option<Self> {
        let (name, args) = match native.split_once('(') {
            Some((name, rest)) => (name.trim_end(), Some(rest.strip_suffix(')')?)),
            None => (native, None),
        };
        let number = |value: &str| {
            let value = value.trim();
            if value.bytes().all(|b| b.is_ascii_digit()) {
                value.parse::<u32>().ok()
            } else {
                None
            }
        };
        Some(match (name.to_ascii_uppercase().as_str(), args) {
            ("INT" | "INTEGER" | "INT4", None) => Self::Integer,
            ("BIGINT" | "INT8", None) => Self::BigInt,
            ("CHAR" | "CHARACTER", Some(n)) => Self::Char(number(n)?),
            ("VARCHAR" | "VARCHAR2" | "CHARACTER VARYING", Some(n)) => Self::VarChar(number(n)?),
            ("DECIMAL" | "NUMERIC" | "NUMBER", Some(args)) => {
                let (p, s) = args.split_once(',').unwrap_or((args, "0"));
                Self::Decimal {
                    precision: number(p)?,
                    scale: number(s)?,
                }
            }
            ("DATE", None) => Self::Date,
            ("TIME" | "TIME WITHOUT TIME ZONE", None) => Self::Time,
            ("DATETIME" | "TIMESTAMP" | "TIMESTAMP WITHOUT TIME ZONE", None) => Self::DateTime,
            ("BOOL" | "BOOLEAN", None) => Self::Boolean,
            ("BLOB" | "BYTEA", None) => Self::Binary,
            ("TEXT" | "CLOB", None) => Self::Text,
            _ => return None,
        })
    }

    fn supports_key(self, protocol: Protocol) -> bool {
        !matches!(protocol, Protocol::Mysql | Protocol::Dm)
            || !matches!(self, DdlType::Text | DdlType::Binary)
    }

    fn sql(self, protocol: Protocol) -> Result<String> {
        use DdlType::*;
        use Protocol::*;

        let name = match (protocol, self) {
            (Mysql, Integer) => "INT",
            (_, Integer) | (Sqlite, BigInt | Boolean) => "INTEGER",
            (_, BigInt) => "BIGINT",
            (_, Char(length) | VarChar(length)) => {
                let (kind, limit) = match (protocol, self) {
                    (Mysql, Char(_)) => ("CHAR", 255),
                    (Mysql, _) => ("VARCHAR", 16_383),
                    (Dm, Char(_)) => ("CHAR", 2_000),
                    (Dm, _) => ("VARCHAR2", 4_000),
                    (_, Char(_)) => ("CHAR", 10_485_760),
                    _ => ("VARCHAR", 10_485_760),
                };
                if !(1..=limit).contains(&length) {
                    return Err(format!("{kind} 长度须在 1 到 {limit} 之间"));
                }
                return Ok(format!("{kind}({length})"));
            }
            (Dm, Text) => "CLOB",
            (_, Text) => "TEXT",
            (_, Decimal { precision, scale }) => {
                let (kind, max_precision, max_scale) = match protocol {
                    Mysql => ("DECIMAL", 65, 30),
                    Dm => ("NUMBER", 38, 38),
                    Postgres | Sqlite => ("NUMERIC", 1000, 1000),
                };
                if !(1..=max_precision).contains(&precision) {
                    return Err(format!("{kind} 精度须在 1 到 {max_precision} 之间"));
                }
                if scale > precision.min(max_scale) {
                    return Err(format!("{kind} 小数位不能超过精度或 {max_scale}"));
                }
                return Ok(format!("{kind}({precision},{scale})"));
            }
            (Sqlite, Date | Time | DateTime) => "TEXT",
            (_, Date) => "DATE",
            (_, Time) => "TIME",
            (Mysql, DateTime) => "DATETIME",
            (_, DateTime) => "TIMESTAMP",
            (Mysql, Boolean) => "TINYINT(1)",
            (Dm, Boolean) => "BIT",
            (Postgres, Boolean) => "BOOLEAN",
            (Postgres, Binary) => "BYTEA",
            (_, Binary) => "BLOB",
        };
        Ok(name.into())
    }
}

impl DdlDefault {
    fn sql(&self, protocol: Protocol, ty: DdlType, not_null: bool) -> Result<String> {
        use DdlType::*;

        match (self, ty) {
            (Self::Null, _) if not_null => Err("非空列不能设置 DEFAULT NULL".into()),
            (Self::Null, _) => Ok("NULL".into()),
            (Self::Integer(n), Integer) if i32::try_from(*n).is_err() => {
                Err("整数默认值超过 32 位有符号范围".into())
            }
            (Self::Integer(n), Integer | BigInt) => Ok(n.to_string()),
            (Self::Decimal(value), Decimal { precision, scale }) => {
                decimal_literal(value, precision, scale)
            }
            (Self::Boolean(value), Boolean) => Ok(match (protocol, value) {
                (Protocol::Postgres, true) => "TRUE",
                (Protocol::Postgres, false) => "FALSE",
                (_, true) => "1",
                (_, false) => "0",
            }
            .into()),
            (Self::Text(value), Char(n) | VarChar(n)) if value.chars().count() > n as usize => {
                Err("文本默认值超过列长度".into())
            }
            (Self::Text(_), Text) if matches!(protocol, Protocol::Mysql | Protocol::Dm) => {
                Err("该方言暂不支持大文本列的非 NULL 默认值".into())
            }
            (Self::Text(value), Char(_) | VarChar(_) | Text | Date | Time | DateTime) => {
                string_literal(value, protocol)
            }
            _ => Err("默认值与列类型不匹配或暂不支持".into()),
        }
    }
}

// Keep exact digits without parsing through floating point. No exponents,
// whitespace, signs other than a leading minus, or SQL expressions.
fn decimal_literal(value: &str, precision: u32, scale: u32) -> Result<String> {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if whole.is_empty()
        || unsigned.ends_with('.')
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || whole.trim_start_matches('0').len() > (precision - scale) as usize
        || fraction.len() > scale as usize
    {
        return Err("小数默认值格式、精度或小数位无效".into());
    }
    Ok(value.into())
}

fn string_literal(value: &str, protocol: Protocol) -> Result<String> {
    if value.contains('\0') {
        return Err("文本默认值不能包含 NUL".into());
    }
    match protocol {
        // Avoid SQL mode dependent escapes and the Windows client EOF marker.
        Protocol::Mysql if value.contains(['\\', '\x1a']) => {
            use std::fmt::Write;
            let mut literal = String::from("X'");
            for byte in value.bytes() {
                write!(literal, "{byte:02X}").expect("writing to a String cannot fail");
            }
            literal.push('\'');
            Ok(literal)
        }
        // Explicit escape strings also work with standard_conforming_strings off.
        Protocol::Postgres if value.contains('\\') => {
            Ok(format!("E{}", sql::quote('\'', &value.replace('\\', "\\\\"))))
        }
        _ => Ok(sql::quote('\'', value)),
    }
}
