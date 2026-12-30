# 栖构数据库 · qigo-dbms

面向栖构工作台的中文数据库管理工具。桌面端使用 Tauri 2 和 Rust 驱动，浏览器端使用内存示例库。左侧展开连接、数据库、表和视图，在顶部标签之间切换，底部查看当前连接、库和编辑器位置。支持深海蓝、曜石黑、晴空白、竹青绿，主题选择保存在本机。

## 快速体验

本次使用 Node.js 22.14、npm 10.9 和 Rust 1.101。Vite 7 需要 Node.js 20.19+ 或 22.12+。在仓库根目录运行以下命令。

```bash
# 仅当前机器需要补充工具路径时使用
export PATH="$HOME/workspace/tools/node/bin:$HOME/.cargo/bin:$PATH"
npm ci
npm run dev
```

浏览器打开 <http://127.0.0.1:1420>。初次进入自动展示订单查询。点击左边的 `orders`，翻页后双击客户名、城市等字段修改，确认后刷新或重新运行查询可看到新值。点「表结构」查看列和索引。

浏览器中的 MySQL、PostgreSQL、SQLite 名称用于演示连接管理。实际 SQL 由 Web Worker 内的 sql.js 执行，使用 SQLite 语法。配置写入 localStorage，密码被忽略。不同连接和数据库各有一份内存数据，刷新页面会重置数据。浏览器不会访问填写的服务器或 SQLite 文件。

## 桌面端

