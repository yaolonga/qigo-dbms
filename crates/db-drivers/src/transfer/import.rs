use super::*;
use db_core::{Column, Structure};
use db_transfer::{inspect_script, read_script, records, ImportPlan, MAX_ROWS};
use std::io::{self, BufRead};

pub fn import(
    profile: &Profile,
    password: Option<&str>,
    database: &str,
    plan: &ImportPlan,
    input: &mut dyn BufRead,
    mut progress: impl FnMut(Progress),
) -> Result<Report> {
    if plan.format == Format::Sql {
        let text = read_script(input)?;
        let (check, statements) = inspect_script(&text, profile.driver)?;
        if check.risks > 0 && !plan.confirmed {
            return Err(format!(
                "已拦截 {} 条风险语句，必须先确认整份脚本",
                check.risks
            ));
        }
        let mut conn = connect(profile, password, database)?;
        for (i, statement) in statements.iter().enumerate() {
            conn.query(statement).map_err(|e| {
                format!(
                    "第 {} 条 SQL 失败 · {e}。前面已执行 {i} 条，部分操作可能已提交",
                    i + 1
                )
            })?;
            if i % 50 == 0 || i + 1 == statements.len() {
                progress(Progress {
                    table: "SQL".into(),
                    rows: i + 1,
                    tables: 0,
                });
            }
        }
        return Ok(Report {
            rows: statements.len(),
            ..Report::default()
        });
    }

    let table = plan.table.as_ref().ok_or("请选择目标表")?;
    let mut conn = connect(profile, password, database)?;
    validate_tables(&mut *conn, std::slice::from_ref(table))?;
    let schema = conn.describe(table)?;
    let mut batch = Batch::new(profile.driver, table, &schema, plan)?;
    conn.prepare_import(table)?;
    conn.query("BEGIN")?;
    let mut n = 0;
    let result = records(input, plan.format, None, |header, row| {
        n += 1;
        if n > MAX_ROWS {
            return Err(io::Error::other("文件超过 100 万行，请分拆后导入"));
        }
        if header.len() != plan.mapping.len() {
            return Err(io::Error::other("列映射与表头不匹配"));
        }
        batch.add(&mut *conn, n, row).map_err(io::Error::other)?;
        if n % 500 == 0 {
            progress(Progress {
                table: table.name.clone(),
                rows: n,
                tables: 0,
            });
        }
        Ok(())
    })
    .and_then(|info| {
        if info.columns.len() != plan.mapping.len() {
            return Err("列映射与表头不匹配".into());
        }
        batch.flush(&mut *conn)
    });
    if let Err(e) = result {
        let rolled_back = conn.query("ROLLBACK").is_ok();
        let status = if rolled_back {
            "事务已回滚"
        } else {
            "请检查事务状态"
        };
        return Err(format!("导入中止 · {status} · {e}"));
    }
    conn.query("COMMIT")
        .map_err(|e| format!("提交未成功确认，请核对数据库 · {e}"))?;
    progress(Progress {
        table: table.name.clone(),
        rows: n,
        tables: 1,
    });
    Ok(batch.report)
}

struct Batch<'a> {
    driver: Driver,
    plan: &'a ImportPlan,
    columns: Vec<(usize, &'a Column)>,
    prefix: String,
    rows: Vec<(usize, Row)>,
    bytes: usize,
    report: Report,
}

