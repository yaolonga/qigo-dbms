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
| SQL | 多标签、语法高亮、格式化、拖动分隔条、Ctrl / ⌘ + Enter 执行选区或全文。显示结果、错误、耗时和影响行数。每次请求使用独立连接，不保留跨请求的事务、临时表或 SET 状态。一次建议执行一条语句，原生 SQLite 要求单条，其他驱动多结果仅展示最后一组。 |
| 结果 | 查询最多保留 1,000 行，超过会提示。此限制不会限制服务器的实际执行开销。列头排序、筛选和 CSV 导出作用于已加载的查询结果或当前表页。结果集只读。 |
| 表结构 | 查看字段名、类型、可空性、主键次序、索引名、唯一性、字段或定义。 |

## 代码分层

- `crates/db-core` 独立 Rust crate，提供 Profile、Registry、SecretStore、Request、Response、表结构、主键更新和方言分页 SQL。使用有序行数组并区分文本和 NULL，保留重名列和 64 位整数精度。
- `crates/db-drivers` 对外提供同步入口 `db_drivers::run`。MySQL 使用 `mysql`，PostgreSQL 使用 `tokio-postgres` 的文本协议和类型推断，SQLite 使用内置 SQLite 的 `rusqlite`。网络驱动使用 native-tls，Linux 构建需要 OpenSSL 开发包。
- `src-tauri` 独立 Cargo 工程，管理应用配置目录、会话和四个 IPC 命令。数据库请求在阻塞线程运行，读取配置后释放注册表锁。根工作区无需桌面依赖，可直接嵌入 qigo 或单独测试。
- `src` 为 React 19、TypeScript、Vite 7 和 CodeMirror 6 前端。连接树在 `Sidebar.tsx`，查询和表标签在 `Workspace.tsx`，结果及编辑在 `Grid.tsx`。桌面 IPC 和演示 Worker 共用 `model.ts`、`api.ts` 的请求模型。

## 验证记录 · 2026-12-30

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
cargo test -p db-core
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
