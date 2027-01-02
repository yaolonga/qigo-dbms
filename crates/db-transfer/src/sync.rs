use super::{inspect_script, Preview};
use db_core::{Driver, Result};
use serde::Serialize;

#[derive(Serialize, Default, Debug)]
pub struct SyncReport {
    pub message: String,
    pub statements: Vec<StatementResult>,
}

#[derive(Serialize, Debug)]
pub struct StatementResult {
    pub sql: String,
    pub ok: bool,
    pub message: String,
}

pub fn inspect_sync(sql: &str, driver: Driver) -> Result<(Preview, Vec<&str>)> {
    if sql.len() > 4 << 20 {
        return Err("同步脚本超过 4 MiB，请分批选择差异".into());
    }
    let (preview, parts) = inspect_script(sql, driver)?;
    if parts.len() > 10000 {
        return Err("同步脚本最多 10000 条语句".into());
    }
    Ok((preview, parts))
}
