# db-mcp 的 stdio 分帧与错误恢复

第二十四轮，分支 `parallel/frame-hardening`，基线 `cd12c84`。改动限于[分帧读取器](../../crates/db-mcp/src/frame.rs)、[集成测试](../../crates/db-mcp/tests/frame_hardening.rs)和本文。

## 协议与边界

[服务入口](../../crates/db-mcp/src/rpc.rs)按 LF 分隔 UTF-8 JSON-RPC 2.0 消息（NDJSON），没有长度头或 `Content-Length` 字段。读取器先拼完整行，随后由 `serde_json` 解析。响应按行编码，每条追加一个 LF 并刷新输出。

单个输入帧最多 **1,048,576 字节**。读取器最多向行缓冲区追加这么多字节。达到上限且末字节为 LF 时立即交付。达到上限但尚无 LF 时，只有紧接 EOF 才接受该帧。若还有数据，直接排空到首个 LF 或 EOF，连第一个超额字节也不追加到缓冲区。超长、EOF 或读取失败返回时，缓冲区长度为零。复用已分配的容量。

| 输入或故障 | 结果 |
| --- | --- |
| 任意位置拆包，包括多字节字符、转义序列和 CRLF 中间 | 等待整帧，CR 和 LF 各计 1 字节。无换行的非空末帧在 EOF 时处理一次。 |
| 一次读取多行，或同一行紧挨两个 JSON 值 | 多行依次处理。同一行的两个值只产生一次解析错误，单独的 CR 不分帧。 |
| 空输入、末尾 LF 后的 EOF | 正常结束，无额外响应。 |
| 空行、纯空白、非法 UTF-8、损坏的行首、截断 JSON | 每个坏帧返回一次 `-32700 Parse error`，ID 为 `null`。下一行继续解析。 |
| JSON 可解析，但协议版本或方法类型有误 | 返回 `-32600 Invalid Request`，保留可用的请求 ID。 |
| 超长帧，包括仅因末尾 LF 超限 | 每帧返回一次 `-32600`，ID 为 `null`。大小检查先于解析，帧尾即使形似合法请求也不执行。 |
| I/O 中断、连接重置或写满 | 读取和排空遇到 `Interrupted` 会重试。连接重置时返回原 I/O 错误。输出写满时停止，不消费下一条请求。 |

错误定位以当前帧为单位。单元测试用单字节缓冲区读取前后有正常帧的坏行，核对空格和制表符后的 `!` 位于 JSON 第 1 行第 3 列，另一帧的非法 UTF-8 起始偏移为 2（从 0 计）。这些位置仅用于验证。线上响应沿用固定错误消息，不回显损坏内容或新增位置字段。

## 离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0，使用项目离线缓存，构建和测试均为单并发。在本工作树根目录运行以下命令。

```bash
export CARGO_HOME="$PWD/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --test frame_hardening --offline --locked
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test frame_hardening --offline --locked -- -D warnings
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前整包 | 53 项通过，0 失败，0 忽略。 |
| 旧实现加首批分帧断言 | 5 项中 2 通过、3 失败。超长帧（有或无 LF）和读取中途断流均会留下部分字节。 |
| 分帧单元测试 | 7 项通过。包括已预留 1 MiB 的缓冲区处理超长帧时不扩容、恰好到限的完整帧不探读后续输入、读取及排空时的中断和重置。 |
| 新增集成测试 | 10 项通过。经 `Server::serve` 遍历样例每个字节切分点，分别核对 LF、CRLF 和无换行的上限前后各 1 字节及恰好到限。输出端每次只接受 1 字节，核对响应边界、刷新、ID、错误码和审计为空。 |
| 构建和警告检查 | `cargo build` 通过。库和 `frame_hardening` 集成测试目标均通过 `-D warnings` 编译。 |
| 改动后整包 | **68 项通过，0 失败，0 忽略**。库单元 32（含分帧 7）、分帧集成 10、SQL 拦截 11、stdio 进程 1、工具 14。二进制单元测试和文档测试各 0 项。 |

另用 Node.js 22.14.0 在空环境启动本地 `target/debug/db-mcp`，不计入 Cargo 数字。首帧恰好 1 MiB，在表情字符内部和 CRLF 之间拆开发送，保持 stdin 开启即收到正确响应。后续包含损坏行首、空行、错误版本、非法 UTF-8、同一行双请求、连续超长帧、通知和恰好到限的无换行末帧。共 12 帧输入，11 条响应（3 成功、5 条 `-32700`、3 条 `-32600`），1 条通知静默，stderr 为 0 字节，进程退出码 0。

当前工具链未安装 rustfmt，未执行自动格式检查。仅使用假数据。MCP 真实驱动未接入，原生桌面、真实主机和真实数据库均未验收，未运行全量浏览器回归。
