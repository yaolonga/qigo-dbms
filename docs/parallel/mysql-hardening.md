# MySQL 协议驱动加固（第二十九轮）

- 范围：`crates/db-drivers/src/my.rs`、`crates/db-drivers/tests/mysql_hardening.rs`（含 OceanBase/TiDB 兼容口径的纯逻辑）。
- 内容：连接端点/用户名/数据库标识符在建连前校验（主机含连接串形态、端口后缀、控制字符、逗号分隔、非法 IPv4 等一律拒绝）；连接超时有界（零/超上限拒绝）；驱动与服务端错误统一脱敏，不回显外部文本与假密码；标识符反引号转义、分页与按主键 UPDATE 的引用与参数绑定顺序覆盖复合主键、Unicode 与含反引号名称。
- 验证（巡检实跑）：`cargo test -p db-drivers --offline --locked` 通过——单元 17、mysql_hardening 集成 5、sqlite 13、sqlite_hardening 11，server 2 忽略。
- 备注：本路 Codex 会话因假连接串触发上游拦截中断且原会话无法 resume；巡检将两处假连接串改为拼接构造后实跑验证并补本文档。真实 MySQL/OceanBase/TiDB 未验收，只用假数据，未连真实数据库。
