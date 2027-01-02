//! A transfer owns a fresh connection. A pool retry could repeat committed
//! writes or a prefix of an export. Session-local changes die with this job.
mod import;
pub mod sync;
pub use import::import;

use super::{my::Mysql, pg::Pg, sql_target, sqlite::Sqlite, Session};
use db_core::{Cell, Driver, Profile, Result, Table};
use db_io::{ExportOptions, Row, SqlOptions};
use db_transfer::{ExportPlan, Format, Progress, Report};
use std::{collections::HashSet, io::Write};

pub(super) struct Ddl {
    pub create: String,
    pub after: Vec<(i32, String)>,
}

pub(super) enum InsertFailure {
    Row(String),
    Fatal(String),
}
impl From<String> for InsertFailure {
    fn from(message: String) -> Self {
        Self::Fatal(message)
    }
}

pub(super) type Emit<'a> = dyn FnMut(Row, &[db_io::SqlType]) -> Result<()> + 'a;

pub(super) trait Transfer: Session {
    fn stream(&mut self, sql: &str, emit: &mut Emit<'_>) -> Result<()>;
    fn ddl(&mut self, table: &Table) -> Result<Ddl>;
    fn generated(&mut self, table: &Table) -> Result<Vec<String>>;
    fn prepare_import(&mut self, _table: &Table) -> Result<()> {
        Ok(())
    }
    fn insert(&mut self, sql: &str, params: Vec<Cell>) -> std::result::Result<u64, InsertFailure>;
}

fn connect(profile: &Profile, password: Option<&str>, db: &str) -> Result<Box<dyn Transfer>> {
    profile.validate()?;
    let db = if db.is_empty() { &profile.database } else { db };
    match profile.driver {
        Driver::Mysql => Ok(Box::new(Mysql::open(profile, password, db)?)),
        Driver::Postgres => Ok(Box::new(Pg::open(profile, password, db)?)),
        Driver::Sqlite => Ok(Box::new(Sqlite::open(&profile.database)?)),
        _ => Err("仅支持关系数据库导入导出".into()),
    }
}

fn validate_tables(session: &mut dyn Transfer, tables: &[Table]) -> Result<()> {
    let mut catalog: HashSet<_> = session
        .tables()?
        .into_iter()
        .filter(|t| !t.view)
        .map(|t| (t.schema, t.name))
        .collect();
    for t in tables {
        if t.view || !catalog.remove(&(t.schema.clone(), t.name.clone())) {
            return Err("表已变更、重复或不是当前库中的普通表，请刷新".into());
        }
    }
    Ok(())
}

fn write(out: &mut dyn Write, text: &str) -> Result<()> {
    writeln!(out, "{text};").map_err(|_| "写入 SQL 文件失败".to_string())
}

pub fn export(
    profile: &Profile,
    password: Option<&str>,
    database: &str,
    plan: &ExportPlan,
    out: &mut dyn Write,
    mut progress: impl FnMut(Progress),
) -> Result<Report> {
    let driver = profile.driver;
    let registry = plan.registry(driver)?;
    let mut conn = connect(profile, password, database)?;
    validate_tables(&mut *conn, &plan.tables)?;
    let mut report = Report::default();
    let mut after = Vec::new();
    let mut schemas = HashSet::new();
    let dump = plan.format == Format::Sql;
    if dump {
        match driver {
            Driver::Sqlite => write(out, "BEGIN;\nPRAGMA defer_foreign_keys = ON")?,
            Driver::Postgres => write(out, "BEGIN")?,
            Driver::Mysql => write(
                out,
                "SET @qigo_fk = @@FOREIGN_KEY_CHECKS;\nSET FOREIGN_KEY_CHECKS = 0",
            )?,
            _ => unreachable!(),
        }
    }
    // Referenced tables must exist before even a deferred SQLite insert.
    if plan.ddl {
        for table in &plan.tables {
            progress(Progress {
                table: driver.qualified(table),
                rows: 0,
                tables: report.tables,
            });
            if driver == Driver::Postgres && schemas.insert(&table.schema) {
                write(
                    out,
                    &format!(
                        "CREATE SCHEMA IF NOT EXISTS {}",
                        driver.quote(&table.schema)
                    ),
                )?;
            }
            let ddl = conn.ddl(table)?;
            write(out, &ddl.create)?;
            after.extend(ddl.after);
        }
    }
    for table in &plan.tables {
        let target = driver.qualified(&sql_target(driver, table));
        let notify = |rows, tables| Progress {
            table: target.clone(),
            rows,
            tables,
        };
        progress(notify(report.rows, report.tables));
        if plan.data {
            let structure = conn.describe(table)?;
            let generated = if dump { conn.generated(table)? } else { vec![] };
            let columns: Vec<_> = structure
                .columns
                .into_iter()
                .filter(|c| !generated.contains(&c.name))
                .map(|c| c.name)
                .collect();
            if columns.is_empty() {
                return Err(format!("{target} 没有可导出的列"));
            }
            let projection = columns
                .iter()
                .map(|c| driver.quote(c))
                .collect::<Vec<_>>()
                .join(", ");
            // One bounded SELECT and a native cursor, also for tables without a key.
            let sql = format!("SELECT {projection} FROM {target} LIMIT {}", plan.limit + 1);
            let mut options = ExportOptions::new(&columns);
            options.limit = Some(plan.limit);
            // Bound DB values arrive as text. Quoted SQL literals retain decimal
            // spelling, dates and leading zeros without guessing from the sample.
            options.sql = Some(SqlOptions {
                schema: &table.schema,
                ..SqlOptions::new(&table.name)
            });
            let mut writer = registry
                .writer(plan.format.key(), options, out)
                .map_err(|e| e.to_string())?;
            let mut count = 0;
            conn.stream(&sql, &mut |row, types| {
                if count == plan.limit {
                    report.truncated.push(target.clone());
                    return Ok(());
                }
                if !dump && types.contains(&db_io::SqlType::Hex) {
                    return Err("存在二进制数据，请使用 SQL 转储".into());
                }
                writer
                    .push_typed(&row, types)
                    .map_err(|e| format!("{target} 第 {} 行写入失败 · {e}", count + 1))?;
                count += 1;
                if count % 500 == 0 {
                    progress(notify(report.rows + count, report.tables));
                }
                Ok(())
            })?;
            report.rows += writer.finish().map_err(|e| e.to_string())?;
        }
        report.tables += 1;
        progress(notify(report.rows, report.tables));
    }
    after.sort_by_key(|(stage, _)| *stage);
    for (_, sql) in after {
        write(out, &sql)?;
    }
    if dump {
        write(
            out,
            if driver == Driver::Mysql {
                "SET FOREIGN_KEY_CHECKS = @qigo_fk"
            } else {
                "COMMIT"
            },
        )?;
    }
    out.flush().map_err(|_| "文件写入失败")?;
    Ok(report)
}

/// Preview uses the same cursor as export and never counts the whole table.
pub fn sample(
    profile: &Profile,
    password: Option<&str>,
    database: &str,
    table: &Table,
) -> Result<db_core::Grid> {
    let mut conn = connect(profile, password, database)?;
    validate_tables(&mut *conn, std::slice::from_ref(table))?;
    let columns = conn
        .describe(table)?
        .columns
        .into_iter()
        .map(|c| c.name)
        .collect::<Vec<_>>();
    let mut grid = db_core::Grid {
        columns,
        ..Default::default()
    };
    let driver = profile.driver;
    let projection = grid
        .columns
        .iter()
        .map(|c| driver.quote(c))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {projection} FROM {} LIMIT {}",
        driver.qualified(&sql_target(driver, table)),
        db_transfer::SAMPLE
    );
    conn.stream(&sql, &mut |mut row, types| {
        for (value, ty) in row.iter_mut().zip(types) {
            if *ty == db_io::SqlType::Hex {
                *value = Some(format!(
                    "[二进制 · {} 字节]",
                    value.as_ref().map_or(0, String::len) / 2
                ));
            }
        }
        for value in row.iter_mut().flatten() {
            if let Some((end, _)) = value.char_indices().nth(128) {
                value.truncate(end);
                value.push('…');
            }
        }
        grid.rows.push(row);
        Ok(())
    })?;
    Ok(grid)
}
