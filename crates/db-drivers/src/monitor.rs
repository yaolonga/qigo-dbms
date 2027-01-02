//! Each view may require different permissions. Retain the sections that are
//! available and never forward database errors containing statement text.
use super::Session;
use db_core::{Cell, Driver, Grid, MonitorQuery as Q, MonitorReport, Result, StopTarget};

fn field(row: &[Cell], i: usize) -> Option<&str> {
    row.get(i)?.as_deref()
}
fn value(grid: &Grid, i: usize) -> Option<&str> {
    field(grid.rows.first()?, i)
}
fn labels(mut grid: Grid, names: &[&str]) -> Grid {
    grid.columns = names.iter().map(|s| s.to_string()).collect();
    grid
}
const MYSQL_SLOW:&str="慢查询不可用。请让管理员启用 slow_query_log、将 log_output 设为 TABLE 并允许读取 mysql.slow_log，或启用 performance_schema 与 statements_digest 采集并授权读取摘要。";
const PG_SLOW:&str="慢查询不可用。请让管理员在 shared_preload_libraries 加入 pg_stat_statements，重启 PostgreSQL 后在当前库运行 CREATE EXTENSION IF NOT EXISTS pg_stat_statements，并授予读取权限。";
const SUMMARY: &[&str] = &[
    "平均耗时 (ms)",
    "调用次数",
    "数据库",
    "总耗时 (ms)",
    "SQL 摘要",
];

pub(super) fn sql(session: &mut dyn Session, driver: Driver) -> Result<MonitorReport> {
    let dialect = driver.dialect();

    let mut report = MonitorReport::default();
    let summary = session.query(dialect.monitor_sql(Q::Summary)?);
    if driver == Driver::Sqlite {
        let g = summary.map_err(|_| "无法读取 SQLite 文件信息，请检查文件权限和锁定状态")?;
        for (i, name) in ["SQLite 版本", "页数", "页大小 (B)", "空闲页", "日志模式"]
            .iter()
            .enumerate()
        {
            if let Some(v) = value(&g, i) {
                report.metric(name, v);
            }
        }
        report
            .warnings
            .push("SQLite 为嵌入式数据库，无服务器会话列表、锁等待目录或内置慢查询日志。".into());
        return Ok(report);
    }
    let mysql = driver == Driver::Mysql;
    match summary {
        Ok(g) if mysql => {
            let status = |key: &str| {
                g.rows
                    .iter()
                    .find(|row| field(row, 0).is_some_and(|s| s.eq_ignore_ascii_case(key)))
                    .and_then(|r| field(r, 1))
            };
            for (name, key) in [
                ("连接数", "Threads_connected"),
                ("运行线程", "Threads_running"),
                ("累计慢查询", "Slow_queries"),
                ("运行时间 (秒)", "Uptime"),
            ] {
                if let Some(v) = status(key) {
                    report.metric(name, v)
                }
            }
            report.queries = status("Questions").map(str::to_owned);
            let number = |key| status(key)?.parse::<u64>().ok();
            report.transactions = number("Com_commit")
                .zip(number("Com_rollback"))
                .map(|(c, r)| c.saturating_add(r).to_string());
        }
        Ok(g) if !g.rows.is_empty() => {
            if let Some(v) = value(&g, 0) {
                report.metric("本库连接数", v);
            }
            if let Some(v) = value(&g, 2) {
                report.metric("累计死锁", v);
            }
            report.transactions = value(&g, 1).map(str::to_owned);
            if let (Some(h), Some(r)) = (
                value(&g, 3).and_then(|v| v.parse::<f64>().ok()),
                value(&g, 4).and_then(|v| v.parse::<f64>().ok()),
            ) {
                if h + r > 0. {
                    report.metric("缓存命中率", format!("{:.2}%", 100. * h / (h + r)));
                }
            }
        }
        Err(e) if session.is_connection_error(&e) => return Err(e),
        _ => report
            .warnings
            .push("连接与速率统计不可用，请检查状态视图读取权限。".into()),
    }

    let mut read = |q| session.query(dialect.monitor_sql(q)?);
    match read(Q::Sessions) {
        Ok(g) => {
            if mysql {
                report
                    .warnings
                    .push("MySQL 展示全实例可见的非休眠会话，查看其他用户需 PROCESS 权限。".into())
            } else if g.rows.iter().any(|row| {
                field(row, 6).is_none() || field(row, 5) == Some("<insufficient privilege>")
            }) {
                report.warnings.push(
                    "部分 PostgreSQL 会话不可见，请联系管理员检查 pg_read_all_stats 权限。".into(),
                )
            }
            report.sessions = labels(
                g,
                &[
                    "ID",
                    "用户",
                    "数据库",
                    "已用秒数",
                    "状态",
                    "SQL",
                    "会话标识",
                ],
            );
        }
        Err(_) => report.warnings.push(
            if mysql {
                "无法读取 processlist，请检查 PROCESS 权限。"
            } else {
                "无法读取 pg_stat_activity，请检查 pg_read_all_stats 权限与数据库版本。"
            }
            .into(),
        ),
    }
    let locks = read(Q::Locks).or_else(|e| if mysql { read(Q::LegacyLocks) } else { Err(e) });
    match locks{
        Ok(g)=>report.locks=labels(g,if mysql{&["等待 ID","阻塞 ID","数据库","表","锁类型"]}else{&["等待 PID","阻塞 PID","数据库","等待事件","SQL"]}),
        Err(_)=>report.warnings.push(if mysql{"锁等待不可用，请检查 performance_schema.data_lock_waits 的读取权限或旧版 InnoDB PROCESS 权限。"}else{"锁等待不可用，请检查 pg_blocking_pids 与 pg_stat_activity 权限。"}.into())
    }
    if mysql {
        let settings = read(Q::SlowSettings).ok();
        let enabled = |i| {
            settings
                .as_ref()
                .and_then(|g| value(g, i))
                .is_some_and(|s| matches!(s, "1" | "ON"))
        };
        let table = enabled(0)
            && settings
                .as_ref()
                .and_then(|g| value(g, 1))
                .is_some_and(|s| s.contains("TABLE"));
        if table {
            if let Ok(g) = read(Q::SlowLog) {
                let threshold = settings
                    .as_ref()
                    .and_then(|g| value(g, 2))
                    .unwrap_or("未知");
                report.source =
                    format!("mysql.slow_log · 最近 100 条 · long_query_time = {threshold} 秒");
                report.slow = labels(g, &["耗时 (ms)", "开始时间", "数据库", "扫描行数", "SQL"]);
            }
        }
        if report.source.is_empty() {
            if enabled(3) || settings.is_none() {
                if let Ok(g) = read(Q::Statements) {
                    report.source =
                        "performance_schema · 按平均耗时排名的语句摘要，非逐条日志".into();
                    report.slow = labels(g, SUMMARY);
                    if report.slow.rows.is_empty() {
                        report.warnings.push(
                            "摘要为空，请检查 performance_schema 的 statements_digest 采集器。"
                                .into(),
                        );
                    }
                }
            }
            if report.source.is_empty() {
                report.warnings.push(MYSQL_SLOW.into());
            } else {
                report.warnings.push("未读到慢日志表。若需逐条记录，请开启 slow_query_log、设置 log_output=TABLE 并授权读取 mysql.slow_log。".into());
            }
        }
    } else {
        match read(Q::Statements).or_else(|_| read(Q::LegacyStatements)) {
            Ok(g) => {
                report.source = "pg_stat_statements · 当前库平均耗时排名，非逐条日志".into();
                report.slow = labels(g, SUMMARY);
                report.queries = read(Q::Queries)
                    .ok()
                    .and_then(|g| value(&g, 0).map(str::to_owned));
                if report
                    .slow
                    .rows
                    .iter()
                    .any(|r| field(r, 4) == Some("<insufficient privilege>"))
                {
                    report
                        .warnings
                        .push("查看其他用户的语句摘要需要 pg_read_all_stats。".into())
                }
            }
            Err(_) => report.warnings.push(PG_SLOW.into()),
        }
    }
    Ok(report)
}

