# db-io 的 CSV 导入导出

分支 `parallel/csv-io` 基于 `661c2f0`。本次只调整 `db_io::Csv` 策略，新增 CSV 集成测试和本页说明。`Registry::default()` 继续为 `csv` 双向注册 `Csv`。`Importer`、`Exporter`、`ImportSink`、`ExportOptions` 和 `Cell = Option<String>` 的接口不变。仍只用标准库。前端已有的 CSV 下载走另一条路径，本次未接入 UI 或 IPC。

## 格式与往返

- 读取 UTF-8，仅去掉文件开头的一个 BOM。其余 U+FEFF 均为文本。导出不写 BOM，记录以 CRLF 结束。导入接受 CRLF、单独 CR、单独 LF 及其混用，也接受没有结束符的末条记录。
- 首条记录是表头，按位置保留列序、重名与空名。表头中的裸空字段变成空列名。空文件或仅含 BOM 的文件为零列零行。零列空表导出为空文件，零列数据行报错。
- 固定以逗号分隔。导出时列名及所有非 NULL 值用双引号包围，字段内的双引号写两次。引号内的逗号、CR、LF、CRLF 原样保留。导入不修剪空白，不转换数字、布尔值、`NULL` 或 `\N` 等文本。
- 数据中的裸空字段为 `None`，包括末尾逗号之后的字段。`""` 是 `Some("")`。例如 `,"",NULL,` 有四列，依次为 NULL、空串、文本 NULL、NULL。其他工具可能合并这两种空值。
- 每个额外空行都代表一条单列 NULL 记录，文件中间和末尾一致。末条记录自己的结束符不会产生额外行。单列文件 `h\r\n\r\n` 有一条 NULL 数据。多列文件遇到空行会报宽度错误，两列全 NULL 应写作 `,`。引号内的空行属于字段内容。
- 缺列和多列均返回 `InvalidData`，导入同时报告数据记录的起始物理行和数据行序号。两者均从 1 开始，物理行计入表头及引号内换行，CRLF 只算一次。例子 `CSV line 7: row 2: expected 2 cells, got 1` 表示第 2 条数据从文件第 7 行开始，缺了 1 列。导出沿用注册表的数据行序号检查。截断的 UTF-8 前缀、非法 UTF-8、裸字段内的引号、引号未闭合和闭引号后的杂字符也会报错。

## 导出给电子表格

**默认以数据库文本往返为准。** 以 `=`、`+`、`-`、`@` 开头的字符串照原文导出。CSV 双引号只处理字段边界，电子表格仍可能把内容作为公式执行。处理不可信数据时应显式按文本导入，避免直接打开文件。

调用方可单独替换导出策略。下例给有风险的字段加前缀，同时为导入指定更小的资源上限。

```rust
use db_io::{Csv, ExportOptions, Registry};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.register_importer("csv", Csv::with_limits(32, 4096));
    registry.register_exporter("csv", Csv::spreadsheet());
    let columns = ["value".into()];
    let mut bytes = Vec::new();
    let rows = [[Some("=1+1".into())]];
    registry.export("csv", &ExportOptions::new(&columns), rows, &mut bytes)?;
    let report = registry.import("csv", &mut bytes.as_slice(), Some(1), |_, row| {
        assert_eq!(row[0].as_deref(), Some("'=1+1"));
        Ok(())
    })?;
    assert_eq!(report.rows, 1);
    Ok(())
}
```

`Csv::spreadsheet()` 对表头和数据采用同一规则。跳过开头的空白字符和 U+FEFF 后，若首字符是上述四个 ASCII 符号之一，就在整段原文最前面添加一个 ASCII 单引号，原有空白仍保留。负数文本也会改变。导入始终保留单引号，避免误删用户原文。已有单引号前缀的值再次导出不会重复添加。该策略只能降低公式注入风险，电子表格程序及其导入选项仍会影响结果。

## 流式处理与上限

