# db-core 核心 SQL 文本处理加固第五轮

第四十轮，分支 `parallel/core-sql-hardening5`，基线 `b1ee31c`。改动限于 [sql.rs](../../crates/db-core/src/sql.rs)、[新增集成测试](../../crates/db-core/tests/sql_hardening5.rs) 和本文。公开签名、依赖和执行路径不变。

## 切分与占位符计数

[第四轮](core-sql-hardening4.md) 已覆盖片段开头的 BOM、MySQL 问号右边界和 SQLite 连续冒号。本轮在 `Driver::split_statements` 与 `Driver::count_placeholders` 共用的扫描器中补了两处边界。

- **SQLite 语句中间的 BOM**　扫描到新词元开头的 U+FEFF 时，将它与后面的参数分开。例如 `SELECT 1 + \u{feff}$名(x;?1)`（这里用转义表示实际字符）含一个参数，括号内的分号不切句。旧实现可能把参数吞进普通名称，漏报无效后缀或把后缀里的单引号当成字符串开头。名称、参数和引号内的 U+FEFF 仍保留原义。切片只去掉整份输入开头的一个 BOM。
- **PostgreSQL 编号参数的右边界**　按 PostgreSQL 的 `param_junk` 规则检查连续 ASCII 数字后的首字符。若能开始普通未引用名称，如 `$1and`、`$002列` 或 `$1E'…'`，两个接口都返回固定错误“PostgreSQL 参数编号后不能紧接标识符”。普通代码沿用已有的 Unicode 空白规则。`$1::text`、`$1$2` 以及编号与美元引号相邻时仍逐个扫描。编号按出现次数计，不解析数值或推算绑定槽位。

SQLite 参数后缀扫描遇到首个右括号、ASCII 空白或控制字符就停止，仅右括号能正常结束后缀。反斜杠不能转义右括号。全局 NUL 检查仍优先，两个接口出错时都不返回部分结果，错误不附原文。

## 新增测试

- MySQL 用单引号、双引号和反引号包围用户变量名，核对双写、反斜杠和控制字符。比较 `--` 后接 ASCII 控制字符和非 ASCII 空白时问号的计数。
- PostgreSQL 检查参数与转义字符串之间的空白和注释、空标签与多字节美元标签连续出现、正文中的伪参数、未闭合标签，以及引号和未引用名称内部的 `$1a`。SQLite 检查相邻 BOM、根命名空间、参数名内部的 BOM 和含标点的后缀。
- 三组输入均超过 1 MiB。PostgreSQL 在 1,048,576 个前导零后接数字，再分别接美元引用或名称。SQLite 在单个参数后缀中重复 131,072 组内容，检查缺失右括号、正常闭合和开头的非法控制字符。MySQL 在一条 `#` 注释中重复 131,072 组含 CR、U+0085 和 U+2028 的内容，核对 LF 后恢复计数及末尾 NUL 拒绝。成功样例同时核对切片内容、借用地址、各片段与整份计数。

## 单并发离线验证

Cargo 和 rustc 均为 1.101.0。复用项目缓存，构建和临时产物放在当前工作树的 `target` 下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening5
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test sql_hardening5 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| db-core | 基线 | 本轮 |
| --- | ---: | ---: |
| 单元测试 | 12 | 12 |
| 原有集成测试 | 262 | 262 |
| 新增集成测试 | 0 | 16 |
| 文档测试 | 11 | 11 |
| **通过 / 失败 / 忽略** | **285 / 0 / 0** | **301 / 0 / 0** |

首批 5 项在旧实现上全部失败，其中 SQLite 样例应计 4 次，实际计 1 次。修复后 5 项通过，最终专项 16 项全部通过，已计入整包。离线构建通过，库、新增测试目标和无依赖文档的 `-D warnings` 检查均通过。当前工具链未安装 rustfmt 和 Clippy，未运行相应检查。

仅用合成 SQL 验证词法处理，未执行 SQL。部分样例只检查词元边界，不保证是可执行语句。输入大小与返回语句数仍由调用方限制。未运行浏览器回归，原生桌面、真实主机和真实数据库均未验收。

本地提交流程只指定上述三个文件，排除 `node_modules` 软链。沙箱中的 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128，未进入 `git commit`。改动保留在工作树，未重试、未推送。
