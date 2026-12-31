# 第三十九轮 · db-io XLSX 导入导出第五轮加固

分支 `parallel/xlsx-hardening5`，基线 `e6f5788`。核对[第四轮记录](xlsx-hardening4.md)和前四轮测试后，只改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增[集成测试](../../crates/db-io/tests/xlsx_hardening5.rs)和本页。沿用标准库、默认双向注册和原有接口。仍只读全部条目为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`。

## 字符串与兼容性

导入内联、共享、注音文本的每个 `t` 和 `t="str"` 的缓存 `v` 时，先做 XML 换行规范化和实体解码，再识别 SpreadsheetML 的 `_xHHHH_`。小写 `x` 后是四个十六进制数字，表示一个 UTF-16 代码单元。跨注释、处理指令、CDATA 和字符引用保留解析状态，每个文本元素单独结束。只暂存未完成的转义前缀和待配对的高代理项。数值、布尔值、共享字符串索引仍按原语法检查。

**旧文件的兼容性变化**　旧版直接写出的 `_x0041_` 与外部文件用该转义表示的 `A` 无法区分，现在均读成 `A`。新版导出把字面量开头的下划线写成 `_x005F_`，表头和数据均适用。导入只解码一次。下表列出工作表 XML 中的实际文本及本库读取结果。

| XML 中的文本 | 读取结果 |
| --- | --- |
| `_x005F_x0041_` | 字面量 `_x0041_` |
| `_xD83D__xDE42_` | `🙂`，占两个 UTF-16 代码单元 |
| `_x000D_` | 回车 |
| `_x0000_` 或孤立的 `_xD800_` | `InvalidData` |
| `_x0041` | 原文保留，缺少结尾下划线 |

## 新增边界

| 场景 | 验证内容 |
| --- | --- |
| ZIP 截断与伪结束记录 | 5 组注释尾部记录均声明非零条目，目录范围算术成立。按每条至少 31 字节本地记录、47 字节中央记录和首个目录签名排除不可能的候选。完整注释回读原行，截掉最后一个字节均在回调前拒绝。仍只解析一次中央目录。 |
| Unicode 与控制字符 | 在代理对转义的 15 个切分位置插入 XML 片段。核对 U+10000、U+10FFFF、相邻及重叠标记。转义的 29 个禁用 C0 字符和 U+FFFE、U+FFFF 在字符串缓存及未引用的共享文本和注音中都被拒绝。后续行出错时仅交付已完成的行，限行仍可提前停止。 |
| 空输入与重复列 | 仅有 BOM、声明、注释、处理指令和空白的 XML 缺少根元素。合法空表返回零列零行。空文本、缺缓存和 NULL 分开处理。三种编码解码成同名列后按位置保留，大小写、补零、字符引用和隐式列产生的重复坐标仍被拒绝。 |
| 超长字段 | 富文本跨段累计，注音单独计数。解码后 32,767 个 UTF-16 代码单元通过，多一个拒绝。4,681 个字面量 `_x0000_` 恰好到限，导出扩写后表头和数据均可回读。超限行未写出行标签。 |
| 数值边界 | 32,767 字符的小数含 32,743 个小数前导零和 15 位有效数字。五位指数抵消前导零后，规范化指数 ±307 导出为数值，±308 为内联文本，均按原文回读。转义数字不能绕过数值、布尔和共享索引检查，解码得到的公式样式文本仍按文本导出。 |

## 本地验证 · 2026-12-30

首批 7 项新增测试在旧实现上复现问题，修复并补齐边界后，本轮定向 **15 项通过，0 失败，0 忽略**。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx_hardening5
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening5 --offline --locked -- -D warnings
```

| db-io 整包离线测试 | 通过数 |
| --- | ---: |
| 单元 / 文档 | 20 / 11 |
| CSV / 文本输入 / JSON / SQL | 69 / 20 / 73 / 44 |
| 流式 / 结构 / XML | 10 / 39 / 70 |
| XLSX 原始 / 第一轮 / 第二轮 / 第三轮 / 第四轮 / 本轮 | 23 / 18 / 18 / 20 / 16 / 15 |
| **合计** | **466** |

整包实跑 **29 组，466 项通过，0 失败，0 忽略**。其中 XLSX 六组共 **110 项**，已含本轮定向的 15 项。离线开发构建通过，库和新增集成测试目标均通过 `-D warnings` 编译。当前工具链未安装 rustfmt，未做自动格式检查。

只使用内存合成数据和项目离线缓存。未运行全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、Excel 和 LibreOffice 均未验收。
