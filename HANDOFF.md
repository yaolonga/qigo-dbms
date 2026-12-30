# 栖构数据库 v1 后续 · Session 4 四功能文档整合交接 · 2026-12-30

## 一、目标与验收

从 `main@cea1610` 继续。该基线已有方言层 `4d0fff0`、db-mcp `cc9b96b` 和 db-io `d4e16ce`。本轮整合四个并行功能的真实口径，复验四个 Rust crate 的离线整包测试、前端构建和两个 Node 功能脚本，并更新 README 与本交接。连接池已接入驱动入口，查询历史筛选和虚拟滚动已接入前端，元数据缓存仍只在 `db-core` crate 层。只用假数据，未连接外部服务。

## 二、已完成改动

### 本轮工作区整合

- 根 `Cargo.toml` 加入 `crates/db-io`、`crates/db-mcp`，保留 `src-tauri` 排除项和现有开发配置。移除两个子包的空 `[workspace]`、两份独立锁文件和 MCP 重复的 `[profile.dev]`。根锁从 202 条变为 204 条，逐条核对原记录未变。未引入外部依赖。
- db-mcp 用项目缓存首次整包编译即通过，未发现需要修改的生产代码。补强 `tests/stdio.rs` 的四工具发现与调用、消息 ID、空授权、SQL 拒绝顺序及 stdout 与 stderr 隔离检查。`src/tests.rs` 增加 128/129 字符、65,536/65,537 UTF-8 字节边界，核对注释和子查询里的 WHERE 不算外层过滤条件，拒绝分类与审计一致。
- db-io 复用原有标准库策略，未修改其源码。CSV、JSON 双向，SQL INSERT、XML 仅导出。xlsx 暂时返回 `Unsupported`。结构导出提供列与索引元数据。两份 `docs/parallel/` 记录的是合并前独立包的接口与历史验证，当前工作区状态以根 README 和本文件为准。

### 四路并行功能的当前接入状态

`git log` 显示四路合并提交均已在当前 `HEAD`（`8f2c020`）历史中：连接池 `e9103dd`、查询历史 `2b015d3`、元数据缓存 `1524b71`、虚拟滚动 `8f2c020`。

- **连接池**：`crates/db-drivers/src/lib.rs` 的 `db_drivers::run` 已经借出和归还进程内会话。池键包含驱动、地址、端口、用户名、目标库、TLS 和进程内密码。默认每键最多 4 个、全局最多 16 个，空闲 5 分钟在下次借出时回收。常见传输错误会丢弃会话并只重连一次，普通 SQL 错误保留健康会话。SQLite 按文件路径复用，`:memory:` 仍被拒绝。该功能已接入驱动层，但没有真实主机验收。
- **查询历史筛选与排序**：`src/historyFilter.ts` 和 `src/ui.tsx` 已接入查询历史弹窗。当前窗口的最多 50 条记录可按 SQL 或连接名字面搜索、成功或失败筛选，并按最近执行、时分秒或耗时稳定排序。筛选计数基于完整窗口，点击记录会在原连接和数据库下新建标签，关闭弹窗后筛选和排序重置。
- **虚拟滚动网格**：`src/virtualGrid.ts` 和 `src/Grid.tsx` 已接入查询结果表格。筛选或排序后超过 200 行时，当前页只挂载可见窗口和占位行，复制、键盘导航、编辑草稿和 CSV 导出仍以完整页数据为准。表数据通常最多是 200 行服务端页，数据库总行数不会直接触发虚拟滚动。
- **元数据缓存**：`crates/db-core/src/meta_cache.rs` 已导出 `db_core::MetaCache`，提供按连接 ID、数据库、表和视图标志区分的有界 LRU、TTL、不可变快照和连接失效。它不保存配置、密码、会话、行数据或查询结果，尚未接入 `db-drivers`、Registry、IPC 或 UI。

### 已合入的方言层

- `crates/db-core/src/dialect.rs` 新增 `DatabaseKind`、`Protocol` 和 `Dialect`，九种数据库共用四组策略。MySQL 系含 OceanBase 的 MySQL 租户和 TiDB，PG 系含 KingbaseES、openGauss、GaussDB。DM 使用独立协议与 DM8 标准分页语法，SQLite 无端口。端口、模式和限制见 README。
- `crates/db-core/src/metadata.rs` 提供库、表、列、索引模板及参数次序。PG 系和 DM 要求模式或所有者，MySQL 系和 SQLite 要求先选库、表的 schema 为空。索引在 MySQL 系、DM、SQLite 按组成列返回，PG 系返回索引定义。各驱动仍需按原生字段解码，确认生成列和只读类型后再允许编辑。
- `crates/db-core/src/sql.rs` 让现有分页和更新语句使用方言引用规则。分页保留主键顺序与 64 位偏移，更新值继续绑定。新接口按单个标识符校验并双写引用符，旧 `Driver::quote`、`Driver::qualified` 保留只转义的签名。
- 已只读核对 `db-drivers` 的 run、dispatch 和三种 Session。run 穷举匹配三个 `Driver`，所以扩展的是 SQL 种类枚举 `DatabaseKind`。连接配置、Registry 和 Session 的实际元数据查询保持原样。没有将国产库自动映射为可用的网络驱动。