| 项目 | 行为 |
| --- | --- |
| 数据行数 | 沿用 `Registry::import` 的 `limit` 与 `ExportOptions.limit`。默认 `None` 处理到末尾。`Some(n)` 只计数据记录，包含单列 NULL 行。达到上限即成功停止，不验证剩余输入，不再拉取导出行。`Some(0)` 仍读写表头。 |
| 每条记录列数 | 默认 `Csv::DEFAULT_MAX_COLUMNS` 为 16,384。表头与数据逐条检查，裸空字段也算一列。发现超宽时在读取多余字段内容之前失败。 |
| 每条记录字节数 | 默认 `Csv::DEFAULT_MAX_RECORD_BYTES` 为 8 MiB，即 8,388,608 字节。按实际 CSV 编码计算，包含逗号、包围引号、双写的引号、公式防护前缀和引号内换行，排除文件头 BOM 及记录结束符。 |
| 自定义 | `Csv::with_limits(max_columns, max_record_bytes)` 返回可复制的双向策略，按需传给 `register_importer` 和 `register_exporter`。两个方向独立，零为实际上限。`Csv::spreadsheet()` 导出使用默认上限。 |

列数或字节数超限返回 `InvalidData`，不会截短字段或补齐记录。导入按字节检查整条逻辑记录，防止未闭合引号或大量短字段绕过限制。策略只保留表头和当前记录，调用方在回调中累积的行及输出缓冲占用另计。导出预先检查当前记录的编码长度，再向 `Write` 写入。接近上限的裸字段重新导出时可能因新增引号而超限。

读写、数据源或回调失败会中止操作。已经回调的行和已经写出的字节不会自动回滚。调用方应处理事务、检查缓冲输出的 `flush` 并丢弃失败文件。

## 验证记录 · 2026-12-30

Rust 与 Cargo 均为 1.101.0。在本 worktree 根目录借用主线的只读离线缓存，构建及临时文件放在本 worktree 的 `target`。单并发执行以下命令。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test csv --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --test docs/parallel/csv-io.md --edition=2021 --extern db_io="$CARGO_TARGET_DIR/debug/libdb_io.rlib" -D warnings
```

| 整包测试 | 单元 | CSV 集成 | 流式 | xlsx | XML | 文档 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 改动前 | 20 | 0 | 10 | 23 | 18 | 2 | 73 | 0 | 0 |
| 改动后 | 20 | 20 | 10 | 23 | 18 | 3 | **94** | **0** | **0** |

- 新增的 20 项 CSV 集成测试覆盖单字节缓冲、起始 BOM 及相似前缀、混合换行、嵌入逗号和双引号、NULL 与空串、空行与尾随空行、宽度及行号、损坏输入、公式防护和跨次导出、行数上限、回调中止和读写失败。
- 实测 16,384 列通过，16,385 列默认被拒，提高上限后可往返。流式生成的 8 MiB 数据记录完整到达回调，下一条未闭合记录超限即停止，后续 32 字节未消费。另测零上限、超出一个字节、逗号及双写引号的计量、公式前缀导致超限和失败记录不落笔。
- 开发构建、库和 CSV 集成测试的 `-D warnings` 编译、文档构建均通过。本页 Rust 示例另用 `rustdoc --test` 通过 1 项，未加进整包合计。
- 独立抽查用 Python 3.12.3 的 `csv.QUOTE_NOTNULL` 生成 2,048 行 × 7 列假数据，含 2,817 个 NULL 和 1,267 个空串。加入 BOM 并去掉末尾 CRLF 后，通过 3 字节缓冲输入实际构建的 `db-io` 库。再导出的 160,251 字节与原始规范输出逐字节一致，Python `csv.reader(strict=True)` 也已核对字段文本。NULL 与空串的区分由字节比较确认。此抽查不计入 Cargo 测试数。

本机工具链未安装 rustfmt 和 Clippy，未执行格式化或 Clippy 检查。只用合成数据，未连接真实主机或真实数据库，未验收原生桌面、Excel 或 LibreOffice，未跑全量浏览器回归。
