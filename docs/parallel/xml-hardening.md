# 第二十六轮 · db-io XML 导入导出加固

基线为 `parallel/xml-hardening` 的 `23ee505`。核对了[原格式说明](xml-io.md)、[注册表](../../crates/db-io/src/lib.rs)、[XML 实现](../../crates/db-io/src/xml.rs)和[原有集成测试](../../crates/db-io/tests/xml.rs)。本轮用标准库实现限长和校验，新增 [21 项集成测试](../../crates/db-io/tests/xml_hardening.rs)。下述字节限制取代旧说明中单字段不限长的约定。

## 文件格式与往返

默认注册表按位置导出，XML 导入需要显式注册。未注册时返回 `Unsupported`，不消费输入。两种导出都写 UTF-8 XML 1.0 声明和原始表头，导入器自动识别布局。

| 布局 | 列和记录的规则 |
| --- | --- |
| `<table><columns>…</columns><rows>…</rows></table>` | 每个 `column` 的文本作为原始列名。每行 `row` 按位置写 `cell`。保留空名、重名、零宽行和只有表头的空表。 |
| 表头后使用 `<rows format="named">` | `Xml::named()` 用序号和替换后的列名生成标签。例如两列都叫 `9 id` 时分别为 `c1_9_id` 和 `c2_9_id`。回读按原始列名重新生成并逐列核对。 |
| 无表头的 `<rows>`，行内为子元素 | 首行按顺序推断列名，允许重名。后续行必须同名、同序、同宽。单元格内禁止嵌套元素。 |
| 无表头的 `<rows>`，列为行属性 | 首行确定列序，后续按名称精确对齐，允许换序。拒绝重名、缺项和多项。遇到重复或未知属性，在读取其值前停止。禁止与子元素或行内正文混用。 |

- 子元素的 `null="true"` 表示 NULL，只允许零长度内容，可以含注释和空 CDATA。`null="false"` 或省略标记时空元素表示空串。`<row null="true"/>` 的属性列名为 `null`，值为文本 `true`。字面量 `NULL`、前导零和大整数均保留原文。
- 导出转义 `&`、`<`、`>`、双引号、单引号，将 CR 写为 `&#13;`。导入只解码一层预定义实体和十进制、十六进制字符引用。CDATA 内保留字面量，可与正文、注释和其他 CDATA 连用。普通正文拒绝字面的 `]]>`。
- 原始 CRLF、CR 归一为 LF，属性中的原始换行和 TAB 再转为空格。字符引用保留相应字符。导出后回读可还原 CR、LF、CRLF 和 TAB。
- 拒绝非法 UTF-8、XML 1.0 禁用字符及相应字符引用。只接受可选的起始 BOM、XML 1.0 声明、注释和上述表格语法。DTD、外部标识符、自定义实体、命名空间和其他处理指令均被拒绝。解析器没有文件或网络资源解析入口。CDATA 或转义文本中的同名字样按数据处理。

## 限制与失败边界

| 限制 | 默认值 | 计量方式 |
| --- | --- | --- |
| 导入列数 | 16,384 | 覆盖显式表头、推断子元素和行属性。`Xml::with_column_limit(n)` 只调整导入宽度。默认两种导出仍允许更宽的表，回读时须相应调高上限。 |
| 单个列名或值 | 8 MiB | 导入和导出均按解码后 UTF-8 字节计算。例如 `&#x1F642;` 占 4 字节，空串和 NULL 均占 0 字节。 |
| 表头或数据行 | 16 MiB | 列名合计与每行的值合计分别计数。无表头输入的推断列名与值分开累计。生成的命名标签、CDATA 定界符和注释不占文本限额。 |
| 导入原始字节 | 256 MiB | 从起始 BOM 到末尾空白，包含标签、注释、转义和字符引用的完整写法。导出不设文件总长上限。较大的合法文件回读时可提高导入上限。 |
| 元素层数 | 最多 4 层 | 由固定语法限定。最深路径为 `table / rows / row / cell` 或对应的命名单元格。无表头记录最多 3 层，无递归下降到任意子树的路径。 |