impl<'a> Batch<'a> {
    fn new(
        driver: Driver,
        table: &Table,
        schema: &'a Structure,
        plan: &'a ImportPlan,
    ) -> Result<Self> {
        let mut seen = HashSet::new();
        let mut columns = Vec::new();
        let mut names = Vec::new();
        for (index, name) in plan.mapping.iter().enumerate() {
            let Some(name) = name else {
                continue;
            };
            if !seen.insert(name) {
                return Err("同一目标列只能映射一次".into());
            }
            let column = schema
                .columns
                .iter()
                .find(|c| &c.name == name && !c.read_only)
                .ok_or("目标列已变更或为只读列")?;
            columns.push((index, column));
            names.push(driver.dialect().quote_identifier(name)?);
        }
        if names.is_empty() {
            return Err("请至少映射一列".into());
        }
        let target = driver.dialect().qualified(&sql_target(driver, table))?;
        let identity = if driver == Driver::Postgres {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        let prefix = format!(
            "INSERT INTO {target} ({}){identity} VALUES ",
            names.join(", ")
        );
        Ok(Self {
            driver,
            plan,
            columns,
            prefix,
            rows: vec![],
            bytes: 0,
            report: Report {
                tables: 1,
                ..Report::default()
            },
        })
    }

    fn error(&mut self, n: usize, message: &str) -> Result<()> {
        let error = format!("第 {n} 行 · {message}");
        if !self.plan.skip {
            return Err(error);
        }
        self.report.skipped += 1;
        if self.report.errors.len() < 50 {
            self.report.errors.push(error);
        }
        Ok(())
    }

    fn add(&mut self, conn: &mut dyn Transfer, n: usize, mut row: Row) -> Result<()> {
        if row.len() != self.plan.mapping.len() {
            return self.error(n, "列数与表头不符");
        }
        let mut values = Vec::with_capacity(self.columns.len());
        for &(i, column) in &self.columns {
            let mut value = row[i].take();
            if !valid(column, &mut value, self.driver) {
                return self.error(
                    n,
                    &format!(
                        "列「{}」不符合 {} 类型或非空约束",
                        column.name, column.data_type
                    ),
                );
            }
            self.bytes += value.as_ref().map_or(0, String::len);
            values.push(value);
        }
        self.rows.push((n, values));
        // Bound both statement size and the number of parameters.
        if self.rows.len() >= 100
            || (self.rows.len() + 1) * self.columns.len() > 32000
            || self.bytes >= 1024 * 1024
        {
            self.flush(conn)?;
        }
        Ok(())
    }

    fn flush(&mut self, conn: &mut dyn Transfer) -> Result<()> {
        let rows = std::mem::take(&mut self.rows);
        self.bytes = 0;
        if rows.is_empty() {
            return Ok(());
        }
        self.write(conn, &rows)
    }

    // A failed multi-value INSERT can invalidate the entire PG transaction.
    // Restore the savepoint before bisecting, preserving order and row numbers.
    fn write(&mut self, conn: &mut dyn Transfer, rows: &[(usize, Row)]) -> Result<()> {
        let mut params = Vec::with_capacity(rows.len() * self.columns.len());
        let mut sql = self.prefix.clone();
        for (_, values) in rows {
            if !params.is_empty() {
                sql.push(',');
            }
            sql.push('(');
            for (i, value) in values.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                params.push(value.clone());
                if self.driver == Driver::Postgres {
                    sql.push_str(&format!("${}", params.len()));
                } else {
                    sql.push('?');
                }
            }
            sql.push(')');
        }
        conn.query("SAVEPOINT qigo_batch")?;
        match conn.insert(&sql, params) {
            Err(InsertFailure::Fatal(message)) => return Err(message),
            Err(InsertFailure::Row(message)) => {
                conn.query("ROLLBACK TO SAVEPOINT qigo_batch")?;
                conn.query("RELEASE SAVEPOINT qigo_batch")?;
                if rows.len() == 1 {
                    return self.error(rows[0].0, &message);
                }
                let (left, right) = rows.split_at(rows.len() / 2);
                self.write(conn, left)?;
                self.write(conn, right)
            }
            Ok(count) if count as usize == rows.len() => {
                conn.query("RELEASE SAVEPOINT qigo_batch")?;
                self.report.rows += rows.len();
                Ok(())
            }
            Ok(_) => Err("插入行数与预期不符".into()),
        }
    }
}

fn valid(column: &Column, cell: &mut Cell, driver: Driver) -> bool {
    let Some(text) = cell else {
        return column.nullable;
    };
    if text.len() > 8 * 1024 * 1024 || text.contains('\0') {
        return false;
    }
    let ty = column.data_type.trim().to_ascii_lowercase();
    if ty.ends_with("[]") {
        return true;
    }
    match ty.split([' ', '(']).next().unwrap_or("") {
        "int" | "integer" | "smallint" | "bigint" | "tinyint" | "mediumint" | "int2" | "int4"
        | "int8" => {
            if ty.contains("unsigned") {
                text.parse::<u64>().is_ok()
            } else {
                text.parse::<i64>().is_ok()
            }
        }
        "float" | "double" | "real" | "numeric" | "decimal" | "float4" | "float8" => {
            text.parse::<f64>().is_ok_and(f64::is_finite)
        }
        "bool" | "boolean" => {
            let value = match text.to_ascii_lowercase().as_str() {
                "true" | "t" | "1" => true,
                "false" | "f" | "0" => false,
                _ => return false,
            };
            *text = if driver == Driver::Postgres {
                value.to_string()
            } else {
                u8::from(value).to_string()
            };
            true
        }
        "json" | "jsonb" => serde_json::from_str::<serde_json::Value>(text).is_ok(),
        _ => true,
    }
}
