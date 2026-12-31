# 第二十五轮 · db-io XLSX 导入导出加固

基线为 `parallel/xlsx-hardening` 的 `fe8f546`。本轮修改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增 [内存集成测试](../../crates/db-io/tests/xlsx_hardening.rs) 和本页。继续使用标准库，沿用 `Registry::default()` 的双向注册和现有 `Importer`、`Exporter` 签名。

## 工作簿与错误

- 导出逐行写单张 `Sheet1`，使用 stored ZIP32 和工作表数据描述符。导入先缓存有上限的归档，固定读 `xl/worksheets/sheet1.xml`，可选读 `xl/sharedStrings.xml`。不跟随活动表关系，不合并多表，不做完整 OOXML 包或样式校验。
- **所有条目都必须使用 stored（方法 0）。** 即使只有未用条目采用 deflate（方法 8），也会在首次回调前返回带 `deflate` 提示的 `Unsupported`。其他压缩方法、加密、分卷和 ZIP64 均不支持。
- 既有校验包括中央目录、本地头、偏移、大小、CRC32 和可选签名的数据描述符。本轮补查两个头内扩展字段的内部长度，截断返回 `InvalidData`，ZIP64 扩展字段返回 `Unsupported`。能从缓冲前缀直接识别的非 ZIP 输入仍返回 `Unsupported`。
- 使用 UTF-8 XML 1.0。现在校验声明位置、版本、编码、属性顺序、处理指令和根元素外的文本。拒绝 DTD、自定义实体、非法字符、错配或截断标签。损坏的工作表或共享字符串 XML 返回 `InvalidData`。未知单元格类型仍返回 `Unsupported`。

## 数据语义

| 输入 | 处理方式 |
| --- | --- |
| 表头 | 首个实际 `row` 定列宽。按位置保留空名、重名，缺失的表头单元格映射为空名。空 `sheetData` 返回零列零行。 |
| 稀疏坐标 | A1 坐标可乱序，无坐标的单元格接在前一列之后。行首、行中和行尾缺列补 NULL。保留显式空行，跳号不补行。重复坐标（含显式 NULL）、超过表头宽度、行号倒退或冲突均报错。 |
| NULL 与空串 | 空 `<c/>` 为 NULL。内联空串、共享空串和 `t="str"` 的空 `<v/>` 保留为 `Some("")`。 |
| 公式 | 只读缓存，不计算。缺少缓存返回 NULL。重复的 `<f>`、缓存之后的公式、公式正文嵌套元素均报错。再导出只写值。 |
| 日期与数字 | 保留解码后的缓存原文，包括 ISO 日期、时区、序列数、小数尾零、指数和长整数。不按样式换算日期，不转浮点数。 |

**导出数字的规则有调整。** 以前符合 JSON 数字语法就写成数值。本轮对有效数字和数量级增加保守检查。从尾数的第一个非零位起计数，包含尾零，最多 15 位。规范化后的十进制指数限定在 -307 到 307，零按原指数判断。通过检查时将原文写进 `<v>`。超出范围的值、前导零编号、ISO 日期和公式样式文本写为 `inlineStr`。例如 `1234567890123456` 改为文本，`-1.230E+4` 保持数值。库内回读保留字面值，外部软件仍可能改变数值显示。表头始终为文本。

## 限制与交付时点

| 项目 | 上限或约定 |
| --- | --- |
| 表头和每个单元格（本轮新增） | 32,767 个 UTF-16 代码单元。普通汉字计 1，`🙂` 计 2。两端超限均返回 `InvalidData`，不截断。 |
| 行号、列号 | 1,048,576 行（含表头），16,384 列（XFD）。零列导出为 `Unsupported`，超列导出为 `InvalidInput`。 |
| 导入归档 | 64 MiB，4,096 个条目。 |
| 导入数据单元格 | 补齐缺列后累计 16,777,216 个，不含表头。 |
| 共享字符串 | 最多 1,048,576 项，按引用累计复制最多 64 MiB UTF-8 文本，含表头。 |
| XML | 嵌套最多 64 层，每个元素最多 128 个属性。 |

导入按 XML 换行规范化和实体解码后的内容计长。内联字符串、共享字符串的所有富文本片段以及各类缓存值均受限。解码时逐段计数，再追加到当前值，避免先构造整段超长解码文本。ZIP 和共享字符串先完整检查，工作表按行回调。`Some(0)` 只读表头，`Some(n)` 只计数据行，达到上限后不再解析后续行。完整检查请使用 `None`。

导出先验证表头再写 ZIP，表头失败时写出 0 字节且不拉取数据。每行先检查列数、长度和 XML 字符，再写行起始标签。直接调用 `Xlsx.write_row` 也按本次表头校验行宽。底层写入仍可能中途失败。已经交付的行和写出的字节不会回滚，调用方负责事务和清理失败文件。

## 验证记录 · 2026-12-30

在本工作树根目录借用主线离线缓存，仅验证 `db-io`。修改前基线测试使用同一环境并加 `--quiet`。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

| db-io 整包测试 | 基线 | 加固后 |
| --- | ---: | ---: |
| 单元 | 20 | 20 |
| CSV 与 CSV 加固 | 20 + 15 | 20 + 15 |
| JSON / SQL / 流式 / 结构 | 24 / 23 / 10 / 24 | 24 / 23 / 10 / 24 |
| 原 XLSX 集成 | 23 | 23 |
| 新增 XLSX 加固集成 | 0 | 18 |
| XML / 文档 | 18 / 7 | 18 / 7 |
| **通过 / 失败 / 忽略** | **184 / 0 / 0** | **202 / 0 / 0** |

- 修改前首批 5 项新测试中有 3 项失败，复现了 ZIP 扩展字段损坏、XML 声明错误和重复公式被接受。最终 XLSX 两组共 41 项通过。测试在内存构造 ZIP 和 XML，逐字节截断归档、工作表和共享字符串，覆盖多字节 UTF-8 中断、未用条目 CRC 损坏和混合 deflate，错误均按预期返回，未发生解析 panic。
- 另验 32,767 与 32,768 个代码单元、跨片段实体和 CDATA、日期及数字原文、空名重名与稀疏列往返、行数限制和失败后的再次导出。实际写出并回读 16,384 列，直接传入末行索引验证 `XFD1048576`，未生成百万行工作簿。
- 开发构建、库与新增测试的 `-D warnings` 编译、文档构建均通过。当前工具链未安装 rustfmt，未进行自动格式化。

仅用本地假数据。Excel、LibreOffice 实机兼容性、原生桌面、真实主机和真实数据库均未验收。未运行全量浏览器回归。
