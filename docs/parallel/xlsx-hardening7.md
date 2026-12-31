# 第四十五轮 · db-io XLSX 导入导出第七轮加固

分支 `parallel/xlsx-hardening7`，基线 `0310321`。对照[第六轮记录](xlsx-hardening6.md)和既有 125 项 XLSX 集成测试，本轮只改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增[第七轮集成测试](../../crates/db-io/tests/xlsx_hardening7.rs)和本页。沿用标准库、默认双向注册及现有限额。导入仍限全部条目均为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`。

## 本轮改动

- 第六轮已检查跨 XML 片段的数值和布尔缓存。本轮让普通文本与 CDATA 按最多 8,192 字节的连续片段交给解码器。保留 UTF-8 字符边界，识别跨分界的 CRLF、字符引用、CDATA 结束符和 SpreadsheetML 转义。遇到未闭合实体，后续实体或标签里的分号不能补齐它。
- 同一片段跨过 32,767 个 UTF-16 代码单元时，先校验限额内的前缀。非法数值前缀不会被后续超长文本掩盖。导出同样先检查限额内的 XML 控制字符，表头失败时不写 ZIP 也不拉取数据行。仍先完成整个归档的 ZIP 校验与相关 XML 的 UTF-8 检查，再逐行回调。
- 读到数据行开始标签后先按表头宽度扣减单元格额度，再解析行内数据和复制共享文本。16,383 列的表头加 1,024 条空行后只剩 1,024 格，下一行直接报 `InvalidData`，不会因首格类型未知而报 `Unsupported`。此前 1,024 条完整行均已交付。

首批 7 项新增测试在旧实现上全部失败。修复后这 7 项和后续补充的 10 项都通过。

## 新增验证

| 边界 | 合成样本与结果 |
| --- | --- |
| 截断与超限 | 未闭合 CDATA 包含 16,383 个表情和 CRLF 时，规范化后恰好 32,767 个单位，报截断。再加 TAB 或表情先报超长。数值、布尔、共享索引和未引用的共享文本、注音中的非法前缀也先于缺失的结束符报错。 |
| Unicode 与控制字符 | 以 32,768 个前导零构造十进制和十六进制字符引用，U+10FFFF 计两个单位。超出 Unicode 范围、孤立代理项、NUL 和整数溢出均拒绝。跳过的元数据也检查 U+001F、U+FFFE、U+FFFF。 |
| 空输入与空值 | 空表根元素内外的大段 XML 空白可读，根外的空 CDATA、字符引用、U+0085、U+00A0 和 NUL 均拒绝。六个空列名下，显式空字符串缓存、空共享字符串和空内联文本保留空串，缺值及空数值缓存保留 NULL。零字节文件的探测沿用第六轮测试。 |
| 重复列与回读 | 将代理对转义的 15 个切分位置分别对齐 8,192 字节分界。乱序的两列解码为同名，空串和 NULL 交叉排列，导出后按位置回读一致。 |
| 数值边界 | 7 组长指数跨过分界，核对 15 与 16 位有效数字、规范化指数 ±307 与 ±308、负零和指数符号。逐格核对输出为数值或内联文本，回读保留原文。 |
| 超长字段与短写 | 恰好 32,767 个单位的表情、转义字面量、回车和中文混排字段，写入器交替返回 `Interrupted` 和最多 31 字节的短写。整个 ZIP 与正常写入逐字节相同，CRC、偏移和内容通过回读校验。 |
| 限行 | 后续行的布尔值跨分界后非法，末尾再接控制字符、非法 CDATA 结束符或截断标签。全读只交付前一条完整数据，`Some(0)` 只取表头，`Some(1)` 取一行后停止。 |

## 本地验证 · 2026-12-30

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx_hardening7
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening7 --offline --locked -- -D warnings
```

| db-io 整包离线测试 | 通过数 |
| --- | ---: |
| 单元 / 文档 | 20 / 11 |
| CSV / 文本输入 / JSON / SQL | 87 / 20 / 94 / 44 |
| 流式 / 结构 / XML | 10 / 39 / 93 |
| XLSX 原始 / 第一轮 / 第二轮 / 第三轮 / 第四轮 / 第五轮 / 第六轮 / 本轮 | 23 / 18 / 18 / 20 / 16 / 15 / 15 / 17 |
| **合计** | **560** |

实跑 **37 组，560 项通过，0 失败，0 忽略**，其中单元测试 20 项、集成测试 529 项、文档测试 11 项。XLSX 八组共 **142 项**，已包含单独运行通过的本轮 **17 项**。离线开发构建通过，库和新增集成测试目标均通过 `-D warnings` 编译。当前工具链未安装 rustfmt，未做自动格式检查。

仅使用内存合成数据和项目离线缓存。未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、Excel 和 LibreOffice 均未验收。
