# XLSX 导出并行实现

本轮只修改 `crates/db-io/src/xlsx.rs`、`crates/db-io/src/lib.rs` 的注册方向、`crates/db-io/tests/xlsx.rs`，以及本页。没有加入依赖，也没有修改样式、根清单、README 或 HANDOFF。

## 实现口径

- `Xlsx` 实现 `Exporter`，生成一个工作簿和一个名为 `Sheet1` 的工作表。
- ZIP 采用存储模式，不依赖压缩库。四个固定 XML 条目在表头阶段写出，工作表条目使用 data descriptor。每个数据行直接写入调用方的 `Write`，同时增量更新 CRC32 和大小，未把整张表或整份工作表 XML 拼成字符串。
- 条目包含 `[Content_Types].xml`、根关系、工作簿、工作簿关系和 `xl/worksheets/sheet1.xml`。中央目录、结束记录、本地头和工作表 data descriptor 都由标准库代码写出。
- 第一行是列头。列头和非数字单元格使用 `inlineStr`，保留前后空格。符合现有 JSON 数字语法的单元格使用 `<v>` 数值单元格，前导零等词法会按文本保留。NULL 写成带坐标的空 `<c/>`，空字符串仍是空的 inline string。
- XML 文本转义 `&`、`<`、`>`、引号、单引号和回车。XML 1.0 不允许的控制字符返回 `InvalidData`。列数和行数按 XLSX 的 16,384 列、1,048,576 行边界检查。
- `Xlsx::import` 仍明确返回 `Unsupported`。默认 `Registry` 不再注册 xlsx 导入器，因此查询导入方向直接返回通用的 `unsupported format or direction`，不会误导调用方以为导入可用。
- 现有 `streaming.rs` 仍要求零列、无限行来源在调用前保持 no-poll 的 `Unsupported` 行为。为保留这个既有契约，零列 xlsx 导出返回 `Unsupported`，至少一列的空表和数据表均正常生成。带列头的空表是本轮覆盖的空表口径。

## 验证

使用项目主工作树只读缓存和本工作树目标目录执行，构建并发为 1。

```text
CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
CARGO_TARGET_DIR=$PWD/target
CARGO_BUILD_JOBS=1
CARGO_NET_OFFLINE=true
RUST_TEST_THREADS=1
cargo test -p db-io --offline --locked
```

实际结果是 **35 项通过，0 失败，0 忽略**，其中库单元测试 20 项、既有流式集成测试 10 项、新增 xlsx 集成测试 4 项、文档测试 1 项。新增测试逐项检查 ZIP 本地头和中央目录的条目名、存储模式、CRC32、data descriptor、工作表 XML 的转义、中文、数值与文本区分、NULL、空表、控制字符拒绝、维度边界和逐行写出。

另用临时假数据程序生成 `/tmp/xlsx_probe.xlsx`，`unzip -t` 报告 5 个条目全部 `OK`，抽出的 `sheet1.xml` 含有 `001` 的 inline string、`42` 的数值单元格、NULL 空单元格以及中文和特殊字符实体。没有连接真实主机或数据库，没有使用真实凭据。

Excel、LibreOffice 和原生桌面窗口尚未实机打开验收。XLSX 导入、通用导入导出 UI、IPC 接入和真实数据库往返仍待后续工作。
