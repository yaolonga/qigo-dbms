# db-core 核心 SQL 处理加固第三轮

第三十四轮，分支 `parallel/core-sql-hardening3`，基线 `856a1a5`。仅改动 [SQL 处理](../../crates/db-core/src/sql.rs)、[新增集成测试](../../crates/db-core/tests/sql_hardening3.rs) 和本文。公开 API、依赖和执行路径不变。

[第一轮](core-sql-hardening.md) 已覆盖分页、按主键更新与名称分段引用。[第二轮](core-sql-hardening2.md) 已覆盖基础切分、引号、注释、BOM 和占位符。本轮沿用三个驱动的共用扫描器，补齐以下边界。

## 切分与计数

- PostgreSQL 的 `E'…'` 或 `e'…'` 后面若隔着含 CR 或 LF 的空白再接单引号，下一段沿用反斜杠转义。间隔可以含 `--` 行注释。仅有横向空白、Unicode 行分隔符、块注释、运算符或语句分隔符时不沿用。按段迭代，最后一段未闭合时两项接口都拒绝整份输入。
- PostgreSQL 美元标签中的全角空格和不换行空格参与精确匹配。例如 `$段　名$甲;$7$段　名$` 内的分号和 `$7` 都属于字符串。普通 ASCII 空格不能组成标签。
- SQLite 的 `:`、`@`、`$` 参数名可含非 ASCII 空格。例如 `:域::甲　乙(x;?7)` 整体计一次。切分时记录最后一个代码词元的末尾，只裁掉词元外的首尾空白，保留参数名末尾的非 ASCII 空格、语句附带的注释和内部换行。普通代码沿用既有 Unicode 空白规则。连续空段和纯注释段不会继承前一条的内容。
- SQLite 的 `?NNN` 一次跳过连续十进制数字。计数按出现次数，重复编号逐次计入，不解析编号数值，也不推算绑定槽位。

## 引用、控制字符和长输入

- 标识符和 DDL 字符串共用的引用函数按双写后的字节数预留容量，按引用符分段并包裹每段，保留首尾和相邻引用符之间的空段。旧 `Driver::quote` 只转义，受检名称仍遵守方言限长。测试交叉核对 0–7 个连续引用符、反斜杠、注释符和分号，另核对 MySQL 字符串和 PostgreSQL 转义字符串中 1–8 个反斜杠的奇偶边界。
- 遍历 C0、DEL 和 C1。普通代码中仅 U+0009–U+000D 和 U+0085 按空白处理，其余控制字符报错。SQLite 参数后缀内的控制字符全部拒绝。任意位置的 NUL 仍使整份输入失败。
- 超过 1 MiB 的样本覆盖稀疏引用符、多段转义字符串、含 256 个近似闭合符的美元字符串和 SQLite 长编号。后者含 65,539 次占位符。核对切片借用原文、分段计数之和、末尾未闭合和末尾 NUL。没有新增输入上限，调用方仍需按可用内存限制输入和返回的语句数。

## 离线验证

Cargo 与 rustc 1.101.0，使用项目已有缓存，单并发运行。测试和构建产物位于当前 worktree 的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening3
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test sql_hardening3 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 实跑结果 |
| --- | --- |
| 改动前整包 | 228 项通过，0 失败，0 忽略 |
| 旧实现复现 | 首批新增 6 项中 1 项通过、5 项失败。跨行转义发生错切或漏报未闭合，美元标签与 SQLite 参数发生错切或截短。修复后 6 项全部通过。 |
| 最终专项 | 16 项通过，0 失败，0 忽略，已计入整包 |
| 最终整包 | **244 项通过，0 失败，0 忽略**。单元 12、原有集成 205、新增集成 16、文档 11 |
| 构建与警告 | 离线构建通过，库、新增测试目标和无依赖文档均通过 `-D warnings` 检查 |

本机工具链缺少 rustfmt 和 Clippy，未安装或运行对应检查。仅用合成文本验证 Rust 词法接口，未执行 SQL。仍假定 MySQL 默认转义和 PostgreSQL 标准字符串模式，不解析存储程序、客户端指令或 `COPY` 数据段。未运行浏览器回归，原生桌面、真实主机和真实数据库均未验收。
