# db-io 的 SQL 脚本导入导出

在 `parallel/sql-io` 分支的 `661c2f0` 上核对了 [注册表和 trait](../../crates/db-io/src/lib.rs)、[SQL 策略](../../crates/db-io/src/sql.rs) 和原有测试。原来只有 `Sql::Standard` 与 `Sql::Sqlite` 两种导出策略，每行一条 INSERT，空表零字节，没有批量参数。默认注册表仍用 `Sql::Standard` 导出，未注册的 SQL 导入会返回 `Unsupported`，输入保持未读。

## 使用方式

显式注册同一方言的导入器和导出器即可往返。只需启用标准 SQL 导入时，调用 `registry.register_importer("sql", Sql::Standard)` 即可。沿用 `Exporter`、`Importer`、`ImportSink` 和原有 `SqlOptions` 字段，未增加依赖。

```rust
use db_io::{ExportOptions, Registry, Sql, SqlOptions, SqlType};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Postgres);
    registry.register_exporter("sql", Sql::Postgres.batched(2)?);

    let columns = ["select".into(), "备注".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions {
        schema: "demo",
        table: "logs",
        types: &[SqlType::Number, SqlType::Text],
    });
    let rows = [[Some("1".into()), Some("O'Brien\\路径".into())], [Some("2".into()), None]];
    let mut script = Vec::new();
    assert_eq!(registry.export("sql", &options, &rows, &mut script)?, 2);

    let mut decoded = Vec::new();
    let report = registry.import("sql", &mut script.as_slice(), None, |_, row| {
        decoded.push(row);
        Ok(())
    })?;
    assert_eq!(report.columns, columns);
    assert_eq!(decoded, rows);
    print!("{}", String::from_utf8(script).unwrap());
    Ok(())
}
```

上述示例生成的脚本为

```sql
-- SQL INSERT
INSERT INTO "demo"."logs" ("select", "备注") VALUES (1, E'O''Brien\\路径'),
(2, NULL);
```

## 方言与值

所有方言都给模式名、表名和每个列名单独加引号，双写嵌入的标识符引号，保留字也按此处理。文本用单引号包裹，内部单引号双写。导入和导出都拒绝 NUL。方言需由调用方选择，不能从文件扩展名判断。

| 策略 | 标识符 | 反斜杠与换行 |
| --- | --- | --- |
| `Sql::Standard` | 双引号 | 按标准字符串处理，保留反斜杠和实际换行。 |
| `Sql::Sqlite` | 双引号 | 反斜杠原样保留。将 CR、LF 写为 `char(13)`、`char(10)` 与字符串的拼接，避免逐行加载时 CRLF 被改写。换行极多时需考虑 SQLite 表达式深度限制。 |
| `Sql::Postgres` | 双引号 | 含反斜杠时使用 `E'…'` 并双写反斜杠。读取普通字符串时按标准字符串语义处理。 |
| `Sql::Mysql` | 反引号 | 使用 MySQL 默认反斜杠转义，要求关闭 `NO_BACKSLASH_ESCAPES`。反斜杠双写，CR、LF、TAB、退格和 Ctrl-Z 分别写为 `\r`、`\n`、`\t`、`\b`、`\Z`。 |

- 导出必须指定目标表和至少一个列名。模式可省略。拒绝空白名称及重复目标列，避免同一列被赋值两次。重名查询结果需先映射到唯一的目标列。判重参照 [db-core 的 DDL 策略](../../crates/db-core/src/ddl.rs)，MySQL 用 Unicode 小写，SQLite 用 ASCII 小写，标准和 PostgreSQL 按原名比较。PostgreSQL 导入时先将未加引号的名称转为 ASCII 小写。沿用原有 SQL 导出的约定，带点的名称仍作为一个带引号的整体。
- `None` 对应 SQL `NULL`。空串、`'NULL'`、前导零和日期时间均可作为 `Text` 保留，时间精度和时区不做转换。未指定 `types` 时所有非空值都按文本写出。指定类型时每列一项。
- `Number` 沿用 JSON 数字语法，直接保留十进制字面量，不经浮点转换。拒绝前导加号、前导零、非有限值和表达式。实际精度与范围取决于目标列。`Boolean` 接受 `1/0`、`t/f` 和 `true/false`，字母忽略大小写，写成 `TRUE/FALSE`，导入规范化为 `true/false` 文本。原始布尔拼写需保留时用 `Text`。
- `db_io::structure` 的列和索引记录也能按行往返，索引定义始终是文本。此接口不重建原表、不执行 SQL。

