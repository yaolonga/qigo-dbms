use super::{mongo_error, Mongo};
use db_core::MonitorReport;
use mongodb::bson::{doc, Bson, Document};

fn number(doc: &Document, key: &str) -> Option<u64> {
    match doc.get(key)? {
        Bson::Int32(x) => u64::try_from(*x).ok(),
        Bson::Int64(x) => u64::try_from(*x).ok(),
        Bson::Double(x) if x.is_finite() && *x >= 0. => Some(*x as u64),
        _ => None,
    }
}

impl Mongo {
    pub(super) fn statistics(&self) -> MonitorReport {
        let db = self.client.database("admin");
        let mut report = MonitorReport {
            sessions: MonitorReport::table(&[
                "操作 ID",
                "客户端",
                "命名空间",
                "已用秒数",
                "状态",
                "操作",
            ]),
            locks: MonitorReport::table(&["等待 ID", "命名空间", "操作", "已用秒数"]),
            ..Default::default()
        };
        let status = self.wait(async {
            db.run_command(doc! {"serverStatus":1,"metrics":0})
                .await
                .map_err(mongo_error)
        });
        match status {
            Ok(data) => {
                for (section, field, label) in [
                    ("connections", "current", "连接数"),
                    ("connections", "active", "活跃连接"),
                    ("connections", "available", "可用连接"),
                    ("mem", "resident", "常驻内存 (MiB)"),
                    ("opcounters", "query", "累计查询"),
                    ("opcounters", "insert", "累计插入"),
                ] {
                    if let Some(n) = data
                        .get_document(section)
                        .ok()
                        .and_then(|d| number(d, field))
                    {
                        report.metric(label, n);
                        if field == "query" {
                            report.queries = Some(n.to_string());
                        }
                    }
                }
            }
            Err(e) => report.warnings.push(format!(
                "serverStatus 不可用，请检查 clusterMonitor 权限（{e}）"
            )),
        }
        let current = self.wait(async {
            db.run_command(doc! {"currentOp":1,"active":true})
                .await
                .map_err(mongo_error)
        });
        match current {
            Ok(data) => {
                if let Ok(ops) = data.get_array("inprog") {
                    for op in ops.iter().filter_map(Bson::as_document) {
                        if report.sessions.rows.len() >= 300 {
                            report.sessions.truncated = true;
                            break;
                        }
                        let text = |key| {
                            op.get_str(key)
                                .ok()
                                .map(|s| s.chars().take(256).collect::<String>())
                        };
                        let id = number(op, "opid")
                            .map(|n| n.to_string())
                            .or_else(|| text("opid"));
                        let elapsed = number(op, "secs_running").map(|n| n.to_string());
                        let waiting = op.get_bool("waitingForLock").unwrap_or(false);
                        // Never export command arguments, filters or client metadata.
                        let verb = text("op");
                        if waiting {
                            report.locks.rows.push(vec![
                                id.clone(),
                                text("ns"),
                                verb.clone(),
                                elapsed.clone(),
                            ]);
                        }
                        report.sessions.rows.push(vec![
                            id,
                            text("client"),
                            text("ns"),
                            elapsed,
                            Some(if waiting { "等待锁" } else { "执行中" }.into()),
                            verb,
                        ]);
                    }
                }
            }
            Err(e) => report.warnings.push(format!(
                "currentOp 不可用，请检查 inprog 权限或 clusterMonitor 角色（{e}）"
            )),
        }
        report
    }
}
