# 第二十六轮 · db-io 的 SQL 导入导出加固

本轮从 `parallel/sql-io-hardening` 的 `23ee505` 开始，核对了[原 SQL 说明](sql-io.md)、[注册表](../../crates/db-io/src/lib.rs)、[SQL 策略](../../crates/db-io/src/sql.rs)和[原有 23 项集成测试](../../crates/db-io/tests/sql.rs)。新增 [21 项集成测试](../../crates/db-io/tests/sql_hardening.rs)和 1 项库文档测试。沿用标准库和现有接口。

## 脚本和字面量

`Registry::default()` 按 `Sql::Standard` 每行导出一条 INSERT。SQL 导入仍须显式注册，未注册时返回 `Unsupported`，保持输入未读。只解析同一目标和列序的 `INSERT INTO [schema.]table [(columns)] VALUES (...), (...)`，不执行脚本。省略列清单时按首行推断 `column1` 等位置名，不能与显式列清单混用。语句间用分号分隔，最后一个分号可省。

四种方言都将标识符分段引用，双写嵌入的定界符。文本使用单引号，内部单引号双写。导入和导出均拒绝 NUL。两个方向应选同一方言。

| 方言 | 标识符 | 文本与换行 |
| --- | --- | --- |
| `Standard` | 双引号 | 保留反斜杠和实际换行。 |
| `Sqlite` | 双引号 | 保留反斜杠。导出用 `char(13)`、`char(10)` 与字符串拼接表示 CR、LF。换行极多时需留意 SQLite 的表达式深度限制。 |
| `Postgres` | 双引号 | 普通字符串按标准字符串读取。含反斜杠的文本导出为 `E'…'`，双写反斜杠。 |
| `Mysql` | 反引号 | 使用默认反斜杠转义，需要关闭 `NO_BACKSLASH_ESCAPES`。反斜杠双写，CR、LF、TAB、退格、Ctrl-Z 分别写成 `\r`、`\n`、`\t`、`\b`、`\Z`。 |

- `None` 对应裸 `NULL`，与 `''`、`'NULL'` 分开。未指定类型时所有非空值均按文本写出。Unicode 原文保留，不做归一化。
- `SqlType::Number` 复用 JSON 数字语法，直接保留 `-0.000E+000`、大整数和指数等拼写。拒绝前导加号、前导零、非有限值和表达式。需要前导零时用文本。
- `SqlType::Boolean` 接受 `1/0`、`t/f`、`true/false`，字母忽略大小写，导出为 `TRUE/FALSE`。导入裸布尔值统一返回 `true/false` 文本。要保留大小写可用带引号的文本。裸 `1`、`0` 按数字读取。

## 控制长语句

直接注册 `Sql` 延续原有大小约定。处理外部输入时可用 `Sql::with_import_limits(最大列数, 每条语句最大字节数)`。下例把导入限制为 2 列、每条 1,024 字节，导出仍按行数分批。

```rust
use db_io::{ExportOptions, Registry, Sql, SqlOptions, SqlType};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Postgres.with_import_limits(2, 1024));
    registry.register_exporter("sql", Sql::Postgres.batched(2)?);
    let columns = ["数值".into(), "备注".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions {
        types: &[SqlType::Number, SqlType::Text],
        ..SqlOptions::new("demo")
    });
    let rows = [
        [Some("-0.010E+005".into()), Some("引'号\\路径\r\n🙂".into())],
        [None, Some("NULL".into())],
    ];
    let mut script = Vec::new();
    registry.export("sql", &options, &rows, &mut script)?;
    let mut decoded = Vec::new();
    let report = registry.import("sql", &mut script.as_slice(), None, |_, row| {
        decoded.push(row);
        Ok(())
    })?;
    assert_eq!(report.columns, columns);
    assert_eq!(decoded, rows);
    Ok(())
}
```

