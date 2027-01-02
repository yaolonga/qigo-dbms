//! Server introspection uses fixed SQL templates. Only a checked numeric
//! session id may enter a cancellation statement.
use crate::{Cell, Grid, Protocol, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize)]
pub struct MonitorReport {
    pub metrics: Vec<(String, String)>,
    pub sessions: Grid,
    pub locks: Grid,
    pub slow: Grid,
    pub source: String,
    pub warnings: Vec<String>,
    // Monotonic counts, not rates. The UI compares consecutive samples.
    pub queries: Option<String>,
    pub transactions: Option<String>,
}
impl MonitorReport {
    pub fn metric(&mut self, label: &str, value: impl ToString) {
        self.metrics.push((label.into(), value.to_string()));
    }
    pub fn table(labels: &[&str]) -> Grid {
        Grid {
            columns: labels.iter().map(|v| v.to_string()).collect(),
            ..Grid::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum StopAction {
    Cancel,
    Terminate,
}

#[derive(Debug, Deserialize)]
pub struct StopTarget {
    pub action: StopAction,
    pub confirmed: bool,
    pub row: Vec<Cell>,
}
impl StopTarget {
    pub fn id(&self) -> Result<u32> {
        if !self.confirmed {
            return Err("请先确认危险操作".into());
        }
        if self.row.len() != 7
            || self.row[6].is_none()
            || self.row[1].is_none()
            || self.row[5]
                .as_deref()
                .is_none_or(|v| v.is_empty() || v == "<insufficient privilege>")
        {
            return Err("会话信息不完整或权限不足，请刷新".into());
        }
        self.row[0]
            .as_deref()
            .and_then(|id| id.parse::<u32>().ok())
            .filter(|id| *id != 0)
            .ok_or_else(|| "会话 ID 无效".into())
    }

    pub fn verify(&self, rows: &[Vec<Cell>]) -> Result<u32> {
        let id = self.id()?;
        // Ignore only elapsed time. The backend/query start or client host,
        // current SQL, user, state and database must still match the preview.
        if !rows
            .iter()
            .any(|live| live.len() == 7 && live[..3] == self.row[..3] && live[4..] == self.row[4..])
        {
            return Err("会话已结束或执行内容已变化，请刷新后重新确认".into());
        }
        Ok(id)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum MonitorQuery {
    Summary,
    Sessions,
    Locks,
    LegacyLocks,
    SlowSettings,
    SlowLog,
    Statements,
    LegacyStatements,
    Queries,
}

pub(crate) fn sql(protocol: Protocol, section: MonitorQuery) -> Result<&'static str> {
    use MonitorQuery::*;
    Ok(match (protocol,section){
        (Protocol::Sqlite,Summary)=>"SELECT sqlite_version(), page_count, page_size, freelist_count, journal_mode
          FROM pragma_page_count, pragma_page_size, pragma_freelist_count, pragma_journal_mode",
        (Protocol::Mysql,Summary)=>"SHOW GLOBAL STATUS WHERE Variable_name IN ('Threads_connected','Threads_running','Questions','Com_commit','Com_rollback','Slow_queries','Uptime')",
        (Protocol::Mysql,Sessions)=>"SELECT ID, USER, DB, TIME, COALESCE(NULLIF(STATE,''),COMMAND), LEFT(INFO,2048), HOST
          FROM information_schema.PROCESSLIST WHERE ID <> CONNECTION_ID() AND COMMAND <> 'Sleep'
          ORDER BY TIME DESC, ID LIMIT 300",
        (Protocol::Mysql,Locks)=>"SELECT wt.PROCESSLIST_ID, bt.PROCESSLIST_ID, l.OBJECT_SCHEMA, l.OBJECT_NAME, l.LOCK_MODE
          FROM performance_schema.data_lock_waits w
          LEFT JOIN performance_schema.threads wt ON wt.THREAD_ID=w.REQUESTING_THREAD_ID
          LEFT JOIN performance_schema.threads bt ON bt.THREAD_ID=w.BLOCKING_THREAD_ID
          LEFT JOIN performance_schema.data_locks l ON l.ENGINE_LOCK_ID=w.REQUESTING_ENGINE_LOCK_ID AND l.ENGINE=w.ENGINE LIMIT 300",
        (Protocol::Mysql,LegacyLocks)=>"SELECT r.trx_mysql_thread_id, b.trx_mysql_thread_id, NULL, l.lock_table, l.lock_mode
          FROM information_schema.innodb_lock_waits w
          JOIN information_schema.innodb_trx r ON r.trx_id=w.requesting_trx_id
          JOIN information_schema.innodb_trx b ON b.trx_id=w.blocking_trx_id
          LEFT JOIN information_schema.innodb_locks l ON l.lock_id=w.requested_lock_id LIMIT 300",
        (Protocol::Mysql,SlowSettings)=>"SELECT @@GLOBAL.slow_query_log, @@GLOBAL.log_output, @@GLOBAL.long_query_time, @@GLOBAL.performance_schema",
        (Protocol::Mysql,SlowLog)=>"SELECT ROUND(TIME_TO_SEC(query_time)*1000,2), start_time, db, rows_examined, LEFT(CONVERT(sql_text USING utf8mb4),2048)
          FROM mysql.slow_log ORDER BY start_time DESC LIMIT 100",
        (Protocol::Mysql,Statements)=>"SELECT ROUND(AVG_TIMER_WAIT/1000000000,2), COUNT_STAR, SCHEMA_NAME, ROUND(SUM_TIMER_WAIT/1000000000,2), LEFT(DIGEST_TEXT,2048)
          FROM performance_schema.events_statements_summary_by_digest WHERE DIGEST_TEXT IS NOT NULL AND COUNT_STAR>0
          ORDER BY AVG_TIMER_WAIT DESC LIMIT 100",
        (Protocol::Postgres,Summary)=>"SELECT numbackends, xact_commit::numeric+xact_rollback, deadlocks, blks_hit, blks_read
          FROM pg_catalog.pg_stat_database WHERE datname=current_database()",
        (Protocol::Postgres,Sessions)=>"SELECT pid, usename, datname, FLOOR(EXTRACT(EPOCH FROM (clock_timestamp()-query_start))),
          CASE WHEN wait_event_type='Lock' THEN '等待锁' ELSE state END, LEFT(query,2048), backend_start::text || '/' || query_start::text
          FROM pg_catalog.pg_stat_activity WHERE pid<>pg_backend_pid() AND datname=current_database()
          AND backend_type='client backend' AND state IS DISTINCT FROM 'idle' ORDER BY query_start LIMIT 300",
        (Protocol::Postgres,Locks)=>"SELECT pid, unnest(pg_catalog.pg_blocking_pids(pid)), datname, wait_event, LEFT(query,1024)
          FROM pg_catalog.pg_stat_activity WHERE wait_event_type='Lock' AND datname=current_database() LIMIT 300",
        (Protocol::Postgres,Statements)=>"SELECT ROUND(mean_exec_time::numeric,2), calls, current_database(), ROUND(total_exec_time::numeric,2), LEFT(query,2048)
          FROM pg_stat_statements WHERE dbid=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())
          AND calls>0 ORDER BY mean_exec_time DESC LIMIT 100",
        (Protocol::Postgres,LegacyStatements)=>"SELECT ROUND(mean_time::numeric,2), calls, current_database(), ROUND(total_time::numeric,2), LEFT(query,2048)
          FROM pg_stat_statements WHERE dbid=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())
          AND calls>0 ORDER BY mean_time DESC LIMIT 100",
        (Protocol::Postgres,Queries)=>"SELECT SUM(calls) FROM pg_stat_statements WHERE dbid=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())",
        _=>return Err("当前方言不支持此监控指标".into())
    })
}
pub(crate) fn stop_sql(protocol: Protocol, action: StopAction, id: u32) -> Result<String> {
    if id == 0 {
        return Err("会话 ID 无效".into());
    }
    Ok(match (protocol, action) {
        (Protocol::Mysql, StopAction::Cancel) => format!("KILL QUERY {id}"),
        (Protocol::Mysql, StopAction::Terminate) => format!("KILL CONNECTION {id}"),
        (Protocol::Postgres, _) if id <= i32::MAX as u32 => {
            let function = match action {
                StopAction::Cancel => "pg_cancel_backend",
                StopAction::Terminate => "pg_terminate_backend",
            };
            format!("SELECT pg_catalog.{function}(pid) FROM pg_catalog.pg_stat_activity WHERE pid={id} AND pid<>pg_backend_pid() AND datname=current_database() AND backend_type='client backend'")
        }
        _ => return Err("当前连接或会话不支持此操作".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Driver;
    #[test]
    fn templates_guard_target_and_dispatch_by_protocol() {
        assert!(Driver::Mysql
            .dialect()
            .monitor_sql(MonitorQuery::Sessions)
            .unwrap()
            .contains("CONNECTION_ID()"));
        assert!(Driver::Postgres
            .dialect()
            .monitor_sql(MonitorQuery::Locks)
            .unwrap()
            .contains("pg_blocking_pids"));
        assert_eq!(
            Driver::Mysql
                .dialect()
                .stop_sql(StopAction::Cancel, 42)
                .unwrap(),
            "KILL QUERY 42"
        );
        assert!(Driver::Postgres
            .dialect()
            .stop_sql(StopAction::Terminate, 42)
            .unwrap()
            .contains("pg_terminate_backend"));
        assert!(Driver::Sqlite
            .dialect()
            .stop_sql(StopAction::Terminate, 42)
            .is_err());
    }
    #[test]
    fn confirmation_and_stale_rows_fail_closed() {
        let mut t = StopTarget {
            action: StopAction::Cancel,
            confirmed: false,
            row: ["23", "app", "db", "1", "active", "SELECT 1", "stamp"]
                .map(|s| Some(s.to_string()))
                .to_vec(),
        };
        let mut row = t.row.clone();
        assert!(t.verify(&[row.clone()]).is_err());
        t.confirmed = true;
        row[3] = Some("2".into());
        assert_eq!(t.verify(&[row.clone()]).unwrap(), 23);
        for field in [0, 1, 2, 4, 5, 6] {
            let mut changed = row.clone();
            changed[field] = Some("different".into());
            assert!(t.verify(&[changed]).is_err());
        }
        t.row[0] = Some("1; SELECT 1".into());
        assert!(t.id().is_err());
    }
}