安装 Rust stable 和 [Tauri 2 平台依赖](https://v2.tauri.app/start/prerequisites/)。Ubuntu 24.04 常用依赖如下。机器需要系统级安装的 WebKitGTK 运行时及其辅助进程。

```bash
sudo apt install build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev
npm run tauri -- dev
# 只构建调试程序，不制作安装包
npm run tauri -- build --debug --no-bundle
# 构建发布程序和平台安装包
npm run tauri -- build
```

桌面端首次启动为空。点击「新建连接」后填写主机、端口、用户名、可选默认库，或输入 SQLite 文件完整路径。SQLite 会在已有目录中创建缺失的文件。MySQL 默认端口 3306，PostgreSQL 默认端口 5432，未填 PostgreSQL 默认库时连接 `postgres`。新建网络连接默认启用 TLS 和证书验证。保存后尝试读取库表，失败时错误显示在树中，可通过连接右侧的「···」修改设置、重新输入密码或删除配置。删除连接保留数据库文件。

### 数据与密码

- 配置文件位于 Tauri 的 `app_config_dir()/connections.json`，Linux 通常为 `~/.config/dev.qigo.dbms/connections.json`。由同目录临时文件写入后原子替换。JSON 不含密码字段，主机和用户名等普通连接信息为明文。
- `SessionSecrets` 仅在进程内保存密码，重启后从「编辑连接」重新输入。更改驱动、主机、端口、用户名或 TLS 设置会丢弃旧密码。可为 `SecretStore` 实现系统钥匙串适配器，本版未接入钥匙串。
- 查询编辑器会直接执行提交的 SQL，包括写入和 DDL。请使用权限合适的数据库账号。查询历史仅在当前窗口保留最近 50 条，勿在 SQL、连接名等字段内放置密码。

## 能力与边界

| 操作 | 行为 |
| --- | --- |
| 浏览 | 按需加载数据库和表，搜索已加载的树节点，手动刷新。PostgreSQL 表名包含模式。连接状态来自最近的目录加载结果。 |
| 表数据 | 默认每页 50 行，支持 10、20、50、100、200 行。按完整主键排序，执行 COUNT、LIMIT 和 OFFSET。无主键时只读，跨页顺序由数据库决定。 |
| 编辑 | 双击普通单元格，支持空字符串和可空列的 NULL。驱动重新读取元数据，校验列和所有主键，引用标识符并绑定参数。事务内检查恰好命中一行，异常时回滚。视图、主键、生成列和不支持的二进制类型只读。并发修改没有版本冲突检测。 |
| SQL | 多标签、语法高亮、格式化、拖动分隔条、Ctrl / ⌘ + Enter 执行选区或全文。显示结果、错误、耗时和影响行数。请求从 `db-drivers` 连接池借出并归还会话，事务型编辑独立提交或回滚。连接池不会主动清理跨请求的临时表或 `SET` 状态，应用不要依赖会话状态。一次建议执行一条语句，原生 SQLite 要求单条，其他驱动多结果仅展示最后一组。 |
| 结果 | 查询最多保留 1,000 行，超过会提示。此限制不会限制服务器的实际执行开销。列头排序、筛选和 CSV 导出作用于已加载的查询结果或当前表页。查询结果筛选或排序后超过 200 行时只挂载当前页的虚拟窗口，表数据仍只包含服务端返回的当前页。结果集只读。 |
| 表结构 | 查看字段名、类型、可空性、主键次序、索引名、唯一性、字段或定义。 |
| 查询历史 | 当前窗口保留最近 50 条，可按 SQL 或当前连接名做大小写不敏感的字面搜索，再筛选成功或失败，并按最近执行、时刻或耗时稳定排序。点击记录会在原连接和数据库下新建查询标签，关闭弹窗后筛选和排序重置。 |

### 性能与交互功能状态

- **连接池（已接入驱动入口）**：`db_drivers::run` 按驱动、地址、端口、用户名、目标库、TLS 和进程内密码区分池键。每键最多 4 个、全局最多 16 个会话，空闲 5 分钟在下次借出时回收。常见传输错误会丢弃会话并只重连一次，普通 SQL 错误不会误剔除健康会话。SQLite 按文件路径复用，`:memory:` 仍被配置校验拒绝。连接池未接入真实主机验收。
- **查询历史筛选与排序（已接入前端 UI）**：`查询历史` 弹窗提供 SQL 或连接名字面搜索、成功/失败筛选和稳定排序，计数取完整的 50 条窗口，未知或异常耗时排在末尾。数据只存在当前窗口，不写入持久化存储。
- **虚拟滚动网格（已接入前端 UI）**：`DataGrid` 在查询结果超过 200 行时按当前页计算可见区间和上下占位，保留筛选、排序、复制、导航、编辑草稿和 CSV 导出的完整数据语义。表数据正常情况下最多加载 200 行服务端页，因此不会因数据库总行数直接启用虚拟滚动。
- **元数据缓存（仅 `db-core` crate 层）**：`db_core::MetaCache` 提供按连接 ID、数据库、表和视图标志区分的有界 LRU、TTL、快照和连接失效接口。它不保存连接配置、密码、会话、行数据或查询结果，当前尚未接入 `db-drivers`、Registry、IPC 或前端，应用运行时元数据请求仍按原流程执行。

## 代码分层

根 Cargo 工作区含 `db-core`、`db-drivers`、`db-io` 和 `db-mcp`，共用根目录的 `Cargo.lock` 和开发构建配置。`src-tauri` 保持独立。

- `crates/db-core` 独立 Rust crate，提供 Profile、Registry、SecretStore、Request、Response、表结构、主键更新、方言分页 SQL 和尚未接入调用链的 `MetaCache`。使用有序行数组并区分文本和 NULL，保留重名列和 64 位整数精度。
- `crates/db-drivers` 对外提供同步入口 `db_drivers::run` 和进程内会话池。MySQL 使用 `mysql`，PostgreSQL 使用 `tokio-postgres` 的文本协议和类型推断，SQLite 使用内置 SQLite 的 `rusqlite`。网络驱动使用 native-tls，Linux 构建需要 OpenSSL 开发包。
- `crates/db-io` 提供流式导入导出和结构元数据转换，仅依赖标准库。
- `crates/db-mcp` 提供 MCP 服务库和 stdio 程序，复用 `db-core` 的连接快照、请求与结果类型。
- `src-tauri` 独立 Cargo 工程，管理应用配置目录、会话和四个 IPC 命令。数据库请求在阻塞线程运行，读取配置后释放注册表锁。根工作区无需桌面依赖，可直接嵌入 qigo 或单独测试。
- `src` 为 React 19、TypeScript、Vite 7 和 CodeMirror 6 前端。连接树在 `Sidebar.tsx`，查询和表标签在 `Workspace.tsx`，查询历史筛选在 `historyFilter.ts` 与 `ui.tsx`，结果及虚拟滚动网格在 `Grid.tsx` 与 `virtualGrid.ts`。桌面 IPC 和演示 Worker 共用 `model.ts`、`api.ts` 的请求模型。

## 数据库方言策略

`db-core` 已实现 `DatabaseKind::dialect()`，返回可复用的 `&dyn Dialect`。它提供协议族、建议端口、分页、标识符引用、元数据模板和类型映射说明。**桌面端仍只接入 MySQL、PostgreSQL 和 SQLite**。`Profile.driver` 继续使用原来的三种 `Driver`，保存的连接和端口保持不变。国产库暂未接入连接窗口、认证或结果解码。

| 数据库 | 种类标识 | 协议或运行方式 | 默认端口 | 标识符引用 |
| --- | --- | --- | ---: | --- |
| MySQL | `mysql` | MySQL | 3306 | 反引号 |
| PostgreSQL | `postgres` | PostgreSQL | 5432 | 双引号 |
| SQLite | `sqlite` | 嵌入式，仅 main | 无 | 双引号 |
| 达梦 DM | `dm` | DM 原生，需专用客户端 | 5236 | 双引号 |
| 人大金仓 KingbaseES | `kingbasees` | PostgreSQL 兼容模式 | 54321 | 双引号 |
| openGauss | `opengauss` | PostgreSQL 系 | 5432 | 双引号 |
| GaussDB | `gaussdb` | PostgreSQL 系 | 8000 | 双引号 |
| OceanBase | `oceanbase` | MySQL 租户，直连 OBServer | 2881 | 反引号 |
| TiDB | `tidb` | MySQL 系 | 4000 | 反引号 |

端口以部署参数为准。OceanBase 的 ODP 代理常用 2883，Oracle 租户不在此策略内。GaussDB 指 PG 系产品。兼容协议仍需逐版本核对认证、TLS、系统视图和权限。

- `page_sql` 从第 1 页起算，每页 1–500 行，按复合主键次序排序，无主键时顺序不保证。达梦目标为支持 `OFFSET … ROWS FETCH NEXT … ROWS ONLY` 的 DM8 版本，其他策略用 `LIMIT … OFFSET …`。旧版 DM 未验证。
- 模式和表名分别传入。受检接口 `quote_identifier`、`qualified`、分页与更新生成器拒绝空白名、控制字符、点号、星号、分号和 `--`，保留中文、内部空格并双写嵌入的引用符。此规则也限制了含上述特殊符号的实际对象名。
- `metadata_sql()` 的 `databases`、`tables` 无参数。`columns`、`indexes` 使用 `table_params(&table)` 返回的原值绑定。PG 系用 `$1`、`$2` 绑定模式和表，DM 用两个 `?` 绑定所有者和表。MySQL 系在当前库、SQLite 在 main 下只绑定一个表名。DM 的 `V$DATABASE` 只返回当前库，对象按所有者区分。
- `type_notes()` 给出显示建议。大整数和精确数值用文本保精度，保留 NULL 区别，二进制列按只读处理。PG 系保留 `format_type` 输出，MySQL 系保留 `COLUMN_TYPE`，DM 保留精度和小数位，SQLite 按实际存储类型读取。

## MCP 服务

构建后运行 `target/debug/db-mcp`，每行收发一条 JSON-RPC 2.0 消息。先发 `initialize`，再发不带 ID 的 `notifications/initialized`，随后用 `tools/list` 发现工具。stdout 仅写响应，stderr 单独写审计。单帧上限 1 MiB，含换行。握手示例及参数见 [MCP 接口说明](docs/parallel/db-mcp.md)。

| 工具 | 用途 | 独立程序的默认行为 |
| --- | --- | --- |
| `list_connections` | 仅列出已授权连接 | 返回 `[]` |
| `list_tables` | 列出默认库的表和视图 | 指定未授权连接时返回 `unauthorized` |
| `describe_table` | 查看列和索引 | 同上 |
| `run_query` | 按权限检查并执行单条 SQL | 同上，包括危险 SQL |

**独立程序没有连接和授权，不读取桌面配置，不打开数据库。** 宿主需要实现 `Executor` 并显式授权，默认权限为只读。连接快照发生变化时会撤权，宿主在编辑、删除或仅修改密码时也应主动调用 `revoke`。授权通过后才检查 SQL。读写授权仍拦截 DROP、TRUNCATE、多语句及缺少外层 WHERE 的 DELETE、UPDATE。词法检查无法判断恒真条件或任意函数的副作用，接入真实驱动时还需数据库侧权限、资源与超时限制。

## 导入导出库

`db_io::Registry` 按格式选择 `Importer` 或 `Exporter`。导出可以借用 `Grid` 的列和行，导入按行回调。CSV、JSON 支持双向处理，保留重名列、空字符串和 NULL。SQL INSERT 和 XML 仅支持导出，xlsx 两个方向都返回 `Unsupported`。表结构可以导出为列和索引的元数据记录，尚不生成建表 DDL。详见 [格式约定和示例](docs/parallel/db-io.md)。

目前通用导入导出 UI 和 IPC 尚未接入。现有界面的 CSV 导出仍只处理已加载的数据，xlsx 两个方向仍不支持。`db-drivers` 的连接池、查询历史筛选和虚拟滚动已经合入当前工作区，元数据缓存仍只在 `db-core` crate 层。MCP `Executor` 尚未接入真实驱动，国产库连接和系统钥匙串待完成。

## 根工作区整合验证 · 2026-12-30

以下命令适用于本机已有项目缓存的环境，在仓库根目录执行。

```bash
export CARGO_HOME="$PWD/.local/cargo" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true TMPDIR="$PWD/target/tmp"
mkdir -p "$TMPDIR"
cargo test --workspace --offline --locked
cargo build --workspace --offline --locked
cargo test -p db-mcp --test stdio --offline --locked
cargo test -p db-mcp --lib --offline --locked policy_is_per_connection_and_runs_before_the_executor
```

| 检查 | 本轮实测 |
| --- | --- |
| 根锁与构建 | `cargo test --workspace --offline --locked` 使用项目缓存和单并发通过，四个成员均完成编译和测试。此前的工作区构建、MCP 二进制编译及 MCP、IO 无依赖文档构建也通过 `-D warnings` 检查。 |
| 整包测试 | **95 项通过，0 失败，2 忽略**。db-core 29（7 单元、10 方言、10 缓存集成、2 文档）、db-drivers 7（5 单元、2 SQLite 集成）、db-io 31、db-mcp 28。忽略项为 MySQL、PostgreSQL 外部服务测试。 |
| Node 功能脚本 | `test-history-filter.mjs` **15 项通过**，`test-virtual-grid.mjs` **9 项通过**，合计 24 项，0 失败、0 跳过。仅使用假数据，Node 22.14.0 的类型剥离功能输出实验性提示。 |
| `npm run build` | TypeScript 检查通过，Vite 7.3.8 转换 **1,792 个模块**，本轮构建耗时 **6.78 秒**。 |
| 独立 MCP 进程 | 协议 `2025-11-25`，8 帧输入、7 条响应、5 条审计。核对四工具、空列表和 4 次未授权拒绝。另验初始化顺序、版本回退、1 MiB 边界、超长帧、无效 UTF-8、NUL、通知和末行无换行恢复。 |
| 临时假执行器进程 | 协议 `2025-06-18`，17 帧输入、16 条响应、17 条审计。四工具均有成功调用。9 次 SQL 策略拒绝、1 次未授权拒绝均未进入执行器，随后安全查询成功。 |
| IO 互操作 | 临时程序直接链接工作区的 db-core 和 db-io。2 行合成 Grid 经 CSV、JSON 分别往返，保留重名列、NULL、空串、中文、CRLF 和 64 位整数文本。Structure 的列和索引转成 2 条 8 列 JSON 记录后回读通过。 |

以上进程抽查和互操作检查不另计入 95 项。仅使用假数据及测试自动创建的临时 SQLite 库，未连接真实主机或已有数据库。未验收国产库、MCP 真实驱动、原生桌面、TLS 或安装包，未运行全量浏览器回归。

## 方言层验证 · 2026-12-30（历史结果）

| 检查 | 方言层历史结果 |
| --- | --- |
| `cargo test -p db-core --offline --locked` | 默认离线缓存缺少 serde。切换到项目已有的 `CARGO_HOME="$PWD/.local/cargo"` 后，6 项单元测试、10 项方言集成测试、1 项文档测试全部通过，共 17 项，0 失败、0 忽略。 |
| Rust 构建 | `cargo build -p db-core --offline --locked` 通过。库编译和无依赖文档构建均通过 `-D warnings` 检查。当前工具链缺少 rustfmt 和 Clippy。 |
| `npm run build` | TypeScript 检查和 Vite 7.3.8 生产构建通过，转换 1,790 个模块。 |
| 离线 SQL 抽查 | sql.js 内存 SQLite 3.54.1 执行 4 条 SQLite 目录查询和第 2 页查询通过。另用模拟目录核对 4 条 DM、3 条 MySQL 系 SELECT 的筛选与顺序。未连接真实主机或数据库，未验收国产库、原生桌面或 TLS，未重跑浏览器回归。 |

## v1 验证记录 · 2026-12-30（历史结果）

| 检查 | 实际结果 |
| --- | --- |
| `npm run build` | TypeScript 检查和 Vite 生产构建通过。 |
| `cargo test --workspace --locked` | 9 项通过，0 失败，2 项外部服务测试默认忽略。覆盖连接 CRUD、密码隔离、损坏配置、IPC 序列化、复合主键、只读保护、SQLite 文件分页、NULL、回滚和结果上限。 |
| MySQL | 在仅监听回环地址的临时 MySQL 8.0.46 实例上单独运行测试，通过。 |
| PostgreSQL | 用 PGlite 0.6.4 和 pglite-socket 0.3.5 经 TCP 验证，通过。当前沙箱仅映射 root，未能启动原生 PostgreSQL。 |
| Chromium | 生产预览的 16 项交互检查通过，包含 4 套主题、分页、主键更新、切换标签、索引、查询及错误、64 位整数、筛选、连接 CRUD 和小窗口。浏览器控制台无报错。 |
| Tauri | 本机未全局安装 GTK / WebKitGTK 开发包。将 Ubuntu 依赖解压至忽略目录 `.local/sys` 并设置本地 pkg-config 和链接搜索路径后，`cargo check --manifest-path src-tauri/Cargo.toml`、调试构建和 `npm run tauri -- build --debug --no-bundle` 通过。 |
| 桌面启动 | Xvfb 下启动失败。WebKitGTK 仍在系统路径 `/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess` 寻找子进程。本机未完成原生窗口、IPC 端到端、TLS 和发布安装包验收。 |

### 复验

```bash
npm run build
cargo test -p db-core --offline --locked
cargo test --workspace --locked
cargo check --manifest-path src-tauri/Cargo.toml
npm run preview -- --host 127.0.0.1 --port 4173
```

浏览器检查脚本用于全新的独立演示会话，需已安装 Playwright CLI 和可用的 Chromium 或 Chrome。在另一终端运行以下命令。若浏览器在自定义目录，使用 CLI 的 `--config` 指定启动路径。

```bash
mkdir -p .local/shots
playwright-cli open http://127.0.0.1:4173
playwright-cli run-code --filename scripts/browser-smoke.js
playwright-cli console error
playwright-cli close
```

截图保存在忽略目录 `.local/shots/`。主界面是 `main.png`（1440 × 900），另有 `ink.png`、`light.png`、`jade.png`、`orders.png`、`edit.png`、`structure.png` 和 `compact.png`（1024 × 680）。

服务测试仅用于一次性隔离实例，会在本地回环地址连接、创建并删除独立测试库。测试需要具备建库权限的测试用户，MySQL 为 root，PostgreSQL 为 dbtest。测试不接受真实凭据。两个环境变量分别指定测试服务端口。

```bash
QIGO_TEST_MYSQL_PORT=43716 cargo test -p db-drivers --test server mysql -- --ignored
QIGO_TEST_PG_PORT=45921 cargo test -p db-drivers --test server postgres -- --ignored
```
