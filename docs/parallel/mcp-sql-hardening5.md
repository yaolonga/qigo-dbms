# 第四十轮 · MCP 危险 SQL 拦截加固（五）

分支 `parallel/mcp-sql-hardening5`，基线 `b1ee31c`。对照[第四轮加固记录](mcp-sql-hardening4.md)，本轮仅修改 [SQL 检查](../../crates/db-mcp/src/sql.rs)，新增 [run_query 集成测试](../../crates/db-mcp/tests/sql_hardening5.rs)和本文。沿用参数校验、授权顺序、拒绝码和审计字段，未增加依赖。

## 本轮覆盖

| 已授权输入 | 只读 | 读写 |
| --- | --- | --- |
| 顶层分号后跨过注释仍有第二条语句或第二个分号，包括首句含 CTE 写入或危险调用 | `multiple_statements` | 同左 |
| 数字、已闭合的分组、集合分支或 `VALUES` 行后无分隔地拼接括号查询 | `unsupported_sql` | 同左 |
| 查询的后续 CTE 含写入，或查询中命中新增的危险调用 | `unsupported_sql` | 同左 |
| 直接写入的查询源、表达式或 `RETURNING` 含上述 CTE、调用或额外查询 | `read_only` | `unsupported_sql` |
| 直接更新或删除缺少外层过滤，目标或赋值为空，过滤出现重复 `WHERE`、缺操作数或空 `IN` 清单 | `read_only` | `missing_where` |
| 整个条件或完整的 `OR` 分支命中新增的字面量恒等比较 | `read_only` | `unsupported_sql` |

- **复用已有拦截。** 原实现已通过本轮三组新样本。引号内的注释标记和注释内的分号不参与分句。后续 CTE 中的 `INSERT … ON CONFLICT DO NOTHING`、行更新和 `RETURNING` 子查询里的写入均被拒绝。分区、联表、`LATERAL` 子查询、行赋值和索引提示中的条件不能替代外层 `WHERE`。
- **括号查询。** 同层扫描保留分组起点，跳过组内词元。检查集合分支、行和带括号的 `INSERT` 查询源之后是否多出查询。保留目标列清单、集合运算、标量子查询、带引号函数的子查询参数和 PostgreSQL 的 `DISTINCT ON (…) (SELECT …)`。
- **写入条件。** 按同层逗号检查 `SET` 赋值两端，跳过行目标、函数和子查询内的逗号及等号，区分 `IS DISTINCT FROM` 和来源表。检查 PostgreSQL 的空 `ONLY` 目标和缺项的 `USING`。拒绝残缺比较和空清单，尤其是 SQLite 中可匹配全部行的 `NOT IN ()`。
- **恒等比较。** 在原十进制整数比较上增加布尔值，以及 `IS`、`IS NOT DISTINCT FROM`、`<=>` 的相同字面量比较。`NULL IS NULL` 会被拒绝，`NULL = NULL` 不按恒真处理。保留列比较和带其他约束的 `AND` 表达式。
- **危险函数。** 保留原有 114 个名称，新增 8 个 PostgreSQL 统计重置名称、`pg_file_sync` 和 `pg_log_backend_memory_contexts`，共 **124 个**按名称拦截的调用。另对 `LAST_INSERT_ID` 按参数判断，有参时拒绝，无参或括号内只有普通注释时保留读取。三种驱动共用规则。测试核对混合大小写、限定名、方言引号、跨注释调用及同名列、别名、字符串和带后缀函数。

## 单并发离线验证 · 2026-12-30

使用项目 Cargo 缓存，构建和临时产物位于本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --test sql_hardening5
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening5 --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 189 通过，0 失败，0 忽略 |
| 首批 11 项新增测试在原实现上 | 3 通过，8 失败，涉及括号查询拼接、写入条件和危险调用 |
| 最终定向测试 | `sql_hardening5` 14 通过，0 失败，0 忽略 |
| 最终整包 | **203 通过，0 失败，0 忽略**。库单元 37、分帧 29、RPC 13、SQL 78、stdio 1、工具 45。二进制单元和文档测试各 0 项 |
| 构建与警告 | 包构建通过。库和新增集成测试目标均通过 `-D warnings` 编译。工具链缺少 rustfmt，未运行自动格式检查 |

SQL 集成测试的 78 项包含原有 64 项和本轮 14 项。测试通过 `Server::serve` 握手，用内存假执行器核对授权快照、权限、SQL 原文及审计字段。拒绝时零次执行、一次拒绝审计，放行时执行一次并依次记录 `executing`、`ok`。恰好 65,536 字节的样本覆盖超过 32,000 层括号及超过 16,000 项赋值的末项与过滤条件。

## 验收边界

词法检查只识别部分结构和恒真条件，读写授权下的 `WHERE 2 > 1` 仍可进入假执行器。危险函数同名表或 CTE 紧接列清单时仍可能误拒。无法推断任意函数、触发器的副作用和实际影响行数。接入真实驱动时仍需数据库侧最小权限、只读、单语句、超时和资源限制。

仅使用假数据。原生桌面、Windows 真机、真实主机、真实数据库均未验收，未运行全量浏览器回归。

## 本地提交状态

仅对文首三个文件尝试一次本地提交，排除 `node_modules` 软链。沙箱中的 Git 元数据只读，`git add` 无法创建工作树的 `index.lock`，退出码 128。提交命令未执行，三个文件的改动保留在工作区，未重试、未推送。