- 两个上限均含边界。显式列名和推断列数都要检查。每条语句从 `INSERT` 的首字节计到分号（含），省略分号时计至文件末尾。按实际编码后的 UTF-8 字节计入引号、转义、多行文本、语句内空白和注释。开头的 BOM、语句前的空白和注释不计入。每条语句独立计数，超限字节留在输入中。零额度仍允许空文件和纯注释。
- 导入保留表头和当前元组，按缓冲区分段读取长字符串、标识符和数字。语句限额不能替代文件总量或进程内存限制。已有多行 INSERT 可超过 1,000 行。`batched(n)` 的 1–1,000 行上限只约束生成批次。
- 导出先验证整行，再以每块最多 8,192 字节写出。直接调用 `write_row` 也会检查行宽和类型个数。错误单元格不会写入当前行或该行前面的批次分隔符。写入器中途报错时，已写字节可能只构成部分语句，调用方负责刷新和清理失败文件。

## 注释、截断和失败处理

- 支持开头一个 UTF-8 BOM、`--` 行注释、非嵌套块注释及 MySQL 的 `#` 行注释。MySQL 的 `--` 后必须有空白，文件末尾单独的 `--` 也会报错。四种方言都拒绝 `/*! … */` 和 `/*M! … */` 可执行注释，字符串中的同样文本会保留。
- 缺少必要的关键字字节、右括号、闭合引号、转义字符或块注释结尾时返回 `InvalidData`。不完整的 BOM、非法 UTF-8 和截断数字也会报错。读取必要字节遇到文件末尾、引号或块注释未闭合及超限等错误附带从 1 起算的物理字节位置，计入起始 BOM。底层读取器返回的 `UnexpectedEof` 保留原错误。
- 完整校验请传 `None`。`Some(0)` 只读到首个 `VALUES`，无法推断列时返回空列。达到正数行数上限或回调中止时停在当前元组的右括号后，后缀未读。完整元组交付后再读分隔符，后续错误不会撤回已交付行。若文件刚好在合法的末元组后结束，语法上无法判断是否缺少后续语句。

## 离线验证 · 2026-12-30

使用 Rust 1.101.0、主线离线缓存和本 worktree 的 `target`，构建和测试均为单并发。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test sql_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --edition=2021 -D warnings --test docs/parallel/sql-io-hardening.md \
  --extern db_io="$CARGO_TARGET_DIR/debug/libdb_io.rlib" --test-args=--test-threads=1
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前 | `db-io` 共 220 项通过，0 失败，0 忽略。另将首批 5 项新增测试运行在旧实现上，5 项均复现预期差异。 |
| 改动后 | **242 项通过，0 失败，0 忽略**。20 单元、35 CSV、42 JSON、44 SQL（原 23、新增 21）、10 流式、24 结构、41 xlsx、18 XML、8 文档。 |
| 长语句 | 四种方言各往返超过 1 MiB 的单个文本值和含 81,930 位小数的数字。单条标准 INSERT 导入 32,769 行。最后一个元组或块注释截断时，前 32,768 行已回调，随后返回 `InvalidData`。 |
| 消费边界 | 对第二元组和第二条语句逐字节截断，对含注释、Unicode 和转义的样本逐字节缩减语句额度。核对首次超限字节、列数边界、已交付行和未读后缀。另测短写、输出中断、回调中止和 BOM 探测时的读取失败。 |
| 构建 | 离线开发构建、库和新增集成测试的 `-D warnings` 编译、无依赖文档构建均通过。另用 `rustdoc --test` 运行本文示例，1 项通过，单独计数。 |

独立抽查使用 Node.js 22.14.0 的 `JSON.parse` 判断字符集 `019.-+eE` 内长度 0 至 5 的全部 37,449 个候选串。临时 Rust 程序链接本次构建的 `db_io`，四种方言的数字导入和类型化导出各接受 1,521 个、拒绝 35,928 个，与 Node 判断一致。逐一核对合法数字拼写、无效数字零回调和零输出。此抽查不计入 Cargo 项数。

仅用合成数据。当前工具链未安装 rustfmt，未执行自动格式检查。未安装系统包，未运行全量浏览器回归。原生桌面、真实主机和真实数据库均未验收。
