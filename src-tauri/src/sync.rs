use super::Connections;
use db_core::{
    sync::{Comparison, RowDiff},
    Result, Table,
};
use db_drivers::transfer::sync::{self, Endpoint, Selection};
use db_transfer::{inspect_sync, Preview, Progress, SyncReport};
use serde::{Deserialize, Serialize};
use tauri::{async_runtime::spawn_blocking, ipc::Channel, State};

#[derive(Deserialize)]
pub struct Side {
    id: String,
    database: String,
    table: Option<Table>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Schema,
    Rows {
        limit: usize,
    },
    Apply {
        limit: usize,
        version: String,
        delete: bool,
        confirmed: bool,
    },
    Inspect {
        sql: String,
    },
    Execute {
        sql: String,
        confirmed: bool,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Schema(Comparison),
    Rows(RowDiff),
    Check(Preview),
    Report(SyncReport),
}

#[tauri::command]
pub async fn synchronize(
    state: State<'_, Connections>,
    source: Side,
    target: Side,
    action: Action,
    progress: Channel<Progress>,
) -> Result<Reply> {
    let ((a, p), (b, q)) = {
        let registry = state.lock()?;
        (registry.resolve(&source.id)?, registry.resolve(&target.id)?)
    };
    if source.id == target.id && source.database == target.database {
        return Err("请选择不同的源库和目标库".into());
    }
    spawn_blocking(move || {
        let src = Endpoint {
            profile: &a,
            password: p.as_deref(),
            database: &source.database,
        };
        let dst = Endpoint {
            profile: &b,
            password: q.as_deref(),
            database: &target.database,
        };
        let send = |update| {
            let _ = progress.send(update);
        };
        match action {
            Action::Schema => sync::schema(src, dst).map(Reply::Schema),
            Action::Inspect { sql } => {
                inspect_sync(&sql, b.driver).map(|(check, _)| Reply::Check(check))
            }
            Action::Execute { sql, confirmed } => {
                sync::script(dst, &sql, confirmed, send).map(Reply::Report)
            }
            request => {
                let from = Selection {
                    endpoint: src,
                    table: source.table.as_ref().ok_or("请选择源表")?,
                };
                let to = Selection {
                    endpoint: dst,
                    table: target.table.as_ref().ok_or("请选择目标表")?,
                };
                match request {
                    Action::Rows { limit } => sync::rows(from, to, limit).map(Reply::Rows),
                    Action::Apply {
                        limit,
                        version,
                        delete,
                        confirmed,
                    } => sync::apply(from, to, limit, &version, delete, confirmed, send)
                        .map(Reply::Report),
                    _ => unreachable!(),
                }
            }
        }
    })
    .await
    .map_err(|_| "同步任务中断，请核对目标库".to_string())?
}
