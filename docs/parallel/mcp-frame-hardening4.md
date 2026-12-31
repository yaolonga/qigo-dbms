# db-mcp 标准输入分帧加固（四）

第三十七轮，分支 `parallel/mcp-frame-hardening4`，基线 `e75a813`。改动限于[分帧读取器及单元测试](../../crates/db-mcp/src/frame.rs)、[集成测试](../../crates/db-mcp/tests/frame_hardening4.rs)和本文。

## 超限后的逐块排空

[首轮](frame-hardening.md)已覆盖常规拆包、粘包、空行、截断、非法 UTF-8 与长度边界。[第二轮](mcp-frame-hardening2.md)核对了长度头和正文的独立分帧。[第三轮](mcp-frame-hardening3.md)已在复制前判断超限，并验证了行缓冲容量和握手恢复。本轮沿用 [stdio 约定](../../README.md#mcp-标准输入分帧与恢复)，1 MiB 上限含行尾，只有 LF 分帧，正常 EOF 交付非空末帧。

以前在超限块中未找到 LF 时，读取器调用输入流的 `skip_until` 排空并丢弃它返回的总字节数。现在读取与排空共用一个循环，每次只在当前借用的切片内扫描到首个 LF。超限后保持 `Oversized`，后续块再短也不复制，不累计整段尾部的长度。遇到 `Interrupted` 重试，收到 LF 或正常 EOF 后只报告一次超限。读取错误仍向调用方返回，清空行缓冲。排空仍需等待 LF、EOF 或读取错误，没有新增超时。

新增 1 项单元测试。首块即有 1,048,577 字节，随后两次中断，中间夹有残缺 UTF-8 和 CR。分别以 EOF 和带下一帧的 LF 收尾，均返回超限，空行缓冲的容量保持 0，LF 后的下一帧可正常读取。

## 握手后的 6 项集成测试

通过 `Server::serve` 输入内存假数据，以空授权的 `list_connections` 核对完整响应、连接清单读取次数与审计。下表中的解析错误为 `-32700`，超限为 `-32600`，两者 ID 均为 `null`，均不读取清单或写入工具审计。

| 场景 | 实测结果 |
| --- | --- |
| 缺右花括号的请求已有 1,048,575 字节 | 追加右花括号后 EOF，恰好到限，成功一次。仅追加 CR 后 EOF，报解析错误。追加 CR 再闭合，或闭合后追加 LF，均超限 1 字节。 |
| 读取器返回 `UnexpectedEof` | 已收 1,048,576 或 1,048,577 字节且没有 LF 时均传回原 I/O 错误，只保留先前的初始化响应。 |
| 在 JSON 左花括号后插入 CR 或两组 CRLF | 单独的 CR 可作 JSON 空白。两组 CRLF 产生截断行、空行和残余行，分别报解析错误。整块与单字节读取均只执行后续完整请求。 |
| 到限的完整请求后接 CR、另一请求和跨块 CRLF | 整个超限帧只报错一次。随后的 CRLF 和 LF 空行分别报解析错误。再下一条含 CRLF 恰好到限的请求成功，只有这一条写入审计。 |
| 请求 ID 内含 LF 的 2、3、4 字节非法过长 UTF-8 编码 | 在末个续字节前拆分，含 CRLF 到限报解析错误，多 1 字节报超限。紧接的合法请求各成功一次。 |
| ID 内含 U+0085、U+2028、U+2029 | 在 CR 与 LF 之间拆分，恰好到限时完整回传 ID，再插入一个 CR 则超限。 |

## 离线验证 · 2026-12-30

Rust / Cargo 1.101.0。本树无独立 `.local/cargo`，沿用第三轮方式，仅链接项目离线索引与包缓存。构建、解包和临时文件均在本树 `target` 内。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$CARGO_HOME/registry" "$TMPDIR"
for dir in index cache; do
  test -d "$CARGO_HOME/registry/$dir" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
done
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --offline --locked --test frame_hardening4
cargo build -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test frame_hardening4 --offline --locked -- -D warnings
cargo test -p db-mcp --offline --locked
```

- 分帧单元 11 项、新增集成 6 项全部通过，已计入整包。包构建与库、新集成测试目标的 `-D warnings` 编译均通过。
- 整包 **164 项通过，0 失败，0 忽略**。库单元 37，分帧集成 10 + 7 + 6 + 6，RPC 13，SQL 11 + 14 + 11 + 13，stdio 1，工具 14 + 10 + 11。二进制单元与文档测试各 0 项。
- 另用 Node.js 22.14.0 空环境启动本地 `target/debug/db-mcp`。超限帧收到 LF 后，保持 stdin 开启且尚未发送下一帧时已收到错误。共 10 帧输入、9 条响应（3 成功、4 条解析错误、2 条超限），1 条通知静默，stderr 仅 1 条成功的清单审计，进程退出码 0。此项单独统计。

仅用假数据。工具链未安装 rustfmt，未做自动格式检查。未运行全量浏览器回归，原生桌面、Windows 真机、真实主机与真实数据库均未验收。
