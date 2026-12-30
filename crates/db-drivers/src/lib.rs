//! Synchronous API. Call from a blocking worker, never from the UI thread.
mod my;
mod pg;
mod sqlite;

use db_core::*;

pub fn run(
    profile: &Profile,
    password: Option<&str>,
    database: &str,
    request: Request,
) -> Result<Response> {
    profile.validate()?;
    let db = if database.is_empty() {
        &profile.database
    } else {
        database
    };
    let mut session: Box<dyn Session> = match profile.driver {
        Driver::Sqlite => Box::new(sqlite::Sqlite::open(&profile.database)?),
        Driver::Mysql => Box::new(my::Mysql::open(profile, password, db)?),
        Driver::Postgres => Box::new(pg::Pg::open(profile, password, db)?),
    };
    dispatch(&mut *session, profile.driver, request)
}

trait Session {
    fn databases(&mut self) -> Result<Vec<String>>;
    fn tables(&mut self) -> Result<Vec<Table>>;
    fn describe(&mut self, table: &Table) -> Result<Structure>;
    fn query(&mut self, sql: &str) -> Result<Grid>;
    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()>;
}

fn dispatch(session: &mut dyn Session, driver: Driver, request: Request) -> Result<Response> {
    Ok(match request {
        Request::Databases => Response::Databases(session.databases()?),
        Request::Tables => Response::Tables(session.tables()?),
        Request::Describe { table } => Response::Structure(session.describe(&table)?),
        Request::Query { sql } => {
            if sql.trim().is_empty() {
                return Err("请输入 SQL".into());
            }
            Response::Grid(session.query(&sql)?)
        }
        Request::Browse { table, page, size } => {
            let schema = session.describe(&table)?;
            let sql = driver.page_sql(&table, &schema, page, size)?;
            let count = session.query(&format!(
                "SELECT COUNT(*) FROM {}",
                driver.qualified(&table)
            ))?;
            let mut grid = session.query(&sql)?;
            grid.total = Some(
                count
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|c| c.as_ref())
                    .and_then(|v| v.parse().ok())
                    .ok_or("无法读取记录数")?,
            );
            grid.structure = Some(schema);
            Response::Grid(grid)
        }
        Request::Update { table, edit } => {
            let schema = session.describe(&table)?;
            let (sql, params) = driver.update_sql(&table, &schema, &edit)?;
            session.update(&sql, params)?;
            Response::Updated
        }
    })
}

fn check_count(count: u64) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(format!("更新影响了 {count} 行，预期 1 行，请刷新后重试"))
    }
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn binary(value: &[u8]) -> String {
    format!("[二进制 · {} 字节]", value.len())
}
