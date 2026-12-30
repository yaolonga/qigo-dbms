# db-io 多格式导入导出

基于 `parallel/db-io` 的 `9e082ca` 开发。`crates/db-io` 只使用 Rust 标准库，独立清单含空 `[workspace]`。本次未改根工作区、`db-core`、前端或 IPC。

## 接口与流式边界

核对了 `crates/db-core/src/lib.rs`。`db_core::Cell` 是 `Option<String>`，`Grid.columns` 是 `Vec<String>`，`Grid.rows` 是 `Vec<Vec<Cell>>`。`db-io` 使用相同的类型别名，`Row = Vec<Cell>`。可以直接借用 `Grid` 的列和行。离线索引缺少 `serde`、`serde_json`，此次未链接依赖它们的 `db-core`。

`Registry::default()` 注册内置策略。格式键忽略首尾空白、前导点和 ASCII 大小写。`register_importer` 与 `register_exporter` 分别新增或替换单个方向的实现，也可从 `Registry::empty()` 开始。自定义 `Exporter` 实现 `write_row` 和可选的 `begin`、`finish`。自定义 `Importer` 通过 `ImportSink` 设置列、检查上限并逐行提交。

```rust
use db_io::{ExportOptions, Registry, SqlOptions, SqlType};

let registry = Registry::default();
let columns = vec!["id".into(), "enabled".into(), "label".into()];
let mut options = ExportOptions::new(&columns);
options.limit = Some(1000);
options.sql = Some(SqlOptions {
    schema: "",
    table: "items",
    types: &[SqlType::Number, SqlType::Boolean, SqlType::Text],
});
let rows = [[Some("42".into()), Some("true".into()), None]];
let mut script = Vec::new();
let written = registry.export("sql", &options, &rows, &mut script)?;
assert_eq!(written, 1);

let mut input = &b"id,label\r\n42,\"\"\r\n"[..];
let report = registry.import("csv", &mut input, Some(1000), |names, row| {
    assert_eq!(names, ["id", "label"]);
    assert_eq!(row, [Some("42".into()), Some(String::new())]);
    Ok(())
})?;
assert_eq!(report.rows, 1);
```

- `export` 接受借用行或按需产生行的迭代器和 `Write`。`try_export` 接受元素为 `io::Result<R>` 的迭代器。两者都校验列数，返回写出的数据行数。对现有结果可传 `&ExportOptions::new(&grid.columns)` 与 `&grid.rows`。只能导出调用方提供的数据，无法补回已截断的结果。
- `import` 接受 `BufRead` 和可失败回调，回调依次收到列名切片和当前行的所有权。返回的 `ImportReport` 含列名和已处理行数。内存主要取决于表头和单条逻辑记录的大小。行数上限不限制单元格字节数。
- `None` 表示不限行。`Some(n)` 只计算数据行，到上限立即停止，剩余输入不再校验。零上限导出空表，导入只读显式表头。JSON 对象数组在零上限下没有可推断的列。需要验证整个文件时用 `None`。
- 读取、写入、行来源或回调报错会中止处理。此前的回调和写出的字节不会自动撤销。调用方负责事务、丢弃失败的输出，以及在使用缓冲写入时检查 `flush`。面向桌面端时，在后台任务中执行同步 I/O。

## 格式约定

| 格式 | 导出 | 导入 | 约定 |
| --- | --- | --- | --- |
| CSV | 支持 | 支持 | UTF-8，首条记录为表头，逗号分隔，导出用 CRLF。所有非 NULL 文本加双引号，内部双引号写两次。裸空字段为 NULL，`""` 为空字符串。 |
| JSON | 支持 | 支持 | 导出位置数组 `{"columns":["x","x"],"rows":[["001",null]]}`，保留重名列、列序和空表表头。也接受对象数组作为输入。 |
| SQL | INSERT | 不支持 | 每行一条，空表为零条。要求目标表和非空、无重名的列。不会执行脚本。 |
| XML | 支持 | 不支持 | UTF-8 XML 1.0，`table/columns/column` 和 `table/rows/row/cell` 按位置对应。空表保留列。 |
| xlsx | 占位 | 占位 | 离线查询未找到 `rust_xlsxwriter`、`xlsxwriter`、`calamine`、`umya-spreadsheet`。`Xlsx` 两个方向均返回 `ErrorKind::Unsupported`，不读输入、不写内容。 |

CSV 和 JSON 允许起始 UTF-8 BOM。CSV 接受 CRLF、LF、CR、带引号的多行字段、末尾空字段和无换行的末条记录。空文件表示零列零行，单列空白记录按一个 NULL 处理。拒绝零列数据行、行宽不一致、引号未闭合或引号外多余字符。文本保留空白，`NULL`、`\N`、数字和布尔外观均按原文处理。考虑数据库往返，导出不插入防公式前缀。将不可信 CSV 交给电子表格软件时应按文本导入。其他工具可能合并裸空字段与带引号的空字符串。

