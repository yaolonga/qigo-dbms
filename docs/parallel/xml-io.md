# db-io 的 XML 导入导出

## 注册与兼容性

本分支基于 `1d338e0`。核对 `crates/db-io/src/lib.rs`、`src/tests.rs` 和 `tests/streaming.rs` 后保留默认行为。原有测试逐字核对位置格式，且要求未注册的 XML 导入返回 `ErrorKind::Unsupported` 并保持输入未消费。默认注册表仍只绑定 XML 导出。调用方可在同一注册表上独立启用导入和命名导出。

```rust
use db_io::{ExportOptions, Registry, Xml};

let mut registry = Registry::default();
registry.register_importer("xml", Xml);
registry.register_exporter("xml", Xml::named());

let columns = ["9 id".into(), "9 id".into(), "备注".into()];
let rows = [[Some("001".into()), None, Some(String::new())]];
let mut bytes = Vec::new();
registry.export("xml", &ExportOptions::new(&columns), &rows, &mut bytes)?;
let report = registry.import("xml", &mut bytes.as_slice(), None, |names, row| {
    assert_eq!(names, columns);
    assert_eq!(row, rows[0]);
    Ok(())
})?;
assert_eq!(report.rows, 1);
```

省略 `register_exporter` 即可继续写出原有的 `<cell>` 格式。两种格式用同一个导入器。复用现有 `Exporter`、`Importer`、`ImportSink` 和标准库，不改 trait 签名、注册表源码、清单或锁文件。表结构可将 `structure::headers()` 与 `column`、`index` 产生的元数据行交给同一接口。

## 表头与数据

上述示例生成以下 XML。

```xml
<?xml version="1.0" encoding="UTF-8"?>
<table><columns><column>9 id</column><column>9 id</column><column>备注</column></columns><rows format="named">
<row><c1_9_id>001</c1_9_id><c2_9_id null="true"/><c3_备注></c3_备注></row>
</rows></table>
```

- `table` 依次包含 `columns` 和 `rows`。每个 `column` 存放原始列名文本，按位置恢复空名、重名和原始拼写。空表也保留列名。零列可有零宽行。
- 默认 `<rows>` 的每行按位置写 `<cell>`。选择 `<rows format="named">` 时，元素名由小写 `c`、从 1 起算的列序号、下划线和处理后的列名拼接。保留 ASCII 字母、数字、`_`、`.`、`-` 和 U+4E00 至 U+9FA5 的汉字，其他字符逐个替换为 `_`。例如空名、`9 id`、`9_id` 依次得到 `c1_`、`c2_9_id`、`c3_9_id`。列序号防止重名或替换碰撞，也处理数字开头和保留前缀。导入时从原始表头重新生成预期标签并逐列核对。
- `null="true"` 表示 `None`，只允许空内容。有文本时即使只有空格也报错。省略该属性或设为 `false` 表示字符串，空标签和空元素均为 `Some("")`。字面量 `NULL`、前导零、正负号、尾零、大整数及指数形式原样保留，不做数值转换或去空白。
- 仅处理 UTF-8 XML 1.0，可带起始 BOM、XML 声明和注释。导出转义五种预定义实体，CR 写成 `&#13;`。导入解码五种实体及十进制、十六进制字符引用，只解码一层。普通文本可与 CDATA 拼接，CDATA 内实体按字面保留。原始 CR、CRLF 归一为 LF，字符引用表示的 CR 保留，因此导出后可还原 CRLF。
- 列名和单元格均拒绝 XML 1.0 禁用字符，包括除 TAB、LF、CR 以外的 C0 控制字符以及 U+FFFE、U+FFFF。非法 UTF-8、非法字符引用、未闭合标签或 CDATA、错配标签、额外根节点、嵌套单元格、错误行宽均报 `InvalidData`。不支持 DTD、自定义实体、命名空间或其他处理指令，不加载外部资源。

## 无显式表头的输入

也可导入以 `<rows>` 为根的平面记录。首行决定整份文件的列名、顺序和形态。

| 形态 | 示例 | 取值规则 |
| --- | --- | --- |
| 行内子元素 | `<rows><row><x>01</x><x null="true"/></row></rows>` | 允许重名和 NULL。后续行标签与顺序必须逐列一致。 |
| 行属性 | `<rows><row x="01" y=""/><row y="b" x="02"/></rows>` | 按首行出现的顺序建列，后续行按名称对齐。属性值均为文本，缺项、多项、重名都报错。原始 TAB 和换行按 XML 规则转为空格，字符引用保留对应字符。 |

显式表头格式只接受行内子元素。无表头输入也禁止在一行内或跨行混用属性列与子元素列。需要 NULL、重名或稳定列序时选子元素，原始列名包含非法标签字符时选带表头格式。

## 流式边界

- 行上限沿用 `ExportOptions.limit` 和 `Registry::import` 的 `limit`。只计数据行，达到 `Some(n)` 就停止，不读取或验证后缀。零上限导出空表，导入读取显式表头和 `rows` 起始标签，无表头时返回空列。验证完整文档需用 `None`。
- 导入默认最多 **16,384 列**。可用 `registry.register_importer("xml", Xml::with_column_limit(128));` 替换上限，零只允许零列。限制覆盖显式表头、行内子元素和行属性，超限返回错误，不截断。导出沿用原有宽度检查，超宽表回读需相应调高导入上限。
- 采用固定层次的表格解析，保留表头、列映射和当前记录。行列上限不限制单个字段的字节数。读写错误和回调错误立即传回调用方，已提交给回调的行和已写出的字节不会自动撤销。调用方负责事务与失败输出清理。

## 验证记录 · 2026-12-30

在 `parallel/xml-io` 的 worktree 根目录使用主线只读 Cargo 缓存，构建产物放在本 worktree 的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前整包测试 | 35 项通过，0 失败，0 忽略。20 单元、10 流式、4 xlsx、1 文档。 |
| 改动后整包测试 | **54 项通过，0 失败，0 忽略**。20 单元、10 流式、4 xlsx、18 XML 集成、2 文档。 |
| XML 集成 | 两种导出往返、元数据、单字节缓冲、非法与重名列、实体和 CDATA、逐字节截断、错误形态、列上限 0、1、16,384 和 16,385、行上限与未读后缀、回调中止及读写失败均通过。 |
| 构建与文档 | 开发构建通过。库、XML 集成测试的 `-D warnings` 编译和无依赖文档构建均通过。本页 Rust 示例另行编译运行，输出与上方 XML 样例逐字节相同。 |
| 独立核对 | 使用本机 Expat 2.6.1 解析实际导出，每种格式各 1,024 行 × 7 列。位置格式 191,735 字节，命名格式 225,542 字节。逐项检查表头、标签、NULL、空串、数值文本、中文、实体和 CRLF，两个输出也分别通过 Rust 导入回读。此抽查不计入 Cargo 项数。 |

仅用合成数据。工具链未安装 rustfmt 和 Clippy，未执行这两项检查。未连接真实主机或数据库，未验收原生桌面、UI 或 IPC，未运行全量浏览器回归。
