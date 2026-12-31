# db-mcp 标准输入分帧加固（五）

第四十轮，分支 `parallel/mcp-frame-hardening5`，基线 `b1ee31c`。改动限于[分帧读取器与单元测试](../../crates/db-mcp/src/frame.rs)、[新增集成测试](../../crates/db-mcp/tests/frame_hardening5.rs)和本文。

## 超限时清空前缀

[第四轮](mcp-frame-hardening4.md)已覆盖逐块排空、中断重试、正常 EOF 与读取错误，以及握手后损坏请求的恢复。本轮沿用 [stdio 约定](../../README.md#mcp-标准输入分帧与恢复)。只有 LF 分帧，CRLF 占 2 字节。上限含行尾，为 1,048,576 字节。正常 EOF 交付非空末帧。

此前，分块到达的超长帧会把已复制的前缀保留到排空结束。现在 `Frame::append` 发现当前片段超过剩余额度时，立即把行缓冲长度清零。随后只靠 `Oversized` 状态持续排空，到首个 LF 或正常 EOF 才报告一次超限。读取错误仍清空缓冲并透传。新增 1 项单元测试，检查恰好到限后再收到非法字节、形似 JSON 的尾部及拆开的 CRLF 时，缓冲长度始终为零，下一帧能复用原容量。`Vec::clear` 保留分配，不擦除底层内存。排空仍无超时。

## 新增 6 项集成测试

通过 `Server::serve` 输入内存假数据，核对完整响应和空审计。假执行器遇到清单读取或数据库调用即失败。下表中解析错误为 `-32700`，超限为 `-32600`，错误 ID 均为 `null`。超限 1 字节指 1,048,577 字节。

| 新增场景 | 实测结果 |
| --- | --- |
| 首次 `initialize` 的 CR 恰好到限，LF 与重试请求一起到达 | 首帧超限 1 字节，握手状态未改变。紧随其后的请求含 CRLF 恰好到限，初始化成功。 |
| JSON 字符串截断在反斜杠，随后是 LF 和跨块的 CRLF 空行 | 首帧到限报解析错误，多 1 字节报超限。空行另报一次解析错误，末尾 `ping` 成功。 |
| 在四字节字符的 3 个内部字节边界分别插入 CRLF | 首行到限报解析错误，多 1 字节报超限。下一行的续字节独立报解析错误，后续请求成功。 |
| 完整 JSON 后跟四字节字符的前三个字节，随后正常 EOF | 到限只报一次解析错误，多 1 字节只报一次超限，均不提前分派前面的完整对象。 |
| `_meta` 键名中含非法序列 `ED BF BF`，在末个字节前拆包 | 到限报解析错误，多 1 字节报超限。下一帧键名含合法 U+FFFD，恰好到限时成功。 |
| 超长帧尾含完整请求，之后依次为 CRLF 空行、LF 空行和孤立续字节行 | 每次写完错误响应后令刷新返回 `BrokenPipe`。逐次核对输入停在当前 LF 后，最后的完整 `ping` 原样保留并成功响应。 |

## 离线验证 · 2026-12-30

Rust / Cargo 1.101.0。本树没有独立的 `.local/cargo`，沿用第四轮做法，仅链接项目离线索引和包缓存，构建和解包均在本树 `target` 中。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$CARGO_HOME/registry" "$TMPDIR"
for dir in index cache; do
  test -d "$CARGO_HOME/registry/$dir" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
done
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --offline --locked --test frame_hardening5
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

- 包构建通过。分帧单元 12 项、新增集成 6 项全部通过，已计入整包。
- 整包 **196 项通过，0 失败，0 忽略**。库单元 38，分帧集成 35（10 + 7 + 6 + 6 + 6），RPC 13，SQL 64，stdio 1，工具 45。二进制单元与文档测试各 0 项。
- 独立进程抽查另计。用 Node.js 22.14.0 以空环境启动本地 `target/debug/db-mcp`。保持 stdin 开启，收到超限错误后才重发初始化。共输入 8 帧，收到 7 条响应（2 成功、4 次解析错误、1 次超限），1 条初始化确认通知静默。stderr 仅有 1 条成功的 `list_connections` 审计，进程退出码 0。

仅使用假数据。当前工具链未安装 rustfmt，未做自动格式检查。未运行全量浏览器回归，原生桌面、真实主机和真实数据库均未验收。

本轮本地提交在暂存阶段受阻。沙箱中的 Git 元数据只读，`git add` 无法创建 `index.lock`（退出码 128）。上述三个文件保留在工作树，未重试、未推送，未纳入 `node_modules` 软链。
