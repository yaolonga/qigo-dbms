# db-mcp 工具参数与拒绝规则

第二十三轮，分支 `parallel/mcp-tools-hardening`，基线 `af16ed1`。本轮改动限于 [工具层](../../crates/db-mcp/src/tools.rs)、[集成测试](../../crates/db-mcp/tests/tools.rs) 和本文。工具发现与分发共用四个固定名称，描述中的通用必填项由 `inputSchema.required` 同步生成。

## 工具参数

| 工具 | 通用必填项 | 其他约束 |
| --- | --- | --- |
| `list_connections` | 无 | 省略 `arguments` 或传 `{}`。只列已授权连接的 ID、名称、驱动和权限，不调用 `execute`。 |
| `list_tables` | `connection_id` | 使用连接的默认数据库，拒绝额外的数据库选择参数。 |
| `describe_table` | `connection_id`、`table` | PostgreSQL 必须提供非空 `schema`。MySQL 和 SQLite 只接受省略或空串。`view` 为可选布尔值，默认 `false`。 |
| `run_query` | `connection_id`、`sql` | 单条 SQL，非空白、无 NUL，最多 65,536 个 UTF-8 字节，保留原文。 |

四个工具均声明 `additionalProperties: false`。提供 `arguments` 时必须是对象，不将显式 `null` 当作省略，不做类型转换。外层 `params._meta` 对象继续由 RPC 层处理，工具参数中不接受 `_meta`。

连接 ID、表名和非空模式名最多 128 个 Unicode 标量值，不能全为空白或含控制字符。遇到第 129 个字符即拒绝。SQL 在去空白判断前检查原文长度，首尾空白计入上限。JSON Schema 的 `maxLength` 按字符计数，工具描述另写明 UTF-8 字节上限，服务端按字节执行。

## 拒绝与审计

每次工具调用先刷新授权快照，随后校验工具名、参数结构、类型和长度。需要连接的工具再查授权。授权通过后才按驱动检查模式名或调用 [SQL 拦截](mcp-sql-guard.md)。只有执行前审计 `executing` 写入并刷新成功才调用宿主。查询成功时记录 `ok`。

非法参数和未知工具都返回 JSON-RPC `-32602 Invalid params`，保留请求 ID。未知 RPC 方法仍是 `-32601`。为保持客户端协议，详细原因仅在工具层的 `invalid_params` 审计记录中提供。使用严格字段列表的审计消费者需允许新增的 `reason` 和可选的 `field`。

| `reason` | 触发条件 |
| --- | --- |
| `missing` | 缺少工具名或必填字段，或已授权 PostgreSQL 连接未指定非空模式名 |
| `unexpected` | 外层或参数对象中有多余字段，不记录多余键名 |
| `wrong_type` | 值的 JSON 类型不符，包括显式 `null` |
| `invalid_value` | 名称或 SQL 内容不合法，或已授权 MySQL、SQLite 连接传入非空模式名 |
| `too_long` | 名称或 SQL 超长 |
| `unknown_tool` | 工具名未精确匹配四个固定名称，审计中的 `tool` 为空 |

`field` 只使用服务端固定字段名。`unexpected` 和 `unknown_tool` 省略该字段。参数校验和授权拒绝时均不回显用户输入。授权通过前审计的 `connection_id` 与 `access` 均为 `null`。有效参数指向未授权或不存在的连接时，统一返回 `result.isError=true` 和 `unauthorized`，不暴露驱动规则或 SQL 分类。授权后发生模式名错误或 SQL 拦截时，审计可包含已批准的连接 ID 与权限。

## 离线验证 · 2026-12-30

在本工作树用 Rust 和 Cargo 1.101.0 单并发执行，借用主线只读缓存。构建和临时文件位于本工作树的 `target`。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-mcp --test tools --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前整包 | 39 项通过。首批 5 项新增测试在原实现上均失败，复现工具描述和审计分类缺项。 |
| 新增工具集成测试 | 14 项通过，0 失败，0 忽略。使用 `Server::serve`、内存假执行器和独立审计缓冲区。 |
| 构建与警告 | 包构建通过。库和 `tools` 集成测试目标均通过 `-D warnings` 编译。 |
| 改动后整包 | **53 项通过，0 失败，0 忽略**。27 项库单元测试、11 项 SQL 拦截、1 项 stdio 进程、14 项工具集成测试。二进制单元测试与文档测试各 0 项。 |
| 独立进程抽查，未计入 53 项 | 空环境下输入 11 帧，stdout 返回 10 条响应，stderr 记录 8 条审计。六类参数拒绝、未授权拒绝和后续空列表成功均符合预期，未出现假数据标记。 |

