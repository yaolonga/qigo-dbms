//! Dedicated sessions, no pool retry, no client-supplied DML. The execution
//! path reconstructs the exact row plan while holding locks on target rows.
mod catalog;
use super::{connect, sql_target, validate_tables, InsertFailure, Transfer};
use db_core::{sync::*, Driver, Profile, Result, Table};
use db_transfer::{inspect_sync, Progress, StatementResult, SyncReport};

pub struct Endpoint<'a> {
    pub profile: &'a Profile,
    pub password: Option<&'a str>,
    pub database: &'a str,
}
impl Endpoint<'_> {
    fn open(&self) -> Result<Box<dyn Transfer>> {
        if self.database.is_empty()
            || (self.profile.driver == Driver::Sqlite && self.database != "main")
        {
            return Err("请明确选择数据库".into());
        }
        connect(self.profile, self.password, self.database)
    }
}
fn distinct(a: &Endpoint, b: &Endpoint) -> Result<()> {
    if (a.profile.id == b.profile.id && a.database == b.database)
        || (a.profile.driver == Driver::Sqlite
            && b.profile.driver == Driver::Sqlite
            && a.profile.database == b.profile.database)
    {
        Err("请选择不同的源库和目标库".into())
    } else {
        Ok(())
    }
}

pub fn schema(source: Endpoint, target: Endpoint) -> Result<Comparison> {
    distinct(&source, &target)?;
    let (from, to) = (source.profile.driver, target.profile.driver);
    let src = catalog::read(
        &mut *source.open()?,
        from,
        from == to || from == Driver::Mysql,
    )?;
    let dst = catalog::read(&mut *target.open()?, to, to == Driver::Mysql)?;
    compare_schema(from, to, src, dst)
}

pub fn script(
    target: Endpoint,
    sql: &str,
    confirmed: bool,
    mut progress: impl FnMut(Progress),
) -> Result<SyncReport> {
    let (check, parts) = inspect_sync(sql, target.profile.driver)?;
    if !confirmed {
        return Err(format!(
            "已拦截脚本（{} 条风险语句），请先核对目标库并确认",
            check.risks
        ));
    }
    let mut conn = target.open()?;
    let mut report = SyncReport::default();
    for (i, part) in parts.iter().enumerate() {
        let result = conn.query(part);
        let ok = result.is_ok();
        let message = match result {
            Ok(grid) => grid
                .affected
                .map_or_else(|| "执行成功".into(), |n| format!("成功 · 影响 {n} 行")),
            Err(e) => e,
        };
        report.statements.push(StatementResult {
            sql: part.chars().take(240).collect(),
            ok,
            message,
        });
        if !ok {
            report.message = format!(
                "第 {} 条失败，已停止，余下 {} 条未执行。之前的语句可能已提交",
                i + 1,
                parts.len() - i - 1
            );
            return Ok(report);
        }
        if (i + 1) % 25 == 0 || i + 1 == parts.len() {
            progress(Progress {
                table: "SQL".into(),
                rows: i + 1,
                tables: parts.len(),
            })
        }
    }
    report.message = format!("已执行 {} 条语句", parts.len());
    Ok(report)
}

pub struct Selection<'a> {
    pub endpoint: Endpoint<'a>,
    pub table: &'a Table,
}

fn read(
    conn: &mut dyn Transfer,
    driver: Driver,
    table: &Table,
    limit: usize,
    lock: bool,
) -> Result<Rows> {
    validate_tables(conn, std::slice::from_ref(table))?;
    let generated = conn.generated(table)?;
    let mut columns = conn.describe(table)?.columns;
    if columns
        .iter()
        .any(|c| c.pk > 0 && generated.contains(&c.name))
    {
        return Err("生成列主键不能安全比对".into());
    }
    columns.retain(|c| !generated.contains(&c.name));
    if columns.is_empty() {
        return Err("无可比对的普通列".into());
    }
    if columns
        .iter()
        .any(|c| c.read_only && c.pk > 0 && driver == Driver::Sqlite)
    {
        return Err("SQLite 二进制或动态类型主键无法安全匹配".into());
    }
    let d = driver.dialect();
    let projection = columns
        .iter()
        .map(|c| d.quote_identifier(&c.name))
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    let name = d.qualified(&sql_target(driver, table))?;
    let cap = if columns.iter().any(|c| c.pk > 0) {
        limit
    } else {
        limit.min(KEYLESS_LIMIT)
    };
    let suffix = if lock && driver != Driver::Sqlite {
        " FOR UPDATE"
    } else {
        ""
    };
    let sql = format!("SELECT {projection} FROM {name} LIMIT {}{suffix}", cap + 1);
    let mut rows = Vec::new();
    let mut remaining = 16usize << 20;
    conn.stream(&sql, &mut |row, types| {
        if types.contains(&db_io::SqlType::Hex) {
            return Err("包含二进制值，请使用 SQL 转储".into());
        }
        remaining = remaining
            .checked_sub(row.len() * 32 + row.iter().flatten().map(String::len).sum::<usize>())
            .ok_or("单表比对数据超过 16 MiB，请缩小范围")?;
        rows.push(row);
        Ok(())
    })?;
    Ok(Rows { columns, rows })
}