pub(super) fn stop(session: &mut dyn Session, driver: Driver, target: &StopTarget) -> Result<()> {
    let dialect = driver.dialect();
    let live = session
        .query(dialect.monitor_sql(Q::Sessions)?)
        .map_err(|_| "无法复核会话，请刷新并检查权限")?;
    let id = target.verify(&live.rows)?;
    let sql = dialect.stop_sql(target.action, id)?;
    let g = session.query(&sql).map_err(|_| {
        if driver == Driver::Mysql {
            "操作失败，请检查会话是否仍存在及 CONNECTION_ADMIN 权限"
        } else {
            "操作失败，请检查会话是否仍存在及 pg_signal_backend 权限"
        }
    })?;
    if driver == Driver::Postgres && !matches!(value(&g, 0), Some("t" | "true" | "1")) {
        return Err("目标会话已退出或数据库未接受终止信号，请刷新".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Restricted;
    impl Session for Restricted {
        fn databases(&mut self) -> Result<Vec<String>> {
            unreachable!()
        }
        fn tables(&mut self) -> Result<Vec<db_core::Table>> {
            unreachable!()
        }
        fn describe(&mut self, _: &db_core::Table) -> Result<db_core::Structure> {
            unreachable!()
        }
        fn update(&mut self, _: &str, _: Vec<Cell>) -> Result<()> {
            unreachable!()
        }
        fn query(&mut self, statement: &str) -> Result<Grid> {
            if statement.starts_with("SHOW GLOBAL") {
                Ok(Grid {
                    rows: vec![vec![Some("Threads_connected".into()), Some("14".into())]],
                    ..Default::default()
                })
            } else {
                Err("internal driver detail".into())
            }
        }
    }
    #[test]
    fn denied_views_do_not_discard_visible_metrics_or_return_driver_details() {
        let report = sql(&mut Restricted, Driver::Mysql).unwrap();
        assert_eq!(report.metrics, [("连接数".into(), "14".into())]);
        let notes = report.warnings.join(" ");
        assert!(
            notes.contains("PROCESS")
                && notes.contains("锁等待")
                && notes.contains("slow_query_log")
        );
        assert!(!notes.contains("internal"));
        let pg = sql(&mut Restricted, Driver::Postgres).unwrap();
        assert!(pg
            .warnings
            .iter()
            .any(|s| s.contains("shared_preload_libraries")));
    }
}
