# 第三十四轮 · MCP SQL 拦截加固（三）

分支 `parallel/mcp-sql-hardening3`，基线 `856a1a5`。已核对[第二十六轮](mcp-sql-guard-hardening.md)和[第三十一轮](mcp-sql-hardening.md)的边界。本轮修改 [SQL 守卫](../../crates/db-mcp/src/sql.rs)，新增 [run_query 集成测试](../../crates/db-mcp/tests/sql_hardening3.rs)。沿用已有词法分隔、授权顺序、拒绝码和审计字段，未增加依赖。

## 本轮补充

| 已授权请求 | 只读 | 读写 |
| --- | --- | --- |
| `SELECT` 只剩 `ALL` 或 `DISTINCT`，集合运算缺少查询分支，CTE 或集合分支中的 `VALUES` 有空行 | `unsupported_sql` | 同左 |
| 用限定列名如 `t.union` 连接两个查询，或 `VALUES` 查询后直接拼接同层 `SELECT` | `unsupported_sql` | 同左 |
| 直接 `UPDATE`、`DELETE`、`INSERT … SET` 后拼接同层 `SELECT`，或 `INSERT … VALUES` 后无集合运算符就接 `SELECT` | `read_only` | `unsupported_sql` |
| 只读查询中调用新增名单内的函数，或递归分支、嵌套 `VALUES` 中的 CTE 包裹写入 | `unsupported_sql` | 同左 |
| 直接写入的表达式中出现上述调用或写入型 CTE | `read_only` | `unsupported_sql` |
| 真实顶层结束分号后又有词元或分号，即使首句有危险调用或不完整 | `multiple_statements` | 同左 |

- **查询边界**　逐层跳过已配对的括号，每个分支只检查到同层下一个未限定的集合运算符或当前层末尾。保留标量子查询、只读 CTE、`INSERT … SELECT`、`VALUES ROW(…)` 和 MySQL 直接插入默认行的 `INSERT INTO t VALUES ()`。直接写入仍需读写授权，`UPDATE`、`DELETE` 仍需通过原外层过滤检查。
- **危险调用**　保留原 51 个精确名称，增加 47 个，共 98 个。新增范围包含 SQLite 扩展和文件访问、MySQL 复制等待和服务锁、PostgreSQL 目录访问、大对象修改、执行 SQL 文本的 XML 函数、备份与复制状态变更等。三种驱动共用名单。逐名核对实际调用、同名列和别名、带后缀的函数、字符串和注释。另验方言引号、混合大小写、跨行注释和 ASCII 空白。
- **参数与审计**　通过 `Server::serve` 握手，用 MySQL、PostgreSQL、SQLite 标识和两档授权，假执行器核对授权快照、权限和 SQL 原文。放行时执行一次，依次记录 `executing`、`ok`。拒绝时不执行，只记录一条审计。同一会话内继续处理下一请求。65,536 字节的全空白为 `invalid_value`，同长度的纯注释为 `unsupported_sql`，超过上限为 `too_long`。两种参数错误均返回 `-32602`，审计含 `field=sql`，连接 ID 和权限为空。

## 单并发离线验证 · 2026-12-30

复用项目 Cargo 离线缓存，构建与临时产物放在本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening3 --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 125 通过，0 失败，0 忽略 |
| 首批 10 项新增测试在原实现上 | 2 通过，8 失败。包括空查询分支、拼接查询和新增危险调用被交给假执行器 |
| 最终整包 | **138 通过，0 失败，0 忽略**。库单元 34、分帧 17、RPC 13、SQL 49、stdio 1、工具 24。二进制单元和文档测试各 0 项 |
| SQL 集成测试 | 原有 11 + 14 + 11，本轮新增 13，已计入整包 |
| 构建 | `cargo build` 通过，库和 `sql_hardening3` 均通过 `-D warnings` 编译 |

按 UTF-8 字节补到 65,536，验证了长注释后函数调用与同名列的区别、超过 3,100 个 `UNION ALL` 的 `VALUES` 链末分支，以及超过 32,000 层括号内的查询与字符串对照。当前工具链未安装 rustfmt，未运行自动格式检查。

## 验收边界

词法检查不能验证完整语法、任意函数或触发器的副作用。同名表或 CTE 紧接列清单时仍可能被当作危险调用。宿主仍需落实数据库侧最小权限、只读、单语句、超时和资源限制。

仅使用假数据，未连接真实主机或数据库，未验收国产数据库实机或原生桌面，未运行全量浏览器回归。
