# 第四十六轮 · MCP 危险 SQL 拦截加固（七）

分支 `parallel/mcp-sql-hardening7`，基线 `bdd7700`。对照[第六轮](mcp-sql-hardening6.md)，仅修改 [SQL 策略](../../crates/db-mcp/src/sql.rs)，新增 [run_query 集成测试](../../crates/db-mcp/tests/sql_hardening7.rs)和本文。授权、审计、拒绝码和依赖保持不变。

## 本轮边界

- **注释、字符串与多语句**　未限定的 `TRUE`、`FALSE`、`NULL` 后直接拼接括号查询报 `unsupported_sql`。保留限定函数、带引号函数和合法集合连接。字符串和普通注释中的分号不参与分句。真正的顶层结束分号后还有词元或分号时仍优先报 `multiple_statements`。
- **写入型 CTE**　沿用原有检查，补测 `CASE`、`LATERAL` 与更新赋值里的嵌套写入，并对照名称带引号、仅在字符串中出现写入关键字的只读 CTE。
- **写入范围**　只读权限下直接写入仍报 `read_only`。读写权限下，缺外层过滤、目标或来源以空缺别名的 `AS` 结束、关系列表首尾缺项报 `missing_where`。赋值和 `RETURNING` 中的字符串、注释或子查询不能替代外层条件。
- **恒真条件**　完整条件或独立析取分支中，布尔字面量反复取反后恒真、已知非空字面量接 `IS NOT NULL` 报 `unsupported_sql`。仅 MySQL 识别前缀 `!`。保留带其他 `AND` 限制的表达式、列的非空检查和 `NULL IS NOT NULL`。两个 65,536 字节样本各含 13,102 层 `NOT`，分别以 `TRUE` 和 `FALSE` 结尾。
- **危险调用**　增加 `dblink_get_result`、`dblink_get_notify`、`pg_import_system_collations`、`pg_log_standby_snapshot`、`pg_logical_slot_peek_changes` 和 `pg_logical_slot_peek_binary_changes`。共 136 个完整名称，另保留 `LAST_INSERT_ID` 参数检查。覆盖混合大小写、限定名、方言引号、跨注释调用、同名列与带后缀函数。

## 单并发离线验证 · 2026-12-30

使用项目 Cargo 缓存，构建产物与临时文件位于本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --test sql_hardening7
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening7 --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 修改策略前的定向测试 | 2 通过，7 失败，0 忽略。多语句优先级和嵌套 CTE 写入已受拦截 |
| 修改策略后的定向测试 | `sql_hardening7` 9 通过，0 失败，0 忽略。另在关系列表用例中补测开头缺项和限定名 `demo.as` |
| 最终整包 | **258 通过，0 失败，0 忽略**。库单元 39、分帧 40、RPC 13、SQL 102、stdio 1、工具 63。二进制单元和文档测试各 0 项 |
| 构建与警告 | 包构建通过。库及 `sql_hardening7` 测试目标均通过 `-D warnings` 编译 |

整包的 102 项 SQL 集成测试已含本轮 9 项。仅统计恢复写权限后完整结束的运行。经 `Server::serve` 握手和授权后，内存假执行器核对连接快照、权限及 SQL 原文。用例检查拒绝时零次执行、一次拒绝审计，放行时执行一次并依次记录 `executing`、`ok`。

## 验收边界

检查只识别上述简单条件，不判断任意表达式的真假。同名自定义函数也可能被拦截。真实接入仍需数据库侧最小权限、只读、单语句和资源限制。

只使用假数据，未运行全量浏览器回归。原生桌面、真实主机、真实数据库均未验收。

## 本地提交状态

恢复写权限后仅对文首三个文件尝试一次本地提交流程，排除 `node_modules` 软链。Git 元数据仍只读，`git add` 无法创建工作树的 `index.lock`，退出码 128，后续 `git commit` 未执行。三份改动已保留在工作树，未重试、未推送。
