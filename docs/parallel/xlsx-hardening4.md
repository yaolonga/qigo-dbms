# 第三十六轮 · db-io XLSX 导入导出第四轮加固

分支 `parallel/xlsx-hardening4`，基线 `2a013ef`。对照[第一轮](xlsx-hardening.md)、[第二轮](xlsx-hardening2.md)和[第三轮](xlsx-hardening3.md)，本轮只改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增[集成测试](../../crates/db-io/tests/xlsx_hardening4.rs)和本页。沿用默认双向注册、现有接口和标准库。仍只读所有条目均为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`，不支持 deflate。

## 导入变化

- **ZIP 条目**　逐字节比对本地头和中央目录中的 DOS 修改时间与日期，包括未使用的条目。名称以 `/` 结尾，或创建系统为 DOS、NTFS、Unix 且对应属性标明是目录时，条目不能携带数据。时间戳只核对一致性，不换算日期。
- **结束记录**　归档注释尾部可能恰好含有完整的 22 字节结束记录样式。按注释长度、卷号、条目数和目录范围筛选候选，只解析一次中央目录。分卷和 ZIP64 标记仍报 `Unsupported`。条目损坏或归档截断在交付行前报 `InvalidData`。
- **共享字符串索引**　按 XML 解码片段累计数字，省去整串索引的临时字符串。只允许 ASCII 数字和首尾 XML 空白。前缀已达到实际 `si` 项数就报越界。CDATA、注释、处理指令和字符引用不会重置解析状态。前导零与首尾空白都计入长度。
- **公式与缓存**　省略公式类型时按 `normal` 处理。另支持 `array`、`dataTable` 和 `shared`。仅共享公式要求且允许 `si`，取值为 0 至 4,294,967,295 的十进制整数。它标识公式组，与 `t="s"` 单元格的共享字符串索引独立。只读本格缓存，不求值、不传播公式、不校验跨单元格的组关系。
- **类型**　非空的 `n` 缓存（含省略类型）须是十进制数，可有正负号、小数点和完整指数。允许 `+001.`、`.5` 等写法，拒绝非数字、非有限值和残缺指数。`b` 接受 `0`、`1`、`true`、`false`。校验时忽略首尾 XML 空白，返回值保留解码原文。空数值或布尔缓存仍为 NULL，显式空字符串缓存仍为空串。日期和错误值保持原文。未知单元格类型仍报 `Unsupported`。

## 新增边界

| 场景 | 实测 |
| --- | --- |
| 归档截断 | 逐字节截断含伪结束记录的 22 字节注释。另在保留真实结束记录、同步缩短目录长度的条件下，逐字节截断最后一条 65 字节中央目录记录，涵盖固定头、名称、扩展字段和多字节注释。均在首次行回调前拒绝。 |
| 单元格长度 | 含换行、CDATA 与字符引用的索引及四类缓存分别验证 32,767 个 UTF-16 代码单元可读，多 1 个即拒绝。导出验证等长的大整数、负指数和带大量前导零的指数，超限行未写出行标签。 |
| 数字精度 | 14 组公式缓存分别核对原值、导出 XML 的单元格类型和回读结果。覆盖 15 位与含尾零的 16 位、规范化指数 ±307 与 ±308、带指数的零、2⁵³ 及相邻整数。沿用既有导出规则，超出精度、指数范围或 JSON 数字语法的值写成内联文本，未经过浮点转换。 |
| 限行 | 后续行的类型、公式或缓存有误时，全读只交付先前的完整行。`Some(1)` 交付一行即停。要检查整个工作表需传 `None`。 |

## 本地验证 · 2026-12-30

首批 7 项新增测试在旧实现上均失败。扩充测试时复现了筛选结束记录导致分卷与 ZIP64 错误分类改变的问题，修复后本轮定向 **16 项全部通过**。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx_hardening4
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening4 --offline --locked -- -D warnings
```

| db-io 整包离线测试 | 通过数 |
| --- | ---: |
| 单元 / 文档 | 20 / 11 |
| CSV / 文本输入 / JSON / SQL | 58 / 20 / 61 / 44 |
| 流式 / 结构 / XML | 10 / 39 / 60 |
| XLSX 原始 / 第一轮 / 第二轮 / 第三轮 / 本轮 | 23 / 18 / 18 / 20 / 16 |
| **合计** | **418** |

整包 25 组共 **418 项通过，0 失败，0 忽略**。五组 XLSX 共 **95 项**，已包含本轮定向测试。开发构建与库、新增测试目标的 `-D warnings` 编译均通过。当前工具链未安装 rustfmt，未做自动格式检查。

只使用内存合成数据和项目离线缓存。未运行全量浏览器回归。真实 Excel、LibreOffice、原生桌面、Windows 真机、真实主机和真实数据库均未验收。
