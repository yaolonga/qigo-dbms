# db-mcp · stdio 服务与整合说明

基线 `9e082ca`，分支 `parallel/db-mcp`。按本项目 `BRIEF.md` 的「MCP 与 AI」落实外部 AI 调用、逐连接授权、改连接撤权、危险 SQL 拦截、只读选项和审计。项目内没有 qigo-ssh 的实现或更详细的协议说明，本次未跨项目读取源码。应用内 AI 对话留待后续。

## 服务与协议

`crates/db-mcp` 包含服务库和同名二进制。独立入口使用空连接目录和空白名单，不读桌面配置、密码或环境凭据，不打开数据库。可发现四个工具，`list_connections` 返回空数组，指定连接的调用均被拒绝。测试通过内存执行器覆盖授权成功路径。

标准输入输出每行一条 UTF-8 JSON-RPC 2.0 消息，单帧上限 1 MiB（含换行）。超过上限时丢弃整帧并继续读下一行。stdout 只写协议响应，审计使用独立的 stderr。客户端先发 `initialize`，再发无 ID 的 `notifications/initialized`。支持协议版本 `2025-11-25` 和 `2025-06-18`，其他版本回告前者。支持 `ping`、`tools/list` 和 `tools/call`。每个会话创建一个 `Server`。通知不会触发工具或产生响应。

下列请求可逐行输入独立程序。最后一条用于验证默认拒绝，所有数据均为示例。

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_connections","arguments":{}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"demo","sql":"SELECT 1"}}}
```

| 工具 | arguments | 成功时 content[0].text 中的 JSON |
| --- | --- | --- |
| `list_connections` | 空对象或省略 | 仅授权连接的 `id`、`name`、`driver`、`access` |
| `list_tables` | `connection_id` | `Request::Tables` → `Response::Tables` |
| `describe_table` | `connection_id`、`table`，可传 `schema`、`view` | `Request::Describe { table: Table }` → `Response::Structure` |
| `run_query` | `connection_id`、`sql` | `Request::Query` → `Response::Grid`，保留有序行、重名列、NULL 和数字文本，最多 `db_core::MAX_ROWS`（1,000）行 |

连接 ID 和表名须非空白，最多 128 个字符且无控制字符。PostgreSQL 必填模式，MySQL 和 SQLite 只接受空模式或省略。SQL 必须非空白、不含 NUL、最多 65,536 字节。拒绝未知字段，包括客户端提供的凭据、数据库覆盖及权限开关。

解析失败用 `-32700`，无效请求或超长帧用 `-32600`，未知方法用 `-32601`，未知工具或非法参数用 `-32602`，返回类型错误用 `-32603`，握手未完成用 `-32002`。拒绝授权、SQL 策略拦截及驱动失败使用 MCP 的 `result.isError=true` 和固定分类字符串。驱动原始报错不会透传。

## 授权、审计与驱动边界

1. 宿主实现 `Executor`，用 `profiles(&mut self)` 刷新并提供当前的非密 `db_core::Profile` 列表。可从 `Registry::list` 取得快照。读取失败时返回空列表。宿主确认后调用 `Server::grant(&profile, access)`。默认权限为 `Access::ReadOnly`，写权限需明确选择 `ReadWrite`，协议没有授权入口。
2. 每次工具调用重新比对完整快照。ID 缺失、重复、主机、驱动、用户名、TLS、端口、默认库、路径或名称变化都会移除原授权。恢复原值不会自动恢复已移除的授权。宿主每次编辑或删除时都要调用 `revoke(id)` 或重建会话，包括两次调用之间改回原值及只改密码的情况。这些变化无法从当前快照单独识别。
3. 审计只包含毫秒时间戳、枚举工具名、已授权连接 ID、权限和结果分类。未验证的 ID 与未知工具名留空。执行前先写 `executing` 并刷新，失败则不调用执行器。结束时写结果分类。日志不包含 SQL、请求 ID、密码、主机、用户名、原始异常或查询结果。宿主应使用非敏感 ID 和显示名，负责日志保存与轮转。
4. `execute` 接收匹配过的快照、权限、`db_core::Request`，返回 `db_core::Result<Response>`。整合时在宿主内部解析凭据并保证快照与实际连接一致，避免按 ID 切到另一端点。现有 `db_drivers::run(profile, password, database, request)` 可用空 `database` 选择配置默认库。还需在驱动或数据库侧落实只读账号或只读事务、单条执行、资源与超时限制。当前二进制未接入真实驱动。
5. SQL 检查按方言识别引号、注释、括号和结尾分号。允许 SELECT 及只读 WITH 查询，读写模式另允许 INSERT 和带外层 WHERE 的 UPDATE、DELETE。拒绝 DROP、TRUNCATE、多语句、写入型 CTE、SELECT INTO、锁定读和部分有副作用的函数。无法明确处理的语法（如美元引号、反斜杠转义、可执行注释）保守拒绝。词法检查不能判定 WHERE 是否恒真，不能约束任意自定义函数、触发器、跨库引用或查询成本，须由数据库权限兜底。

## 离线验证 · 2026-12-30

独立清单使用空 `[workspace]` 和 `db-core = { path = "../db-core" }`。仅直接复用已有 `serde`、`serde_json`。独立锁文件从根锁文件的 db-core 依赖子图提取，27 个注册表包的名称、版本、来源、校验值均与根锁文件匹配。Cargo 尚未完成依赖解析验证。

| 检查 | 本次实际结果 |
| --- | --- |
| `cargo metadata --manifest-path crates/db-mcp/Cargo.toml --offline --locked --no-deps --format-version=1` | 通过，工作区根为 `crates/db-mcp`，含库、二进制和 stdio 集成测试目标 |
| `cargo test --manifest-path crates/db-mcp/Cargo.toml --offline` | 退出 101。离线索引缺少 `serde`，整包执行 0 项。源码共 26 项单元测试、1 项进程测试 |
| `cargo build --manifest-path crates/db-mcp/Cargo.toml --offline --locked -j 1` | 退出 101。同一依赖解析阻塞，未生成可验收的服务二进制 |
| `rustc --test` 局部验证 | SQL 9 项、分帧 2 项、授权 2 项，共 13 项通过，0 失败。分帧直接使用源码。SQL 与授权使用从 db-core 提取并去掉 serde 派生的类型，授权部分单独编译相应方法和测试。未验证 JSON 序列化、JSON-RPC、审计输出或进程交互 |
| 格式检查 | 工具链缺少 rustfmt 和 cargo-fmt，未安装组件 |

本次只用假数据，未联网下载依赖，未验收原生桌面、真实主机或数据库。离线缓存补齐后需重新执行上表的测试与构建。整合时移除子 crate 的空 `[workspace]` 和局部构建配置，把 `crates/db-mcp` 加入根 workspace 的 `members`，统一使用根锁文件。本次未改根工作区。
