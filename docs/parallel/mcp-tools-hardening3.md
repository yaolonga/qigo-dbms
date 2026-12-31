# 第三十四轮 · MCP 工具参数校验与授权边界

2026-12-30，分支 `parallel/mcp-tools-hardening3`，基线 `856a1a5`。核对了[前两轮工具加固](mcp-tools-hardening.md)和现有工具、RPC、SQL 测试。本轮仅改[工具层](../../crates/db-mcp/src/tools.rs)，新增[集成测试](../../crates/db-mcp/tests/tools_hardening3.rs)和本文。四个工具、授权顺序、SQL 策略和审计字段保持原样。

## 名称校验

- 连接 ID、表名和非空模式名继续先检查 128 个 Unicode 标量值上限。原先的控制字符检查漏掉了行分隔符 U+2028、段落分隔符 U+2029，现在出现在名称任意位置都拒绝。工具发现中的参数说明同步更新。
- 与 [db-core 方言层](dialect-hardening2.md)的空名称判定一致。仅含空白和下列 17 个字符的任意组合也算空名。范围为 U+061C、U+200B–U+200F、U+202A–U+202E、U+2060、U+2066–U+2069、U+FEFF。该集合未穷举不可见字符。与可见文字混用时原样保留并计长，授权匹配不做归一化。
- `Server::grant` 共用此检查，拒绝上述非法 ID。工具参数在查授权前返回 `-32602`，审计为 `invalid_value` 和固定字段名，超长仍优先记 `too_long`。PostgreSQL 省略或传空串的模式名仍在授权后判为缺失。
- **RPC 兼容性**　方法名也调用 `valid_name`。以前可作为未知方法的纯零宽名称或内嵌行、段分隔符的名称，现在返回 `-32600`，不进工具审计。合法未知方法仍返回 `-32601`。`tools/call` 的字符串 `params.name` 仍按解码后的四个固定名称精确匹配，其他值记 `unknown_tool`，返回 `-32602`。SQL 文本不走名称校验。

## 本轮新增覆盖

通过 `Server::serve`、内存假执行器和独立审计缓冲区核对响应、审计和执行记录。假连接串与假密码均分段拼接。

| 边界 | 核对内容 |
| --- | --- |
| 工具名与嵌套值 | 四工具的全角下划线、方向控制符、ESC、路径前缀和超长后缀均不分派。JSON 转义解码后可精确匹配。嵌套调用不能补齐外层缺项，32 层对象与数组包装不能替代标量，超长多余键名不进审计。 |
| Unicode 与限额 | 逐个检查 17 个不可见字符、C0、DEL、C1 和两个 Unicode 分隔符。含组合字符和连接符的 128 标量名称原样交付。129 标量名称、65,537 字节 SQL 同时含非法字符时长度拒绝优先。 |
| 白名单与只读 | 三个 ID 仅在是否有连接符及连接符种类上有差异。同一会话中恰好 65,536 字节的 INSERT、UPDATE、DELETE 各自得到未授权拒绝、只读拒绝和一次读写执行。嵌套元数据不能改变权限。用过期快照重新授权失败后，原读写连接从列表消失，三个执行型工具均拒绝该 ID，另一只读连接仍能查询。 |
| 错误脱敏 | 三种执行请求收到含假凭据的错配结果均返回固定的 `-32603`，下一次查询成功。驱动报错且最终审计写出 64 字节后断开时，宿主只收到 `BrokenPipe` 和固定的 `MCP audit write failed`。该请求没有响应，执行器只调用一次。审计端可能留下不完整的末行。 |

宿主仍须提供非敏感的连接 ID、显示名和请求 ID。已批准的 ID 会进入审计，合法请求 ID 会随响应返回。执行后审计失败不能撤销已经发生的操作。

## 离线验证

Rust、Cargo 均为 1.101.0。借用主线依赖缓存，产物和临时文件位于本工作树。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --test tools_hardening3 --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening3 --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 基线与复现 | 原整包 125 项通过。首批两项新增测试在旧实现均失败，空白夹 U+061C 的 ID 可获授权，含 U+2028 的模式名可执行。 |
| 定向与构建 | 新增 11 项通过，0 失败，0 忽略。库和新测试的 `-D warnings` 编译、包构建均通过。 |
| 最终整包 | **136 项通过，0 失败，0 忽略**。库单元 34、分帧 10 + 7、RPC 13、SQL 11 + 14 + 11、stdio 1、工具 14 + 10 + 11。二进制单元和文档测试各 0 项。 |
| 独立进程抽查，另计 | Node 22.14.0 用空环境启动 `target/debug/db-mcp`，13 帧输入、12 条响应、9 条审计，退出码 0。核对发现说明、7 次参数拒绝、未授权、空列表及后续 ping。stdout 和 stderr 均无假凭据标记。 |

当前工具链缺少 rustfmt，未运行自动格式检查。独立程序仍使用 `Disconnected` 和空白名单。仅用假数据，原生桌面、真实主机、真实数据库及真实驱动均未验收，未运行浏览器回归。
