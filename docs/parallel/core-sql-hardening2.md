# db-core 核心 SQL 处理加固第二轮

第三十一轮，分支 `parallel/core-sql-hardening2`，基线 `1d54ca9`。改动限于 [sql.rs](../../crates/db-core/src/sql.rs)、[集成测试](../../crates/db-core/tests/sql_hardening2.rs) 和本文。

[上一轮](core-sql-hardening.md) 已覆盖主键校验、更新参数次序、标识符分段引用和九种方言分页。[方言加固](dialect-hardening.md) 已覆盖名称限长、空白和零宽字符。本轮保留现有接口和校验规则，给三个现有 `Driver` 增加两个独立的词法处理方法。未修改依赖、驱动或执行路径。

## 切分与计数

- `split_statements(&str) -> Result<Vec<&str>>` 返回借用输入的片段。忽略开头一个 BOM，在引号和注释外按 ASCII 分号切分，去掉首尾空白和分隔符。保留语句附带的注释和内部换行，略过空段和纯注释段。末句可无分号。空串字面量 `''` 仍算内容。
- `count_placeholders(&str) -> Result<usize>` 共用同一套扫描规则，无需收集语句。按整个输入中占位符的出现次数计数。例如 `SELECT ';$9', $1, $1; SELECT $$;$$` 在 PostgreSQL 下有两条语句，两个占位符都指向第一项参数。计数不能用来推断需要的绑定槽位数，也不校验编号范围。

| 驱动 | 占位符 | 主要词法边界 |
| --- | --- | --- |
| MySQL | `?` | 单、双引号内识别反斜杠转义，反引号内只双写。支持 `#` 行注释，区分 `1--2` 和 `-- ` 注释。拒绝可执行注释。 |
| PostgreSQL | `$` 加十进制数字 | 普通字符串按标准模式，`E'…'` 识别反斜杠。支持 `$$…$$`、区分大小写的 `$tag$…$tag$`、嵌套块注释。忽略 JSON 运算符 `?` 和普通标识符内部的 `$1`。 |
| SQLite | `?`、`?NNN`、`:名`、`@名`、`$名` | 支持双引号、反引号、方括号和命名参数后缀。`$scope::key(x;?1)` 整体计一次。 |

三种驱动均跳过字符串和引用标识符内的分号及占位符，支持双写引号、行注释和块注释。任意位置含 NUL、普通代码中含非空白控制字符、引号或块注释未闭合、SQLite 参数后缀无效时，两种方法均返回错误，不交付部分结果，错误不附输入原文。

标识符和 DDL 字面量共用的双写逻辑改为直接追加到输出字符串。旧 `Driver::quote` 和 `qualified` 仍只转义。集成测试将相邻引号、组合字符和占位符放入名称，核对受检名称拒绝控制字符，更新值和主键值保持原样绑定。另将建表默认值、更新语句和目录查询模板交给扫描器核对。

适用范围为普通 SQL 文本。假定 MySQL 默认引号及反斜杠模式和 PostgreSQL 标准字符串模式。未解析客户端 `DELIMITER`、存储程序或触发器的语句块、`COPY` 数据段等，也未接入 MCP 策略。调用方仍需使用驱动参数绑定和独立的执行权限校验。

## 离线验证

Cargo 与 rustc 1.101.0。使用项目已有依赖缓存，构建和临时产物在本 worktree 的 `target` 下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening2
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test sql_hardening2 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 实跑结果 |
| --- | --- |
| 改动前整包 | 197 项通过，0 失败，0 忽略 |
| 专项复现 | 初版对 SQLite 的 `$scope::key(x;?1)` 错切，预期 2 条得到 3 条，17 项通过、1 项失败。修复后 18 项全部通过。 |
| 最终整包 | **216 项通过，0 失败，0 忽略**。单元 12、原有集成 177、新增集成 18、文档 9（含新增示例 1）。专项已计入整包。 |
| 构建和警告 | 离线构建通过，库、新增集成测试目标和无依赖文档均通过 `-D warnings` 检查。 |

当前工具链缺少 rustfmt 和 Clippy，未安装或运行。仅用合成数据核对 Rust 接口、SQL 文本与绑定值，未执行生成的 SQL。未运行浏览器回归，原生桌面、真实主机及真实数据库均未验收。
