# db-io 的 XLSX 导入

在 `parallel/xlsx-import` 分支上，`Registry::default()` 已注册 `Xlsx` 导入器。可用 `registry.import("xlsx", &mut reader, limit, on_row)` 读取本库导出的工作簿。实现只使用 Rust 标准库，沿用现有 `Cell`、`Row` 和 `ImportSink` 接口。

**Excel 常用的 deflate 压缩目前不受支持。** 仅接受所有条目均为 stored（方法 0）的单卷 ZIP32。任何条目使用 deflate（方法 8），包括混合压缩包，都会在首次回调前返回带有 `deflate` 提示的 `ErrorKind::Unsupported`。加密、分卷、ZIP64 和其他压缩方法也不在支持范围内。

## 工作表和表头

- 固定读取 `xl/worksheets/sheet1.xml`，按需引用 `xl/sharedStrings.xml`。不根据工作簿关系选择活动表，不合并多个工作表，也不校验完整的 OOXML 包结构。
- 首个实际出现的 `row` 是表头，保留重名和列序。空表头单元格映射为空列名。只有表头时返回列名和 0 行，空 `sheetData` 返回 0 列 0 行。
- 按 A1 坐标放置单元格，允许行内乱序。省略坐标时顺次定位。行内缺列和尾部缺列补 NULL，超出表头宽度、重复坐标、行号冲突或倒退均报错。显式空行保留，跳过的行号不生成额外记录。
- 空 `<c/>` 为 NULL，空的内联字符串和共享字符串为 `Some("")`。支持 UTF-8 XML、命名空间前缀、富文本片段、CDATA、五种预定义实体、十进制及十六进制字符引用。禁用 DTD 和外部实体。
- 数值、布尔值、日期和错误值按缓存的 `<v>` 原文读取，不做浮点转换或样式格式化。公式只读缓存值，无缓存返回 NULL，不执行公式。

## 读取、错误和上限

`BufRead` 不提供随机定位。导入器先缓存有上限的归档，再核对 ZIP 结束记录、中央目录、本地头、条目边界、CRC32 和可选的数据描述符。支持描述符带签名或省略签名。对可从缓冲区前缀识别的非 ZIP 输入，返回 `Unsupported` 并保留输入。损坏的 ZIP 记录、XML 结构错误、非法引用和超过资源限制返回 `InvalidData`。

完成 ZIP 校验、共享字符串解析和工作表 UTF-8 检查后才逐行回调。`Some(0)` 只解析表头，`Some(n)` 只计数据行，达到上限后停止解析剩余行。需要检查整张工作表时用 `None`。输入错误和回调错误直接返回，已提交的行不自动回滚。

| 检查项 | 上限 |
| --- | --- |
| 归档大小和条目数 | 64 MiB，4,096 个条目 |
| 行号和列号 | 1,048,576 行（含表头），16,384 列（XFD） |
| 数据单元格 | 补齐缺列后累计 16,777,216 个，不含表头 |
| 共享字符串 | 1,048,576 项，按引用累计复制最多 64 MiB UTF-8 文本（含表头） |
| XML 结构 | 嵌套 64 层，每个元素 128 个属性 |

## 验证记录 · 2026-12-30

在本工作树根目录执行，借用主线的只读离线缓存。只使用合成数据。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
```

| 验证项 | 实测 |
| --- | --- |
| 修改前的 db-io 基线 | 35 项通过，0 失败，0 忽略 |
| 修改后的 db-io 整包测试 | **54 项通过，0 失败，0 忽略**。单元 20 项、流式集成 10 项、xlsx 集成 23 项、文档 1 项 |
| 构建 | 开发构建和库的 `-D warnings` 编译均通过 |
| 新增 19 项 xlsx 测试 | 覆盖导出往返、单字节缓冲、空表、中文、空串与 NULL、数字原文、共享字符串、稀疏坐标、限行、读错误、回调中止、ZIP 损坏、deflate、XML 错误和资源上限 |
| 独立抽查 | 用 Python `struct` 和 `zlib` 在内存中构造 ZIP，交给链接本库的 Rust 程序。stored 和带数据描述符的样本各读到 3 列 1 行。全 deflate 和混合压缩样本均明确拒绝，回调 0 次。64 MiB 加 1 字节的输入被拒绝。这些抽查未计入 Cargo 测试数 |

当前工具链缺少 rustfmt 和 Clippy 组件，未运行这两项检查。未实机验收 Excel 或 LibreOffice 生成的工作簿、原生桌面、真实主机或真实数据库。未接入 UI 和 IPC，未运行全量浏览器回归。