### v1 基础

- db-core、db-drivers 将配置 JSON 与密码存储分离，接口支持后续替换成系统钥匙串。后端根据最新结构生成参数化 UPDATE，支持复合主键和 NULL，检查受影响行数。
- src-tauri 管理配置目录、会话和 IPC。src 实现连接树、标签、CodeMirror 编辑器、数据和结构视图、查询历史筛选与排序、CSV 导出、分页、虚拟滚动网格、状态栏及主题。
- 浏览器通过 sql.js Worker 在内存中执行 SQL。scripts/browser-smoke.js 驱动生产预览、检查交互和保存截图。README 收录操作说明、构建步骤和已知边界。

## 三、验证与真实结果

### 本轮

- 中断恢复时曾因整个沙箱只读而无法写入。恢复工作区写权限后，本轮按 `export CARGO_HOME="$PWD/.local/cargo" CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1 TMPDIR="$PWD/target/tmp"` 执行，未连接外部服务。
- 本轮 `cargo test --workspace --offline --locked` 实际为 **95 项通过、0 失败、2 忽略**。db-core 为 7 单元、10 方言、10 元数据缓存集成、2 文档，共 29 项。db-drivers 为 5 单元、2 SQLite 集成，共 7 项，MySQL 和 PostgreSQL 服务测试默认忽略。db-io 为 20 单元、10 流式、1 文档，共 31 项。db-mcp 为 27 单元、1 stdio 进程，共 28 项。
- 本轮 `node --experimental-strip-types --test --test-concurrency=1 scripts/test-history-filter.mjs` 通过 **15 项**，`scripts/test-virtual-grid.mjs` 通过 **9 项**，合计 24 项，0 失败、0 跳过。Node.js 22.14.0 对类型剥离输出实验性提示，测试只用假数据。
- 本轮 `npm run build` 通过。TypeScript 检查完成，Vite 7.3.8 转换 **1,792 个模块**，构建耗时 **6.78 秒**。
- 此前对同一工作区运行的 `cargo build --workspace --offline --locked` 通过。db-mcp 的 `--lib` 和 `--bin db-mcp` 分别以 `cargo rustc` 加 `-D warnings` 编译通过，`RUSTDOCFLAGS="-D warnings" cargo doc -p db-mcp -p db-io --no-deps --offline --locked` 也通过。
- 空环境启动 `target/debug/db-mcp`，发 `initialize`、`notifications/initialized`、`tools/list` 和 5 个工具请求。协议 `2025-11-25`，8 帧输入、7 条响应、5 条审计。四工具名称与必填参数符合预期，`list_connections` 返回 `[]`。`list_tables`、`describe_table` 和两次 `run_query`（SELECT、DROP）均返回 `unauthorized`。响应保留 JSON-RPC 请求 ID，审计未泄露未授权连接 ID、SQL 或表名。另开进程验证握手前拒绝、未知协议回退、恰好 1 MiB 帧、超长帧排空、无效 UTF-8、SQL 含 NUL、通知静默和无换行末帧恢复。
- 单独启动临时测试宿主，用真实 `db_mcp::Server` 和两个内存假连接，分别授予只读、读写。协议 `2025-06-18`，17 帧输入、16 条响应、17 条审计。四个工具都有成功调用。DROP 和 TRUNCATE 返回 `destructive_sql` 共 2 次。无外层 WHERE 的 DELETE、UPDATE 含注释和子查询变体共 4 次返回 `missing_where`。`multiple_statements`、`unsupported_sql`、`read_only`、`unauthorized` 各 1 次。10 次拒绝都未进入假执行器，末尾 SELECT 1 成功。未给正式程序添加测试授权入口。
- 临时 Rust 程序链接实际 db-core、db-io 库。2 行 Grid 分别经 CSV 和 JSON 往返，重名列、NULL、空串、前导零、中文、CRLF、引号与 64 位整数文本均一致。Structure 的列和索引导出为 2 条 8 列 JSON 记录，回读核对主键次序、只读、唯一性和定义。临时测试源码已清理，进程和互操作抽查不计入 Cargo 测试数。
- 未运行浏览器全量回归或桌面构建，未验收原生窗口、真实主机或已有数据库、国产库、MCP 真实驱动、TLS 和安装包。xlsx 仍不支持，通用导入导出 UI 与 IPC 仍未接入。

### 方言层历史记录

