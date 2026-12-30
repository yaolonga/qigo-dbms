//! Typed CREATE TABLE input. Native Column::data_type and Index::definition
//! describe a source database and are never interpolated into a new table.
use crate::{sql, Dialect, Protocol, Result, Table};
use std::collections::HashSet;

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
        if table.view {
            return Err("不能用视图定义创建表".into());
        }
        if columns.is_empty() {
            return Err("建表至少需要一列".into());
        }
        let protocol = self.protocol();
        check_name(protocol, &table.name).map_err(|e| format!("表名无效，{e}"))?;
        check_name(protocol, &table.schema).map_err(|e| format!("模式名无效，{e}"))?;
        let target = self.qualified(table).map_err(|e| format!("表名或模式名无效，{e}"))?;
        if protocol == Protocol::Sqlite && table.name.to_ascii_lowercase().starts_with("sqlite_") {
            return Err("SQLite 表名不能使用保留前缀 sqlite_".into());
        }

        // Size by the number of keys, never by a caller-supplied position.
        let key_count = columns.iter().filter(|c| c.pk != 0).count();
        let mut keys = vec![String::new(); key_count];
        let mut names = HashSet::new();
        let mut definitions = Vec::with_capacity(columns.len());
        let mut has_auto = false;
        for (i, column) in columns.iter().enumerate() {
            let name = check_name(protocol, &column.name)
                .and_then(|()| self.quote_identifier(&column.name))
                .map_err(|error| format!("第 {} 列名称无效，{error}", i + 1))?;
            let normalized = match protocol {
                Protocol::Mysql => column.name.to_lowercase(),
                Protocol::Sqlite => column.name.to_ascii_lowercase(),
                Protocol::Postgres | Protocol::Dm => column.name.clone(),
            };
            if !names.insert(normalized) {
                return Err(format!("第 {} 列名称重复", i + 1));
            }
            if column.pk != 0 {
                if column.pk > key_count || !keys[column.pk - 1].is_empty() {
                    return Err("主键序号必须从 1 开始连续且不重复".into());
                }
                keys[column.pk - 1] = name.clone();
            }
            if column.auto_increment && has_auto {
                return Err("每张表只支持一个自增列".into());
            }
            has_auto |= column.auto_increment;
            let definition = column
                .definition(protocol, key_count)
                .map_err(|error| format!("第 {} 列无效，{error}", i + 1))?;
            definitions.push(format!("{name} {definition}"));
        }
        // SQLite requires AUTOINCREMENT on the inline INTEGER PRIMARY KEY.
        if !keys.is_empty() && !(protocol == Protocol::Sqlite && has_auto) {
            definitions.push(format!("PRIMARY KEY ({})", keys.join(", ")));
        }
        Ok(format!("CREATE TABLE {target} ({})", definitions.join(", ")))
    }
}

// Supplement Dialect's single-component checks, particularly to avoid
// PostgreSQL silently truncating different names to the same identifier.
fn check_name(protocol: Protocol, name: &str) -> Result<()> {
    match protocol {
        Protocol::Postgres if name.len() > 63 => Err("标识符不能超过 63 字节".into()),
        Protocol::Dm if name.len() > 128 => Err("标识符不能超过 128 字节".into()),
        Protocol::Mysql if name.chars().count() > 64 || name.ends_with(' ') => {
            Err("标识符不能超过 64 个字符或以空格结尾".into())
        }
        Protocol::Mysql if name.chars().any(|c| c > '\u{ffff}') => {
            Err("标识符只能使用 Unicode 基本多文种平面内的字符".into())
        }
        _ => Ok(()),
    }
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
        if self.pk != 0
            && matches!(protocol, Protocol::Mysql | Protocol::Dm)
            && matches!(self.data_type, DdlType::Text | DdlType::Binary)
        {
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
    if value.contains('\\') {
        match protocol {
            // Keep backslashes literal with or without NO_BACKSLASH_ESCAPES.
            Protocol::Mysql => {
                use std::fmt::Write;
                let mut literal = String::from("X'");
                for byte in value.bytes() {
                    write!(literal, "{byte:02X}").expect("writing to a String cannot fail");
                }
                literal.push('\'');
                return Ok(literal);
            }
            // Explicit escape strings also work with standard_conforming_strings off.
            Protocol::Postgres => {
                return Ok(format!("E{}", sql::quote('\'', &value.replace('\\', "\\\\"))));
            }
            Protocol::Sqlite | Protocol::Dm => {}
        }
    }
    Ok(sql::quote('\'', value))
}
