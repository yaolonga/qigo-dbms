# db-core 核心 SQL 文本处理加固第四轮

第三十七轮，分支 `parallel/core-sql-hardening4`，基线 `e75a813`。改动限于 [sql.rs](../../crates/db-core/src/sql.rs)、[集成测试](../../crates/db-core/tests/sql_hardening4.rs) 和本文。公开签名、依赖与执行路径不变。

[第一轮](core-sql-hardening.md) 已覆盖主键更新、分页和分段引用，[第二轮](core-sql-hardening2.md) 已覆盖基础切分、占位符和引号，[第三轮](core-sql-hardening3.md) 已覆盖跨行转义、标签内空格、SQLite 参数后缀和长编号。本轮只补以下词法边界。

## 切分与计数

- **片段开头的 BOM**　旧实现会将分号后的 U+FEFF 和紧邻的 `$1`、美元标签或 `E` 并入普通名称。对返回的片段单独计数时，开头的 BOM 又会被去掉，导致两次结果不同。现在只从整份输入开头去掉一个 BOM。各段首个代码词元之前的其他 BOM 保留在原文切片中，扫描时与后面的词元分开。仅有 BOM、空白或注释的段略去。名称中间、字符串和美元标签内的 U+FEFF 仍保留原义。
- **MySQL**　按预处理语句的右侧边界识别 `?`。紧接普通名称字符时不计数，包含字母、数字、下划线、美元符和扫描器接受的非 ASCII 名称字符。空白沿用现有 Unicode 规则。例子 `SELECT ?0, ?12, ?, ??` 在 MySQL 下计 3 次，在 SQLite 下计 5 次。
- **SQLite**　独立的 `::` 不会从第二个冒号引入命名参数。连续冒号按对处理，奇数个可留下一个参数前缀。`$::域::键(x;?1)`、`@::名(x;?1)` 和 `:::名(x;?1)` 均整体计一次。缺少名称时不吞掉括号中的词元。这里只验证词法切分，不能据此推断某个表达式能在 SQLite 中执行。

## 其他新增覆盖

- MySQL 的 `_utf8mb4`、`N` 字符串及反引号，PostgreSQL 的 `U&` 引用、`UESCAPE` 和带 BOM 的跨行转义，SQLite 方括号、反引号和普通字符串。检查引号内部的分号与参数标记不外泄。
- PostgreSQL 美元标签逐字匹配，区分预组字符与组合序列、零宽连接符和全角数字。近似标签末尾的美元符也可以是实际闭合符的起点。另检查紧邻引用的编号参数、正文内控制字符与 NUL，以及占位符后普通代码中的非法控制字符。
- MySQL 字符串重复 131,072 组多字节转义与双写引号。SQLite 用 1 MiB 的连续冒号构造奇偶长度和根命名空间。PostgreSQL 用 65,537 个非空片段逐一核对借用地址与内容，整段计数为 65,537。三种输入均超过 1 MiB，尾部未闭合时切分与计数均返回错误，不交付部分结果。

## 离线验证

Cargo 和 rustc 1.101.0。复用项目已有依赖缓存，单并发运行，构建及临时产物位于当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening4
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test sql_hardening4 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 实跑结果 |
| --- | --- |
| 旧实现复现 | 首批新增 6 项全部失败。含 BOM 的样本整段计 0 次，分段合计 2 次。MySQL、SQLite 样本分别多计 1 次、2 次。修复后 6 项全部通过。 |
| 长输入测试校正 | 初跑 15 项通过、1 项失败。测试误把整份输入起始 BOM 算进首个切片，按原规则修正首段文本和地址预期。 |
| 最终专项 | 16 项通过、0 失败、0 忽略，已计入整包。 |
| 最终整包 | **271 项通过、0 失败、0 忽略**。单元 12、原有集成 232、新增集成 16、文档 11。 |
| 构建与警告 | 离线构建通过，库、新增集成测试和无依赖文档均通过 `-D warnings` 检查。 |

中断前的整包运行没有完整结果，未计入。工具链缺少 rustfmt 和 Clippy，未安装或运行相应检查。仅用合成 SQL 验证文本接口，未执行 SQL。扫描器仍按出现次数计数，不校验绑定槽位或编号范围。调用方需限制输入大小和返回语句数。未运行浏览器回归，原生桌面、Windows 真机、真实主机和真实数据库均未验收。
