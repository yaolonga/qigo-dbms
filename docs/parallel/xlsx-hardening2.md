# 第三十轮 · db-io XLSX 导入导出第二轮加固

分支 `parallel/xlsx-hardening2`，基线 `7bd37e9`。对照[导出](xlsx-export.md)、[导入](xlsx-import.md)和[第一轮加固](xlsx-hardening.md)的约定，在 [Xlsx](../../crates/db-io/src/xlsx.rs) 补充导入校验，并用[内存集成测试](../../crates/db-io/tests/xlsx_hardening2.rs)验证两端边界。沿用标准库、默认注册和现有接口。仍只读全条目 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`，不支持 deflate。

## 本轮边界

| 项目 | 实现与验证 |
| --- | --- |
| 共享字符串 | 索引只允许 ASCII 数字，首尾可有 XML 空白（空格、制表、换行、回车）。不再把不换行空格等 Unicode 空白当成填充。按实际 `si` 数量检查，覆盖虚高的 `count` 和 `uniqueCount`、末项、等于表长、`usize::MAX` 和百位整数。末行公式缓存引用越界时，全读只交付先前的有效行，`Some(1)` 到限后跳过该行。 |
| 日期序列 | 保留缓存原文。构造两种 `date1904` 取值和日期样式，分别回读 16 个序列值，含负值、零、小数、59／60／61、1462、2957003／2957004、2958465／2958466 及高精度指数形式。导出仍按数值精度规则选择数值或文本。未做日历换算，也不保留原工作簿样式。 |
| 空单元格与缺行 | 第 7 行作表头，跳至第 1,048,574 行，再接省略行号的空行与末行。仅实际数据行占用限额。缺列、无值的带类型单元格、空日期缓存为 NULL，显式内联空串、字符串空缓存、共享空串仍为空串。首个实际行完全为空时列宽为 0，后续空行保留，有单元格则报错。 |
| 公式 | 拒绝工作表根下的直接 `f` 子元素，以及单元格 `extLst` 后再放公式、缓存或第二个扩展列表。覆盖表头、共享公式、数组公式和数据表公式。只读各自缓存，不计算、不传播相邻结果。以 `=` 开头的缓存文本再导出为内联文本。 |
| 超长文本 | 公式正文沿用每项 32,767 个 UTF-16 代码单元的导入上限，按解码片段累计，不保存正文，与缓存独立计数。这是本库的读取限制。覆盖 CDATA、实体、补充平面字符、超长前导零索引和 32,767／32,768 边界。即使没有缓存，超长公式也会被拒绝。导出第二条数据超限时，限一行可正常回读，全量写出只保留至第一条数据行末。 |
| ZIP 结构 | 本地头和中央目录声明的解压所需的最低版本须一致，条目名拒绝 NUL。设置通用标志位 11 时，文件名和条目注释必须为 UTF-8，未设置时仍允许旧编码。覆盖未使用条目、修正目录偏移后逐字节截短数据描述符、目录前或目录内夹入多余字节。损坏样本均在首次回调前返回 `InvalidData`。 |

ZIP 及共享字符串表在回调前检查，工作表按行读取。完整检查使用 `None`。已交付的行和已写出的字节不会回滚。

## 验证记录 · 2026-12-30

本工作树使用项目离线缓存，构建与测试均单并发。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx --test xlsx_hardening --test xlsx_hardening2 --quiet
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening2 --offline --locked -- -D warnings
```

| db-io 测试 | 修改前通过 | 修改后通过 |
| --- | ---: | ---: |
| 单元及文档 | 20 + 10 | 20 + 10 |
| 其余格式、输入、流式和结构集成 | 229 | 229 |
| `xlsx`、`xlsx_hardening` | 23 + 18 | 23 + 18 |
| `xlsx_hardening2` | 0 | 18 |
| **合计** | **300** | **318** |

两次整包验证均为 0 失败、0 忽略。三组 XLSX 定向测试共 **59 项通过**，已包含在 318 项中。开发构建、库与新增测试的 `-D warnings` 编译均通过。当前工具链未安装 rustfmt，未运行自动格式化。

首批 7 项新增测试在旧实现上全部失败，复现了异常索引空白、超长公式、扩展列表错位和 ZIP 元数据损坏仍被接受。扩充到 18 项后，另复现工作表根下的公式被跳过，修复后全部通过。

只使用内存中的合成数据。未用真实 Excel 或 LibreOffice 打开验收，原生桌面、真实主机、真实数据库均未验收。未运行全量浏览器回归。
