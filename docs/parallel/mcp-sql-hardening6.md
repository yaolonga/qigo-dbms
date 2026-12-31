# 第四十三轮 · MCP 危险 SQL 拦截加固（六）

分支 `parallel/mcp-sql-hardening6`，基线 `3b3f93f`。对照[第五轮记录](mcp-sql-hardening5.md)，本轮仅修改 [SQL 检查](../../crates/db-mcp/src/sql.rs)，新增 [run_query 集成测试](../../crates/db-mcp/tests/sql_hardening6.rs)和本文。参数、授权、审计和拒绝码保持不变，未增加依赖。

## 本轮边界

| 已授权输入 | 只读 | 读写 |
| --- | --- | --- |
| 顶层结束分号后跨注释还有语句或分号，即使首句含下列问题 | `multiple_statements` | 同左 |
| 查询中在显式别名、嵌套的 `VALUES`、`TABLE` 或已分组查询后直接拼接另一查询 | `unsupported_sql` | 同左 |
| 查询中有写入型 CTE、危险函数调用或自定义转义的函数调用 | `unsupported_sql` | 同左 |
| 直接写入的表达式、谓词、来源或 `RETURNING` 中含上述写入型 CTE、危险调用或拼接查询 | `read_only` | `unsupported_sql` |
| 直接更新、删除缺少外层过滤，目标或来源为空，或过滤缺少操作数 | `read_only` | `missing_where` |
| 整个过滤条件或完整析取分支为相同单引号字符串的等值比较，或 MySQL 的双竖线分支命中简单恒真规则 | `read_only` | `unsupported_sql` |

- **注释、字符串与分句**　普通注释和引号内的分号、集合连接符、写入关键字均不参与结构判断。新增样本确认原有多语句优先级和 CTE 检查有效，覆盖 `EXISTS` 谓词、行赋值及 `VALUES` 内的写入型 CTE。嵌套来源另检查同层拼接，保留合法集合运算、表别名列清单和标量子查询参数。
- **写入目标与过滤**　单独检查 PostgreSQL 的 `ONLY` 目标、`FROM` 和 `USING` 来源，拒绝空括号、只剩别名或 `CURRENT OF` 缺少游标名的写法。MySQL 的 `LOW_PRIORITY IGNORE` 和 SQLite 的冲突动作不能代替更新目标。拒绝以缺左操作数的 `IN`、`IS`、`LIKE`、`BETWEEN` 开始的分支，保留 SQLite 的 `like(pattern, value[, escape])` 函数形式。
- **恒等比较**　单引号字符串保留原始大小写和定界符，按字节判断相等。不会把 `'a'='A'`、引号标识符比较或字符串与整数比较视作恒真。MySQL 连续的 `||` 按逻辑或检查，PostgreSQL 和 SQLite 的拼接行为不变。仍跳过带额外 `AND` 限制的子表达式和子查询内部条件。
- **危险调用**　增加 PostgreSQL 大对象读取和描述符操作 `lo_get`、`lo_open`、`lo_close`、`loread`、`lo_lseek`、`lo_lseek64`。共 **130 个**不重复名称，另保留 `LAST_INSERT_ID` 的参数判断。三种驱动仍按完整调用名匹配，覆盖混合大小写、模式限定、各方言引号和跨注释括号。PostgreSQL 的 `U&"…"` 后接 `UESCAPE` 时，继续检查跨行拼接的转义字符串之后是否出现调用括号。普通转义列、同名字段、别名及带后缀的函数可通过。

## 单并发离线验证 · 2026-12-30

使用项目 Cargo 缓存，编译和临时产物位于本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --test sql_hardening6
cargo test -p db-mcp --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test sql_hardening6 --offline --locked -- -D warnings
```

| 验证 | 实测结果 |
| --- | --- |
| 恢复后改动前整包 | 220 通过，0 失败，0 忽略。中断前的运行未计入 |
| 原实现运行首批 13 项 | 2 通过，11 失败。通过的是 CTE 写入和多语句优先级 |
| 首批修复后追加 2 项 | 单独运行时 2 项均失败，复现 PostgreSQL 和 SQLite 缺少写入目标仍放行 |
| 最终定向测试 | `sql_hardening6` 15 通过，0 失败，0 忽略 |
| 最终整包 | **235 通过，0 失败，0 忽略**。库单元 38、分帧 35、RPC 13、SQL 93、stdio 1、工具 55。二进制单元和文档测试各 0 项 |
| 构建与警告 | 包构建通过，库和新增集成测试目标均通过 `-D warnings` 编译。工具链未安装 rustfmt，未运行自动格式检查 |

SQL 集成测试的 93 项含原有 78 项和本轮 15 项。测试通过 `Server::serve` 握手，使用内存假执行器，核对批准的连接快照、权限、SQL 原文、响应和审计字段。拒绝时零次执行、一次拒绝审计。放行时执行一次，依次记录 `executing`、`ok`。恰好 65,536 字节的样本覆盖 32,742 层括号后只有注释的拼接、32,745 层括号后的合法集合连接，以及两个各含 32,755 字节内容的字符串仅末字母大小写不同或完全相同的比较。

## 验收边界

检查不求值，也不推断排序规则。既有测试中 `WHERE 2 > 1` 仍可进入假执行器。MySQL 启用 `PIPES_AS_CONCAT` 时，按逻辑或检查双竖线可能误拒合法拼接。危险函数同名表或 CTE 带列清单、普通函数用自定义转义时也可能误拒。真实接入仍需数据库侧最小权限、只读、单语句、超时和资源限制。

只用假数据，未连接主机或数据库。原生桌面、Windows 真机、真实主机、真实数据库均未验收，未运行全量浏览器回归。

## 本地提交状态

仅对文首三个文件尝试一次本地提交流程，排除 `node_modules` 软链。沙箱中的 Git 元数据只读，`git add` 无法创建工作树的 `index.lock`，退出码 128。后续 `git commit` 未执行。三份改动保留在工作区，未重试、未推送。
