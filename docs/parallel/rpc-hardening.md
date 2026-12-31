# 第二十七轮 · MCP JSON-RPC 边界加固

分支 `parallel/rpc-hardening`，基线 `9316226`。改动限于 [RPC 分派](../../crates/db-mcp/src/rpc.rs)、[集成测试](../../crates/db-mcp/tests/rpc_hardening.rs) 和本文。

## 方法名与消息格式

本轮将方法名从仅拒绝空串改为复用 [工具层](../../crates/db-mcp/src/tools.rs) 的名称校验。JSON 解码后最多 **128 个 Unicode 标量值**，不能全为空白或含控制字符。此上限是本服务的选择。匹配时保留大小写和首尾空格，不截断。因此 `Ping`、`ping ` 和 128 个表情字符均为未知方法，129 个表情字符为非法请求。

沿用逐行 JSON-RPC 2.0，每帧一个对象，不支持批量。响应携带 `jsonrpc`、`id` 和 `result` 或 `error` 之一。按以下顺序处理。

| 条件 | 响应与副作用 |
| --- | --- |
| 帧超过 1 MiB，含行尾 | 排空该帧，返回 `-32600`，ID 为 `null`。恰好到限仍解析，详见[分帧规则](frame-hardening.md)。 |
| JSON 无法解析 | `-32700 Parse error`，ID 为 `null`。 |
| 顶层非对象，或 ID 类型非法 | `-32600 Invalid Request`，ID 为 `null`。 |
| `jsonrpc` 不是字符串 `2.0`、方法缺失或非法、含 `result` 或 `error` 字段（即使为 `null`） | `-32600 Invalid Request`，保留合法 ID，缺失则为 `null`。这类消息未通过请求格式校验。 |
| `params` 或其中的 `_meta` 存在但不是对象 | 请求返回 `-32602 Invalid params`，通知静默。先于方法分派和握手状态检查，不刷新授权、不写工具审计。 |
| 已通过格式校验且缺失 ID | 通知静默，不调用工具。只有等待初始化确认时收到有效的 `notifications/initialized` 通知才进入就绪状态。 |
| 未就绪时请求 `tools/list` 或 `tools/call` | `-32002 Server not initialized`。 |
| 名称合法但未知的方法，包括带 ID 的 `notifications/initialized` | `-32601 Method not found`，不进入工具层。 |

ID 保留原有类型和值。接受字符串（含空串、`"0"`、`"null"`）和 `serde_json` 解码成 `i64` 或 `u64` 的整数。显式 `null`、布尔值、数组、对象、浮点数均非法。当前锁定版本将 `-0`、`1.0`、`1e0`、`-9223372036854775809` 和 `18446744073709551616` 解码为浮点数，返回 `-32600`。`1e999` 在 JSON 解析阶段失败，返回 `-32700`。客户端应使用不含敏感信息的关联 ID，错误响应也会回传合法 ID。

省略 `params` 等价于空对象。分派前移除对象形式的 `_meta`，其内容不会传给工具。`ping`、`tools/list` 和初始化确认通知要求移除后为空对象。无 ID 的 `initialize` 不启动握手。首次初始化字段错误返回 `-32602`，可重新发起。成功后重复初始化返回 `-32600`。

## 授权与错误信息

四工具白名单及授权顺序未改。就绪的 `tools/call` 通过 RPC 校验后，先刷新授权，再检查通用参数、连接授权、驱动相关模式要求或 SQL 策略。执行前必须成功写入并刷新 `executing` 审计。

- 未知工具与非法工具参数均返回 `-32602`。审计只写固定原因和可选的已知字段名。未授权时审计中的 `connection_id` 和 `access` 均为 `null`。
- 用目录中未获授权的连接和不存在的连接分别请求列出表、查看表结构（省略 PostgreSQL 所需的模式名）、执行普通查询和危险 SQL。两组均得到 `result.isError=true` 与 `unauthorized`，不透露连接是否存在、驱动要求或 SQL 分类。
- 假执行器报错时仅返回工具错误 `execution_failed`。响应类型不符返回 `-32603 Internal error`。测试逐字段比较响应和去掉时间戳的审计，核对目录刷新与执行次数，确保不回显方法名、参数、原始驱动错误或错配数据。

## 本工作树验证

Rust / Cargo 1.101.0，离线、锁定依赖、单并发。工作树没有独立的 `.local/cargo`。在本树 `target/cargo-home/registry` 下将 `index` 和 `cache` 链接至项目 `/home/hatch/workspace/qigo-dbms/.local/cargo/registry` 中的同名目录。依赖解包、构建和临时文件均位于本树 `target`。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR" "$CARGO_HOME/registry"
for dir in index cache; do
  if [ ! -e "$CARGO_HOME/registry/$dir" ]; then
    ln -s "/home/hatch/workspace/qigo-dbms/.local/cargo/registry/$dir" "$CARGO_HOME/registry/$dir"
  fi
done
cargo test -p db-mcp --offline --locked --test rpc_hardening
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test rpc_hardening --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

| 验证 | 实测结果 |
| --- | --- |
| 改动前整包 | 83 项通过，0 失败，0 忽略。首批新增测试在原实现上 3 项通过、1 项失败，全空白方法名搭配错误参数得到 `-32602`。 |
| 新增 RPC 集成测试 | 13 项通过，含 ASCII、表情字符和 JSON 转义、127／128／129 名称边界、接近 1 MiB 的方法名、错误后继续处理下一帧。已计入整包。 |
| 编译 | 构建通过。库和新增测试目标均通过 `-D warnings` 编译。工具链缺少 `rustfmt`，未安装组件。 |
| 改动后整包 | **96 项通过，0 失败，0 忽略**。库单元 33、分帧 10、RPC 13、SQL 两组 11 和 14、stdio 1、工具 14。二进制单元和文档测试各 0 项。 |

另用 Node.js 22.14.0 在空环境启动 `target/debug/db-mcp`，不计入 Cargo 数字。21 帧输入、16 条响应（含 11 条 JSON-RPC 错误）、5 条静默通知、3 条审计，退出码 0。恰好 1 MiB 的超长方法名返回 `-32600` 并保留 ID，后续握手成功。未知工具记录一次参数错误，两次未授权调用均未透露连接或 SQL。无换行末帧的多字节字符串 ID 正确往返。

仅使用内存假执行器和无连接、无授权的独立程序。原生桌面、真实主机和真实数据库均未验收，未运行浏览器回归。
