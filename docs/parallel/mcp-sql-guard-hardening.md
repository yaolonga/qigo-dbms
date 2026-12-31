# 第二十六轮 · MCP 危险 SQL 拦截加固

分支 `parallel/mcp-sql-guard-hardening`，基线 `23ee505`。本轮修改 [SQL 守卫](../../crates/db-mcp/src/sql.rs)，新增 [集成测试](../../crates/db-mcp/tests/sql_guard_hardening.rs) 和本文。沿用现有依赖、权限、拒绝码和审计字段。范围仅含 MCP 的 `run_query`，应用内查询编辑器不经过此守卫。

## 实际调用顺序与权限

[Server](../../crates/db-mcp/src/lib.rs) 初始授权列表为空，宿主需要显式授权，`Access::default()` 为只读。[工具层](../../crates/db-mcp/src/tools.rs) 先刷新授权，依次校验通用参数、连接授权和 SQL。SQL 检查使用已批准快照中的驱动标识和权限。独立程序仍使用 `Disconnected`，没有真实驱动或预置授权。

- SQL 原文按 UTF-8 字节计数，包括首尾空白。超过 65,536 字节返回 JSON-RPC `-32602`，审计为 `invalid_params`、`reason=too_long`、`field=sql`。未超限的空白或含 NUL 的输入为 `invalid_value`。本轮在 `sql::check` 创建大写副本和词元前也做等额检查，内部直接调用超限时返回 `Unsupported`。对外仍由工具层先报参数错误。
- 参数有效且未授权时只返回 `unauthorized`，不暴露 SQL 分类。参数拒绝和未授权审计中的连接 ID、权限均为 `null`。
- 授权后策略拒绝返回 `result.isError=true`，仅审计一次，`outcome` 与返回原因相同，执行器零调用。放行时先写入并刷新 `executing`，把 SQL 原文交给执行器一次，执行成功后记录 `ok`。审计不含 SQL、表名或结果内容。

| 已授权请求 | 只读 | 读写 |
| --- | --- | --- |
| 普通 `SELECT`、只读 `WITH … SELECT`，可用完整外层括号包裹 | 放行 | 放行 |
| 直接 `INSERT`，含只读查询源，或有外层筛选条件的直接 `UPDATE`、`DELETE` | `read_only` | 放行 |
| `UPDATE`、`DELETE` 缺少外层条件，或条件只有空组、一元运算符、空 `EXISTS` 等 | `read_only` | `missing_where` |
| `UPDATE`、`DELETE` 的完整条件或顶层 `OR` 分支命中下述简单恒真形式 | `read_only` | `unsupported_sql` |
| `INSERT OR REPLACE`、直接 `INSERT` 的查询源含写入型 CTE 或额外 `INTO` | `read_only` | `unsupported_sql` |
| `DROP`、`TRUNCATE` | `destructive_sql` | `destructive_sql` |
| 写入型 `WITH`、`WITH` 后接写入、锁定读、`SELECT INTO`、`REPLACE`、其他白名单外命令 | `unsupported_sql` | `unsupported_sql` |
| 顶层结束分号后还有语句或第二个分号 | `multiple_statements` | `multiple_statements` |

词法检查先于命令分类。表中单条语句按可分词、无其他冲突的情形列出。多语句即使以写入开头，也先按多语句拒绝。

## 本轮边界与限制

- **注释与单语句**　普通注释分隔词元。引号内的分号、命令、注释标志和 `WHERE` 不参与相应判断。只允许一个可选的顶层末尾分号，之后可有普通注释和 ASCII 空白。开头或括号内的分号、未闭合引号、嵌套或可执行块注释、优化器提示、美元引号和有歧义的反斜杠转义按 `unsupported_sql` 拒绝。MySQL 支持 `#` 注释，`--` 后须有 ASCII 空白。PostgreSQL 遇 CR 或 LF 结束行注释，MySQL 和 SQLite 等待 LF。本轮对行注释内的 U+0085、U+2028、U+2029 保守拒绝。
- **大小写与 Unicode**　按 ASCII 大写副本比较关键字，保留中文等可见标识符。未加引号的词中拒绝非 ASCII 空白、控制字符及指定的不可见格式字符，包括软连字符、零宽间隔和双向控制符。普通字符串、引号标识符和块注释可以包含 Unicode 空白。沿用全局拒绝 U+FEFF 的规则。不会删除字符或归一化后执行。
- **CTE**　逐层核对 CTE 和主查询，保留 `RECURSIVE`、物化修饰、多个 CTE、嵌套只读查询和 CTE 内的 `VALUES`。可选列清单现在要求非空，每个逗号分隔项恰有一个普通或带引号的词元。语句体仍扫描各层的写入命令，不能用后续 `SELECT` 抵消写入。测试包含 1,500 层只读 CTE 和最内层写入的对照。
- **外层条件**　按括号配对跳过子查询与分组，忽略点号限定的词，在外层 `RETURNING`、`ORDER`、`LIMIT` 之前取条件。检查顶层 `OR` 的每个分支是否有起始操作数。对完整条件或完整分支剥去包住整体的括号后，拒绝单独的 `TRUE`、`1` 和两边文本相同的无符号十进制整数等式（如 `1=1`、`42=42`）。有条件的 `1=1 AND id=2`、字符串里的 `'1=1'` 和子查询内的条件不触发这条规则。

**恒真条件仍有遗漏。** 词法检查不做表达式求值，也不推断类型、嵌套布尔逻辑或数据分布。测试确认 `WHERE 2 > 1` 在读写授权下仍会进入假执行器。放行不保证语法正确、影响行数受限或所有函数与触发器无副作用。真实接入时仍需数据库侧的最小权限、只读账号或事务、单语句约束、超时与资源限制。

## 离线验证 · 2026-12-30

使用主线项目的 Cargo 离线缓存，构建与临时文件放在本工作树的 `target` 下。构建和测试均单并发。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --test sql_guard_hardening --test sql_guard
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_guard_hardening --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 68 项通过，0 失败，0 忽略 |
| 两组 SQL 集成测试 | 25 项通过，原有 11 项、新增 14 项，已计入整包 |
| 改动后整包 | **83 项通过，0 失败，0 忽略**。库单元测试 33、分帧 10、原 SQL 11、新 SQL 14、stdio 1、工具 14，二进制单元测试和文档测试各 0 项 |
| 构建 | `cargo build` 通过，库及新增集成测试目标均通过 `-D warnings` 编译 |

新增测试经 `Server::serve` 完成握手与调用，使用 MySQL、PostgreSQL、SQLite 三种驱动标识、两档权限和内存假执行器。核对响应 ID、拒绝码、审计字段与顺序、执行次数、授权快照、SQL 原文和拒绝后的会话恢复。长度覆盖 65,535／65,536／65,537 字节，含多字节字符串、尾部空白、到限时的第二条语句和长注释后的最后一个分号。

当前工具链未安装 rustfmt，未运行自动格式检查。只用假数据，未连接真实主机或数据库，未验收国产数据库实机和原生桌面，未运行全量浏览器回归。
