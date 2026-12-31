# 第三十七轮 · MCP 危险 SQL 拦截加固（四）

分支 `parallel/mcp-sql-hardening4`，基线 `e75a813`。对照了[初版](mcp-sql-guard.md)、[第二十六轮](mcp-sql-guard-hardening.md)、[第三十一轮](mcp-sql-hardening.md)和[第三十四轮](mcp-sql-hardening3.md)。改动限于 [SQL 检查](../../crates/db-mcp/src/sql.rs)、[集成测试](../../crates/db-mcp/tests/sql_hardening4.rs)和本文。沿用 `run_query` 的参数、授权顺序、拒绝码和审计字段，无新增依赖。

## 本轮行为

| 已授权输入 | 只读 | 读写 |
| --- | --- | --- |
| 顶层结束分号后跨过普通注释仍有词元或第二个分号 | `multiple_statements` | 同左 |
| 查询后直接拼接同层 `VALUES`、`TABLE` 或带括号主查询的 CTE | `unsupported_sql` | 同左 |
| 直接写入后拼接独立查询，含 `INSERT … VALUE (…)`、`INSERT … TABLE …` 后另接 `SELECT` | `read_only` | `unsupported_sql` |
| `WHERE` 缺失、位于外层 `UPDATE … SET` 或 `DELETE … FROM` 之前、紧跟空的赋值或目标位置，或完整的 `OR` 分支缺少操作数 | `read_only` | `missing_where` |
| 整个条件或经括号嵌套的完整 `OR` 分支命中下述简单恒真形式 | `read_only` | `unsupported_sql` |
| 查询中出现写入型 CTE、命中新名单的调用或下述自定义转义调用 | `unsupported_sql` | 同左 |
| 直接写入的表达式或 `RETURNING` 中出现上述 CTE 或调用 | `read_only` | `unsupported_sql` |

- **分隔与 CTE**　复用原有分词。加倍引号、相邻块注释和行注释中的命令、分号、括号都不参与结构判断。新增用例核对集合分支里的 `MERGE`、`WITH` 后的 `UPDATE OR REPLACE` 和 `RETURNING` 子查询里的 `DELETE … USING`。这些写入和有真实分号的多语句在改动前已拒绝。新检查识别同层多出的查询头，保留集合运算、标量子查询、`WITH ORDINALITY` 和 `WITH TIES`。区分表名 `value`、MySQL 单数 `VALUE` 和 PostgreSQL `OVERRIDING … VALUE`。
- **外层过滤**　多表删除、联表更新、`UPDATE … FROM`、`DELETE … USING`、索引提示和返回表达式均有假 SQL 对照。用显式栈拆开完整的 `OR` 分支，拒绝缺少操作数的分支及以 `AND`、`NOT` 或等号收尾的残缺条件。沿用 `TRUE`、整数 1 和相等十进制整数的规则，增加操作数括号、前导加号、前导零和 `==`。直接比较数字文本，避免整数溢出。保留 `(id=1 OR TRUE) AND tenant=3` 等有其他约束的条件。
- **危险调用**　三种驱动共用的精确名称从 98 个增至 **114 个**。新增 PostgreSQL 消费逻辑复制槽变更、修改复制源状态及同步复制槽的 10 个名称，MySQL Version Tokens 修改和锁操作的 6 个名称。逐名验证混合大小写、限定名、引号、注释间隔及同名列、别名、字符串、带后缀函数的对照。对 PostgreSQL `U&"…"` 后接 `UESCAPE` 和调用括号的形式保守拒绝，不解码函数名。普通转义列名可通过。

## 单并发离线验证 · 2026-12-30

复用项目 Cargo 缓存，构建和临时产物位于本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --test sql_hardening4
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening4 --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 157 通过，0 失败，0 忽略 |
| 首批 12 项新增测试在原实现上 | 3 通过，9 失败，涉及额外查询头、条件分支和函数调用 |
| 最终定向测试 | `sql_hardening4` 15 通过，0 失败，0 忽略 |
| 最终整包 | **172 通过，0 失败，0 忽略**。库单元 36、分帧 23、RPC 13、SQL 64、stdio 1、工具 35。二进制单元和文档测试各 0 项 |
| 构建与警告 | 包构建通过，库及新增集成测试目标均通过 `-D warnings` 编译。工具链未安装 rustfmt，未运行自动格式检查 |

SQL 集成测试包含原有 49 项和本轮 15 项，均已计入整包。通过 `Server::serve` 握手并批量调用工具，内存假执行器核对授权快照、权限和 SQL 原文。拒绝只记录一次审计、零次执行，放行记录 `executing`、`ok` 并执行一次。压力样本包括左右两种嵌套方向、超过 9,300 层的 `OR` 分支，以及恰好 65,536 字节的长整数等式。

## 验收边界

检查仅覆盖部分 SQL 结构和简单恒真条件，读写授权下 `WHERE 2 > 1` 仍可通过。带列清单的同名表或 CTE、自定义转义的普通函数可能被误拒。无法推断任意函数、触发器的副作用或实际影响行数。真实接入仍需数据库侧最小权限、只读、单语句、超时和资源限制。

仅用假数据。原生桌面、Windows 真机、真实主机、真实数据库均未验收，未跑全量浏览器回归。
