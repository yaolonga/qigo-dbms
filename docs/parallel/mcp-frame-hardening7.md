# db-mcp 标准输入分帧加固（七）

第四十六轮，分支 `parallel/mcp-frame-hardening7`，基线 `bdd7700`。沿用[第六轮](mcp-frame-hardening6.md)的分帧规则，本轮只补[集成测试](../../crates/db-mcp/tests/frame_hardening7.rs)。[读取器](../../crates/db-mcp/src/frame.rs)和公开接口未改动。

## 环形缓冲区回绕

第六轮已验证同块超限、跨块非法 UTF-8、数字截断和 CRLF 之间的读取中断。本轮使用 `VecDeque<u8>` 直接作为 `Server::serve` 的输入。测试先断言首段长度，确保读取器消费到环形缓冲区末尾后，才从队首读到第二段。每个场景各测两个长度，按原始字节计数，包含已有的行尾。

| 首帧与回绕位置 | 1,048,576 字节 | 1,048,577 字节 | 后续处理 |
| --- | --- | --- | --- |
| 有效 `ping` 的 CR 位于末槽，LF 位于首槽 | ID `ok` 成功 | 一次 `-32600` | CRLF、LF 空行各报一次 `-32700`。末帧 ID 中转义的 CRLF 正确回传。 |
| ID 中 CESU-8 的 `ED A0 BD` 和 `ED B8 80` 分居两段 | 一次 `-32700` | 一次 `-32600` | 下一帧中合法的 JSON 转义 `\uD83D\uDE00` 解码为 `😀` 并成功回传。 |
| ID 中的 `\uD83D` 在 `8` 后回绕，高代理项结束即 EOF | 一次 `-32700` | 一次 `-32600` | 无低代理项、引号或右括号，末帧只报错一次。 |

逐条核对完整响应、顺序、末尾 LF、输入耗尽及空审计。所有错误 ID 均为 `null`。假执行器一旦收到连接清单或数据库请求即令测试失败。

## 离线验证

在工作树内复用项目 `.local/cargo` 的离线索引和包缓存，构建产物、解包和临时文件均留在本树 `target`。使用 Rust / Cargo 1.101.0。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked --test frame_hardening7
cargo test -p db-mcp --offline --locked
```

- 包构建通过。新增 3 项集成测试全部通过，覆盖 6 组边界样本。定向结果已计入整包。
- 整包 **252 项通过，0 失败，0 忽略**。库单元 39，分帧集成 43（10 + 7 + 6 + 6 + 6 + 5 + 3），RPC 13，SQL 93，stdio 1，工具 63。二进制单元和文档测试各 0 项。
- Node.js 独立复算 6 组样本的字节数、UTF-8 和 JSON 预期，全部通过，另计。

仅使用假数据。工具链未安装 rustfmt，未做自动格式检查。未跑全量浏览器回归。原生桌面、真实主机和真实数据库均未验收。

本地提交在暂存阶段受阻。Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128。新增测试与本文保留在工作树中，未纳入 `node_modules` 软链，未重试、未推送。
