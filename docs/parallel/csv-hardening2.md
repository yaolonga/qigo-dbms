# 第三十轮 · db-io CSV 导入导出加固（二）

分支 `parallel/csv-hardening2`，基线 `7bd37e9`。核对了 [CSV 格式](csv-io.md)、[首轮限长与定位](csv-hardening.md) 和 [通用文本检查](input-hardening.md)。改动限于 [CSV 策略](../../crates/db-io/src/csv.rs)、[新增集成测试](../../crates/db-io/tests/csv_hardening2.rs) 和本页。沿用标准库及现有注册表，前端下载路径未变。

## 导入

原有 35 项 CSV 集成测试已覆盖起始 BOM、混合换行、双写引号、空值、行宽、默认 8 MiB 记录上限和分块读写。本轮补充错误优先级及多种边界同时出现的情形。

- 普通导入读取字段正文时，遇到不可能属于 UTF-8 的字节 `C0`、`C1`、`F5` 至 `FF`，在预算内消费该字节即返回 `InvalidData`，后缀留给调用方。UTF-16/32 大小端 BOM 中的 `FE` 或 `FF` 因此能在后续引号之前报错。仍只接受 UTF-8。其他非法序列继续通过字段解码检查，已读部分有更早的坏序列时报告其物理行。
- 单字节缓冲下，空文件和仅 BOM 得到零列，BOM 后单个 CRLF 或 `""` 得到一个空名列，均无数据行。文件起始 BOM 与引号内 U+FEFF 同时出现时只移除前者。混用 CRLF 和 LF，保留引号内换行、双写引号、NULL 和空串的区别。
- 跨行表头和两条数据后，第 3 条数据从物理行 6 开始。缺列和多列分别定位字段 3 和 4，下一条记录未消费。`Some(2)` 在错误记录前停止。
- `Registry::import` 继续保留合法 UTF-8 中的控制字符。需要限制原始控制字符、总字节数及物理行长度时使用 `Registry::import_text_with_limits`。

## 电子表格导出

默认 `Csv` 保留原文。显式注册 `Csv::spreadsheet()` 后，对表头和数据检查 `= + - @` 及全角 `＝ ＋ － ＠`。检测时跳过开头连续的 Unicode 空白、控制字符、U+FEFF、U+061C、U+200B–200F、U+202A–202E、U+2060 和 U+2066–2069。命中时把一个 ASCII 单引号放在整段原文之前，保留前导字符。负数也会改变，回读保留单引号，再次导出不会重复添加。此策略只能降低公式注入风险，处理不可信文件仍应按文本导入。

新增 `Csv::spreadsheet_with_limits(列数, 解码字段字节数, 编码记录字节数)`，只注册为导出器。回读可用同参数的 `Csv::with_field_limits`。新增单引号同时占用字段和记录各 1 字节。例如 `＝1` 原文占 4 字节，加前缀后占 5 字节，单列记录加包围引号共 7 字节，结束符另计。该示例已纳入 Rust 文档测试。

预检覆盖整条记录。测试中 21,843 个 U+200B 后接全角等号、双引号及 CRLF，原文 65,535 字节。加前缀后字段 65,536 字节，前置一列 NULL 后记录 65,540 字节，恰好到限可往返。任一上限少 1 字节会保留已写完整行且不写失败行。表头超限时未拉取数据行，输出为零字节。底层写入失败仍可能留下部分输出。

## 验证记录 · 2026-12-30

Rust 和 Cargo 均为 1.101.0。分两次先跑新增用例，分别复现 3 项公式前缀遗漏和 2 项非法编码被引号或超限错误掩盖的问题。修复后在工作树根目录单并发离线执行以下验证。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test csv_hardening2 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

| db-io 整包 | 基线 | 本轮 |
| --- | ---: | ---: |
| 单元 | 20 | 20 |
| CSV 集成 | 35 | 47 |
| 其他集成 | 235 | 235 |
| 文档 | 10 | 11 |
| **通过 / 失败 / 忽略** | **300 / 0 / 0** | **313 / 0 / 0** |

新增 12 项集成和 1 项文档测试，已计入整包。开发构建、库与新增测试的 `-D warnings` 编译及文档构建均通过。工具链未安装 rustfmt，未执行自动格式化。

仅使用本地内存假数据。原生桌面、真实主机、真实数据库和电子表格软件均未验收，未跑全量浏览器回归。
