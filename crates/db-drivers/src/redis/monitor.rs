use super::{redis_error, Redis};
use db_core::{MonitorReport, Result};
use redis::{cmd, from_redis_value, Value};
use std::collections::HashMap;

impl Redis {
    pub(super) fn statistics(&mut self) -> Result<MonitorReport> {
        self.prepare(false, true)?;
        let mut report = MonitorReport {
            slow: MonitorReport::table(&["耗时 (ms)", "时间 (Unix 秒)", "节点", "日志 ID", "命令"]),
            source: "SLOWLOG GET · 各主节点最近 30 条，仅显示命令名".into(),
            ..Default::default()
        };
        let nodes = self.primaries();
        let mut totals = HashMap::<String, u64>::new();
        let mut available = 0;
        for address in &nodes {
            let info = self
                .connection(address)
                .and_then(|conn| cmd("INFO").query::<String>(conn).map_err(redis_error));
            match info {
                Ok(info) => {
                    available += 1;
                    for line in info.lines() {
                        let Some((name, v)) = line.split_once(':') else {
                            continue;
                        };
                        if !matches!(
                            name,
                            "used_memory"
                                | "connected_clients"
                                | "instantaneous_ops_per_sec"
                                | "keyspace_hits"
                                | "keyspace_misses"
                                | "blocked_clients"
                        ) {
                            continue;
                        }
                        if let Ok(n) = v.parse::<u64>() {
                            let total = totals.entry(name.to_owned()).or_default();
                            *total = total.saturating_add(n);
                        }
                    }
                }
                Err(e) => {
                    self.connections.remove(address);
                    report
                        .warnings
                        .push(format!("{address} 无法读取 INFO，统计可能不完整（{e}）"));
                }
            }
            let rows = self.connection(address).and_then(|conn| {
                cmd("SLOWLOG")
                    .arg("GET")
                    .arg(30)
                    .query::<Vec<Vec<Value>>>(conn)
                    .map_err(redis_error)
            });
            match rows {
                Err(e) => {
                    self.connections.remove(address);
                    report.warnings.push(format!(
                        "{address} 慢日志不可用，请检查 SLOWLOG GET 权限（{e}）"
                    ));
                }
                Ok(rows) => {
                    for row in rows {
                        let [id, at, micros, Value::Array(args), ..] = row.as_slice() else {
                            continue;
                        };
                        let Ok(duration) = from_redis_value::<u64>(micros) else {
                            continue;
                        };
                        let text = |v: &Value| from_redis_value::<String>(v).ok();
                        // No arguments, keys, client names or addresses from the slow log.
                        let name = args
                            .first()
                            .and_then(text)
                            .map(|s| s.chars().take(64).collect());
                        report.slow.rows.push(vec![
                            Some(format!("{:.3}", duration as f64 / 1000.)),
                            text(at),
                            Some(address.clone()),
                            text(id),
                            name,
                        ]);
                    }
                }
            }
        }
        report.metric("已采集节点", format!("{available}/{}", nodes.len()));
        if let Some(n) = totals.get("used_memory") {
            report.metric("已用内存 (MiB)", format!("{:.2}", *n as f64 / 1048576.));
        }
        for (name, label) in [
            ("connected_clients", "连接数"),
            ("blocked_clients", "阻塞客户端"),
            ("instantaneous_ops_per_sec", "命令/秒"),
        ] {
            if let Some(n) = totals.get(name) {
                report.metric(label, n);
            }
        }
        if let (Some(&h), Some(&m)) = (totals.get("keyspace_hits"), totals.get("keyspace_misses")) {
            let sum = h as f64 + m as f64;
            report.metric(
                "键命中率",
                if sum > 0. {
                    format!("{:.2}%", 100. * h as f64 / sum)
                } else {
                    "—".into()
                },
            );
        }
        if report.slow.rows.is_empty() {
            report.warnings.push("慢日志暂无记录，请检查 slowlog-log-slower-than（微秒，负数会关闭采集）与 slowlog-max-len。".into())
        }
        Ok(report)
    }
}