所有字节和列数上限均包含边界，零也生效。与同库 JSON 一致，单值和记录分别默认 8 MiB、16 MiB。本轮另选 256 MiB 作为原始输入默认值，限制大量空白、注释和冗长字符引用的解析开销。文本限额不含向量、散列表、列名副本、缓冲区容量或调用方保存的行。

`Xml::with_limits(列数, 单值字节, 记录字节)` 可同时注册为导入器和位置导出器。下例单独指定原始输入上限，并选用命名导出。

```rust
use db_io::{ExportOptions, Registry, Xml};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml::with_import_limits(3, 8, 16, 4096));
    registry.register_exporter("xml", Xml::named_with_limits(3, 8, 16));

    let names = ["名".into(), "名".into(), "".into()];
    let rows = [[Some("01<&\r\n".into()), None, Some(String::new())]];
    let mut bytes = Vec::new();
    registry.export("xml", &ExportOptions::new(&names), &rows, &mut bytes)?;
    let report = registry.import("xml", &mut bytes.as_slice(), None, |columns, row| {
        assert_eq!(columns, names);
        assert_eq!(row, rows[0]);
        Ok(())
    })?;
    assert_eq!(report.rows, 1);
    Ok(())
}
```

- 超限或格式错误返回 `InvalidData`。追加字符前检查剩余额度。CDATA 最多暂存两个可能属于结束符的右方括号。固定标签和已知列标签直接匹配，不缓存输入中任意长的结束标签。
- `Some(n)` 只计数据行，达到上限就保留未读后缀。`Some(0)` 可读显式表头，无表头时不推断列。要检查整份输入，传 `None`。坏行不交给回调，后续错误不会撤销先前回调。
- 导出在写表头或当前行前校验宽度、长度和字符。底层读写及回调错误原样上报，包括读取 BOM 时的 `UnexpectedEof`。写入故障仍可能留下部分输出，事务和失败文件由调用方处理。

## 离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0，主线离线缓存，本工作树独立构建目录。改动前原 XML 集成测试 18 项全过。在旧实现上运行首批 5 项新增测试，其中 4 项复现了属性值读取过晚、非法字符留下部分输出、直接调用位置导出器漏查行宽、读取错误被当作文档截断的问题。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --edition=2021 -D warnings --test docs/parallel/xml-hardening.md --extern db_io=target/debug/libdb_io.rlib
```

| 检查 | 实测结果 |
| --- | --- |
| `db-io` 整包 | **242 项通过，0 失败，0 忽略**。单元 20、CSV 35、JSON 42、SQL 23、流式 10、结构 24、xlsx 41、XML 39、文档 8。 |
| XML 集成 | 原 18 项和新增 21 项全部通过。覆盖两种布局往返、空名和重名、属性换序、缺项与重复项、实体、分段 CDATA、全部非法 C0 字符、外部实体拒绝、限行、读取与回调错误。 |
| 资源边界 | 生成流单值 8 MiB、整行 16 MiB 双向通过，各多 1 字节报错。两种布局的 16,385 列均需调高默认导入上限后才能回读。65,536 层嵌套样本在首个非法子元素处停止。 |
| 构建与文档 | 开发构建、库与新增测试的 `-D warnings` 编译、无依赖文档构建均通过。本页 Rust 示例另测 1 项通过。 |

另用标准输入编译临时校验程序，产物放在本工作树的 `target/tmp`。以下两项抽查单列，不计入 Cargo 测试数。

- **原始输入上限**　按流生成 32 行共 268,435,456 字节，默认导入成功。末尾多一个空格时返回 `InvalidData`，额外字节未消费。两次均有 32 次回调。
- **跨解析器核对**　位置格式 160,980 字节、命名格式 177,892 字节，各 1,024 行 × 6 列。Rust 回读及本机 Expat 2.6.1 按 37 字节分块解析均通过。逐项核对表头、标签、NULL、空串、中文、前导零、实体字面量、CRLF 和 TAB。

只用合成数据。当前工具链缺少 rustfmt，未运行自动格式检查。未安装系统包，未做全量浏览器回归。原生桌面、真实主机、真实数据库、UI 和 IPC 均未验收。
