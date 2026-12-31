# 第二十四轮 · db-io CSV 导入导出加固

基线为 `parallel/csv-hardening` 的 `cd12c84`。本轮只改动 [CSV 策略](../../crates/db-io/src/csv.rs)，新增 [集成测试](../../crates/db-io/tests/csv_hardening.rs) 和本页说明。沿用标准库和默认注册表。前端下载 CSV 仍走独立路径，以下约定适用于 Rust 的 `db_io::Csv`。

## 文件与空值

首条逻辑记录是表头，空名和重名均按位置保留。空文件或仅有 BOM 的文件为零列零行。只去掉开头的一个 UTF-8 BOM，后续 U+FEFF 作为文本保留。导出不加 BOM，表头和所有非 NULL 文本都用双引号包围，内部双引号写两次。

| 数据记录中的写法 | 导入结果 |
| --- | --- |
| 裸空字段，含末尾逗号之后的字段 | `None`，即数据库 NULL |
| `""` | `Some("")`，即空字符串 |
| `NULL`、`\N`、空格 | 原样文本 |
| `"甲,""乙"""` | 文本 `甲,"乙"` |
| 一条空行 | 单列 NULL。多列表会报缺列，两列全 NULL 应写成 `,` |

引号内的逗号、CR、LF、CRLF 和连续空行都属于字段内容。引号外可以混用三种换行，最后一条记录可以没有结束符。单个结束符不会再产生空行。导出统一用 CRLF。默认保留公式样式的文本，给电子表格使用时仍可单独注册 [原有的公式前缀策略](csv-io.md)。

## 限长与流式处理

默认仍为 16,384 列，每条编码后记录最多 8 MiB。原有 `Csv::with_limits(列数, 记录字节数)` 继续可用。新增 `Csv::with_field_limits(列数, 字段字节数, 记录字节数)`，可为表头和数据增加独立的单字段上限。三个上限都包含边界值，零也生效。

- 单字段按解码后的 UTF-8 字节计量，双写引号算 1 字节，CRLF 算 2 字节，NULL 和空串均为 0 字节。
- 记录按 CSV 编码后的字节计量，包含包围引号、转义、分隔逗号和引号内换行，排除文件头 BOM 与记录结束符。裸文本重新导出时新增的引号可能导致记录超限。

下面将同一策略注册到两个方向。样例第二列的内容为 7 字节，整条数据记录为 11 字节。

```rust
use db_io::{Csv, ExportOptions, Registry};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(2, 7, 11);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    let names = ["a".into(), "b".into()];
    let rows = [[None, Some("名\"\r\n,".into())]];
    let mut output = Vec::new();
    registry.export("csv", &ExportOptions::new(&names), &rows, &mut output)?;
    let report = registry.import("csv", &mut output.as_slice(), None, |columns, row| {
        assert_eq!(columns, names);
        assert_eq!(row, rows[0]);
        Ok(())
    })?;
    assert_eq!(report.rows, 1);
    Ok(())
}
```

导入从 `BufRead` 分段取文本，复制前检查字段和记录的剩余字节数。解析器只保留表头和当前记录。导出逐行拉取，先检查整条记录再向 `Write` 写入。读写缓冲以及调用方自行收集的数据另计。行数上限只计数据行，`Some(0)` 仍处理表头。限行到达后停止，未读后缀未经校验。需要完整校验时使用 `None`。

## 错误定位

- 行宽错误保留起始物理行、数据行序号和期望及实际列数，新增首个缺失或多余字段的位置。例如 `CSV line 6: row 2: expected 3 cells, got 1 (missing field 2)`。编号均从 1 开始。物理行计入表头和字段内换行，CRLF 只算一次。若先达到列数上限，解析器在读取多余字段内容前停止，报告上限和字段序号。
- 非法引号、UTF-8 和超限错误标明表头或数据行及字段序号。多行字段中非法 UTF-8 定位到首个坏字节所在行。错误消息不回显字段内容。起始 BOM 残缺时返回 `InvalidData`，读取器自身返回的 `UnexpectedEof` 原样传递。
- 注册表导出继续按数据行号检查宽度。直接调用 `Exporter::write_row` 也会拒绝缺列和多列。长度或宽度校验失败不会写出该条记录。底层写入仍可能中途失败，已写出的字节和已交付的行不会回滚，调用方负责事务、刷新与失败文件清理。

## 验证记录 · 2026-12-30

Rust 和 Cargo 均为 1.101.0。在本工作树根目录使用已有离线缓存，单并发执行以下命令。

```bash
export CARGO_HOME="$PWD/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test csv_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --test docs/parallel/csv-hardening.md --edition=2021 --extern db_io="$CARGO_TARGET_DIR/debug/libdb_io.rlib" -D warnings
```

| db-io 整包测试 | 基线 | 加固后 |
| --- | ---: | ---: |
| 单元 | 20 | 20 |
| 原 CSV 集成 | 20 | 20 |
| 新增 CSV 加固集成 | 0 | 15 |
| JSON / SQL / 流式 | 24 / 23 / 10 | 24 / 23 / 10 |
| 结构 / xlsx / XML | 24 / 23 / 18 | 24 / 23 / 18 |
| 库文档 | 6 | 7 |
| **通过 / 失败 / 忽略** | **168 / 0 / 0** | **184 / 0 / 0** |

- 新增测试覆盖所有单次分块位置上的 BOM、中文、双写引号、逗号、字段内连续换行和无结束符的末尾空字段。另验零字节字段、空行、损坏的 UTF-8 和引号、错误行号、读错误透传与直接导出行宽。
- 流式生成的 65,536 字节字段完整交付，下一条未闭合字段在第 65,537 字节报错，保留后缀。另测原有默认 8 MiB 记录和 16,384 列上限。导入、导出各用 4,096 行假数据检查拉取顺序。读取器要求上一行已回调才能继续供数，写入器每次最多接受 2 字节，逐字节检查内容和进度。
- 开发构建、库及新增集成测试的 `-D warnings` 编译和文档构建均通过。本页 Rust 示例单独通过 1 项，未计入 184 项。当前工具链未安装 rustfmt，未执行自动格式化。
- 独立抽查使用 Python 3.12.3 生成 4,096 行 × 8 列假数据，含 3,118 个 NULL 和 3,329 个空串。495,583 字节输入含 BOM、混合换行、带引号及裸字段，末行无结束符。临时程序链接本轮构建的 `db_io`，分别用 1、2、3、7、64、8,192、262,144 字节的输入缓冲逐行读写。7 次结果均与 Python `csv.QUOTE_NOTNULL` 生成的 502,604 字节规范输出逐字节一致。此抽查单独记录。

仅使用本地假数据。原生桌面、真实主机、真实数据库往返和电子表格软件均未验收，未运行全量浏览器回归。
