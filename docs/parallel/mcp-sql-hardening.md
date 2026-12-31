# 第三十一轮 · MCP SQL 拦截加固

分支 `parallel/mcp-sql-hardening`，基线 `1d54ca9`。核对了[第一版拦截规则](mcp-sql-guard.md)和[第二十六轮加固记录](mcp-sql-guard-hardening.md)。本轮仅调整 `run_query` 使用的 [SQL 检查](../../crates/db-mcp/src/sql.rs)，新增[集成测试](../../crates/db-mcp/tests/sql_hardening.rs)。沿用已有授权顺序、拒绝码和审计字段，无新增依赖。

## 本轮边界

| 已授权请求 | 只读 | 读写 |
| --- | --- | --- |
| 空串或全空白 | 参数错误 `-32602` | 同左 |
| 只有注释、空括号、单独的分号，或 `SELECT` 后只有注释 | `unsupported_sql` | 同左 |
| 真实顶层分号后还有词元或第二个分号 | `multiple_statements` | 同左 |
| 同层相邻的两个 `SELECT` 缺少集合运算符 | `unsupported_sql` | 同左 |
| 只读查询或 CTE 内出现名单中的函数调用，或 CTE 包裹写操作 | `unsupported_sql` | 同左 |
| 直接写入的表达式中含危险调用或写入型 CTE，或只剩 `INSERT` 命令词 | `read_only` | `unsupported_sql` |
| 直接 `UPDATE` 的过滤条件只出现在字符串或注释中 | `read_only` | `missing_where` |

- **名称与调用**　保留原有 9 个函数名，新增 42 个，涵盖文件访问、扩展执行、延时、锁、会话与远程操作等。三种驱动共用 51 个精确名称。按 ASCII 大小写无关的完整词元匹配，名称后的下一个词元须为左括号。模式限定、方言允许的标识符引号、空白或普通注释不会中断检查。普通同名列、别名、字符串和注释中的调用文本可通过。
- **语句与查询体**　沿用原分号检查，先处理多语句，再分类单条命令。同层再次出现未限定的 `SELECT` 时，要求前有 `UNION`、`INTERSECT` 或 `EXCEPT`，可带 `ALL` 或 `DISTINCT`。按已配对的括号跳过子查询，各层分别检查。拒绝空的查询头、空括号投影和只有命令词的 CTE 查询体。普通子查询、多个集合分支及含只读 CTE 的筛选写入保留原有权限。
- **测试观察**　经 `Server::serve` 握手并调用工具，使用 MySQL、PostgreSQL、SQLite 标识和两档授权。假执行器核对授权快照、权限及 SQL 原文。策略拒绝只产生一条审计，执行器零调用。空参数审计为 `invalid_params`、`invalid_value`、`field=sql`，连接 ID 和权限为空。放行时执行一次，审计依次为 `executing`、`ok`。

## 单并发离线验证 · 2026-12-30

使用项目 Cargo 缓存，构建和临时产物放在本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 96 通过，0 失败，0 忽略 |
| 改动后整包 | **107 通过，0 失败，0 忽略**。库单元 33、分帧 10、RPC 13、SQL 36、stdio 1、工具 14。二进制单元和文档测试各 0 项 |
| SQL 集成测试 | 原有 11 + 14，本轮新增 11，已计入整包。51 个函数名称均有表驱动用例 |
| 构建 | `cargo build` 通过，库与 `sql_hardening` 均通过 `-D warnings` 编译 |

到限测试按 65,536 个 UTF-8 字节补齐。7,280 层嵌套查询和包含 3,448 个 `UNION ALL` 的查询均通过。最后追加缺少集合运算符的查询头并保持总长到限时，两档权限均拒绝。当前工具链未安装 rustfmt，未运行自动格式检查。

## 验收范围

词法检查无法验证完整 SQL 语法、识别任意自定义函数或推断触发器副作用。没有投影内容的裸 `SELECT` 保守拒绝。函数名紧接括号时，即使同名对象实际是带列清单的表或 CTE，也可能被拒绝。宿主仍需落实数据库权限、单语句、只读、超时与资源限制。

仅用假数据。未连接真实主机或数据库，未验收原生桌面和国产数据库实机，未跑全量浏览器回归。
