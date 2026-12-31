# db-mcp 标准输入分帧加固（六）

第四十三轮，分支 `parallel/mcp-frame-hardening6`，基线 `3b3f93f`。改动限于[分帧读取器与单元测试](../../crates/db-mcp/src/frame.rs)、[新增集成测试](../../crates/db-mcp/tests/frame_hardening6.rs)和本文。

## 同一输入块内判定超限

[第五轮](mcp-frame-hardening5.md)已覆盖超限后清空前缀、跨块排空和下一帧恢复。当同一个输入块还包含很长的帧尾时，原实现要先扫描到首个 LF 或块尾，才判断是否超限。

现在 `Frame::read_prefix` 最多扫描当前帧剩余额度内的字节。如果其中没有 LF，且同块还有至少一个字节，就清空行缓冲并标记超限。排空从该块的首个未扫描字节开始，首个 LF 后的内容留给下一帧。若刚好用完额度且没有后续字节，仍等下一次读取，正常 EOF 交付末帧。新增 1 项单元测试，验证只剩 2 字节时，扫描到四字节字符中间便清空前缀，同样位置的 CRLF 则完整保留。

沿用 [stdio 约定](../../README.md#mcp-标准输入分帧与恢复)。上限含行尾，为 1,048,576 字节。超限仍需排空到 LF 或正常 EOF 才返回一次错误，未增加超时。`Vec::clear` 保留容量，不擦除底层内存。

## 新增 5 项集成测试

通过 `Server::serve` 输入内存假数据，核对完整响应、顺序及空审计。假执行器遇到连接清单或数据库访问即失败。下表中解析错误为 `-32700`，超限为 `-32600`，两者 ID 均为 `null`。超限 1 字节即 1,048,577 字节。

| 新增场景 | 实测结果 |
| --- | --- |
| 同块包含首帧的 CRLF、完整第二帧和以 CR 结束的末帧 | 首帧含 CRLF 恰好到限，第二帧仅 LF 超限 1 字节，末帧含 CR 恰好到限。依次收到 ID 7 成功、一次超限、ID 9 成功。 |
| 剩余额度分别落在同块四字节字符的 3 个内部边界 | 整帧一次超限。孤立 CR 后形似请求的尾部未执行，紧接的 LF 空行报解析错误，下一条请求成功。 |
| `Read::take` 在数字 ID 的 `1e-` 后形成 EOF | 到限报解析错误，多 1 字节报超限。底层可补全数字的后缀原样保留，再读时后缀独立报错，随后的请求成功。 |
| 无 ID 通知的方法名含跨块非法 UTF-8 `E0 9F BF` | 到限报解析错误，多 1 字节报超限。后续含合法 `E0 A0 80` 的通知静默，随后 `ping` 成功。 |
| 请求与空行的 CRLF 中间各连续两次 `Interrupted` | 请求到限成功，多 1 字节报超限。LF 与 CRLF 空行各报一次解析错误。随后 `ping` 成功，末尾孤立 CR 在 EOF 时另报一次解析错误。 |

## 离线验证

Rust / Cargo 1.101.0。工作树内 `target/cargo-home` 仅链接项目 `.local/cargo` 的离线索引和包缓存，构建与解包均在本树 `target` 内。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$CARGO_HOME/registry" "$TMPDIR"
for dir in index cache; do
  test -d "$CARGO_HOME/registry/$dir" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
done
cargo test -p db-mcp --offline --locked --lib frame::tests
cargo test -p db-mcp --offline --locked --test frame_hardening6
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

- 包构建通过。分帧单元测试改动前 12 项通过，改动后 13 项通过。新增集成测试 5 项全通过，定向结果已计入整包。
- 整包 **226 项通过，0 失败，0 忽略**。库单元 39，分帧集成 40（10 + 7 + 6 + 6 + 6 + 5），RPC 13，SQL 78，stdio 1，工具 55。二进制单元与文档测试各 0 项。
- 独立进程抽查另计。Node.js 22.14.0 以空环境启动本地 `target/debug/db-mcp`，保持 stdin 开启直至收到恢复后的 `ping` 响应，再输入截断末帧并关闭。8 帧输入，7 条响应（2 成功、4 次解析错误、1 次超限），1 条通知静默。stderr 为空，退出码 0。

仅使用假数据。工具链缺少 rustfmt，未做自动格式检查。未跑全量浏览器回归。原生桌面、Windows 真机、真实主机和真实数据库均未验收。

本地提交尝试在暂存阶段受阻。沙箱中的 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128。三个文件的改动保留在工作树中，未纳入 `node_modules` 软链，未重试、未推送。
