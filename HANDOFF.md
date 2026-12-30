# 栖构数据库 v1 交接 · 2026-12-30

## 一、目标与验收

交付中文 Tauri 2 数据库客户端，核心可供 qigo 工作台直接复用。v1 范围含 MySQL、PostgreSQL、SQLite 连接管理，库表树，分页与按主键编辑，多标签 SQL，结果集与错误，表结构和索引，四套主题。浏览器需可独立演示，交付 Rust 测试、前端构建、Chromium 截图、README 和 Git 提交。

## 二、已完成改动

- 根 Cargo 工作区含 db-core、db-drivers。配置 JSON 与密码存储分离，接口支持后续替换成系统钥匙串。后端根据最新结构生成参数化 UPDATE，支持复合主键和 NULL，检查受影响行数。
- src-tauri 管理配置目录、会话和 IPC。src 实现连接树、标签、CodeMirror 编辑器、数据和结构视图、查询历史、筛选、排序、CSV 导出、分页、状态栏及主题。
- 浏览器通过 sql.js Worker 在内存中执行 SQL。scripts/browser-smoke.js 驱动生产预览、检查交互和保存截图。README 收录操作说明、构建步骤和已知边界。

## 三、验证与真实结果

- npm run build 通过。cargo test --workspace --locked 通过 9 项，0 失败，2 项服务测试默认忽略。单独运行的 MySQL 8.0.46 和 PGlite TCP 测试各通过 1 项。原生 PostgreSQL 未启动。
- Chromium 生产预览 16 项检查通过，控制台无错误。主界面为 .local/shots/main.png，另有三种配色、表数据、编辑、结构、小窗口共 7 张。它们是本地交付物，未纳入 Git。
- 本机缺桌面开发包。使用项目内临时解压的 Ubuntu 库后，cargo check、cargo build 和 npm run tauri -- build --debug --no-bundle 通过，程序位于 src-tauri/target/debug/qigo-dbms。Xvfb 启动在 WebKitNetworkProcess 路径处失败，未验证原生窗口和 IPC 闭环。

## 四、未完成与下一步第一条指令

下一步先在安装了 WebKitGTK 4.1 完整运行时及开发包的机器上执行 `npm run tauri -- dev`。用临时 SQLite 文件创建带复合主键的表，验证保存连接、重启读取配置、分页编辑和错误提示，再用真实 PostgreSQL 和启用证书校验的网络测试库复核。发布安装包及其他操作系统尚未验证。钥匙串目前只预留接口。

本轮开发期间 BRIEF.md 追加了性能、国产数据库、导入导出、MCP 与 AI 的扩展要求。当前按任务消息列出的 v1 范围交付。已具备分页、异步执行、结果限行、前端目录缓存和已加载数据 CSV 导出。连接池、专用国产方言及实机测试、通用导入导出策略、db-mcp 授权和审计尚未实现。

## 五、关键约束与排雷结论

- 遵守 AGENTS.md，代码和验证产物限定在项目目录，参考项目只读。禁止记录真实密钥。连接密码仅进程内保存，重启后需在编辑连接中重新输入。
- 根工作区排除 src-tauri，db-core 可独立测试。桌面依赖的 pkg-config 查找路径与 WebKitGTK 运行时查找辅助进程的路径不同。单独解压库可以完成编译，本环境启动仍查找 /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess。
- 沙箱仅映射 root，原生 PostgreSQL 的 initdb 需要非 root 用户。此次使用 PGlite 配合 pglite-socket 验证协议。浏览器演示的所有连接均使用 SQLite 语法，刷新重置示例数据。桌面端每次请求新建连接，查询最多返回 1,000 行。
- 原仓库 .git 为只读挂载，git add 和 commit 均无法创建 index.lock。使用项目内独立 Git 目录 .local/v1.git 生成 main 提交，另存为 .local/qigo-dbms-v1.bundle。原仓库分支没有变动。恢复写权限且原仓库仍为空时，先运行 `git fetch .local/qigo-dbms-v1.bundle main`，再运行 `git reset --mixed FETCH_HEAD` 关联提交并保留工作区文件。若已有新提交或暂存内容，请先核对差异。
