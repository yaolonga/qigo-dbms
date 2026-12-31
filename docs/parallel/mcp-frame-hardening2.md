# db-mcp 标准输入分帧加固（二）

第三十一轮，分支 `parallel/mcp-frame-hardening2`，基线 `1d54ca9`。改动限于[分帧读取器](../../crates/db-mcp/src/frame.rs)、[新增集成测试](../../crates/db-mcp/tests/frame_hardening2.rs)和本文。

## 分帧约定

沿用 [README 的 stdio 约定](../../README.md#mcp-标准输入分帧与恢复)和[首轮分帧说明](frame-hardening.md)。每个 LF 结束一行，行尾计入 1 MiB，EOF 交付非空末行。首轮已测普通空行、同一行双请求、非法 UTF-8、EOF 截断、超长恢复等，`Content-Length` 只测了与 JSON 同行的前缀。

本轮核对独立的 `Content-Length` 行。服务没有长度头模式，始终按实际字节分帧。例如发送 `Content-Length: 0\r\n\r\n` 后再发一行合法的 `ping`，头行和空行各返回一次 `-32700`，随后正常响应 `ping`。声明长度不会触发预分配、等待或跳过后续字节。合法 JSON 字符串中的同名文本原样保留。

## 本轮改动与覆盖

旧读取器限制了行长，但 `Vec` 扩容还会受分块位置影响。新增单元测试用超长数字头行复现，首块 524,289 字节时旧实现排空后仍保留 **1,048,578 字节**容量。现在先读取至多 512 KiB，读满且没有 LF 才用 `reserve_exact` 预留至 1 MiB 并继续读取。短行无需预分配整帧。单元测试从空缓冲开始核对三处分块后的容量、排空和下一帧，并在两段读取的边界检查 LF 后不探读、连接中断时清空缓冲。容量数字指行缓冲区的 `Vec::capacity()`，不代表进程总内存。

新增 7 项集成测试通过 `Server::serve` 输入内存假字节流，逐条比较完整响应，检查审计为空。假执行器遇到连接清单或数据库访问即失败。

| 场景 | 验证结果 |
| --- | --- |
| 12 种声明值 | 包括空值、零、正负号、小数、指数、混杂字符、逗号分隔、实际请求长度、超过 1 MiB、`u64::MAX` 和再加一。头行和空行分别报错，后续请求成功。 |
| 大小写、额外空白及冲突的重复头 | 整块输入与单字节读取的响应顺序相同。合法请求前后允许 JSON 空白。 |
| 实际头行长含 CRLF | 1,048,576 字节返回 `-32700`，1,048,577 字节只返回一次 `-32600`。两者 ID 均为 `null`，后续空行与请求仍独立处理。 |
| 512 KiB 交界 | 在汉字首字节之后或 CR 与 LF 之间切开，两条合法请求均成功。 |
| EOF 截断 | 半个头名、缺 LF 的头行、未完成的 UTF-8、空行后无正文、半个 JSON 字符串和完整无换行请求逐项核对。 |
| 粘包与空帧 | 跨 LF 的 UTF-8 残片分别报错，LF 和 CRLF 空行各自报错，通知静默，前后成功响应保留各自 ID。 |
| 元数据内非法 UTF-8 | 即使位于会被忽略的 `params._meta` 内，整行仍返回 `-32700`，不回显 ID，下一行正常。 |

## 离线验证 · 2026-12-30

Rust / Cargo 1.101.0。工作树无独立 `.local/cargo`，仅通过本树 `target/cargo-home/registry` 下的链接复用项目离线索引和包缓存。依赖解包、构建与临时文件均在本树 `target` 内。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$CARGO_HOME/registry" "$TMPDIR"
for dir in index cache; do
  test -d "$CARGO_HOME/registry/$dir" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
done
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --offline --locked --test frame_hardening2
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test frame_hardening2 --offline --locked -- -D warnings
cargo test -p db-mcp --offline --locked
```

- 修复前加入容量断言后，库单元测试 33 项通过、1 项失败。修复后分帧单元 8 项、新增集成 7 项全部通过。构建与两个目标的 `-D warnings` 编译通过。
- 整包 **104 项通过，0 失败，0 忽略**。库单元 34，分帧集成 10 + 7，RPC 13，SQL 11 + 14，stdio 1，工具 14。二进制单元和文档测试各 0 项。定向测试已计入整包。
- 另用 Node.js 22.14.0 空环境启动本地 `target/debug/db-mcp`。只写入混合大小写、声明值为 2⁶⁴ 的头行，保持 stdin 打开，在发送空行和正文之前已收到 `-32700`。全程 8 帧、7 条响应（2 成功、4 条 `-32700`、1 条 `-32600`）、1 条通知静默，stderr 0 字节，退出码 0。此项单独统计。

仅用假数据。工具链未安装 rustfmt，未做自动格式检查。未运行全量浏览器回归，原生桌面、真实主机与真实数据库均未验收。