fn source_rows(source: &Selection, target: &Selection, limit: usize) -> Result<Rows> {
    distinct(&source.endpoint, &target.endpoint)?;
    if !(1..=ROW_LIMIT).contains(&limit) {
        return Err("行数上限应为 1–10000".into());
    }
    read(
        &mut *source.endpoint.open()?,
        source.endpoint.profile.driver,
        source.table,
        limit,
        false,
    )
}
pub fn rows(source: Selection, target: Selection, limit: usize) -> Result<RowDiff> {
    let src = source_rows(&source, &target, limit)?;
    let driver = target.endpoint.profile.driver;
    let dst = read(
        &mut *target.endpoint.open()?,
        driver,
        target.table,
        limit,
        false,
    )?;
    compare_rows(driver, target.table, src, dst, limit)
}

pub fn apply(
    source: Selection,
    target: Selection,
    limit: usize,
    version: &str,
    delete: bool,
    confirmed: bool,
    mut progress: impl FnMut(Progress),
) -> Result<SyncReport> {
    if !confirmed {
        return Err("写入前必须确认同步范围和删除选项".into());
    }
    progress(Progress {
        table: "重新核对数据".into(),
        rows: 0,
        tables: 0,
    });
    let src = source_rows(&source, &target, limit)?;
    let driver = target.endpoint.profile.driver;
    let table = target.table;
    let mut conn = target.endpoint.open()?;
    conn.prepare_import(table)?;
    conn.query(if driver == Driver::Sqlite {
        "BEGIN IMMEDIATE"
    } else {
        "BEGIN"
    })?;
    let result = (|| -> Result<SyncReport> {
        let dst = read(&mut *conn, driver, table, limit, true)?;
        let diff = compare_rows(driver, table, src.clone(), dst, limit)?;
        if diff.version != version {
            return Err("数据或列定义已变化，请重新比对并确认".into());
        }
        if diff.keys.is_empty() {
            return Err("无主键表不能写入".into());
        }
        let deletes = if delete { diff.deletes } else { 0 };
        let total = diff.inserts + diff.updates + deletes;
        if total == 0 {
            return Err("没有可执行的变更".into());
        }
        let expected = diff.deletes - deletes;
        let verify_limit = src.rows.len() + expected;
        if verify_limit > limit {
            return Err(format!(
                "同步后目标表会超过 {limit} 行上限，请调整后重新比对"
            ));
        }
        let mut done = 0;
        let mut batch = 0;
        let mut notify = |rows| {
            progress(Progress {
                table: table.name.clone(),
                rows,
                tables: total,
            })
        };
        notify(0);
        diff.write_batches(driver, &sql_target(driver, table), delete, |write| {
            let n = conn.insert(&write.sql, write.params).map_err(|e| match e {
                InsertFailure::Row(s) | InsertFailure::Fatal(s) => {
                    format!("第 {} 项写入失败 · {s}", done + 1)
                }
            })?;
            if n != write.count as u64 {
                return Err(format!("预期影响 {} 行，实际 {n} 行", write.count));
            }
            done += write.count;
            if done / BATCH_SIZE > batch || done == total {
                batch = done / BATCH_SIZE;
                notify(done)
            }
            Ok(())
        })?;
        // Refuse silent loss/truncation, failed conversions or unexpected trigger changes.
        let actual = read(&mut *conn, driver, table, limit, true)?;
        let check = compare_rows(driver, table, src, actual, limit)?;
        if !diff.matches_after(&check, delete) {
            return Err("写入后数据不一致，请核对类型转换、触发器和约束".into());
        }
        Ok(SyncReport {
            message: format!(
                "事务已提交 · 新增 {} · 更新 {} · 删除 {deletes} · 保留目标独有行 {expected}",
                diff.inserts, diff.updates
            ),
            statements: vec![],
        })
    })();
    match result {
        Ok(report) => {
            conn.query("COMMIT")
                .map_err(|e| format!("提交未确认，请核对目标库 · {e}"))?;
            Ok(report)
        }
        Err(e) => {
            let status = if conn.query("ROLLBACK").is_ok() {
                "事务已回滚"
            } else {
                "请核对事务状态"
            };
            Err(format!("{status} · {e}"))
        }
    }
}
