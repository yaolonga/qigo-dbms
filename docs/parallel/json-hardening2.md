# 第三十轮 · db-io 的 JSON 导入导出加固（二）

在 `parallel/json-hardening2` 起点 `7bd37e9` 核对了 [JSON 布局](json-io.md)、[第一轮加固](json-hardening.md) 和[文本输入限额](input-hardening.md)。本轮只调整 [JSON 策略](../../crates/db-io/src/json.rs)，新增 [11 项集成测试](../../crates/db-io/tests/json_hardening2.rs)。默认注册、公开接口、数字语法和解码后文本限额保持不变。

## 四项修复

首批四项测试在旧实现上全部失败。修复后通过。

- **导出再导入**　原来转义输入的 DEL 和 C1 会在导出时变成原始控制字符，导致 `Registry::import_text_with_limits` 拒绝回读。现在列名和值中的 U+007F 至 U+009F 全部写成 `\uXXXX`。33 个字符与中文、U+00A0 和表情混排，在单值和记录限额恰好等于解码长度时往返一致。转义会增加文件字节数，原始输入和物理行限额仍按实际字节计。
- **原始 UTF-8**　普通 `Registry::import` 读到 `E0 9F`、`ED A0`、`F0 8F`、`F4 90` 时已可确定编码非法。现在错误指向序列首字节，即使文件到此结束也不会误报截断。单字节缓冲和整段输入均保留后缀。
- **Unicode 转义**　孤立的低代理项前缀（如 `\uDC`）和高代理项后不可能配对的前缀（如 `\uD800\u0`）立即报错。仍可能补全的原始字符和转义键逐字节截断时，错误指向下一个应读字节。另用标准库 UTF-16 编码生成 16 组代理对，覆盖高位 D8 至 DB 和低位 DC 至 DF 的组合。
- **外层数组截断**　数组刚开始或已交付完整行后缺少 `]`，只报物理行和 UTF-8 字节列。已读行间逗号时另报下一行的逻辑行号。例如 `[{}` 和 `[{},` 都已交付一行，前者报第 4 字节，后者报第 5 字节、逻辑第 2 行。两种布局均验证了 BOM、CRLF 和尾部空白。

## 沿用的规则与新增交叉验证

| 边界 | 本轮实测 |
| --- | --- |
| 嵌套深度 | 根容器算第 1 层。位置表最多 3 层，对象数组最多 2 层。已有测试覆盖 65,536 层输入。本轮把原始输入限额设在单元格的首个 `[` 或 `{`，空数组和空对象也立即拒绝，起始符未消费。字符串内的转义括号仍是文本。 |
| 重复键 | `"\u0000"` 与 `"\\u0000"` 解码后分别是 NUL 和六个可见字符。后者与 `"\u005cu0000"` 重复。原值为 NULL，原始限额正好到重复键末尾时，仍定位到重复键开头，冒号未读。 |
| 精度与大整数 | 两种布局各导入 14 个原生数字，包括 2⁵³ 和相邻整数、有符号及无符号 64 位边界、2¹²⁸、相邻小数以及极小和极大指数。逐字比较导出的带引号文本和回读单元格。 |
| NULL 与缺键 | 首行空名和中文键均为 NULL，次行换序给出空串和文本 `"null"`。第三行只给其中一个 NULL 或给空对象，均在 `}` 报缺键。前两行已交付，第三行未回调。 |
| 空数组与空对象 | 两个空行 `[]` 或两个空对象 `{}` 均计两行零列。限两行时保留分隔符及后缀。完整读取时第三行新增 NULL 字段，分别报行宽超限和未知键。 |

## 离线验证 · 2026-12-30

Rust 1.101.0，使用已有项目缓存，构建和测试串行执行。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test json_hardening2
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --offline --locked --no-deps
```

| 检查 | 结果 |
| --- | --- |
| 改动前 db-io | 300 项通过，0 失败，0 忽略 |
| JSON 集成 | 53 项通过，含原有 24 项、第一轮 18 项和本轮 11 项 |
| 最终 db-io | **311 项通过，0 失败，0 忽略**。20 单元、281 集成、10 文档。JSON 集成已计入总数 |
| 构建与警告 | 库构建、库编译和文档的警告检查均通过 |

仅用合成数据。工具链未安装 rustfmt，未执行自动格式检查。未安装系统包，未跑全量浏览器回归。原生桌面、真实主机和真实数据库均未验收。
