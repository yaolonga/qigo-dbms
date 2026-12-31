# db-core 核心 SQL 文本处理加固第六轮

第四十三轮，分支 `parallel/core-sql-hardening6`，基线 `3b3f93f`。本轮只改 [SQL 扫描器](../../crates/db-core/src/sql.rs)，新增[集成测试](../../crates/db-core/tests/sql_hardening6.rs)和本文。公开接口、依赖和执行路径不变。

## PostgreSQL 数字与美元符号的边界

[第五轮](core-sql-hardening5.md) 已处理 SQLite 句中 BOM 和 PostgreSQL 参数编号的右边界。本轮补齐美元符号左侧紧接数字字面量的场景。

旧扫描器逐个跳过数字，遇到 `1e2$1` 时会把 `e2$1` 一起读成名称。类似的输入也可能漏报未闭合的美元引号，或误把引号内的分号和参数当作普通代码。`Driver::split_statements` 和 `Driver::count_placeholders` 现在共用 PostgreSQL 数字扫描逻辑，识别十进制小数、带可选正负号的指数、二进制、八进制、十六进制及数字分隔下划线。只移动借用切片的起点，不转换数值。

| 合成片段 | 两项接口的词法结果 |
| --- | --- |
| `1e2$1`、`0xCA_FE$2`、`1_000$3` | 每段各计一个参数 |
| `0xEE$段9$;$8junk$段9$$1` | 只计末尾的 `$1`，正文中的分号不切句 |
| `列1_0$2`、`"1e2""$5"` | 名称中的美元符号不引入参数 |
| `8_000$02列`、`$1_000`、`$1e2` | 均报“PostgreSQL 参数编号后不能紧接标识符”，参数编号仍只接受连续 ASCII 数字 |

## 新增边界验证

- 同一组空标签、汉字标签和组合字符标签在三种驱动下分别切分。以 `SELECT $$; SELECT ?, '$2;?', $1, ?; SELECT $$, ?` 为例，PostgreSQL 返回 1 段、0 个参数，MySQL 返回 3 段、3 个参数，SQLite 返回 3 段、6 个参数。
- PostgreSQL 检查美元引号后紧接转义字符串、编号参数和双写双引号的名称。U+0085 在普通代码中是空白，不能进入美元标签。U+00A0、U+2028 和全角空格可以进入标签。另查数字后紧接非法控制字符、未闭合引用以及 NUL 优先报错。
- MySQL 检查问号紧贴单、双引号字符串两端，字符串内含反斜杠、多字节字符、双写引号和可执行注释的起始符。SQLite 检查编号参数、带后缀的命名参数和方括号、反引号标识符连续出现时的边界。
- 三组输入均超过 1 MiB。PostgreSQL 指数重复 262,144 组 `_123`，MySQL 反引号内重复 131,072 组含双写反引号和控制字符的文本，SQLite 命名参数重复 131,072 组 `::甲$乙`。成功时核对切片内容和借用地址、分段与整份计数，失败时核对两个接口的固定错误。

## 单并发离线验证

Cargo 和 rustc 均为 1.101.0。复用项目离线缓存，编译及临时产物放在当前工作树的 `target` 下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening6
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test sql_hardening6 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| db-core | 基线 | 本轮 |
| --- | ---: | ---: |
| 单元测试 | 12 | 12 |
| 原有集成测试 | 288 | 288 |
| 新增集成测试 | 0 | 16 |
| 文档测试 | 11 | 11 |
| **通过 / 失败 / 忽略** | **311 / 0 / 0** | **327 / 0 / 0** |

首批 5 项在旧实现上全部失败，其中含下划线与进制前缀的样例应计 5 次，实际为 0 次。修复后 5 项通过。扩展至 12 项时，1 项误把 U+0085 当作美元标签字符，预期 1 段，实际 2 段。按既有控制字符规则拆开验证后，最终专项 16 项全部通过，已计入整包。离线构建通过，库、专项测试目标和无依赖文档均通过 `-D warnings` 检查。工具链缺少 rustfmt 和 Clippy，未运行对应检查。

仅使用合成 SQL 测试词法接口，未执行 SQL。相邻词元样例不保证语法有效，未校验数字范围、服务端版本或绑定槽位。输入大小及语句数量仍由调用方限制。未运行浏览器回归，原生桌面、Windows 真机、真实主机和真实数据库均未验收。

本地提交只指定上述三个文件，排除 `node_modules` 软链。沙箱内 Git 工作树元数据只读，`git add` 无法创建 `index.lock`，退出码 128，未进入 `git commit`。三处改动留在工作树，未重试、未推送。