## 批量与导入边界

- `batched(n)` 每条 INSERT 最多写 `n` 行。新增的生成上限 `Sql::MAX_BATCH_SIZE` 为 **1,000**，零或超限返回 `InvalidInput`。该值限制行数，不能保证符合各数据库的报文或字节上限。逐行验证并写出，不缓存整批。批量文件以 `-- SQL INSERT` 开头，空表只有一行 `-- SQL INSERT;` 注释。`ExportOptions.limit = Some(0)` 不拉取数据。
- 导入支持 UTF-8、起始 BOM、空白、`--` 行注释、非嵌套块注释和 MySQL 的 `#` 行注释。MySQL 的 `--` 后要有空白。拒绝 `/*! … */` 可执行注释。空文件或纯注释返回零行、空列清单，无法从零条 INSERT 还原表头。
- 只解析 `INSERT INTO [schema.]table [(columns)] VALUES (...), (...)`。多条语句用分号分隔，末尾分号可省。首条语句确定目标与列序，后续必须一致。省略列清单时按首行宽度生成 `column1`、`column2` 等位置名。禁止混用显式和推断列清单。
- 只接受单引号文本、支持的转义、NULL、布尔、数字和上述 SQLite 换行拼接。语句损坏、引号或注释未闭合、列数不符、混入其他语句、函数、子查询或额外子句均报 `InvalidData`。解析器只检查这个子集，不校验数据库对象是否存在或服务器类型约束。
- 导入按元组计数，外部脚本单条可超过 1,000 行。`Some(0)` 读到首个 `VALUES`，有显式列名时返回列名，否则返回空列。达到正数上限或回调中止后，停在已交付元组的右括号之后，后缀保持未读。完整校验需用 `None`。内存主要用于表头和当前行，未限制单字段字节数。
- 读写及回调错误立即返回。后续错误不会撤回已交付的行。调用方负责写入事务、回滚和丢弃失败的部分输出。

## 离线验证 · 2026-12-30

使用 Rust 1.101.0、主线只读 Cargo 缓存和本 worktree 的 `target`，串行执行。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test sql --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

| 项目 | 实测结果 |
| --- | --- |
| 改动前 | **73 通过，0 失败，0 忽略**。20 单元、10 流式、23 xlsx、18 XML、2 文档。 |
| 改动后 | **97 通过，0 失败，0 忽略**。20 单元、23 SQL 集成、10 流式、23 xlsx、18 XML、3 文档。 |
| [SQL 集成](../../crates/db-io/tests/sql.rs) | 23 项覆盖四种方言往返、重名与保留字、数值和时间文本、结构记录、空表、批次与总行数、单字节缓冲、逐字节截断、非法 UTF-8、损坏语句、未读后缀、回调及输入输出错误。 |
| 构建 | 开发构建、库和 SQL 集成测试的 `-D warnings` 编译、无依赖文档构建均通过。当前工具链未安装 rustfmt。 |
| 独立抽查 | Rust 实际导出，Node.js 22.14.0 内置 `node:sqlite`（实验性，SQLite 3.47.2）在 `:memory:` 逐值核对。标准脚本 220,258 字节，SQLite 脚本 288,292 字节，各 3 条 INSERT、2,001 行 × 5 列。大于 2⁵³ 的整数、CRLF、引号、反斜杠、布尔、时间、NULL、空串与文本 NULL 全部匹配。此抽查不计入 Cargo 项数。 |

仅使用合成数据。**国产数据库实机、真实主机和真实数据库均未验收**，MySQL 与 PostgreSQL 仅验证脚本文本和库内往返。未接入 UI 或 IPC，未验收原生桌面，未运行全量浏览器回归。
