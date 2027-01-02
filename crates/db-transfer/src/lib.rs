//! Transfer contracts and format selection shared by desktop and browser.
use db_core::{sql_policy, Cell, Driver, Result, Table};
use db_io::{Registry, Row, Sql, Xlsx};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};

#[cfg(target_arch = "wasm32")]
mod browser;
mod sync;
pub use sync::*;

pub const MAX_ROWS: usize = 1_000_000;
pub const SAMPLE: usize = 5;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Csv,
    Json,
    Xlsx,
    Sql,
}

impl Format {
    pub fn key(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xlsx => "xlsx",
            Self::Sql => "sql",
        }
    }

    pub fn max_bytes(self) -> u64 {
        (match self {
            Self::Sql => 32,
            Self::Xlsx => 64,
            _ => 512,
        }) * 1024
            * 1024
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPlan {
    pub format: Format,
    pub tables: Vec<Table>,
    pub limit: usize,
    pub batch: usize,
    pub ddl: bool,
    pub data: bool,
}

impl ExportPlan {
    pub fn registry(&self, driver: Driver) -> Result<Registry> {
        if self.tables.is_empty()
            || self.tables.iter().any(|t| t.view)
            || !(1..=MAX_ROWS).contains(&self.limit)
            || !(self.ddl || self.data)
            || (self.format != Format::Sql && (self.ddl || self.tables.len() != 1))
        {
            return Err("请选择有效的表、导出范围和行数上限".into());
        }
        let mut registry = Registry::default();
        if self.format == Format::Sql {
            let dialect = match driver {
                Driver::Mysql => Sql::Mysql,
                Driver::Postgres => Sql::Postgres,
                Driver::Sqlite => Sql::Sqlite,
                _ => return Err("该连接不支持 SQL 转储".into()),
            };
            registry.register_exporter(
                "sql",
                dialect
                    .dump_batches(self.batch)
                    .map_err(|_| "每条 INSERT 需包含 1 到 1000 行")?,
            );
        }
        Ok(registry)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlan {
    pub format: Format,
    pub table: Option<Table>,
    /// Position in the file -> exact catalog column name. None ignores a field.
    pub mapping: Vec<Option<String>>,
    pub skip: bool,
    pub confirmed: bool,
}

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub rows: usize,
    pub tables: usize,
    pub skipped: usize,
    pub truncated: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct Progress {
    pub table: String,
    pub rows: usize,
    pub tables: usize,
}

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
    pub types: Vec<&'static str>,
    pub statements: usize,
    pub risks: usize,
    pub warnings: Vec<String>,
}

pub fn records(
    input: &mut dyn BufRead,
    format: Format,
    limit: Option<usize>,
    callback: impl FnMut(&[String], Row) -> io::Result<()>,
) -> Result<db_io::ImportReport> {
    if format == Format::Sql {
        return Err("SQL 脚本需单独检查".into());
    }
    let mut registry = Registry::default();
    registry.register_importer("xlsx", Xlsx::with_deflate());
    registry
        .import_records(format.key(), input, limit, true, callback)
        .map_err(|e| e.to_string())
}

pub fn read_script(input: &mut dyn BufRead) -> Result<String> {
    let mut sql = String::new();
    let limit = Format::Sql.max_bytes();
    let bytes = input
        .take(limit + 1)
        .read_to_string(&mut sql)
        .map_err(|_| "请使用 UTF-8 SQL 文件")?;
    if bytes as u64 > limit {
        return Err("SQL 脚本超过 32 MiB".into());
    }
    Ok(sql)
}

/// Run the MCP policy on every complete statement, including those after the
/// visible sample. DDL and ambiguous forms also require explicit desktop consent.
pub fn inspect_script(sql: &str, driver: Driver) -> Result<(Preview, Vec<&str>)> {
    let statements = driver.split_statements_limited(sql, 100_000)?;
    if statements.is_empty() {
        return Err("脚本中没有可执行的 SQL".into());
    }
    let mut result = Preview {
        columns: vec!["SQL".into()],
        statements: statements.len(),
        ..Preview::default()
    };
    let mut other = Vec::new();
    for (i, statement) in statements.iter().enumerate() {
        if i < SAMPLE {
            result.rows.push(vec![Some(abbreviate(statement, 300))]);
        }
        if let Err(reason) = sql_policy::check(statement, driver, false) {
            use sql_policy::Denial::*;
            let kind = match reason {
                Destructive => "DROP / TRUNCATE 等破坏性操作",
                MissingWhere => "缺少有效 WHERE 条件",
                MultipleStatements => return Err(format!("第 {} 条 SQL 无法安全分句", i + 1)),
                _ => "结构变更或超出安全检查范围",
            };
            result.risks += 1;
            // A long DDL preamble must not hide a later unfiltered DELETE.
            let warnings = if matches!(reason, Destructive | MissingWhere) {
                &mut result.warnings
            } else {
                &mut other
            };
            if warnings.len() < 10 {
                warnings.push(format!(
                    "第 {} 条 · {kind} · {}",
                    i + 1,
                    abbreviate(statement, 120)
                ));
            }
        }
    }
    result
        .warnings
        .extend(other.into_iter().take(10 - result.warnings.len()));
    Ok((result, statements))
}

fn abbreviate(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn infer(cells: impl Iterator<Item = Cell>) -> &'static str {
    let mut kind = "空值";
    for text in cells.flatten() {
        let next = if text.parse::<i128>().is_ok() {
            "整数"
        } else if text.parse::<f64>().is_ok_and(f64::is_finite) {
            "数值"
        } else if matches!(text.to_ascii_lowercase().as_str(), "true" | "false") {
            "布尔"
        } else {
            "文本"
        };
        if kind == "空值" {
            kind = next;
        } else if kind != next {
            if matches!((kind, next), ("整数", "数值") | ("数值", "整数")) {
                kind = "数值";
            } else {
                return "文本";
            }
        }
    }
    kind
}

pub fn preview(input: &mut dyn BufRead, format: Format, driver: Driver) -> Result<Preview> {
    if format == Format::Sql {
        return Ok(inspect_script(&read_script(input)?, driver)?.0);
    }
    let mut result = Preview::default();
    let report = records(input, format, Some(SAMPLE), |names, row| {
        if names.len() > 2048 || row.len() > 2048 {
            return Err(io::Error::other("预览最多支持 2048 列"));
        }
        if names.len() != row.len() {
            result
                .warnings
                .push(format!("第 {} 行列数与表头不符", result.rows.len() + 1));
        }
        result.rows.push(
            row.iter()
                .map(|c| c.as_ref().map(|s| abbreviate(s, 128)))
                .collect(),
        );
        Ok(())
    })?;
    if report.columns.is_empty()
        || report.columns.len() > 2048
        || report.columns.iter().any(|c| c.len() > 512)
    {
        return Err("缺少表头或表头过大（最多 2048 列，列名最多 512 字节）".into());
    }
    result.columns = report.columns;
    result.types = (0..result.columns.len())
        .map(|i| infer(result.rows.iter().filter_map(|r| r.get(i).cloned())))
        .collect();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_summary_prioritizes_destructive_sql_after_long_ddl() {
        for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
            let sql = "CREATE TABLE t(id INT);".repeat(50) + "DELETE FROM t; DROP TABLE t;";
            let (view, _) = inspect_script(&sql, driver).unwrap();
            assert_eq!(view.risks, 52);
            assert_eq!(view.warnings.len(), 10);
            assert!(view.warnings[0].contains("第 51 条"));
            assert!(view.warnings[1].contains("DROP"));
        }
    }

    #[test]
    fn reject_invalid_scripts_and_statement_overflow_before_execution() {
        for sql in [
            "/* empty */",
            "SELECT 1; SELECT '",
            "SELECT 1; /*! DROP TABLE t */",
        ] {
            assert!(inspect_script(sql, Driver::Mysql).is_err());
        }
        let sql = "SELECT 1;".repeat(100_001);
        assert!(inspect_script(&sql, Driver::Sqlite).is_err());
    }

    #[test]
    fn object_array_inference_preserves_order_and_preview_limit() {
        let json = br#"[{"n":1,"flag":true,"note":null},{"note":"x","n":2.5,"flag":false},
            {"n":2,"flag":true,"note":null},{"n":3,"flag":true,"note":null},
            {"n":4,"flag":true,"note":null},{"n":5,"flag":true,"note":null}]"#;
        let view = preview(&mut json.as_slice(), Format::Json, Driver::Mysql).unwrap();
        assert_eq!(view.rows.len(), 5);
        assert_eq!(view.columns, ["n", "flag", "note"]);
        assert_eq!(view.types, ["数值", "布尔", "文本"]);
    }

    #[test]
    fn invalid_export_settings_fail_before_writing() {
        let table = Table {
            name: "t".into(),
            schema: String::new(),
            view: false,
        };
        let mut plan = ExportPlan {
            format: Format::Csv,
            tables: vec![table.clone(), table],
            limit: 1,
            batch: 1,
            ddl: false,
            data: true,
        };
        assert!(plan.registry(Driver::Sqlite).is_err());
        plan.format = Format::Sql;
        assert!(plan.registry(Driver::Sqlite).is_ok());
        plan.limit = MAX_ROWS + 1;
        assert!(plan.registry(Driver::Sqlite).is_err());
        plan.limit = 1;
        plan.batch = 1001;
        assert!(plan.registry(Driver::Sqlite).is_err());
    }
}

#[cfg(test)]
mod dump_tests {
    use super::*;
    use db_io::{ExportOptions, SqlOptions, SqlType};

    #[test]
    fn binary_literals_are_validated_before_interpolation() {
        let columns = ["payload".into()];
        let mut options = ExportOptions::new(&columns);
        options.sql = Some(SqlOptions {
            types: &[SqlType::Hex],
            ..SqlOptions::new("t")
        });
        let mut registry = Registry::default();
        registry.register_exporter("sql", Sql::Mysql.dump_batches(10).unwrap());
        for invalid in ["0", "X0", "00');DELETE FROM t;-- "] {
            let mut out = vec![];
            assert!(registry
                .export("sql", &options, [[Some(invalid.into())]], &mut out)
                .is_err());
            assert_eq!(out, b"-- SQL INSERT");
        }
    }
}