- 初次 `cargo test -p db-core --offline --locked` 因默认缓存缺少 serde 失败。使用项目已有依赖缓存 `export CARGO_HOME="$PWD/.local/cargo" CARGO_BUILD_JOBS=2` 后，改动前基线 6 项通过。最终同命令通过 17 项（原单元测试 6、`tests/dialects.rs` 10、文档示例 1），0 失败、0 忽略。覆盖九种策略、配置兼容、占位符、复合主键、无主键、页码与页大小边界、最大偏移、错误模式与非法名称。
- `cargo build -p db-core --offline --locked`、`cargo rustc -p db-core --lib --offline --locked -- -D warnings` 和 `RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps` 通过。工具链未安装 rustfmt，`cargo fmt` 无法运行，Clippy 也不可用。
- `npm run build` 通过。Node.js 22.14.0，npm 10.9.2，Vite 7.3.8 转换 1,790 个模块。未运行全量浏览器回归或桌面构建。
- 用临时测试导出生成的 SQL，在项目已有的 sql.js 内存 SQLite 3.54.1 执行四类目录和第 2 页查询，验证带引号的表名、视图、生成列、复合主键及索引。另建同名表分属不同模式的模拟目录，DM 的 4 条和 MySQL 系的 3 条 SELECT 通过筛选与顺序断言。该抽查只验证 SQLite 上的查询逻辑。未运行真实主机、国产数据库、原生桌面或 TLS 验收。

### v1 历史记录

- npm run build 通过。cargo test --workspace --locked 通过 9 项，0 失败，2 项服务测试默认忽略。单独运行的 MySQL 8.0.46 和 PGlite TCP 测试各通过 1 项。原生 PostgreSQL 未启动。
- Chromium 生产预览 16 项检查通过，控制台无错误。主界面为 .local/shots/main.png，另有三种配色、表数据、编辑、结构、小窗口共 7 张。它们是本地交付物，未纳入 Git。
- 本机缺桌面开发包。使用项目内临时解压的 Ubuntu 库后，cargo check、cargo build 和 npm run tauri -- build --debug --no-bundle 通过，程序位于 src-tauri/target/debug/qigo-dbms。Xvfb 启动在 WebKitNetworkProcess 路径处失败，未验证原生窗口和 IPC 闭环。

## 四、未完成与下一步第一条指令

下一步第一条指令是 `git status --short && git diff --check`，确认本轮只留下 README.md 与 HANDOFF.md 后，再评审 `MetaCache` 接入 `src-tauri` 元数据请求的版本化失效方案。本轮没有改动源码、测试、脚本或根 Cargo.toml。

- 真实驱动还未接入 MCP `Executor`。宿主需要根据已批准快照解析连接，在修改、删除或仅更改密码时撤权，并在数据库侧落实只读、单语句、超时与资源限制。空目录的 `unauthorized` 只证明授权检查生效。SQL 分类可用 `cargo test -p db-mcp --lib --offline --locked policy_is_per_connection_and_runs_before_the_executor` 复验。
- 导入导出 UI、后台 IPC、写入事务与失败清理待实现。现有页面只支持已加载数据的 CSV 导出。库不能补回截断行，尚无 xlsx 读写和跨方言建表 DDL。
- 国产数据库还需接入连接模型、认证、驱动、结果解码和前端。实机验收要逐版本确认 PG 兼容模式、OceanBase 租户和代理端口、DM 客户端绑定方式、系统视图权限与 `OFFSET … FETCH NEXT` 支持。
- 元数据缓存目前只在 `db-core` crate 层，尚未接入驱动、Registry、IPC 或 UI。连接池已经接入 `db-drivers::run`，查询历史筛选和虚拟滚动已经接入前端，仍需浏览器与原生窗口实测。系统钥匙串尚未实现，已有分页、异步执行、结果限行和前端目录缓存。
- 原生桌面需在有完整 WebKitGTK 4.1 运行时的机器上验收保存连接、重启、分页编辑及错误提示。真实 PostgreSQL、TLS、安装包和其他操作系统尚未验收。

## 五、关键约束与排雷结论

- 遵守 AGENTS.md，代码和验证产物限定在项目目录，参考项目只读。禁止记录真实密钥。连接密码仅进程内保存，重启后需在编辑连接中重新输入。
- 根工作区排除 src-tauri，db-core 可独立测试。桌面依赖的 pkg-config 查找路径与 WebKitGTK 运行时查找辅助进程的路径不同。单独解压库可以完成编译，本环境启动仍查找 /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess。
- v1 验证时沙箱仅映射 root，原生 PostgreSQL 的 initdb 需要非 root 用户，当时使用 PGlite 配合 pglite-socket 验证协议。浏览器演示的所有连接均使用 SQLite 语法，刷新重置示例数据。桌面端通过 `db_drivers::run` 借还池化会话，查询最多返回 1,000 行；池不会主动清理跨请求会话状态。
- 主线已包含 v1 和方言层提交。无需重放旧 bundle、重置分支或补交旧方言文件。整合改动仅涉及根清单与锁、两个子包清单和锁、MCP 测试、README 与 HANDOFF。排除 node_modules 和并行工作树。
- 本轮只允许修改 README.md 与 HANDOFF.md。已尝试 `git -c user.name=小岚 -c user.email=yaolong-lanlan@muse.ai commit --only README.md HANDOFF.md`，但沙箱拒绝创建 `.git/index.lock`（`Read-only file system`，退出 128）。未反复重试，改动留在工作区，尚无新提交。