JSON 位置格式要求 `columns` 在 `rows` 之前且只含这两个成员。对象数组如 `[{"id":1,"ok":true},{"ok":null,"id":2}]`，以首条键序为准，后续行可换序，拒绝重键、缺键、多键和嵌套单元格。支持标准转义和 Unicode 代理对。`null` 映射为 `None`，字符串解码为文本，原生布尔与数字保留词法文本，不经浮点转换。导出 `Some` 一律为 JSON 字符串。源 JSON 的数字和字符串类型在进入 `Cell` 后无法区分。

SQL 默认 `Sql::Standard`。模式名、表名和各列分别用双引号包裹并加倍内部双引号。文本使用单引号且内部单引号加倍，拒绝 NUL。要求目标支持标准字符串语义，反斜杠按字面处理，未适配 MySQL 默认转义模式。`None` 始终为 SQL `NULL`。`SqlOptions::new` 默认所有列是文本，可按位置为每列指定类型。`Number` 只接受 JSON 数字语法，拒绝前导零、非有限值和表达式。`Boolean` 接受大小写不敏感的 `true/false`、`t/f` 或 `1/0`，输出 `TRUE/FALSE`。

SQLite 命令行逐行读取脚本会将原始 CRLF 规整为 LF。可用 `registry.register_exporter("sql", db_io::Sql::Sqlite)` 在可变注册表中切换，实现用 `char(13)`、`char(10)` 和拼接表达式保留文本换行。换行极多的单元格可能触及 SQLite 表达式深度限制，可用标准模式整体传入脚本。

XML 列名作为文本写入，转义五种预定义实体，CR 写成 `&#13;`，拒绝 XML 1.0 禁用字符。`<cell null="true"/>` 和 `<cell></cell>` 分别表示 NULL 与空字符串。

## 表结构与整合

`structure` 将 `db_core::Structure` 的字段和索引映射为同一张元数据表。保留类型、可空性、主键次序、只读标记、唯一性及索引定义。以下片段假设 `s` 为 `&db_core::Structure`，`out` 为输出流。

```rust
use db_io::{structure, ExportOptions, Registry};

let headers = structure::headers();
let columns = s.columns.iter().map(|c| {
    structure::column(&c.name, &c.data_type, c.nullable, c.pk, c.read_only)
});
let indexes = s.indexes.iter().map(|i| {
    structure::index(&i.name, i.unique, &i.definition)
});
Registry::default().export("json", &ExportOptions::new(&headers), columns.chain(indexes), out)?;
```

四种策略都可输出这些元数据。SQL 生成向指定元数据表写入的 INSERT，索引定义只作为文本保存。恢复原表所需的跨方言建表 DDL 尚未实现。

整合时删除 `crates/db-io/Cargo.toml` 的空 `[workspace]`，把 `crates/db-io` 加入根 `Cargo.toml` 的 `workspace.members`，转用根锁文件并移除独立锁文件。调用方按需增加路径依赖。整合后再验证 `cargo test -p db-io --offline`、实际驱动和桌面调用。

## 验证记录 · 2026-12-30

在项目根执行，设置 `CARGO_BUILD_JOBS=1`。全部使用合成数据。

| 检查 | 实测结果 |
| --- | --- |
| `cargo test --manifest-path crates/db-io/Cargo.toml --offline` | **31 项通过，0 失败，0 忽略**。20 项单元测试、10 项流式接口测试、1 项文档测试。 |
| `cargo build --manifest-path crates/db-io/Cargo.toml --offline --locked --release` | 通过，生成独立 release 库。 |
| `RUSTDOCFLAGS="-D warnings" cargo doc --manifest-path crates/db-io/Cargo.toml --locked --offline --no-deps` | 通过。 |
| 本页 Rust 示例 | 两段均编译并运行通过。结构示例只提取了 `db-core` 的 `Column`、`Index` 和 `Structure` 字段定义，未链接整个 crate。 |
| 流式与异常 | 四种格式逐次检查写入后才拉取下一行，限 1,001 行未多取。另覆盖零上限、单字节缓冲、未消费后缀、回调中止、读写错误、策略替换与 xlsx 拒绝。 |
| 独立复核 | 临时两行样例经 Python `csv`、Perl `JSON::PP`、Expat 分别核对 CSV、JSON、XML。JSON 经 ASCII 转义后回读通过。SQLite 3.45.1 `:memory:` 临时表核对标准 SQL 整体传入和 SQLite 策略逐行加载，两者均保留 CRLF、引号、64 位整数、布尔和 NULL。 |

独立复核使用本机现有工具，不属于 Cargo 测试依赖。当前工具链缺少 rustfmt 和 Clippy，未执行这两项检查。未连接真实主机或已有数据库，未做原生桌面、浏览器或根工作区回归。
