# 第三十三轮 · db-io XLSX 导入导出第三轮加固

分支 `parallel/xlsx-hardening3`，基线 `c269439`。对照[第一轮](xlsx-hardening.md)和[第二轮](xlsx-hardening2.md)的覆盖范围，本轮只改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增[集成测试](../../crates/db-io/tests/xlsx_hardening3.rs)和本页。保留默认双向注册、`Importer` 与 `Exporter` 接口和标准库依赖。导入仍限所有条目均为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`，不支持 deflate。

## 行为变化

- **损坏的 XML**　工作表、行、共享字符串表与单元格共用 `extLst` 检查。扩展列表只能出现一次且必须在最后，里面的内容不作为数据。富文本的每个 `r` 只允许一个可选的 `rPr`，随后必须有一个 `t`。注音 `rPh` 只接受一个 `t`，注音后不能再追加显示文本，`phoneticPr` 如有则须放在最后。
- **超长注音**　每段注音独立采用与公式正文相同的 32,767 个 UTF-16 代码单元上限。逐段计入 XML 解码后的文本，不保留注音，也不占用显示值的额度。内联和共享字符串均验证 32,768 被拒绝。
- **Unicode**　按 XML 1.0 第五版名称字符范围解析元素名、属性名和前缀，区分首字符与后续字符。限定名至多含一个冒号，开闭标签按完整名称匹配。仍按局部名识别工作表元素，不解析命名空间绑定或校验整套 OOXML。
- **空输入**　零字节输入明确报 `empty xlsx ZIP input`。截断 ZIP、空工作表 XML 和存在但为空的共享字符串 XML 均返回 `InvalidData`。合法空 `sheetData` 返回零列零行。有两列空名且导出限额为零时仍写表头，不读取数据源。
- **直接导出**　直接调用 `Xlsx.write_row` 时要求索引严格递增。重复或倒退返回 `InvalidInput`，失败行不写任何字节，后续 `finish` 不能封装残缺文件。仍允许跳号，实测跳到工作表末行后可回读。注册表正常连续编号的行为不变。

## 新增边界验证

| 场景 | 实测结果 |
| --- | --- |
| 截断 | 工作表后续行中截断实体、CDATA 或扩展标签，全读仅交付前一条完整数据，`Some(1)` 在该行后停止。用 8 种长度的输出缓冲区截断 ZIP 头、表头或数据中的 UTF-8、转义、描述符、目录和结尾，均报 `WriteZero`。残片不能回读，随后重新导出与正常输出逐字节相同。 |
| 重复列名 | 共享字符串、富文本与字符串缓存解码为三列同名的“名🙂”。乱序数据按位置保留空串、NULL 和数值。预组字符与组合字符保持原文，导出再导入不合并。 |
| 控制字符 | 枚举 XML 1.0 禁用的 29 个 C0 字符和 U+FFFE、U+FFFF。覆盖表头零输出、坏行预检、CDATA、扩展属性和注音中的字符引用。TAB、CR、LF、U+0085 及 U+10FFFF 等合法字符可往返。 |
| XML 限额 | 扩展内嵌套 64 层且同一元素 128 个属性通过，分别增至 65 层或 129 个属性均拒绝。 |
| 共享字符串 | 实际 1,048,576 个空项时末项可引用，多一项即使 `Some(0)` 也拒绝。重复列名也计入 64 MiB 复制额度。每项 65,536 个 UTF-8 字节，引用 1,024 次后空行仍交付，再引用 1 字节报错。 |
| ZIP 限额 | 4,096 条目且归档注释长 65,535 字节可回读，注释截短一字节或条目增至 4,097 均拒绝。用流式填充的无结束记录样本检查字节上限。恰好 64 MiB 时进入 ZIP 解析并报缺少结束记录，多一字节时先报超限，该字节仍可读取。 |

需要检查整个工作表时传 `None`。限行不会验证未解析的后续行，已回调的数据和已写出的字节不会回滚。

## 本地验证 · 2026-12-30

修改前原有三组 XLSX 集成测试 **59 项通过**。首批 7 项新测试在旧实现上全部失败，复现了扩展列表、富文本和注音异常被接受。另在对应修复前复现了 2 项 Unicode 名称解析失败和 1 项直接导出重复行号未被拒绝。修复后 `xlsx_hardening3` 定向 **20 项通过，0 失败，0 忽略**。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx --test xlsx_hardening --test xlsx_hardening2
cargo test -p db-io --offline --locked --test xlsx_hardening3
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening3 --offline --locked -- -D warnings
```

| 整包离线测试 | 通过数 |
| --- | ---: |
| 单元 / 文档 | 20 / 11 |
| CSV / 文本输入 / JSON / SQL | 47 / 20 / 53 / 44 |
| 流式 / 结构 / XML | 10 / 39 / 50 |
| XLSX 原始 / 第一轮 / 第二轮 / 本轮 | 23 / 18 / 18 / 20 |
| **合计** | **373** |

整包 21 组共 **373 项通过，0 失败，0 忽略**。四组 XLSX 合计 **79 项**，定向结果已包含在整包数字中。开发构建、库及新增测试目标的 `-D warnings` 编译均通过。当前工具链未安装 rustfmt，未做自动格式检查。

仅使用内存合成数据和本地离线缓存。未用 Excel 或 LibreOffice 实机验收，原生桌面、真实主机和真实数据库均未验收。未运行全量浏览器回归。
