# db-mcp 标准输入分帧加固（三）

第三十四轮，分支 `parallel/mcp-frame-hardening3`，基线 `856a1a5`。本轮仅改[读取器及单元测试](../../crates/db-mcp/src/frame.rs)，新增[集成测试](../../crates/db-mcp/tests/frame_hardening3.rs)和本文。

## 协议与缓冲

沿用 [README 的 stdio 约定](../../README.md#mcp-标准输入分帧与恢复)。[首轮](frame-hardening.md)已测拆包、粘包、空行、非法 UTF-8、截断和正常请求的长度边界。[第二轮](mcp-frame-hardening2.md)已测 12 种长度声明、头名大小写、空白、重复头和实际头行长度。每个 LF 结束一帧，行尾计入 1 MiB，EOF 交付非空末帧。`Content-Length` 仍按普通输入行处理。

旧读取器即使从当前输入块就能判定超限，也会先复制到 1 MiB。现在先在 `fill_buf` 借出的字节中找到第一个 LF，按剩余字节预算判断是否复制。当前片段已超限时，若片段包含 LF 就停在该处，否则继续排空到 LF 或 EOF。只有实际需要越过 512 KiB 且容量不足时才预留到 1 MiB。已分配的容量继续复用。

新增两项容量断言。修复前分帧单元测试 8 项通过、2 项失败。整块超长头使空缓冲容量从 0 增至 1,048,576 字节，恰好 512 KiB 后 EOF 也使容量从 524,288 增至 1,048,576 字节。修复后两者分别保持 0 和 524,288 字节。另核对 32 字节和 512 KiB 前缀之后的超限块、跨块排空及超限 LF 后不探读下一帧。数字仅指行缓冲的 `Vec::capacity()`，分块到达时仍需缓存尚未判定超限的前缀。

## 新增集成覆盖

6 项测试经 `Server::serve` 输入内存假字节流，比较整块和分块的结果，断言审计为空。假执行器遇到连接清单或数据库访问即失败。

| 场景 | 实测结果 |
| --- | --- |
| 声明长度恰好等于第一个 JSON、混合大小写和空白的 128 位十进制负数、含 NUL 的异常值 | 头行、空行和同行紧邻的两个 JSON 各报一次 `-32700`。即使在两个 JSON 之间拆包也不会分派其中任何一个。下一行请求正常。 |
| 巨大负数头以空白和 CR 结束，随后 EOF | 实际 1,048,576 字节报 `-32700`，1,048,577 字节报 `-32600`。 |
| 制表符填充的 CRLF 空白行 | 到限报 `-32700`，仅 LF 超限时报 `-32600`。紧随的空帧单独报错，末帧成功。 |
| 请求 ID 内的 Unicode 转义在低代理项中截断，随后 EOF | 到限只报一次 `-32700`，超一字节只报一次 `-32600`。 |
| 请求 ID 末尾出现超出 U+10FFFF 的四字节序列 | 到限报 `-32700`，超一字节报 `-32600`。错误 ID 均为 `null`，不回显损坏内容，下一空帧与后续请求保持独立。 |
| 初始化确认通知与工具发现粘包 | 通知超一字节时返回 `-32600`，随后 `tools/list` 仍返回 `-32002`。恰好到限的通知静默生效，随后可列出工具。 |

## 离线验证 · 2026-12-30

Rust / Cargo 1.101.0。本树无独立 `.local/cargo`，按第二轮方式在本树 `target/cargo-home/registry` 下链接项目离线索引与包缓存。依赖解包、编译与临时文件均在本树 `target` 下。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$CARGO_HOME/registry" "$TMPDIR"
for dir in index cache; do
  test -d "$CARGO_HOME/registry/$dir" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
done
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --offline --locked --test frame_hardening3
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test frame_hardening3 --offline --locked -- -D warnings
cargo test -p db-mcp --offline --locked
```

- 分帧单元 10 项、新增集成 6 项全部通过，均已计入整包。构建和两个目标的 `-D warnings` 编译通过。
- 整包 **133 项通过，0 失败，0 忽略**。库单元 36，分帧集成 10 + 7 + 6，RPC 13，SQL 11 + 14 + 11，stdio 1，工具 14 + 10。二进制单元和文档测试各 0 项。
- 另用 Node.js 22.14.0 空环境启动本地 `target/debug/db-mcp`。只发超限负数头行，保持 stdin 打开，在发送空行前已收到 `-32600`。再核对恰好到限的 U+10FFFF 与越界编码、空行、通知、同行双请求、超限空白行、恢复请求和截断末帧。共 9 帧，8 条响应（2 成功、4 条 `-32700`、2 条 `-32600`），1 条通知静默，stderr 0 字节，退出码 0。此项单独统计。

仅用假数据。当前工具链未安装 rustfmt，未执行自动格式检查。未运行全量浏览器回归，原生桌面、真实主机、真实数据库均未验收。
