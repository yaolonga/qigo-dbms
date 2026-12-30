# MCP 危险 SQL 拦截加固

分支 `parallel/mcp-sql-guard`，基线 `1d338e0`。本次只改动 `db-mcp` 的 SQL 检查，新增 `tests/sql_guard.rs` 和本文。沿用现有 `Denial` 枚举、MCP 返回码和审计字段，未增加依赖。

## 分类与权限

`run_query` 先校验参数并核对连接授权，再用已授权快照中的驱动和权限检查 SQL。未授权请求仍返回 `unauthorized`。下表按单条语句列出结果，“通过”表示将原始 SQL 交给宿主执行器。

| SQL 类型 | 只读 | 读写 |
| --- | --- | --- |
| 普通 `SELECT`、只读 `WITH … SELECT`，包括完整外层括号 | 通过 | 通过 |
| 直接 `INSERT`，包括 `INSERT INTO … SELECT` | `read_only` | 通过 |
| 直接 `UPDATE`、`DELETE`，有外层 `WHERE` 和条件 | `read_only` | 通过 |
| 直接 `UPDATE`、`DELETE`，没有外层条件 | `read_only` | `missing_where` |
| `DROP`、`TRUNCATE` | `destructive_sql` | `destructive_sql` |
| `CREATE`、`ALTER`、`RENAME`、`GRANT`、`REVOKE` 等白名单外命令 | `unsupported_sql` | `unsupported_sql` |
| 写入型 CTE、`WITH` 后接写入、`REPLACE`、`SELECT INTO`、锁定读 | `unsupported_sql` | `unsupported_sql` |
| `INSERT OR REPLACE`、`INSERT` 的查询源中另有 `INTO` | `read_only` | `unsupported_sql` |
| 顶层结束分号后还有语句或第二个分号 | `multiple_statements` | `multiple_statements` |

## 与基线的差异

- 原检查用后续出现的顶层 `SELECT` 判断 `WITH`。现在逐项核对 CTE 的名称、可选列清单、`AS`、可选物化修饰和查询边界。允许 `RECURSIVE`、多个 CTE、嵌套只读查询和 CTE 内的 `VALUES`。主查询必须以 `SELECT` 开始。沿用原测试的限制，带过滤条件的写入型 `WITH` 也拒绝。
- 原检查拒绝所有以左括号开头的语句。现在迭代配对括号，只剥离覆盖整条语句的外层括号。括号包裹的写入仍拒绝，能识别其中的危险命令和缺少外层条件的写入。
- 原检查把 `WHERE` 后的任意符号当作条件。现在跳过整组子查询、点号限定列名和注释，在 `RETURNING`、`ORDER`、`LIMIT` 前检查外层条件。空括号、单独的 `NOT` 或一元运算符不算条件。
- 原检查对 `INSERT` 中的 `INTO` 不限位置，也会放行 SQLite 的 `INSERT OR REPLACE`。现在只允许在插入目标前使用 `INTO`，拒绝替换写入，保留 `replace()` 字符串函数。读写授权仍允许从只读查询插入。
- 词法检查先于命令分类。普通注释和空白分隔词元，单引号、双引号、MySQL 和 SQLite 的反引号、SQLite 的方括号内不提取命令、分号或 `WHERE`。MySQL 支持 `#` 行注释，`--` 后要求空白。PostgreSQL 遇到回车或换行都结束行注释，MySQL 和 SQLite 等待换行。可执行注释（包括 `/*T!`）、提示、嵌套块注释、未闭合引号、美元引号、反斜杠转义和有歧义的非 ASCII 空白保守拒绝。

## 离线验证 · 2026-12-30

只读借用主线 Cargo 缓存，构建输出和临时文件在本工作树。以下命令均以单并发运行。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_guard --offline --locked -- -D warnings
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前整包测试 | 28 项通过，含 27 项单元测试、1 项 stdio 进程测试 |
| 改动后整包测试 | **39 项通过，0 失败，0 忽略**。27 项单元测试、11 项 SQL 集成测试、1 项 stdio 进程测试，二进制单元测试和文档测试各 0 项 |
| 构建与警告 | 包构建通过，库和 `sql_guard` 测试目标均通过 `-D warnings` 编译 |

集成测试通过 `Server::serve` 完成握手和工具调用，使用内存假执行器覆盖 MySQL、PostgreSQL、SQLite 三种驱动标识及两档权限。拒绝时核对返回码、唯一审计结果和零次执行。通过时核对原文、权限、一次执行及 `executing`、`ok` 两条审计。另验 65,536 字节、32,764 层括号的查询及缺失右括号的反例。工具链未安装 rustfmt，未运行自动格式检查。

## 验收边界

仅使用假数据。MCP 尚未接入真实驱动，未连接真实主机或数据库，未验收原生桌面或国产数据库，未跑全量浏览器回归。词法检查不能验证完整语法、恒真条件、任意函数或触发器的副作用。宿主仍需在数据库侧落实只读账号或只读事务，并限制单次执行的语句数、超时和资源用量。
