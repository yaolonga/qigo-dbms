# 第三十六轮 · db-io 的 JSON 导入导出加固（四）

分支 `parallel/json-hardening4` 起点为 `2a013ef`。对照[第一轮](json-hardening.md)、[第二轮](json-hardening2.md)和[第三轮](json-hardening3.md)，本轮在 [JSON 策略](../../crates/db-io/src/json.rs) 修复读写边界，新增 [12 项集成测试](../../crates/db-io/tests/json_hardening4.rs)。沿用原有布局、注册方式、公开接口、数字语法和解码后字节限额。

## 复现与修复

首批 4 项测试在原实现上均失败。修复导入后这 4 项通过，再加入的 2 项长字符串导出测试复现了写入过大和过碎的问题。

- **首次 EOF**　原实现可能把 EOF 后追加的数字拼到截断的行里，也可能把追加的文档误报为尾随数据。现在逐字节预读和批量复制 ASCII 共用首次 EOF 状态，只对本次导入生效。两种布局分别在每个字节位置切开，使用单字节和整段缓冲模拟 EOF 后追加剩余输入。截断位置、已交付行数和未读后缀均符合预期。正常结束和读取器主动返回的 `UnexpectedEof` 分别验证，后者保留原错误。
- **固定成员名**　解码完 `columns` 或 `rows` 后只可能接结束引号。若此处有多余字符，即使是残缺的反斜杠转义，也在起始引号处报成员名错误，多余字节未读。直接到 EOF 仍报截断。只有名称完整匹配并已闭合，才可能报重复键。
- **长字符串**　列名和值按字符边界分块，单次请求最多写 8,192 字节。普通文本直接借用原切片，遇到转义才使用可在本行复用的缓冲区。原先一段普通文本单次写入 106,499 字节。含 C0、DEL、C1、双引号、反斜杠和表情的样本重复 8,192 次，输出共 262,176 字节，测试写入器的调用次数从 163,852 次降至 45 次。逐字节核对并经 `import_text_with_limits` 回读。写入中途空间用尽时只留下对应前缀，返回 `WriteZero`，不拉取下一行。

## 交叉边界

| 边界 | 实测行为 |
| --- | --- |
| 重复键和 Unicode | U+20000 与后接变体选择符 U+E0100 的同一字符可分别建列。原始字符与两对混合大小写的代理项转义按解码结果匹配。前值为 NULL 或空串时重复键都在冒号前被拒绝。字段内的 U+FEFF 保留。 |
| 代理对 | 高代理项后用双反斜杠或 `\u005c` 拼接低代理项均失败。分别在对象键和位置值中检查错误位置及未读后缀。 |
| 数字精度与指数 | 两个数的尾数末位相差 1，指数各带 4,096 个前导零，均按原文保留。两种布局在记录限额恰好用完时可往返。少 1 字节时，导入保留指数最后一位，导出保留表头，错误行未写入。 |
| 嵌套、NULL 与空串 | 第一格的 `-1.2E+34` 正好用完 8 字节。第二格的 `null` 和 `""` 仍分别得到 `None` 和空文本。裸数字 `0` 超限，嵌套的 `[` 和 `{` 仍报嵌套错误并留在输入中。 |

## 离线验证 · 2026-12-30

Rust 1.101.0，使用项目已有的离线缓存，构建产物和临时文件位于本工作树，构建与测试串行运行。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test json_hardening4
cargo build -p db-io --offline --locked
cargo test -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --offline --locked --no-deps
```

| 检查 | 实跑结果 |
| --- | --- |
| 第四轮 JSON 集成测试 | 12 项通过，0 失败，0 忽略 |
| JSON 集成测试合计 | 73 项通过，原有 24 项与四轮加固的 18、11、8、12 项，均已计入整包 |
| 最终 db-io | **414 项通过，0 失败，0 忽略**。20 项单元、383 项集成、11 项文档测试 |
| 构建和警告检查 | 库构建通过，库编译和文档生成均通过 `-D warnings` 检查 |

仅用合成数据。工具链缺少 rustfmt 组件，未执行自动格式检查。未安装系统包，未跑全量浏览器回归。原生桌面、Windows 真机、真实主机和真实数据库均未验收。