新增测试逐项核对发现结果、缺参、多参、错误类型、未知工具、128／129 字符和 65,536／65,537 字节的分界、三种驱动的模式名要求、权限与 SQL 检查顺序。拒绝时核对零次执行和审计字段。另验连接仅在非法请求期间消失，恢复同一 ID 后原授权仍已撤销。

当前工具链未安装 rustfmt，未运行自动格式检查。只用假数据，未连接真实主机或数据库，未验收原生桌面、真实驱动或国产数据库，未运行全量浏览器回归。

## 第三十一轮 · 审计错误脱敏与工具边界复验

2026-12-30，分支 `parallel/mcp-tools-hardening`，基线 `1d54ca9`。上文保留第二十三轮记录。本轮核对了[既有工具测试](../../crates/db-mcp/tests/tools.rs)、[分帧](frame-hardening.md)、[JSON-RPC](rpc-hardening.md)和 [SQL 拦截](mcp-sql-guard-hardening.md)的覆盖范围，沿用四个工具、校验顺序、授权规则和原有拒绝码。

原先，记录最终审计时如果写入或刷新失败，`Server::serve` 会把审计写入端的原始错误交给宿主，宿主打印错误时可能带出凭据。[工具层](../../crates/db-mcp/src/tools.rs)现在保留 `io::ErrorKind`，将错误文本固定为 `MCP audit write failed`，丢弃原始错误及其来源。该处理只作用于工具审计错误。合法 RPC 请求 ID 仍会回传，宿主仍须提供非敏感的连接 ID 和显示名。

执行前的 `executing` 审计刷新失败会阻止执行。若写入端随即恢复，服务记录 `internal_error` 并返回 `-32603`。若最终审计也失败，服务以 I/O 错误结束，该请求没有响应。**执行后才发生审计错误时，操作可能已经生效**，服务不会自动重试。

### 新增集成测试

[tools_hardening.rs](../../crates/db-mcp/tests/tools_hardening.rs) 用内存执行器和独立审计缓冲区通过 `Server::serve` 验证以下组合。假连接串和假密码均在内存中分段拼接。

| 边界 | 新增检查 |
| --- | --- |
| 未知工具、缺参和错误类型 | 多个错误并存时先检查工具名。外层 `_meta`、大小写不同的键不能补齐必填字段。多余键名、错类型的嵌套值不进入审计。 |
| 白名单与只读 | 同显示名、Unicode 组合形式不同的 ID、尾随空格和未授权 ID 均按原文匹配。三个执行型工具均拒绝白名单外调用。同一会话对每条 INSERT、UPDATE、DELETE 依次授予读写、降为只读、撤权，仅首次执行。`_meta` 无法改变权限。 |
| 错误脱敏 | 三个执行型工具收到含假凭据的驱动错误时只返回 `execution_failed`。另验审计写入失败、刷新失败和首次刷新失败后恢复，检查宿主错误、响应、审计内容和实际执行次数。 |
| 超长参数 | JSON 转义的代理对解码后按 128／129 个 Unicode 标量值判断表名，转义的多字节 SQL 解码后按 65,536／65,537 个 UTF-8 字节判断。含 LF 恰好 1 MiB 的帧由工具层拒绝超长 SQL，下一帧查询执行一次。 |

### 本轮离线验证

使用上文相同的主线 Cargo 缓存、本工作树 `target` 和单并发环境，Rust 与 Cargo 均为 1.101.0。

```bash
cargo test -p db-mcp --test tools_hardening --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 基线与复现 | 原整包 96 项通过。最先新增的 2 项审计错误测试在原实现上均失败，宿主错误文本含假凭据标记。 |
| 定向与构建 | 新增 10 项通过，0 失败，0 忽略。包构建、库与新增测试目标的 `-D warnings` 编译通过。 |
| 改动后整包 | **106 项通过，0 失败，0 忽略**。库单元 33、分帧 10、RPC 13、SQL 11 + 14、stdio 1、工具 14 + 10。二进制单元和文档测试各 0 项。 |
| 独立进程抽查，另计 | Node 在空环境启动 `target/debug/db-mcp`，8 帧输入、7 条响应、6 条审计，退出码 0。依次核对未知工具、缺参、错误类型、超长 SQL、未授权和空列表成功，stdout 与 stderr 均未出现假凭据标记。 |

工具链未安装 rustfmt，未做自动格式检查。独立程序仍使用 `Disconnected` 和空白名单。本轮仅用假数据，未验收原生桌面、真实主机、真实数据库或真实驱动，未运行浏览器回归。
