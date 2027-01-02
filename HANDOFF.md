# 栖构数据库 · Redis 与性能监控交接 · 2027-01-02

本轮按顺序完成功能 6、7。共 **81 个改动文件**，65 个已跟踪文件修改、16 个新增。40 个文件仅补一行 Redis 默认字段。未提交、未推送，未改 qigo-ssh。临时数据库与生产预览均已关闭。操作说明和权限边界见 [README](README.md#redis-集群与哨兵--2027-01-02)。

## 功能 6 · Redis 集群与哨兵 · 2027-01-02

- `db-core/src/redis_topology.rs` 定义模式、地址校验、槽位表、重定向和无状态游标。Profile 新增可省略的 redis 字段，原有 Rust 构造点补默认值。注册表按部署区分内存密码，连接池按部署与实际 DB 分开。
- `db-drivers/src/redis/routing.rs` 负责发现、分节点连接、哨兵切主、SCAN 和单键路由。拓扑由桌面测试连接、键浏览共用。MCP 沿用原有执行器边界，游标不能指定拓扑外地址。Redis 标签保留原先打开的 SQL 工作区。
- 旧配置默认单机。集群 DB 固定为 0，首轮或显式刷新重新读槽位。类型与剩余 TTL 通过流水线批量读取，遇迁移时逐键处理重定向。SCAN 游标关联主节点，键及集合的大游标使用十进制字符串避免 JavaScript 精度损失。哨兵用 DB 0 发现，随后连接配置指定的数据 DB。改部署后需重填密码并重新授权 MCP。

## 功能 7 · 慢查询与性能监控

- `db-core/src/monitor.rs` 和 `Dialect::monitor_sql` 维护查询模板。驱动层 `monitor.rs` 分栏目取数，保留权限允许的结果。SQL 监控独立使用每配置 1 条、全局最多 4 条的连接池，避免占用普通查询池或继承编辑器事务。独立控制连接只在明确确认后复核会话、发送一次 KILL 或 PostgreSQL 信号。MCP 未增加监控和终止入口。
- `redis/monitor.rs` 复用节点发现与数据连接，INFO 按节点汇总，SLOWLOG 只返回命令名与计时。MongoDB 沿用官方客户端、运行时和超时，`mongo/monitor.rs` 提取 serverStatus 和 currentOp 的必要字段。
- `src/MonitorPanel.tsx`、`monitor.ts`、`monitor.css` 提供五类连接的中文面板。速率按 BigInt 计数差计算，隐藏标签和确认期间不定时采样。演示通过 Worker 修改内存会话。两套旧浏览器脚本的配置总数断言已随新增集群样例更新。

## 功能 6、7 验证记录 · 2027-01-02

| 检查 | 最终结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | **1,546 通过、0 失败、8 忽略**。比功能 5 新增 19 项默认测试。覆盖槽位与重定向、注册表和 MCP、回环 Redis 协议、大游标、不重放结果不明的写入、慢日志权限、SQL 模板、二次确认、目标变化和 SQLite 文件指标。已有 MongoDB 回环 BSON 测试增加 serverStatus 与 currentOp。 |
| `cargo test --manifest-path src-tauri/Cargo.toml --offline` | 独立桌面工程编译成功，**3 通过**。 |
| `npm run build` | Node.js 22.14.0，TypeScript 检查通过，Vite 7.3.8 转换 **1,818 个模块**，生产构建成功。 |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-*.mjs` | **130 通过、0 失败**。 |
| Playwright + Chromium 生产预览 | **193 项通过**。Redis 16、监控 28、基础 16、MongoDB 20、数据同步 33、ER 图 17、查询构建器 27、导入导出 36。覆盖四主题、820 像素窄屏、定时刷新与暂停、筛选排序、操作确认与取消。各组控制台均无错误或警告。 |

**另行运行的服务测试**　默认忽略的 8 个测试全部通过，共 10 次成功执行，未加到工作区通过数。MySQL 和 PostgreSQL 的监控测试各跑了两种配置。

- 本地编译的 Redis 7.2.7，回环三主三从集群对分布在 3 个主节点的 18 个键执行分页搜索、详情、TTL 和删除，INFO 汇总覆盖全部主节点。另一套一哨兵、一主一从服务执行主动故障转移，原连接配置重新发现新主并成功读写。MOVED、ASK、READONLY 与慢日志权限分支通过本地 TCP 模拟。
- 隔离 MySQL 8.0.46 分别使用 performance_schema 和写入 TABLE 的慢日志。验证真实 InnoDB 行锁等待、取消查询、终止连接及 4 条普通连接均忙时独立监控和取消。PGlite 0.6.4 经 PostgreSQL 协议分别验证有、无 pg_stat_statements。另跑两种协议原有的服务与同步测试。

**未验证项**　未启动 Tauri 原生窗口联调。未测原生 PostgreSQL 的权限与实际终止信号、真实 MongoDB、生产 ACL、TLS、真实 Redis 在线迁槽、多哨兵仲裁、超大集群及生产负载。Redis MCP 通过宿主模拟执行器核对授权、只读、游标和审计，未接真实外部宿主。兼容方言未做国产库实机验证。

### 复测与排查

- 项目内 Cargo 缓存为 `target/cargo-home`，独立桌面工程使用 `target/sync-cargo` 和项目内 GTK、WebKit 库。Node.js 使用 `~/workspace/tools/node/bin`。最终统计来自完整运行结束的工作区日志，未重复计入定向测试。浏览器脚本为 `scripts/browser-redis.js`、`scripts/browser-monitor.js` 等 8 组。
- PostgreSQL 跨连接同步首次与服务冒烟测试共用 PGlite 实例时，建表步骤报服务器错误。改为给同步两端各用独立空实例后通过，未修改同步逻辑。复测请隔离实例，避免同名 sample 表相互影响。
- 服务测试只在隔离回环实例上运行。`crates/db-drivers/tests/redis.rs` 的 live_cluster 期望三个主节点，live_sentinel 在首次发现后等待测试环境主动切换 cache 主节点。`tests/monitor.rs` 的 MySQL 用例会创建临时测试库、制造行锁等待并向测试会话发送 KILL。测试前先核对端口和隔离范围。
- 如后续有实机验收环境，先用非生产 PostgreSQL 的两个账号核对受限视图、取消查询、断开会话与确认时目标变更，再测 Redis 证书与迁槽、MongoDB clusterMonitor 权限和 Tauri 窗口。

---

## 历史交接 · 数据同步与结构对比 · 2027-01-02

## 本轮范围与状态

功能 5 已完成，工作区共 **26 个改动文件**，13 个已跟踪文件修改、13 个新增文件。未提交，未推送，未改动 qigo-ssh。操作步骤、默认值及约束见 [README](README.md#数据同步与结构对比--2027-01-02)。

- **核心逻辑**　`crates/db-core/src/sync/` 生成差异列表、分阶段 DDL、类型映射与参数化行计划。复合主键使用有序元组，无主键按整行重复次数统计。SQLite 需要重建时，同表关联项共用一个勾选组，避免把建表与保留数据的步骤拆开。
- **目录与写入**　`crates/db-drivers/src/transfer/sync/` 复用 `describe`、方言引用、原生 SQL 转储、流式读取和参数绑定。额外目录查询补充默认值和约束信息。同步使用独立连接，避免连接池重试重复写入。数据执行重新读取源，在目标事务内加锁、重算差异并核对预览版本。提交前连同保留的目标独有行一起逐值核对。脚本走 `db_transfer::inspect_sync` 和现有危险 SQL 策略，失败停止并返回逐条结果。
- **入口与演示**　`src-tauri/src/sync.rs` 注册 `synchronize`，按连接 ID 通过注册表解析，阻塞任务与进度通道沿用导入导出方式。`src/SyncPanel.tsx`、`src/sync.ts` 和 `src/sync.css` 提供四主题中文界面。浏览器使用 `src/demo.worker.ts` 的两套示例数据，复用 `db-transfer` 的 WebAssembly 桥接。修改核心后运行 `node scripts/build-transfer.mjs` 重建 `src/transfer.wasm`。本轮已核对二进制与编译产物一致。
- **权限边界**　未增加 MCP 工具。单连接授权不涵盖双端数据传输与删除确认。MCP 保留原有授权白名单、只读拦截和审计。

### 数据同步与结构对比实际验证 · 2027-01-02

| 检查 | 最终结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | **1,527 通过、0 失败、4 忽略**。新增默认运行 14 项，含 6 项核心单元测试和 8 项 SQLite 集成测试。覆盖复合主键、转义、类型映射、无主键重复行、1,201 行分批写入、旧预览拒绝、跨批失败回滚、触发器改写和 SQLite 重建后复比。 |
| 另行运行 4 项默认忽略的服务测试 | **4 项通过**，未重复计入上行。隔离 MySQL 8.0.46 和 PGlite 0.6.4 各 2 项。新增 MySQL 同连接跨库和两个独立 PGlite 服务跨连接测试，实际执行结构和数据同步后复比均无差异。 |
| `CARGO_BUILD_JOBS=1 cargo test --manifest-path src-tauri/Cargo.toml --offline` | 独立桌面工程编译通过，原有 **3 项测试通过**。 |
| `npm run build` | Node.js 22.14.0，TypeScript 检查通过，Vite 7.3.8 转换 **1,813 个模块**，生产构建成功。 |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-*.mjs` | **125 通过、0 失败**。 |
| Playwright + Chromium 生产预览 | **149 项通过**。同步 33 项、ER 图 17 项、查询构建器 27 项、导入导出 36 项、基础回归 16 项、MongoDB 20 项。覆盖四主题、紧凑窗口、跨方言建表草稿、编辑后危险检查、删除确认、模拟报告及无主键限制，控制台无错误或警告。 |

**未验证项**　未启动 Tauri 原生窗口逐步联调进度和确认弹窗。PostgreSQL 协议用 PGlite 验证，当前环境不能切换到原生 PostgreSQL 所需的非 root 用户。未实测国产兼容数据库、真实跨方言迁移、生产级大库、复杂权限与 TLS、并发 DDL 或跨库一致性。

### 本轮排查与后续实机验收

本环境的默认 Cargo 缓存只读，工作区验证使用项目内的 `target/cargo-home`。Wasm 使用项目内准备的 Rust 1.101.0 和 `wasm32-unknown-unknown` 目标。首次全量测试的文档测试阶段与下一次编译重叠，旧依赖产物失效。上表统计来自随后独立跑完的完整工作区命令。SQLite 跨批回滚用已插入行数触发约束，避免文本键顺序让测试在首批提前失败。

后续在隔离的 Tauri 测试环境选两份 SQLite 文件，先验证无触发器子表的整组重建、回滚和目标刷新。再对原生 PostgreSQL 验证跨模式约束、序列和并发更新，检查跨方言时间与高精度数值。避免对生产库直接运行未经核对的脚本。

---

## 历史交接 · ER 图与查询构建器 · 2027-01-02

## 本轮完成情况

工作区共改动 **32 个文件**，其中 19 个已跟踪文件有修改，13 个新增文件尚未跟踪。复核时未发现临时文件进入改动清单，`git diff --check` 通过。

按顺序完成了功能 3「ER 图」和功能 4「查询构建器」。两者在关系型连接的顶部打开独立标签。改动保留在工作区，未提交、未推送。未改动 qigo-ssh 或增加 MCP 工具。演示步骤与边界见 [README](README.md#er-图与查询构建器--2027-01-02)。

- **关系元数据**　`db-core/src/relations.rs` 通过 `Dialect::foreign_keys_sql` 按协议生成有序目录查询，`ForeignKeys` 复用限行网格。组件按源模式、表、约束和目标表合并复合键。SQLite 按目录实际拼写解析隐式主键。唯一性使用主键和目录唯一索引，排除部分索引。兼容方言共享对应协议路径，达梦只有模板。
- **画布**　`src/useRelations.ts` 复用连接树目录和 `describe`，按页限制并发。`src/relations.ts`、`src/ErPanel.tsx` 做分层布局、交互和 SVG 下载。每页 16 张表，单页最多 200 条连线，外键目录超过 5 万个分量会停止展示并提示。推断只在本页生效，默认关闭。
- **构建与执行**　`db-core/src/select.rs` 从结构化查询生成 SQL 与参数。`PreviewSelect` 在取数据库连接前返回。`RunSelect` 根据实际驱动重新生成 SQL，使用 MySQL 预处理、PostgreSQL 文本参数和 SQLite 绑定。`src/BuilderPanel.tsx` 从外键双向生成 JOIN 建议，复用 `DataGrid` 和 `QueryPanel`。编辑器仅在语句与绑定模板一致时执行原计划。参数不进入历史文本。
- **演示**　`src/demo.worker.ts` 的 8 张表包含 7 条外键。格式与 SQL 复用 `src/demoCodec.ts` 的 WebAssembly 桥接，仍在 Worker 中执行。改动 Rust 生成器后运行 `node scripts/build-transfer.mjs` 并核对 `src/transfer.wasm`。本轮已核对二进制与构建产物一致。

### ER 图与查询构建器实际验证 · 2027-01-02

| 检查 | 结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | **1,513 通过、0 失败、2 忽略**。新增 10 项，含 6 项 db-core 测试和 4 项 SQLite 集成测试。SQLite 覆盖 1,001 个外键分量，最后一条复合键跨页。 |
| 另行运行两项默认忽略的服务测试 | 隔离 MySQL 8.0.46 和 PGlite 0.6.4 本地协议服务各 **1 项通过**。覆盖外键目录、添加唯一索引后的基数变化、带引号与反斜杠的参数及 JOIN。未计入上行通过数。 |
| `CARGO_BUILD_JOBS=1 cargo test --manifest-path src-tauri/Cargo.toml --offline` | 独立桌面工程编译通过，原有 **3 项测试通过**。 |
| `npm run build` | Node.js 22.14.0，TypeScript 检查通过，Vite 7.3.8 转换 **1,810 个模块**并完成生产构建。 |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-*.mjs` | **125 通过、0 失败**，含 5 项关系、布局和连接建议测试。 |
| Playwright + Chromium 生产预览 | **116 项通过**，ER 图 17 项、查询构建器 27 项、导入导出 36 项、基础回归 16 项、MongoDB 20 项。四主题、紧凑窗口、158 张表跨页搜索、SVG 下载、直接执行与编辑器结果一致性均通过，控制台无错误或警告。 |

**未验证项**　未启动 Tauri 原生窗口手动联调，桌面 WebView 的 SVG 保存行为待确认。PostgreSQL 仅用 PGlite 验证协议路径，未测原生 PostgreSQL、国产数据库实机、复杂权限或 TLS。合成目录覆盖分页边界，未做生产级大库性能或并发 DDL 压测。

### 后续实机验收

在隔离的桌面库创建跨模式复合外键、唯一外键及自引用表，核对图中列对、基数和 JOIN 建议。再对比原生 PostgreSQL 上的参数查询结果，检查桌面 SVG 下载与大库切页延迟。

---

## 历史交接 · 数据导入导出 · 2027-01-02

## 本轮范围和完成情况

本轮仅完成导入导出，保留在工作区，未提交或推送。入口为关系型连接的顶部「导入导出」。可在浏览器演示库选 orders 下载文件，再选「导入数据」检查预览与映射。桌面端支持实际写库。格式、操作示例及限额见 [README](README.md#数据导入导出向导--2027-01-02)。

- **共用策略**　`db-io` 注册表新增逐行写入接口，保留原有严格解析约定。向导选择允许报告 CSV 行宽错误的入口，xlsx 选择支持 deflate 的有界读取器。SQL 复用方言转义与批量 INSERT，支持 SQLite 动态存储类型、SQLite/MySQL 十六进制数据、PostgreSQL 标识列。新 `db-transfer` 统一格式参数、预览、类型推断、风险报告和浏览器接口。调整这些策略后用 `node scripts/build-transfer.mjs` 重建 `src/transfer.wasm`，需 Rust 的 `wasm32-unknown-unknown` 目标。已核对工作区静态文件与本轮编译产物一致。
- **数据库读写**　`db_drivers::transfer` 每次使用独立连接，避免池重试重复执行。桌面端按表单次 SELECT 读取，行数上限加一判断截断。可按单表、多表或当前库全部普通表导出 SQL，先建表再写数据，后置索引或约束。CSV、xlsx、JSON 导入只写已有表，列名按实时目录检查，参数化批量插入。行级错误通过保存点拆批定位，可选中止并回滚或跳过，最多列 50 条错误。
- **脚本与权限**　MCP 的 SQL 检查已移入 `db_core::sql_policy`。桌面端按方言切分整份脚本，预览和执行都检查风险，需确认才放行。脚本自行管理事务，失败前可能已有提交。MCP 继续直接拒绝危险语句。未增加文件工具，因为连接授权不包含本机文件权限，stdio 无交互式选文件与确认流程。
- **向导与 IPC**　`TransferWizard.tsx` 复用四主题变量，浏览器 Worker 调用 Rust WebAssembly 实现下载和预览。桌面端的 `preview_export`、`export_file`、`preview_import`、`import_file`、`discard_import` 在 `src-tauri/src/transfer.rs`。路径只来自原生对话框，快照票据一次有效，导出临时文件成功后才保存到新文件名。执行使用阻塞工作线程及 Tauri Channel 进度通知，未开放通用前端文件系统权限。

### 本轮实际验证 · 2027-01-02

| 检查 | 结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | **1,503 通过、0 失败、2 忽略**。比上一轮增加 15 项，含 9 项 SQLite 导入导出集成测试、5 项共享格式与脚本检查、1 项压缩 xlsx 测试。 |
| 两项默认忽略的服务测试 | 另行运行 `crates/db-drivers/tests/server.rs`，隔离 MySQL 8.0.46 **1 项通过**，PGlite 0.6.4 本地协议服务 **1 项通过**。覆盖 CSV 映射、重复键跳过、生成列、引号与反斜杠转义、转储和恢复。未计入上行通过数。 |
| 独立桌面工程 | `cargo check --manifest-path src-tauri/Cargo.toml --offline` 通过。相同清单的 `cargo test` **3 项通过**，覆盖文件路径与防覆盖、符号链接、预览快照及文件限额。 |
| `npm run build` | Node.js 22.14.0，TypeScript 检查通过，Vite 7.3.8 转换 **1,803 个模块**并完成生产构建。 |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-*.mjs` | **120 项通过、0 失败**。 |
| Playwright + Chromium 生产预览 | **72 项通过**。向导 36 项、基础回归 16 项、MongoDB 回归 20 项。四主题下下载并重新预览 CSV、xlsx、JSON 和 SQL，控制台无错误或警告。将下载的多表 SQL 恢复到空 SQLite 库，两张表各 6 行。 |
| LibreOffice Calc 24.2.7.2 无界面转换 | 打开下载的 xlsx，转成 CSV 后表头和 6 行值与 JSON 一致。另存为压缩 xlsx 后，用当前 WebAssembly 模块回读，表头和前 5 行预览一致。 |

**未验证项**　未启动 Tauri 原生窗口手动联调文件对话框、进度和风险确认。未使用 Microsoft Excel、原生 PostgreSQL 服务或生产规模大表。PGlite 验证了 PostgreSQL 驱动和协议路径，未覆盖原生服务器权限、TLS 和复杂对象。SQLite 用 3,001 行合成数据验证了越过网格上限和截断提示，未做百万行内存、吞吐或并发一致性压测。

### 下一步验收

在隔离的桌面测试库中，从原生窗口依次验证文件选择、预览后修改源文件、风险确认与回滚报告。再用 Microsoft Excel 生成带共享字符串和公式缓存的工作簿，在原生 PostgreSQL 校对约束和标识列恢复，最后测大表峰值内存和写出吞吐。整库转储不覆盖视图、触发器、过程、账号或权限，也没有跨表快照保证。导出可超过导入文件的大小上限。

---

## 历史交接 · MongoDB 连接 · 2027-01-02

## MongoDB 只读连接

本轮只处理 MongoDB。沿用现有 `Profile`、`Registry`、`SessionSecrets`、`Request/Response`、驱动会话池和 Tauri 阻塞任务入口。官方 Rust 驱动 `mongodb 3.11.0` 与 `bson 2.15.0` 已成功拉取并构建，工作区和独立桌面工程的锁文件均已更新。生产连接使用官方驱动，`crates/db-drivers/tests/mongo.rs` 中的模拟服务仅用于测试。

- **连接与密码**　中文窗口支持主机、端口、用户名、密码、认证库、默认库、TLS、超时和测试连接。单主机 URI 仅在前端解析，配置不保存 URI 或密码。认证库改变后不再沿用旧密码，连接池键区分认证库和超时。新增 `Profile.auth_source` 默认为空，序列化名称为 `authSource`，实际缺省值为 `admin`。旧配置兼容，Rust 结构体字面量及其测试夹具同步补齐。
- **浏览与查询**　连接树和独立标签支持库、集合、统计及索引（含唯一性与 TTL）。文档和聚合结果可在 JSON 树与表格间切换。支持扩展 JSON、过滤、排序、投影与管道。服务端按 `skip/limit` 多取一条判断下一页，每页上限 100 条。原始 BSON 按字段读取，大文档截断并提示。单页内容预算 1 MiB，单文档最多 32 KiB。集合列表只为前 32 个集合尝试补充统计，其余可单独打开「统计」。
- **权限与 MCP**　未开放写操作。共享策略递归拦截 `$out`、`$merge` 和服务器脚本。新增 `list_databases`、`list_collections`、`collection_stats`、`list_indexes`、`find_documents`、`aggregate`，总计 15 个工具。沿用连接快照白名单、变更撤权、执行前审计与结果审计。MongoDB 有效授权始终只读。独立 stdio 程序继续使用 `Disconnected`，接入真实数据库需要宿主提供执行器和授权。
- **浏览器演示**　「文档演示」提供 `shop.orders`、`shop.customers`、`analytics.events`，Web Worker 支持常用查询和聚合子集。四个主题共用现有 CSS 变量。示例操作和限制见 [README](README.md#mongodb-只读连接--2027-01-02)。

### 本轮实际验证

| 检查 | 结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | **1,488 通过、0 失败、2 忽略**。忽略的是既有 MySQL 和 PostgreSQL 实机测试。新增的 16 项包含核心 5 项、驱动单测 7 项、本地 TCP 模拟服务 1 项及 MCP 3 项。 |
| `npm run build` | Node.js 22.14.0，`tsc --noEmit` 通过，Vite 7.3.8 转换 1,800 个模块并完成生产构建。 |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-*.mjs` | **120 通过、0 失败**，其中 7 项为 MongoDB 专项。 |
| Playwright + Chromium 生产预览 | `scripts/browser-mongo.js` 20 项、`scripts/browser-smoke.js` 16 项全部通过。覆盖四主题、紧凑窗口、两种视图、聚合末页、危险拦截、索引、URI 分离及保存后无密码。两次控制台均无错误或警告。 |
| `CARGO_BUILD_JOBS=1 cargo check --manifest-path src-tauri/Cargo.toml --offline` | 已使用项目内 GTK/WebKit 开发依赖通过独立桌面工程编译检查。 |

### 未验证项

环境未安装 `mongod`，访问 MongoDB 官方分发站和软件包索引均超时。回环模拟服务验证了官方驱动实际发出的命令与返回值处理，真实服务器的认证、证书校验、权限差异和大集合性能仍待验证。未启动原生桌面窗口，未联调真实 MCP 宿主。后续实机验收可在隔离实例用只读账号核对认证库、TLS、集合统计权限、分页和聚合。所有改动保留在工作区，未提交或推送。

---

## 历史交接 · Redis 连接 · 2027-01-02

## Redis 连接

- 桌面端已接入 Redis 驱动。中文连接窗口可配置主机、端口、用户名、密码、数据库索引、TLS 和超时。密码只保留在当前进程的内存中，不落盘。
- 中文面板用 `SCAN` 按模式分页浏览键，显示键值、类型和 TTL。删除键、修改 TTL 需要确认。命令输入支持引号和转义，驱动会拦截 `FLUSHALL`、`FLUSHDB`、`SHUTDOWN`、`CONFIG`、`KEYS` 等危险命令。浏览器 demo 使用独立的假数据。
- `db-mcp` 新增 `list_keys`、`get_key`、`delete_key`、`expire_key`、`run_redis_command` 五个 Redis 工具。独立程序默认使用 `Disconnected`，真实请求需要宿主接入执行器。

## 验证与下一步

| 检查 | 结果 |
| --- | --- |
| `CARGO_BUILD_JOBS=1 cargo test --workspace` | 上一会话运行，本次核对本地日志，**1472 项通过、0 项失败、2 项忽略**。 |
| `npm run build` | 本次使用 Node.js 22.14.0，`tsc --noEmit` 和 Vite 7.3.8 生产构建均通过。 |

**尚未验证真实 Redis 服务器和原生桌面端。** 下一步可在原生桌面端连接测试用 Redis 实例，用临时键核对分页、类型、TTL 修改和删除，再验证危险命令拦截。

---

## 历史交接 · Session 30 第四十五轮四项整合 · 2026-12-30

## 一、目标与验收

Session 30 在 `main@bdd7700` 对照四份并行说明和 Git 摘要，将第四十五轮 CSV、JSON、XML 和 xlsx 的加固整合进 [README](README.md) 和本交接。仅修改这两份文档。主线巡检构建通过，Cargo 工作区 **1,444 项通过、2 项忽略**。本地离线 `npm run build` 通过。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 二、已完成改动

### 第四十五轮四项（已合入）

四个功能提交均基于 `0310321`。主线先以 `01587de` 收录 Session 29 的两份文档，再依次合入以下四项。四种格式的注册方式与默认限额不变，通用导入导出尚未接入 UI 和 IPC。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening7.md) | `ab993c4` → `e9ffd40` | 重试底层读取中断，同条记录的分隔符、引号、前缀和短文本共用缓冲。 |
| [JSON](docs/parallel/json-hardening7.md) | `b25c794` → `385e74f` | 复用跳过空白后看到的字节，分块检查数字和关键字，行间逗号随下一行写出。 |
| [XML](docs/parallel/xml-hardening7.md) | `c7480f9` → `8339903` | 成段读取多字节文本，在多余属性名开始前停止。两种导出布局均按行合并写入。 |
| [xlsx](docs/parallel/xlsx-hardening7.md) | `b8f64ca` → `bdd7700` | 分段解码正文与 CDATA，先验限额内前缀，解析数据行内容前按表头宽度扣减单元格额度。 |

### 第四十四轮四项（已合入）

四个功能提交均基于 `8fb11b2`。主线先以 `07243e5` 收录 Session 28 的两份文档，再依次合入以下四项。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MySQL](docs/parallel/mysql-hardening6.md) | `6619490` → `d6bfefe` | 扩展误贴检查，限制密码长度，拒绝异常目录名。核对年份、浮点数、定点数和 JSON 的协议类型，补充 6 个错误码。 |
| [PostgreSQL](docs/parallel/postgres-hardening6.md) | `5958b13` → `3e7f4db` | 检查原文和还原一层百分号编码的副本。绑定前核对目录参数，解码前检查长度，含异常控制字符的类型只读。 |
| [SQLite](docs/parallel/sqlite-hardening6.md) | `bde2a54` → `55d1b54` | 拦截伪装的内存和 URI 标识，提交主库写事务前复查文件。按序读取自动索引成员并累计长度。 |
| [方言策略](docs/parallel/dialect-hardening6.md) | `db2e964` → `0310321` | PG 系按关系类别查列，递归合并域的非空约束。达梦索引关联核对所属表，另验 MySQL 系表达式索引位置。 |

九种目标仍用四组方言策略。桌面端仍只接入 MySQL、PostgreSQL 和 SQLite。目录权限备用查询仅供浏览，驱动未接入自动重试。

### 第四十三轮四项（已合入）

四个功能提交均基于 `3b3f93f`。主线先以 `704f9a2` 收录 Session 27 的两份文档，再依次合入以下四项。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening6.md) | `ef773da` → `4db3d4b` | 审计检查 11 个口令键，保留不可见字符形成的键名边界，转义 16 个非 ASCII 空格分隔符。 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening6.md) | `a5b9401` → `a719e70` | 按剩余额度扫描输入块。同块中一旦确定超限即清空前缀，从首个未扫描字节开始排空。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening6.md) | `e2895f5` → `ca54750` | 补查嵌套查询拼接、写入目标与来源、过滤缺项、相同字符串比较及 MySQL 逻辑或。危险调用名增至 130 个。 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening6.md) | `3b2b93b` → `8fb11b2` | PostgreSQL 切分与计数共用数字扫描逻辑，正确区分紧跟数字的编号参数和美元引号。 |

MCP 的四个工具、授权顺序、分帧限额及 SQL 拒绝码保持不变。`db-core` 仅处理文本，公开接口和执行路径不变。其美元引号规则不适用于 MCP 的 `run_query`，后者仍拒绝美元引号。

### 第四十二轮四项（已合入）

四个功能提交均基于 `80a5433`，各含对应格式的策略、集成测试和并行说明。主线先以 `9a21aea` 收录 Session 26 的两份文档，再依次合入以下四项。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening6.md) | `f0d037f` → `08bffec` | 分块读取带引号正文，合并写出短文本和双写引号。核对跨块转义、限额顺序和写入中断后的回读结果。 |
| [JSON](docs/parallel/json-hardening6.md) | `d588a4f` → `cc051a5` | 分块解码密集转义，合并写出同一行内的短字段。核对代理项对、重复键、长指数和宽表。 |
| [XML](docs/parallel/xml-hardening6.md) | `910a8bf` → `6ad3e38` | 分块扫描空白、注释、标签、引用和文本。两种导出布局按列预检，保留首个错误。 |
| [xlsx](docs/parallel/xlsx-hardening6.md) | `6f754a6` → `3b3f93f` | ZIP 探测遇中断重试，提前检查行列坐标与缓存。工作表按行缓冲写出，按实际字节更新 CRC32 和偏移量。 |

公开接口、默认注册和限额不变。CSV、JSON、xlsx 默认可双向读写，XML 导入和命名导出须分别注册。界面仍独立导出已加载数据的 CSV。

### 第四十一轮四项（已合入）

四个功能提交均以 `e4dcfbb` 为基线，每个提交均包含实现、集成测试和并行说明。主线先以 `663952c` 收录 Session 25 的两份文档，再依次合入以下四项。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MySQL](docs/parallel/mysql-hardening5.md) | `6e1d452` → `f910d6b` | 扩展连接参数和错误检查。校验索引组、生成列属性和协议值类型，截断后的行也要通过检查。 |
| [PostgreSQL](docs/parallel/postgres-hardening5.md) | `3e6f355` → `fdcf2f7` | 扩展误贴检查和 SQLSTATE 提示。执行固定目录语句前校验结果类型，开启写事务前检查绑定值。 |
| [SQLite](docs/parallel/sqlite-hardening5.md) | `20101d1` → `1ee48e1` | Unix 写入前核对文件身份。拒绝有歧义的无穷大主键值。校验目录文本，并将 8 MiB 限额扩展至查询列名、传入表名和目录文本。 |
| [数据库方言](docs/parallel/dialect-hardening5.md) | `862f3a1` → `80a5433` | PG 系库清单显式限定系统函数。MySQL 系排除同名外键干扰。复核达梦所有者隔离、分页、标识符引用和类型映射。 |

**接入提醒**　九种方言仍对应四组策略，桌面只接入三种驱动。权限备用查询仅供浏览，驱动未接入自动降级。PostgreSQL 兼容服务器即使返回零行也要匹配指定的结果类型。SQLite 池中旧连接拒绝向已替换的路径写入后，读取仍可能指向原文件。

### 第四十轮四项（已合入）

四个功能提交均以 `b1ee31c` 为基线。主线先以 `d4edc3d` 收录 Session 24 两份文档，再按下表顺序合入四项。各功能提交均包含实现、测试和并行说明。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening5.md) | `78ae7c2` → `2fe8596` | 名称判空和审计转义再覆盖 32 个格式字符。审计隐藏疑似含凭据的已授权连接 ID。 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening5.md) | `74c61a7` → `6984e31` | 发现超限即清空行缓冲，排空到首个 LF 或正常 EOF 才报告一次超限。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening5.md) | `f3e5c2f` → `8e04512` | 检查括号查询拼接、写入目标与赋值、外层过滤和恒等比较。按名称拦截 124 个危险调用，另检查 `LAST_INSERT_ID` 的参数。 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening5.md) | `3e8af66` → `e4dcfbb` | 切分和计数均识别 SQLite 句中 BOM 后的参数，拒绝 PostgreSQL 编号参数后紧接未引用名称。 |

**接入提醒**　审计中的 `connection_id=null` 也可能伴随已批准的 `access`。宿主应结合权限和结果分类判断授权状态。`db-core` 的切分和计数接口签名不变，调用方需处理新增的 PostgreSQL 参数编号错误。

### 第三十九轮四项（已合入）

四个分支均以 `e6f5788` 为基线。主线先以 `f08c4a8` 收录 Session 23 两份文档，再依次合入以下四项。每个功能提交均包含对应格式的 Rust 实现、集成测试和并行说明。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening5.md) | `ba8889e` → `70d3714` | 按编码顺序检查列数和字节限额，减少探测起始 BOM 时提前消费的字节。 |
| [JSON](docs/parallel/json-hardening5.md) | `539c998` → `5b4ce73` | 导出逐列预检，分块读取字符串、数字和空白，保留精确的错误位置与未读后缀。 |
| [XML](docs/parallel/xml-hardening5.md) | `f079f7a` → `ad53135` | 声明、格式标记、NULL 标记和行宽一旦确定有误就停止，分块写长文本与命名标签。 |
| [xlsx](docs/parallel/xlsx-hardening5.md) | `6d1e62d` → `b1ee31c` | 读写 SpreadsheetML 字符串转义，保护字面量，排除归档注释中的伪结束记录。 |

**兼容性提醒**　旧版直接写出的 `_x0041_` 现在读成 `A`，无法从文件本身判断原意。新版为保留字面量写出 `_x005F_x0041_`，只解码一层。四项均限于库层，默认注册方式未变，前端 CSV 下载路径仍独立。

### 第三十八轮四项（已合入）

四个分支均以 `fd93bbd` 为基线。主线先以 `f4b3abf` 收录 Session 22 的两份文档，再按下表顺序合入四项。各功能提交均包含 Rust 实现、集成测试和并行说明。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MySQL](docs/parallel/mysql-hardening4.md) | `b846a82` → `64b77d6` | 收紧 IDNA 转换前的主机检查和误贴检查，补充固定错误提示，限制单值长度并校验类型化值。 |
| [PostgreSQL](docs/parallel/postgres-hardening4.md) | `b02f7c3` → `e39643a` | 扩展不可见字符与独立密码选项检查，校验目录行宽和二进制布尔标志，限制查询别名长度。 |
| [SQLite](docs/parallel/sqlite-hardening4.md) | `6760de3` → `3cb56b9` | 区分已有文件与可创建路径，拒绝有歧义的主键更新，返回行的写入解码失败时回滚本条语句。 |
| [方言层](docs/parallel/dialect-hardening4.md) | `0324796` → `e6f5788` | 统一有无筛选时的表类别，排除排序名与普通列重名的歧义，扩展名称和类型标签的判空范围。 |

三种驱动的单值上限均为 **8 MiB（8,388,608 字节）**，覆盖字段和截断后的处理不同，见 README 的对照表。方言层仍为九种目标、四组策略，未新增连接类型或驱动。国产库仍只核对生成的 SQL 和绑定参数。

### 第三十七轮四项（已合入）

四个分支均以 `e75a813` 为基线。主线先以 `53b48b2` 收录 Session 21 的两份文档，再依次合入以下四项。每个功能提交均含一份 Rust 实现、集成测试和并行说明。

| 主题与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening4.md) | `0fa2bcb` → `3a19642` | 名称判空覆盖 Unicode 16.0 默认可忽略字符，更新工具发现说明，审计转义已授权 ID 中的这些字符。 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening4.md) | `d2a2b0e` → `a039342` | 读取与超限排空共用逐块循环，保留超限状态到 LF 或正常 EOF，不再累计尾部总长度。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening4.md) | `16637f5` → `85b30e6` | 检查同层查询拼接、外层过滤位置和嵌套 `OR` 分支。危险函数名从 98 个增至 114 个，另拒绝自定义转义调用。 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening4.md) | `56d44d3` → `fd93bbd` | 分开识别片段开头的 BOM 和后续词元，修正 MySQL 问号右边界和 SQLite 连续冒号计数。 |

MCP 的四个工具、授权顺序、拒绝码和审计字段不变，仍未接入真实驱动。`db-core` 两项文本接口的公开签名和执行路径不变。MCP 拒绝 SQL 中任何位置的 U+FEFF，不能将核心库的切分规则套用于 `run_query`。

### 第三十六轮四项（已合入）

四个分支均从 `2a013ef` 开始。主线先以 `235d323` 收录 Session 20 的两份文档，再按下表顺序合入四项。每个功能提交各含一份格式实现、集成测试和并行说明。

| 格式与并行说明 | 功能提交 → 主线 | 主要变化 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening4.md) | `3eb5634` → `65546e0` | 按编码顺序预检表头和数据行。电子表格模式识别小型标点及 Unicode 16.0 默认可忽略字符。 |
| [JSON](docs/parallel/json-hardening4.md) | `0a0bc18` → `36eb303` | 两种布局均在首次 EOF 停读。精确定位固定成员名错误，长字符串按字符边界分块写出。 |
| [XML](docs/parallel/xml-hardening4.md) | `9efab52` → `80c8bd6` | 统一首次 EOF，提前拒绝重复属性。原始 CR 先核对额度再查看 LF，读写采用相同的超限判断顺序。 |
| [xlsx](docs/parallel/xlsx-hardening4.md) | `e2066d4` → `e75a813` | 检查 ZIP 时间戳、目录条目与结束记录，逐段解析共享字符串索引，校验公式类型、组号和数值、布尔缓存。 |

改动限于 Rust 库和对应测试、说明。CSV、JSON、xlsx 仍默认双向注册，XML 默认按位置导出，导入和命名导出各需显式注册。前端的 CSV 下载独立实现，通用导入导出 UI 和 IPC 尚未接入。

### 第三十五轮四项（已合入）

四个功能提交均基于 `368d067`。主线先以 `7245eed` 纳入 Session 19 的两份根文档，再依次合并下表四项，最后以 `2a013ef` 合入 MySQL 的测试和说明修正。

| 功能与并行说明 | 功能提交 → 主线 | 行为和接入范围 |
| --- | --- | --- |
| [MySQL 驱动](docs/parallel/mysql-hardening3.md) | `dcc7728` → `63941d3` | IDNA 转换前校验主机。用户名含租户和集群后缀限 256 个 Unicode 标量值。补齐枚举、集合、类型化日期时间和超限错误提示。 |
| [PostgreSQL 驱动](docs/parallel/postgres-hardening3.md) | `4201410` → `80a693f` | 检查主机原始字节和数字地址，递归解析域的基础类型与非空约束。查询单元格、更新绑定值、类型显示名和索引定义各限 8 MiB。 |
| [SQLite 驱动](docs/parallel/sqlite-hardening3.md) | `258f7dd` → `8910a6b` | 拒绝文件 URI、控制字符和目录结尾。用临时文件核对只读连接、亲和力、STRICT 表、NUL、长文本和超限失败后的会话复用。 |
| [国产数据库方言](docs/parallel/dialect-hardening3.md) | `bfc734e` → `46de06c` | PG 系表清单按字面前缀过滤 `pg_toast`。三种分页入口检查主键序号和排序列重名。受检名称与类型显示采用 Unicode 16.0 的默认可忽略字符属性。 |

**MySQL 合并后复验**　分支原有 5 项集成测试全过。用 `main@46de06c` 的方言与原分支驱动组合复现 4 项通过、1 项失败。库名里的 7 个方向控制符仍由驱动拒绝，U+2028、U+2029 已先由方言的 `quote_identifier` 拒绝，原断言只接受驱动提示。`4f21ac2` 增加合法库名对照，按校验顺序核对两种固定提示，只改测试和说明。与主线方言组合复验 5 项全过，合并后的工作区复验也通过。

本轮未新增连接类型、国产库认证、驱动重试或权限降级。桌面仍只接入原有三个驱动，浏览器演示仍使用独立的 sql.js Worker。

### 第三十四轮四项（已合入）

四个分支均从 `856a1a5` 分出。主线先以 `796282c` 纳入 Session 18 的两份根文档，再按下表顺序合并。每个功能提交各涉及一份 Rust 实现、一份集成测试和一份并行说明。

| 功能与并行说明 | 功能提交 → 主线 | 行为和接入范围 |
| --- | --- | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening3.md) | `59ce263` → `075fcef` | 方法名、连接 ID、表名和非空模式名共用更严格的名称校验。工具发现说明同步更新。授权按原文匹配。 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening3.md) | `fca4649` → `a5c3ad4` | 复制前按首个 LF 和剩余额度判断超限，按需预留行缓冲。沿用含行尾 1 MiB 的上限与逐帧恢复规则。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening3.md) | `fda2be9` → `e6864be` | `run_query` 逐层检查查询分支和直接写入后的拼接。三种驱动共用的危险函数名从 51 个增至 98 个。 |
| [核心 SQL](docs/parallel/core-sql-hardening3.md) | `41639cc` → `368d067` | 补齐 PostgreSQL 跨行转义与美元标签、SQLite 参数边界。引用函数按双写后的字节数预留容量。公开接口和执行路径不变。 |

MCP 的四个工具、授权顺序、拒绝码和审计字段保持原样。独立程序仍使用 `Disconnected`，没有连接或授权。应用内 SQL 编辑器不走 MCP 拦截。`db-core` 只处理 SQL 文本，不代替授权或执行检查。

### 第三十三轮四项（已合入）

四个分支均从 `c269439` 分出。主线先以 `b065f5c` 纳入 Session 17 的两份根文档，再按下表顺序合并。每个功能提交各涉及一份格式实现、一份集成测试和一份并行说明。

| 格式与并行说明 | 功能提交 → 主线 | 行为和接入范围 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening3.md) | `597bae2` → `bd02e36` | 首次 EOF 后不再读取。引号错误或超限时检查已收集的 UTF-8 前缀。导出编码和前端下载路径不变。 |
| [JSON](docs/parallel/json-hardening3.md) | `3591490` → `bc8c5e9` | 更早定位错误的首个成员名，区分意外分隔符和列数超限。导入导出按相同规则判定哪项字节限额先耗尽。 |
| [xlsx](docs/parallel/xlsx-hardening3.md) | `bb825d4` → `e08b783` | 检查扩展列表、富文本、注音及 XML 限定名。区分空文件与空表，直接写行要求索引严格递增。 |
| [XML](docs/parallel/xml-hardening3.md) | `2e92192` → `856a1a5` | 立即拒绝确定非法的 UTF-8 前缀。两种布局均转义 DEL/C1，文本额度耗尽时在引用起点停止。 |

这些变化限于 `db-io`。CSV、JSON、xlsx 仍默认双向注册，XML 默认按位置导出，导入须显式注册。通用导入导出 UI 和 IPC 未接入。

### 第三十二轮四项（已合入）

四个分支均从 `77bd135` 分出。主线先以 `5a69dfb` 纳入 Session 16 文档，再依次合入下列提交。每个功能提交各涉及一份实现、一份集成测试和一份并行说明。

| 功能与并行说明 | 功能提交 → 主线 | 行为和接入范围 |
| --- | --- | --- |
| [MySQL 驱动](docs/parallel/mysql-hardening2.md) | `65afef8` → `56f1205` | 建连前检查用户名、密码和实际选用的库名。区分目录名称与查询别名，按协议类型及排序规则解码结果，细分本地错误提示。 |
| [PostgreSQL 驱动](docs/parallel/postgres-hardening2.md) | `da07f5b` → `7c05b95` | 用户名与最终库名各限 63 个 UTF-8 字节。按 OID 和直接域属性判断列类型与只读性，隐藏绑定值原文，校验当前行描述与列数。 |
| [SQLite 驱动](docs/parallel/sqlite-hardening2.md) | `618e426` → `519d6ab` | 补齐文件重开、零字节空库、打开前拒绝内存标识、动态存储类型和 BLOB 亲和力边界。统一返回本地提示，非法 UTF-8 TEXT 报错。 |
| [国产数据库方言](docs/parallel/dialect-hardening2.md) | `f9d724b` → `c269439` | `db-core` 增加 `DatabaseKind::from_label_or` 与可选的 `page_sql_compact`。空名称检查纳入 12 个方向控制符。严格解析和默认分页输出保持原样。 |

驱动改动限于 `db-drivers` 原有三种驱动。方言分支只验证 Rust 接口、SQL 文本和绑定值。未新增桌面连接类型、国产库认证或执行失败后的方言切换。

### 第三十一轮四项（已合入）

四个分支都从 `1d54ca9` 分出。工具审计分支直接进入主线，其余三个分支按 Git 日志顺序合并。每项均包含一份实现、一份集成测试和一份并行说明。

| 功能及并行说明 | 功能提交 → 主线 | 接口与接入范围 |
| --- | --- | --- |
| [MCP 工具审计脱敏](docs/parallel/mcp-tools-hardening.md) | `fa7e1ce` → `fa7e1ce` | `db-mcp` 保留四工具、授权白名单和校验顺序。审计写入或刷新失败只返回固定的 `MCP audit write failed`，执行前刷新失败阻止执行，执行后错误不重试。 |
| [MCP 分帧加固二](docs/parallel/mcp-frame-hardening2.md) | `f57e15b` → `63ca33a` | `Content-Length` 行按普通 LF 帧处理，不触发预分配、等待或跳过正文。读取器在接近 512 KiB 且未见 LF 时才预留至 1 MiB，超限排空和恢复协议不变。 |
| [MCP SQL 拦截加固](docs/parallel/mcp-sql-hardening.md) | `50e109f` → `7744c25` | `run_query` 增加 51 个危险函数的精确词元检查、同层 `SELECT` 的集合运算要求、空查询体拒绝和逐层 CTE 检查。沿用既有授权顺序、拒绝码和审计字段。 |
| [核心 SQL 切分与占位符](docs/parallel/core-sql-hardening2.md) | `f2cbb1f` → `77bd135` | `db-core` 新增 `split_statements` 与 `count_placeholders`。三种驱动分别处理引号、注释、分号、BOM 和参数标记，接口只处理普通 SQL 文本，不接入执行路径。 |

本轮未改变桌面入口、真实驱动接入、MCP 独立程序的空授权状态或应用内 SQL 编辑器行为。MCP 分支使用内存假执行器和独立审计缓冲区，核心 SQL 分支只核对文本与绑定规则。

### 第三十轮四项（已合入）

四个 `db-io` 分支都从 `7bd37e9` 开始。主线以 `c080749` 纳入第二十九轮文档后，按下表顺序合并。每次合并相对第一父提交各涉及一份格式实现、一份集成测试和一份并行说明。

| 格式及并行说明 | 功能提交 → 主线合并 | 调用方式与变化 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-hardening2.md) | `35e7f2d` → `17b4bb4` | 普通导入提前报告非法 UTF-8 字节。电子表格模式扩展前缀检查，新增导出器 `Csv::spreadsheet_with_limits`，回读可用 `Csv::with_field_limits`。默认导出仍保留原文。 |
| [JSON](docs/parallel/json-hardening2.md) | `c518151` → `87a9afd` | 列名和值中的 DEL 和 C1 导出为 Unicode 转义，便于受限文本入口回读。区分非法编码、代理项错误和行间截断。两种布局、数字语法和解码后限额不变。 |
| [XML](docs/parallel/xml-hardening2.md) | `f9251b0` → `3aaf19a` | 提前拒绝非法引用，区分文档截断与读取器错误。导入仍需显式注册 `Xml`，默认按位置导出，可选 `Xml::named()`。 |
| [xlsx](docs/parallel/xlsx-hardening2.md) | `2a7dc3a` → `1d54ca9` | 收紧 ZIP 元数据、共享字符串索引和公式校验。仍只接受全条目 stored 的单卷 ZIP32，固定读 `xl/worksheets/sheet1.xml`。 |

默认注册未变。CSV、JSON、xlsx 默认双向，XML 和 SQL 默认只导出。通用导入导出尚未接入 UI 或 IPC，前端 CSV 下载仍独立实现。

### 第二十九轮四项（已合入）

四个功能提交均基于 `3df5308`。主线先以 `ced06ca` 纳入第二十八轮文档，再按下表顺序合并。每次合并相对第一父提交各涉及一份 Rust 实现、一份集成测试和一份并行说明。

| 功能及并行说明 | 功能提交 → 主线合并 | 接口与接入范围 |
| --- | --- | --- |
| [MySQL 驱动](docs/parallel/mysql-hardening.md) | `f2985b5` → `64e5242` | `db-drivers` 建连前检查端点、用户名、数据库标识符和超时，隐藏驱动与服务端错误原文。OceanBase 的 MySQL 租户及 TiDB 只核对离线逻辑。 |
| [PostgreSQL 驱动](docs/parallel/postgres-hardening.md) | `12ed404` → `123627a` | `db-drivers` 增加异步建连总期限，按 SQLSTATE 或错误类型返回提示。复用 PG 库清单模板及 `indexes_query` 校验和索引主语句，保留驱动的表与列查询，未启用权限降级。 |
| [数据库方言](docs/parallel/dialect-hardening.md) | `8f06dab` → `b6a8271` | `db-core` 提前拒绝过长的种类标识，收紧空白和零宽名称检查，按主键序号逐列生成分页排序。仍为九种目标、四组策略，连接配置仍只支持三个驱动。 |
| [元数据缓存](docs/parallel/meta-cache-hardening2.md) | `176098c` → `7bd37e9` | `db_core::MetaCache` 在累计计时溢出时保留未到期快照，禁用存储时跳过时钟。公开接口和统计字段不变，未接入 Registry、驱动、IPC 或 UI。 |

### 第二十八轮四项（已合入）

四个功能提交都基于 `342fa5b`。主线先纳入第二十七轮文档 `8b7bdad`，再按下表顺序合并。Git 日志显示每次合并相对第一父提交各涉及一份 Rust 实现、一份集成测试和一份并行说明。

| 功能及并行说明 | 功能提交 → 主线合并 | 接口与接入范围 |
| --- | --- | --- |
| [核心 SQL 生成](docs/parallel/core-sql-hardening.md) | `0c0768d` → `13f821c` | `db-core` 的 `Driver::update_sql` 拒绝重复列名和异常主键序号。更新只覆盖三个现有驱动。九种方言均核对分页与引用。 |
| [连接注册表](docs/parallel/registry-hardening2.md) | `3f1b44b` → `c6118ef` | `db_core::Registry` 收紧单主机地址和配置文件校验，处理自定义密码存储已改值却返回错误的情况。沿用八字段配置，桌面编辑仍用 `save`。 |
| [单表结构导入导出](docs/parallel/structure-hardening.md) | `d6bb1bd` → `3f220d7` | `db_io::structure::Structure` 校验解码后的类型名，报告重名位置，保留首次结构回调错误。复用八字段和十字段布局，未接入 UI 或 IPC。 |
| [SQLite 驱动](docs/parallel/sqlite-hardening.md) | `65b232c` → `3df5308` | `db_drivers::run` 按主库实际对象类型标记视图只读，首次打开只读文件和复用可写连接时分别处理写权限。浏览器演示仍使用独立的 sql.js Worker。 |

### 第二十七轮四项（已合入）

四个功能提交均基于 `9316226`。主线先纳入 Session 11 文档 `daba1aa`，再按下表顺序合并。Git 日志显示各次合并相对第一父提交均涉及一份实现、一份集成测试和一份并行说明。

| 功能及并行说明 | 功能提交 → 主线合并 | 接口与接入范围 |
| --- | --- | --- |
| [建表 DDL 与普通索引](docs/parallel/ddl-hardening2.md) | `c5ceedd` → `aa64a19` | `db-core` 新增 `create_table_sql_with_indexes`，返回建表语句及有序的普通索引语句列表。可显式调用 `DdlType::from_native_or_text`。仅生成 SQL 文本，未接入驱动、IPC 或 UI。 |
| [元数据模型](docs/parallel/metadata-hardening.md) | `6f68bb3` → `010c9cd` | `db-core` 为 `Column`、`Index`、`Structure` 补齐 `Deserialize`。`Table` 原已支持双向 Serde。保持字段、输出和目录 SQL 不变。 |
| [文本输入](docs/parallel/input-hardening.md) | `ee1eb1a` → `9b37aef` | `db-io` 通过 `Registry::import_text_with_limits` 显式启用原始输入总量、物理行限长及 UTF-8 检查。`import` 和默认注册不变，SQL、XML 需先注册，xlsx 仍用原入口。 |
| [MCP JSON-RPC](docs/parallel/rpc-hardening.md) | `30995bf` → `342fa5b` | `db-mcp` 收紧方法名校验。核对了请求 ID、通知、握手、错误优先级及审计。四工具及授权顺序不变。独立程序仍无连接和授权。 |

### 第二十六轮四项（已合入）

四个功能提交均基于 `23ee505`。主线先纳入 Session 10 文档 `965c450`，再依次合并下表四项。四个功能提交各包含一份实现、一份集成测试和一份并行说明。

| 功能及并行说明 | 功能提交 → 主线合并 | 接口与接入范围 |
| --- | --- | --- |
| [XML 导入导出](docs/parallel/xml-hardening.md) | `17c3729` → `8f68d7d` | `db-io` 的 `Xml::with_limits` 和 `Xml::named_with_limits` 可设置文本限额，`Xml::with_import_limits` 另设原始输入上限。导出先校验表头或整行。 |
| [SQL 脚本导入导出](docs/parallel/sql-io-hardening.md) | `aae9905` → `9a0428b` | `db-io` 的 `Sql::with_import_limits` 可限制列数和每条语句字节数。只解析目标与列序一致的 INSERT VALUES，不执行脚本。导出先验整行，再分块写入。 |
| [数据库方言](docs/parallel/dialect-hardening.md) | `2d5b90b` → `3848511` | `db-core` 为 `DatabaseKind` 实现严格的 `FromStr`，新增 `page_sql_signed`，受检入口按四组策略限制原名。九种目标只核对 Rust 接口、SQL 文本和绑定值。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-guard-hardening.md) | `26bb026` → `9316226` | `db-mcp` 收紧注释、Unicode、CTE 和外层条件检查，沿用原拒绝码与审计字段。仅适用于 MCP 的 `run_query`。独立程序仍用 `Disconnected`，无预置授权。 |

在 `db_io::Registry::default()` 中，XML 和 SQL 均只启用导出，分别按位置写 XML、按行写标准 INSERT。两种导入均需显式注册，否则返回 `Unsupported` 且不读输入。通用导入导出尚未接入 UI 和 IPC。应用内 SQL 编辑器不经过 MCP 的检查。

### 第二十五轮四项（已合入）

四个功能提交都基于 `fe8f546`。主线先纳入 Session 9 文档 `5eae4df`，再按下表顺序合并。已核对四个合并的双亲及 `5eae4df..23ee505` 的 13 个文件，5 份实现、4 份测试和 4 份并行说明都与对应功能提交一致。编辑前根文档与 `5eae4df` 一致。前端、桌面入口、默认格式注册表及依赖未变。

| 功能及并行说明 | 功能提交 → 主线合并 | 接入位置与边界 |
| --- | --- | --- |
| [SQLite 同名临时表修复](docs/parallel/sqlite-temp-table-fix.md) | `ab37a48` → `7ff1087` | `crates/db-drivers/src/sqlite.rs` 从 `main.sqlite_schema` 读取目录和索引定义，三项表值 PRAGMA 同时限定函数及目标库。`crates/db-drivers/src/lib.rs` 校验原表描述后用 `sql_target` 给分页、COUNT 和按主键 UPDATE 补上 `main`。Session 7 复现的问题已修复。 |
| [JSON 加固](docs/parallel/json-hardening.md) | `b0f84f3` → `001e6f8` | `crates/db-io/src/json.rs` 逐段校验数字，区分截断、非法标量、重复键和超限。位置格式和对象数组的列序、NULL 及数字原文约定不变。SQL 数字和 xlsx 数值判定复用这套数字语法。 |
| [xlsx 加固](docs/parallel/xlsx-hardening.md) | `fa7d060` → `137cd1f` | `crates/db-io/src/xlsx.rs` 新增 ZIP 扩展字段、XML 声明及公式位置检查，限制单元格长度。导出时把超出精度或指数范围的数字写为文本。仍限所有条目均为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`。 |
| [元数据缓存加固](docs/parallel/meta-cache-hardening.md) | `e88bede` → `23ee505` | `crates/db-core/src/meta_cache.rs` 按相邻时钟读数累计正向时间，回拨不恢复已过期项。新增 `prepare_insert_databases`、`prepare_insert_tables`、`prepare_insert_structure` 三个一次性回填入口。仅有库接口，Registry、驱动、IPC 和 UI 尚未接入。 |

SQLite 的 `Table.schema` 对外仍须为空。修复覆盖 `db_drivers::run` 的目录、结构、浏览和更新请求。手写 `Request::Query` 不改写，连接池不清理临时对象，直接调用 `Driver::update_sql` 传空模式仍得到未限定的目标。浏览器演示走独立的 sql.js Worker。JSON 和 xlsx 仍由 `db_io::Registry::default()` 双向注册，通用导入导出尚未接入界面或 IPC。

### 第二十四轮四项（已进入主线）

四项功能提交的父提交均为 `cd12c84`。`git log --first-parent` 显示主线先纳入连接汇总，随后是 Session 8 文档提交 `bf6ffd3`，再依次合并 CSV、DDL 和分帧。已核对三个合并的父提交。四项共 13 个文件与各自功能提交一致。另两份根文档在本轮编辑前与 `bf6ffd3` 一致。驱动、桌面入口、格式注册表、依赖和样式表未变。

| 功能及并行说明 | 功能提交 → 主线合并 | 接入位置与边界 |
| --- | --- | --- |
| [连接汇总](docs/parallel/connection-summary.md) | `e53ab21` 直接进入主线 | `src/Sidebar.tsx` 接入 `src/connectionSummary.ts`，按种类统计全部连接，将关键词及种类匹配结果与四份清单分别取交集。「最近使用」按窗口内选择顺序排列。当前 `src/main.tsx` 未传 `passwordStatus`，网络连接列入「密码待确认」。 |
| [CSV 加固](docs/parallel/csv-hardening.md) | `dde9565` → `4dc70d2` | `crates/db-io/src/csv.rs` 新增 `Csv::with_field_limits`，独立限制解码字段和编码记录，细化错误位置，直接调用 `write_row` 也校验行宽。默认注册仍双向，`src/Grid.tsx` 下载 CSV 走前端原有逻辑。 |
| [建表 DDL 加固](docs/parallel/ddl-hardening.md) | `92de85b` → `c664648` | `crates/db-core/src/ddl.rs` 新增 `create_table_sql_with_unique_keys`，按指定列序生成匿名 `UNIQUE`，原入口传空键列表。收紧 PG 系系统列名校验，MySQL 系含 Ctrl+Z 的文本默认值改用十六进制。只生成 SQL 文本，未接入驱动、IPC 或 UI。 |
| [MCP 分帧加固](docs/parallel/frame-hardening.md) | `1e2e905` → `fe8f546` | `crates/db-mcp/src/rpc.rs` 的 `Server::serve` 调用 `frame.rs`。输入行最多 1 MiB，超限排空，只有完整且未超限的消息留在行缓冲区。消息解析及响应协议不变，独立进程仍用 `Disconnected`。 |

### 第二十三轮四项（已合入）

四个分支均从 `af16ed1` 分出。逐一核对合并双亲，`8fd6dbb..cd12c84` 仅含四份实现、四份测试和四份并行说明，12 个文件都与相应功能提交一致。驱动、桌面入口、依赖、样式和默认格式注册项没有改动。

| 功能及并行说明 | 功能提交 → 主线合并 | 接入位置与边界 |
| --- | --- | --- |
| [表结构导入导出](docs/parallel/structure-io.md) | `0d20be0` → `cd12c84` | `crates/db-io/src/structure.rs` 新增 `Structure::from_rows`、`import`、`export` 和 `keys()`。复用格式注册表，整表校验，保留八字段兼容性，按需追加默认值两字段。未接入驱动、IPC 或 UI，SQL 只交换元数据 INSERT。 |
| [SQL 显式别名修复](docs/parallel/sql-format-alias-fix.md) | `0ee79fe` → `863c863` | `src/Workspace.tsx` 已按需调用 `src/sqlFormat.ts`。识别 `AS` 后的别名时跳过其后的空白与连续注释，识别 `WINDOW` 等边界。Session 5 的两组 SQLite 列名变化已修复，范围限于显式别名。 |
| [MCP 工具校验](docs/parallel/mcp-tools-hardening.md) | `460d51e` → `2b8f70a` | `crates/db-mcp/src/tools.rs` 统一工具发现和调用的四个名称。刷新授权后依次检查通用参数、连接授权、驱动模式名或 SQL 策略，刷新 `executing` 审计成功才调用执行器。独立程序仍用 `Disconnected`，无连接、无授权。 |
| [连接注册表](docs/parallel/registry-hardening.md) | `c37c797` → `779bdf9` | `crates/db-core/src/registry.rs` 加强整份文件校验及密码变更失败时的恢复。新增 `update` 只改已有 ID。`src-tauri/src/main.rs` 共享 `Mutex<Registry>`，编辑和新增仍都调用 `save`，同 ID 原位替换，新 ID 追加。 |

### 第二十二轮四功能（已合入）

四个功能分支均从 `661c2f0` 分出。相对 `8f4dcc1`，合并只涉及四份 Rust 实现、四份集成测试与四份并行说明。默认注册表、驱动、IPC、前端和依赖均未改动。

| 功能及并行说明 | 功能提交 → 主线合并 | 已接入的位置与边界 |
| --- | --- | --- |
| [CSV](docs/parallel/csv-io.md) | `b543ace` → `e4aad9a` | `crates/db-io/src/csv.rs` 默认双向。表头和非 NULL 值加引号，裸空字段为 NULL，`""` 为空串。可用 `Csv::with_limits` 调整列数和编码后记录字节数。`Csv::spreadsheet()` 需另行注册为导出器。 |
| [JSON](docs/parallel/json-io.md) | `a1f83b3` → `9a727a8` | `crates/db-io/src/json.rs` 默认双向。导出按位置保留重名列，导入另支持扁平对象数组并按首行键序对齐。只把 `null` 映射为 NULL，数字与布尔保留原文，再导出为字符串。`Json::with_limits` 按解码后的 UTF-8 字节限制单值及累计文本。 |
| [SQL 脚本](docs/parallel/sql-io.md) | `1cda5d7` → `d4d6dc3` | `crates/db-io/src/sql.rs` 默认用 `Sql::Standard` 逐行导出 INSERT。导入默认返回 `Unsupported` 且不读输入。可显式注册 `Standard`、`Sqlite`、`Mysql` 或 `Postgres` 的导入器和同方言批量导出器。只解析同一目标和列序的 INSERT VALUES，不执行 SQL。 |
| [方言元数据](docs/parallel/dialect-meta.md) | `3a833c3` → `af16ed1` | `crates/db-core/src/dialect.rs` 为九种目标提供 `databases_query`、`tables_query`、`columns_query`、`indexes_query`。返回主语句、绑定值和可选的权限降级语句。当时驱动尚未接入目录接口，`Driver::page_sql` 已转调方言分页。 |

`crates/db-io/src/lib.rs` 的默认注册表双向支持 CSV、JSON、xlsx，SQL 和 XML 默认仅导出。启用标准 SQL 和 XML 导入分别调用 `registry.register_importer("sql", Sql::Standard)` 和 `registry.register_importer("xml", Xml)`。通用导入导出 UI 与 IPC 未接入。`src/Grid.tsx` 的 CSV 下载仅处理已加载结果或当前表页，NULL 与空串都会写成 `""`。

### 第二十一轮四功能（已合入）

| 功能及并行说明 | 功能提交 → 主线合并 | 已接入的位置与边界 |
| --- | --- | --- |
| [xlsx 导入](docs/parallel/xlsx-import.md) | `6f14aa5` → `c5f9b47` | `crates/db-io/src/lib.rs` 的默认注册表已双向注册 `Xlsx`。导入先缓存并校验单卷 ZIP32，要求所有条目均为 stored（方法 0）。任一条目为 deflate（方法 8），即使不参与工作表读取，也在首次回调前返回含 `deflate` 的 `Unsupported`。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-guard.md) | `8f897bf` → `6255dcd` | `crates/db-mcp/src/tools.rs` 处理 `run_query` 时，在参数和连接授权通过后调用 `sql::check`。按授权快照中的驱动和权限分类，拒绝时写审计并阻止执行。独立程序仍用 `Disconnected`，没有授权和真实驱动。应用内查询编辑器不走此检查。 |
| [连接树搜索](docs/parallel/conn-search.md) | `7d7706b` → `4ff4fc5` | `src/Sidebar.tsx` 调用 `connectionSearch.ts`，多词在同一路径上匹配连接名、主机、种类和已加载库表或视图，不触发加载。先按关键词统计匹配的连接数，再筛种类。支持按名称自然升降序排列，同名保持原顺序。九种检索标签中，六种国产库仅用合成数据验证，`Profile.driver` 仍只有三种。 |
| [XML 导入导出加固](docs/parallel/xml-io.md) | `1258433` → `661c2f0` | `crates/db-io/src/xml.rs` 保留默认位置导出。默认导入返回 `Unsupported` 且不消费输入。用 `registry.register_importer("xml", Xml)` 启用导入，用 `registry.register_exporter("xml", Xml::named())` 独立切换命名导出。两种布局共用导入器，也支持无表头的平面记录。 |

旧 [db-io 说明](docs/parallel/db-io.md) 和 [xlsx 导出说明](docs/parallel/xlsx-export.md) 早于第二十一轮的 xlsx、XML 导入实现和第二十二轮的 SQL 导入实现。

### 第二十轮四功能（已合入）

| 功能及并行说明 | 功能提交 → 主线合并 | 已接入的位置与边界 |
| --- | --- | --- |
| [xlsx 导出](docs/parallel/xlsx-export.md) | `1b68e3c` → `506df02` | `Xlsx` 逐行写出未压缩的单张 `Sheet1`，保留表头和 NULL 与空串的区别。第二十一轮新增的导入器可回读符合导入上限的工作簿。 |
| [建表 DDL](docs/parallel/ddl-gen.md) | `43aaf7f` → `2a73afc` | 仅 `crates/db-core/src/ddl.rs` 提供 `create_table_sql`，按九种数据库、四组方言生成单条 `CREATE TABLE` 文本。不执行 SQL，尚未接入驱动、IPC 或 UI。 |
| [列统计与整行复制](docs/parallel/grid-stats.md) | `4c369be` → `2852f69` | `src/Grid.tsx` 已接入 `gridStats.ts`。工具栏展示焦点列七项统计，页脚可复制焦点行 TSV 或 JSON。统计与 CSV 使用筛选、排序后的全部已加载查询结果或当前服务端表页，虚拟滚动不缩小统计范围。 |
| [SQL 格式化](docs/parallel/sql-format.md) | `f094813` → `1d338e0` | `src/Workspace.tsx` 的「格式化」按需加载 `sqlFormat.ts`，按 MySQL、PostgreSQL、SQLite 方言处理 CodeMirror 主选区，主选区为空时处理全文。可独立撤销，不运行查询、不写历史。 |

第二十三轮的 `db_io::structure::Structure` 能保存显式默认值。驱动返回的 `db_core::Structure` 仍缺少默认值和自增信息。生成 DDL 需调用方另行提供 `DdlColumn`、`DdlType` 及可选的 `DdlDefault`。普通索引语句由第二十七轮新增的接口生成。

### 此前的工作区整合（`66cf624`）

- 根 `Cargo.toml` 加入 `crates/db-io`、`crates/db-mcp`，保留 `src-tauri` 排除项和现有开发配置。移除两个子包的空 `[workspace]`、两份独立锁文件和 MCP 重复的 `[profile.dev]`。根锁从 202 条变为 204 条，逐条核对原记录未变。未引入外部依赖。
- db-mcp 用项目缓存首次整包编译即通过，未发现需要修改的生产代码。补强 `tests/stdio.rs` 的四工具发现与调用、消息 ID、空授权、SQL 拒绝顺序及 stdout 与 stderr 隔离检查。`src/tests.rs` 增加 128/129 字符、65,536/65,537 UTF-8 字节边界，核对注释和子查询里的 WHERE 不算外层过滤条件，拒绝分类与审计一致。
- db-io 复用原有标准库策略。db-mcp、db-io 的并行记录保留合并前的独立包验证，当前工作区状态以根 README 和本文件为准。

### Session 4 已核对的功能

此前的合并提交包括连接池 `e9103dd`、查询历史 `2b015d3`、元数据缓存 `1524b71` 和虚拟滚动 `8f2c020`。

- **连接池**：`crates/db-drivers/src/lib.rs` 的 `db_drivers::run` 已经借出和归还进程内会话。池键包含驱动、地址、端口、用户名、目标库、TLS 和进程内密码。默认每键最多 4 个、全局最多 16 个，空闲 5 分钟在下次借出时回收。常见传输错误会丢弃会话并只重连一次，普通 SQL 错误保留健康会话。SQLite 按文件路径复用，`:memory:` 仍被拒绝。该功能已接入驱动层，但没有真实主机验收。
- **查询历史筛选与排序**：`src/historyFilter.ts` 和 `src/ui.tsx` 已接入查询历史弹窗。当前窗口的最多 50 条记录可按 SQL 或连接名字面搜索、成功或失败筛选，并按最近执行、时分秒或耗时稳定排序。筛选计数基于完整窗口，点击记录会在原连接和数据库下新建标签，关闭弹窗后筛选和排序重置。
- **虚拟滚动网格**　`src/virtualGrid.ts` 和 `src/Grid.tsx` 已接入查询结果表格。筛选或排序后超过 200 行时，当前页只挂载可见窗口和占位行。复制与键盘导航按当前页定位，列统计与 CSV 导出覆盖筛选后的全部已加载查询结果。表数据每页最多 200 行，数据库总行数不会直接触发虚拟滚动。
- **元数据缓存**：`crates/db-core/src/meta_cache.rs` 已导出 `db_core::MetaCache`，提供按连接 ID、数据库、表和视图标志区分的有界 LRU、TTL、不可变快照和连接失效。它不保存配置、密码、会话、行数据或查询结果，尚未接入 `db-drivers`、Registry、IPC 或 UI。

### 已合入的方言层

- `crates/db-core/src/dialect.rs` 新增 `DatabaseKind`、`Protocol` 和 `Dialect`，九种数据库共用四组策略。MySQL 系含 OceanBase 的 MySQL 租户和 TiDB，PG 系含 KingbaseES、openGauss、GaussDB。DM 使用独立协议与 DM8 标准分页语法，SQLite 无端口。端口、模式和限制见 README。
- `crates/db-core/src/metadata.rs` 提供库、表、列、索引模板及参数次序。PG 系和 DM 要求模式或所有者，MySQL 系和 SQLite 要求先选库、表的 schema 为空。索引在 MySQL 系、DM、SQLite 按组成列返回，PG 系返回索引定义。各驱动仍需按原生字段解码，确认生成列和只读类型后再允许编辑。
- `crates/db-core/src/sql.rs` 让现有分页和更新语句使用方言引用规则。分页保留主键顺序与 64 位偏移，更新值继续绑定。新接口按单个标识符校验并双写引用符，旧 `Driver::quote`、`Driver::qualified` 保留只转义的签名。
- 方言层初次合入时已核对 `db-drivers` 的 run、dispatch 和三种 Session。run 穷举匹配三个 `Driver`，所以扩展的是 SQL 种类枚举 `DatabaseKind`。第二十九轮 PostgreSQL 开始复用部分方言目录查询，连接配置仍未将国产库自动映射为可用的网络驱动。

### v1 基础

- db-core、db-drivers 将配置 JSON 与密码存储分离，接口支持后续替换成系统钥匙串。后端根据最新结构生成参数化 UPDATE，支持复合主键和 NULL，检查受影响行数。
- src-tauri 管理配置目录、会话和 IPC。src 实现连接树、标签、CodeMirror 编辑器、数据和结构视图、查询历史筛选与排序、CSV 导出、分页、虚拟滚动网格、状态栏及主题。
- 浏览器通过 sql.js Worker 在内存中执行 SQL。scripts/browser-smoke.js 驱动生产预览、检查交互和保存截图。README 收录操作说明、构建步骤和已知边界。

## 三、验证与真实结果

### Session 30 第四十五轮验证

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,444 项通过、2 项忽略**。比第四十四轮的 1,397 项通过增加 47 项，与四个分支新增集成测试数之和一致。Session 30 未重跑 Cargo 工作区测试或全量浏览器回归。

**Session 30 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。离线 `npm run build` 退出码 0，`tsc --noEmit` 通过。Vite 7.3.8 转换 **1,796 个模块**，报告用时 **31.67 秒**。Vite 列出的 8 项产物及 `dist/mark.svg` 共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　各分支的 `db-io` 构建和定向测试均通过。整包均含 20 项单元测试和 11 项文档测试，集成测试已含定向结果。按各分支数字倒推，共同基线为 543 项（其中集成 512 项），整包结果不能相加。

| 分支 | 新增集成 | 该格式集成 | 全部集成 | 整包通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| CSV | 8 | 95 | 520 | 551 | 0 | 0 |
| JSON | 10 | 104 | 522 | 553 | 0 | 0 |
| XML | 12 | 105 | 524 | 555 | 0 | 0 |
| xlsx | 17 | 142 | 529 | 560 | 0 | 0 |

CSV、XML、xlsx 分支还通过了库和新增集成测试目标的 `-D warnings` 编译，XML 另通过无依赖文档警告检查。四个分支均缺少 rustfmt，未做自动格式检查。

### Session 30 第四十五轮边界核对（据四份并行说明）

- **CSV**　每个字节和 EOF 前连续两次 `Interrupted` 可重试，行回调和导出行源出错即停。空流或仅 BOM 在三项限额为零时仍为空表。裸数字末列 12 个切点区分正常 EOF、`UnexpectedEof` 与原始超限。U+009F 的第二字节分别触发总量、物理行和控制字符错误。另验 16,384 个重名列、长指数和电子表格前缀、13 字节短写与 12 处断管。
- **JSON**　限零行时也区分残缺 BOM 和原始超限。布尔值耗尽额度时区分 EOF、非法与合法续字节，`null` 不占文本额度。位置表保留同名 U+0085 列，对象中等价转义键在冒号前报重复。另验长指数跨块、含 NUL 转义的 8,192 字节输出块、少 1 字节时不写行间逗号、末尾缺结束符与 `BrokenPipe`。
- **XML**　只有注释仍缺根，追加 `<rows/>` 可读空表。换序属性行的 80 个切点区分截断、原始超限与底层错误。属性、正文和 CDATA 追加 U+10FFFF，文本额度少 1 至 4 字节时读完字符，保留定界符。属性列已满时保留多余键名，显式列数超限优先。两种布局均验 1,024 个重名列、NULL 与空串、浮点边界原文及合计 12 处 `WriteZero`。
- **xlsx**　未闭合 CDATA 中 16,383 个表情加 CRLF 规范化后恰为 32,767 个 UTF-16 代码单元，再加 TAB 则先报超长。另验代理项对跨块的 15 个切点、空缓存与 NULL、15/16 位有效数字、指数 ±307/±308、31 字节短写后的 ZIP 逐字节一致。16,383 列下交付 1,024 个空行后，下一行额度不足先于未知类型报错。限行可跳过后续行的非法布尔值。

**内存样本调用次数（分支记录）**　CSV 宽表的 `write` 从 118,784 次降至 22 次。JSON 的 6,144 个短标量样本中，`fill_buf` 从 84,452 次降至 26,192 次，1,024 个零列行的 `write` 从 2,051 次降至 1,028 次。XML 长注释、换序属性、正文与 CDATA 的 `fill_buf` 分别从 61,453、278,608、237,671 次降至 74、294、275 次。1,024 个重名列的 `write` 从各 8,966 次降至位置布局 9 次、命名布局 10 次。仅统计接口调用，未测系统调用或耗时。

**Session 30 文档检查**　核对 4 组功能提交及合并提交、分支测试增量、构建数字和未验收范围。变更行的 17 处本地链接、本轮 4 张表格的列数、行内代码与加粗标记、`git diff --check` 均通过。

仅用合成数据。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 29 第四十四轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,397 项通过、2 项忽略**。比上轮 1,348 项通过增加 **49 项**，与新增 13 项单元测试（6 + 6 + 1）和 36 项集成测试（6 + 5 + 15 + 10）一致。两项忽略分别需要独立 MySQL、PostgreSQL 实例。Session 29 未重跑 Cargo 工作区测试。

**Session 29 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。离线 `npm run build` 退出码 0，`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **19.59 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　三个驱动分支共用 229 项通过的基线。整包已含定向测试，核对工作区增量时只累加新增项。

| 分支 | 包 | 基线通过 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MySQL | `db-drivers` | 229 | 6 | 6 | 241 | 0 | 2 |
| PostgreSQL | `db-drivers` | 229 | 6 | 5 | 240 | 0 | 2 |
| SQLite | `db-drivers` | 229 | 1 | 15 | 245 | 0 | 2 |
| 方言策略 | `db-core` | 327 | 0 | 10 | 337 | 0 | 0 |

四个分支离线包构建均通过。MySQL 定向单元 54 项、新集成 6 项通过，PostgreSQL 分别为 47 项、5 项。SQLite 新集成 15 项通过，其中 2 项仅 Unix。`db-core` 整包含单元 12、集成 314、文档 11，方言集成 97 项中本轮新增 10 项。PostgreSQL、SQLite 和方言分支的库均通过 `-D warnings` 编译，方言分支还检查了新增集成目标及无依赖文档。各分支缺少 rustfmt，未做自动格式检查。

**方言分支内存假目录抽查（另计）**　用 Node.js 内置 SQLite 运行适配后的模板，**46 次查询、10 次对照通过**。PG 系 40 次查询、8 次对照，达梦 3 次查询、2 次对照，MySQL 系 3 次查询。PG 系替换类型转换、占位符和显示函数，达梦及 MySQL 系模拟当前用户或当前库。结果不计入 Cargo 测试，也不能据此确认目标服务器兼容性。

### Session 29 第四十四轮边界核对（历史结果，据四份并行说明）

- **MySQL**　用户名、配置库名和请求覆盖库名均检查非空口令后接 `@`、括号选项和成对引号键。冒号赋值要求键带引号。独立密码先验 8 MiB 再查 NUL。异常目录名使整次读取失败，查询别名及单元格另按各自规则检查。类型化 `YEAR` 只接受 0 和 1901–2155，零年显示为 `0000`。无符号浮点列拒绝负数，保留负零。新旧 `DECIMAL`、`JSON` 仅接受字节或 SQL NULL。第 1、1,001、1,002 行检查相同，另验末列 JSON 到限和第 1,000、1,001 行超限。1043、1071、1524、1819、1827、1873 仅显示固定提示及数值错误码。
- **PostgreSQL**　用户名和最终库名按原文限 63 字节。仅误贴检查还原一层 `%HH`，新增 `oauth_client_secret`，建连保留原文。密码只查 NUL。`42P02`、`42P08`、`42P18` 不触发重试。目录库表清单无参数，列和索引按模式、表绑定两个 `TEXT`。目录名限 63 字节，类型显示名和索引定义各限 8 MiB，二进制文本超长优先于编码错误。类型名末尾含方向控制符时仍保留原文，该列只读且不能用作更新定位键。
- **SQLite**　拒绝 U+206A 至 U+206F。识别 `file:` 和 `:memory:` 时忽略混入的 U+FEFF、U+200B、U+2060，普通文件名内部保留。主库写事务在 `COMMIT`、`END` 和每次 `RELEASE` 前复查，包括内层保存点。失败后仍能回滚或恢复文件后重试。纯读和仅写临时表的事务可提交。核对 STRICT 复合主键的 ANY 歧义、多行 UPSERT 解码失败时连同触发器一起回滚、UTF-16LE 库按 UTF-8 计长、含 NUL 的第二主键分量到限和超限。自动索引按 `seqno` 排列，空列名占位，分隔符计入 8 MiB。
- **方言策略**　PG 系按名称查列仅取 `relkind` 为 `r/p/v/m/f` 的对象，表清单不变。递归域用 `UNION` 去重，不沿数组元素传播非空约束。达梦主查询在索引所属信息外匹配表所有者和表名，备用查询也核对表名。缺少匹配列时保留索引。MySQL 系混合索引第二项保留 NULL 列名。另验数字列名 `1` 与 `01`、希腊词尾小写判重、引用符之间的不可见字符和控制字符，以及数值精度、小数位在 4,294,967,295 和 4,294,967,296 的解析与建表限制。

**Session 29 本地样本复算（另计）**　Node.js 内存样本核对四字节字符结尾的 63 字节与 8 MiB 文本、各多 1 字节及到限时尾部损坏的 UTF-8。含 NUL 和四字节字符的模拟键分别为 8,388,608 和 8,388,609 字节。两份文本从 UTF-16LE 到 UTF-8 的字节数分别为 5,592,406 → 8,388,609 和 8,388,610 → 4,194,305。第 3,221,225,473 页每页 4、500 行时，偏移分别为 12,884,901,888 和 1,610,612,736,000，低 32 位均为零。只复算样本，未调用驱动或执行 SQL。

**Session 29 文档检查**　核对 4 组功能提交与合并提交、分支测试分组及增量、构建数字和未验收范围。变更行中的 18 处本地链接、涉及的 7 张表格列数、标题、行内代码、加粗标记及 `git diff --check` 均通过。

仅用假数据，未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 28 第四十三轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,348 项通过、2 项忽略**。较上轮 1,303 项通过增加 **45 项**，与分支共新增 1 项分帧单元测试和 44 项集成测试（8 + 5 + 15 + 16）一致。Session 28 未重跑 Cargo 工作区测试。

**Session 28 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`，离线 `npm run build` 退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **31.48 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　三个 `db-mcp` 分支共用 220 项基线。各分支整包已含定向测试，计算工作区增量时只累加新增项。

| 分支 | 包 | 基线 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MCP 工具 | `db-mcp` | 220 | 0 | 8 | 228 | 0 | 0 |
| MCP 分帧 | `db-mcp` | 220 | 1 | 5 | 226 | 0 | 0 |
| MCP SQL 拦截 | `db-mcp` | 220 | 0 | 15 | 235 | 0 | 0 |
| 核心 SQL 文本处理 | `db-core` | 311 | 0 | 16 | 327 | 0 | 0 |

四个分支离线包构建均通过。工具分支有 63 项工具集成测试，分帧分支有 13 项分帧单元测试、40 项分帧集成测试，SQL 拦截分支有 93 项 SQL 集成测试。`db-core` 整包含单元 12、集成 304、文档 11。工具、SQL 拦截和核心 SQL 分支的库及新增集成测试目标均通过 `-D warnings` 编译，核心 SQL 另通过无依赖文档的警告检查。各分支缺少 rustfmt，未做自动格式检查。

**分支独立进程抽查（另计）**　工具分支向无授权的 `db-mcp` 输入 136 帧，得到 135 条响应、133 条审计，两个输出流均无假标记。分帧分支在收到恢复后的 `ping` 响应后才输入截断末帧并关闭 stdin。8 帧得到 7 条响应（2 成功、4 次解析错误、1 次超限），1 条通知静默，stderr 为空。两个进程退出码均为 0。

### Session 28 第四十三轮边界核对（历史结果，据四份并行说明）

- **MCP 工具**　四个工具名换用兼容等价的数学粗体字母均报 `-32602`、`unknown_tool`。15 组键名变体均未执行。128 个纯空格记 `invalid_value`，129 个优先记 `too_long`，换入可见文字后原样交付。末位分别为普通空格、不换行空格和窄不换行空格的三个 ID 独立授权，同一更新分别得到 `read_only`、成功、`unauthorized`。撤权后按默认权限重授仍拒写。11 个口令键各配 3 种不可见分隔符，共 33 组未向审计写入假口令，8 组相近名称保留原 ID。命中隐藏规则时仅置空审计中的 ID，授权前拒绝仍同时置空 ID 和权限。
- **MCP 分帧**　上限 1,048,576 字节，含行尾。同块内 CRLF 到限、追加 LF 超限、末帧以 CR 到限并正常 EOF，依次返回成功、`-32600`、成功。四字节字符的 3 个内部边界都能触发超限清空，帧尾不执行。数字 ID 在 `1e-` 处截断或通知含跨块非法 UTF-8 时，到限报 `-32700`，多 1 字节报 `-32600`。CRLF 之间连续两次 `Interrupted` 可重试，后续 `ping` 成功。孤立 CR 单独成末帧时报解析错误。
- **MCP SQL 拦截**　跨注释的多语句优先报 `multiple_statements`。查询拼接、写入型 CTE 或危险调用报 `unsupported_sql`。直接写入在只读权限下报 `read_only`，读写权限下缺目标、来源、游标名或过滤操作数报 `missing_where`，完整恒真分支或危险调用报 `unsupported_sql`。按字节比较单引号字符串，仅 MySQL 把 `||` 当逻辑或。新增 6 个大对象调用名，另保留 `LAST_INSERT_ID` 的参数检查。拒绝时零执行、一次拒绝审计，放行成功时执行一次，依次记录 `executing`、`ok`。65,536 字节样本覆盖 32,742 层括号后的非法拼接、32,745 层后的合法集合连接及两个各含 32,755 字节的字符串比较。
- **核心 SQL 文本处理**　PostgreSQL 的 `1e2$1`、`0xCA_FE$2`、`1_000$3` 各计一次，名称内的 `列1_0$2` 不计。`8_000$02列`、`$1_000`、`$1e2` 在两个接口均报编号后紧接标识符。美元标签允许 U+00A0、U+2028 和全角空格，不接受 U+0085。对 `SELECT $$; SELECT ?, '$2;?', $1, ?; SELECT $$, ?`，PostgreSQL、MySQL、SQLite 分别返回 1 段 0 参数、3 段 3 参数、3 段 6 参数。超过 1 MiB 的三组样本核对借用切片、分段与整份计数及固定错误，NUL 优先报错。

**Session 28 本地样本复算（另计）**　用 Node.js 和内存合成数据按 Unicode 16.0 核对 16 个非 ASCII 空格分隔符的 JSON 转义往返、128 与 129 个标量边界和 3 个不同末位空格的 ID。复算 CRLF 到限与多 1 字节、四字节字符的 3 处拆分，检查非法与合法 UTF-8 以及截断数字的 JSON 解析结果。两组字符串比较和两种括号深度的样本各占 65,536 字节。重复 262,144 组 `_123` 占 1,048,576 字节，重复 131,072 组 `::甲$乙` 占 1,179,648 字节，均未计其他词元。仅核对样本，未调用 Rust 接口或执行 SQL。

**Session 28 文档检查**　核对 4 组功能提交与合并提交、各分支整包通过数、工作区增量、四项加固的边界、构建数字和未验收范围。变更行中的 20 处本地链接、5 张表格的列数、标题、行内代码、加粗标记及 `git diff --check` 均通过。

本次仅用假数据，未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 27 第四十二轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,303 项通过、2 项忽略**。较上轮 1,257 项通过增加 **46 项**，与四个分支新增的集成测试数一致（9 + 10 + 12 + 15）。Session 27 未重跑 Cargo 工作区测试。

**Session 27 本地构建**　中断前的进程未留下可核实的退出码。恢复后使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`，离线 `npm run build` 退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **18.37 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　四个分支共用 `db-io` 原有的 497 项测试。各分支整包数均含单元 20 项、文档 11 项及表中全部集成测试。格式定向测试已计入整包。只累加新增项，避免重复计算基线。

| 分支 | 该格式原有集成 | 新增集成 | 该格式集成合计 | 全包集成 | 整包通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| CSV | 78 | 9 | 87 | 475 | 506 | 0 | 0 |
| JSON | 84 | 10 | 94 | 476 | 507 | 0 | 0 |
| XML | 81 | 12 | 93 | 478 | 509 | 0 | 0 |
| xlsx | 110 | 15 | 125 | 481 | 512 | 0 | 0 |

四个分支的 `cargo build -p db-io --offline --locked` 均通过。CSV、XML、xlsx 分支另通过库和新增集成测试目标的 `-D warnings` 编译，XML 还通过无依赖文档的警告检查。分支工具链缺少 rustfmt，未做自动格式检查。

### Session 27 第四十二轮边界核对（历史结果，据四份并行说明）

- **CSV 限额与转义**　重复 8,192 组混合字符的字段解码后 98,304 字节，含首列空串的记录占 114,693 字节。另一组样本中，末对双写引号占记录第 8,195 和 8,196 字节。字段限 6,144 字节时，记录限 8,195 先报记录超限，放宽到 8,196 则报字段超限。5 组限额各验 5 个切点，定位到物理行 2,051。U+0085 跨原始第 8,192 和 8,193 字节，普通导入保留，受限入口在两档总量下分别报原始超限和控制字符错误。重名列与长小数按位置回读，电子表格模式只给样本中的负值加单引号。
- **CSV 中断**　7 个截断点写入均返回 `WriteZero`。按正常 EOF 回读时，3 处 UTF-8 残缺、3 处引号未闭合，恰在双写引号中间截断时交付缩短的第二行。同一批位置由读取器返回 `UnexpectedEof` 时均原样传错，只交付首行。零容量下，无列空表导出成功，两个重名空列的表头写入失败，两份空输出回读均为零列零行。
- **JSON 截断与限额**　空流或仅有 BOM 和空白时缺少主体。只允许读 `[]` 的首字节时，`Some(0)` 留下右括号。U+10FFFF 的代理项对转义在 13 个切点区分正常 EOF、文件与物理行超限，读全 12 字节才报记录超限。U+10000 的 13 个切点各验 3 档额度，只有完整读入且限 1,367 字节时先报单值超限，其余 38 组原样返回 `UnexpectedEof`。另用 5 种缓冲大小核对 8 种错误或超限后缀。
- **JSON 键与值**　位置表保留重名列。两个等价键各占 3,072 字节，前值为 NULL。键总额少 1 字节先报记录超限，足额且闭引号读完才报重复，冒号未读。带 2,048 个指数前导零的裸数字与转义字符串解码后各 2,056 字节，额度少 1 字节时前者保留末位，后者读完末位转义。2,048 列第二行的 7 处写入中断均保留精确前缀，回读只交付首行。
- **XML 读取**　空流或仅有完整 BOM 时缺少根元素，BOM 只读到 1 或 2 字节时报截断。原始额度只够长前言时，整个 `<rows/>` 留在输入中。首次交付后逐一检查 168 个截断位置，分别核对正常 EOF、原始超限及读取器错误。长标签末字从“名”换成“同”时，首个不匹配字节为第三个 UTF-8 字节。属性、正文、CDATA 各测 8,192 组标点，单值额度少 1 字节时不读结束定界符。
- **XML 字符与预检**　补零引用解码出的 DEL、U+0085 和 U+10FFFF 合计 7 字节。零、代理码点及 U+FFFE 在分号处拒绝，超出 U+10FFFF 在首个越界数字处拒绝。两种布局均按列预检，首个放不下的字符若被 XML 禁用则先报字符错误。6 个重名列覆盖有符号 128 位两端及相邻越界值、无符号最大值和 65,537 位小数，末值 65,550 字节、整行 65,747 字节。少 1 字节时不写失败行。
- **xlsx 探测与缓存**　首次探测、跨块读取 `PK` 和 64 MiB 边界均重试 `Interrupted`。空输入或只有 `P`、`PK` 报 `InvalidData`。首块只有 `P` 时只消费该字节，不匹配的下一字节和归档首个超限字节均保留。数值与布尔缓存按解码片段校验，非法前缀先于后续实体或 CDATA 错误报出，在 `</v>` 检查完整性。8 个合法值覆盖 44 个切点，另验 4 个值的 28 个前缀。零长度为 NULL，仅含 XML 空白则无效。
- **xlsx 坐标与写入**　显式及推算行号一旦倒退或越界就拒绝。乱序 XFC、XFD 的同名表头按位置保留 `false` 和 `-.5`，后续重复占用 XFD 先于该格类型报错，`Some(1)` 可跳过后续行。缓存含填充恰好 32,767 个 UTF-16 代码单元时通过，多一个 TAB 或表情均拒绝。第二条数据行开始后 8,191、8,192、8,193 和 100,000 字节处中断时保留前缀，不取下一行，`finish` 无法补全文件。

**分支内存读写器实测**　下列读样本均用 4,096 字节缓冲。计数仅反映各自样本的接口调用次数，无法推算系统调用次数或耗时。

| 格式与样本 | `fill_buf` 次数（改动前 → 后） | `write` 次数（改动前 → 后） |
| --- | ---: | ---: |
| CSV 混合转义 | 49,184 → 48 | 32,783 → 30 |
| JSON 读取混合转义键值、写出 8,192 列宽表 | 237,595 → 846 | 57,349 → 16 |
| XML 无根长前言、补零引用、长重名标签 | 106,514 → 46、327,844 → 193、196,738 → 182 | — |
| xlsx 含 4,681 个字面量 `_x0001_` | — | 74,928 → 69 |

**Session 27 本地复算（另计）**　Node.js 用内存合成数据复算 CSV 混合字段与记录的 98,304 和 114,693 字节，确认两组 JSON 代理项对各占 12 个转义字节、解码后各 4 字节。XML 三个字符共 7 字节，数字末值及整行分别为 65,550 和 65,747 字节。xlsx 的 XFC、XFD 分别为第 16,383、16,384 列，4,681 个字面量共 32,767 个 UTF-16 代码单元，等长普通汉字占 98,301 个 UTF-8 字节，再加 TAB 或表情分别为 32,768 或 32,769 个代码单元。仅核对样本和计量单位，未调用 Rust 接口。

**Session 27 文档检查**　核对 4 组功能与合并提交、各分支整包数和新增测试数、工作区增量、8 组读写器调用次数、构建结果及未验收范围。变更行中的 15 处本地链接、5 张表格的列数、行内代码与加粗标记、各节标题及 `git diff --check` 均通过。

本次只用假数据，未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 26 第四十一轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,257 项通过、2 项忽略**。较上轮 1,205 项通过增加 **52 项**，对应 16 项单元测试（9 + 7）和 36 项集成测试（6 + 4 + 16 + 10）。Session 26 未重跑 Cargo 工作区测试。

**Session 26 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。中断前的进程无可核实的退出码。恢复后，npm 因用户和全局配置指向同一路径而在构建前退出。分开指定两个空配置路径后，离线 `npm run build` 退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **19.53 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　三条驱动分支共用 187 项通过的基线，忽略的是需要独立 MySQL 和 PostgreSQL 实例的两项测试。定向测试已计入各自整包，不能累加整包通过数或重复计算忽略项。

| 分支 | 包 | 基线通过 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MySQL | `db-drivers` | 187 | 9 | 6 | 202 | 0 | 2 |
| PostgreSQL | `db-drivers` | 187 | 7 | 4 | 198 | 0 | 2 |
| SQLite | `db-drivers` | 187 | 0 | 16 | 203 | 0 | 2 |
| 数据库方言 | `db-core` | 301 | 0 | 10 | 311 | 0 | 0 |

MySQL 修复前有 8 项单元和 5 项新集成测试失败，修复后定向 48 项单元、6 项新集成均通过。PostgreSQL 相关 68 项通过（41 单元、27 集成）。SQLite 集成 80 项通过，新增 16 项中有 4 项仅限 Unix。方言分支修复前首批 4 项目录断言失败，最终方言集成 87 项通过，整包含单元 12、集成 288、文档 11。

四个分支离线包构建均通过。PostgreSQL、SQLite 和方言分支的库编译均通过 `-D warnings`，方言分支另对新增集成测试目标及无依赖文档做了同等检查。分支工具链缺少 rustfmt，未做自动格式检查。

### Session 26 第四十一轮边界核对（历史结果，据四份并行说明）

- **MySQL**　主机和 IPv6 区域标识在 IDNA 转换前检查默认可忽略字符和格式字符。用户名判空、选项分隔处和键内的检查也覆盖新增字符。用户名和实际库名另拒绝 U+206A 至 U+206F。新增检查三种独立选项 `MYSQL_PWD`、`MYSQL_PASSWORD`、`MYSQL_ROOT_PASSWORD`，不读取环境变量。错误码 1129、1251、1364、1690、1698 和未知认证插件使用固定提示，隐藏插件名、SQLSTATE、正文和伪造的重试提示。
- **MySQL 目录与结果**　可空标志只认 `YES`、`NO`，异常表类别只读，单独的 `DEFAULT_GENERATED` 仍可编辑。索引的 `NON_UNIQUE` 须为一致的 0 或 1，`SEQ_IN_INDEX` 从 1 连续递增，结束的组再现则整次读取失败。按协议位宽及有无符号检查整数，区分日期、日期时间和时长，限制 NULL 类型和二进制列的取值。第 1、1,001、1,002 行均检出类型错误。另覆盖 8 MiB 末尾的多字节属性及格式字符和超长 1 字节的非法 UTF-8。
- **PostgreSQL**　主机、用户名、最终库名、类型显示名和四种密码键的检查覆盖新增 32 个格式字符。误贴检查包括拆开的协议分隔符、双连字符前缀及以 `@` 结尾且含非空口令的用户信息。SQLSTATE `08P01`、`53300`、`57P03` 均用本地提示。内存流验证错误隐藏和协议行为。固定库、表、列、索引查询在执行前分别检查 1、3、6、3 列及各列类型，指定 `TEXT` 时不接受 `NAME` 等替代类型。结构查询后、`BEGIN` 前拒绝含 NUL 或超长的新值和复合主键分量，下一次查询仍能读取原应答。类型名和索引定义覆盖 8,388,608 与 8,388,609 字节。第 1,001 行的十六进制 `bytea` 含前缀恰到上限只截断结果行，再加一个源字节则整次查询失败。
- **SQLite 文件与主键**　路径拒绝 U+2028、U+2029 和 12 个双向控制字符，保留普通从右向左书写的文字和零宽连接符、非连接符。Unix 以设备号和 inode 核对原路径与 SQLite 解析路径，覆盖原址换文件、符号链接改指、循环、指向目录及修复。只读硬链接恢复权限后原连接仍不能删除主库行，临时表可用 `DELETE RETURNING`。任一主键分量恰为 `inf` 或 `-inf` 均拒绝更新，含同名纯文本键。有限值、带末尾 NUL 的近似值和非主键列写入不受此限。非 ASCII 近似字母不按 ASCII 类型关键词识别。
- **SQLite 解码与长度**　临时库验证 UTF-16BE 下含 NUL、辅助平面字符的键值和重复、空别名。目录表名、列名、声明类型、索引名和定义要求合法 UTF-8 TEXT 且无 NUL，异常目录读取或更新失败后可回滚并复用连接。8 MiB 限额另覆盖零行查询列名、外层事务内的 `RETURNING` 别名、传入表名和完整建索引语句。目录文本和文本单元格先检查长度，超长且含 NUL 或非法尾字节时优先报长度错误。
- **方言目录**　PG 系库清单显式使用 `pg_catalog.has_database_privilege` 和 `pg_catalog.current_database`。MySQL 系在列主查询的左联接条件和索引备用查询中排除 `REFERENCED_TABLE_NAME` 非空的记录，保留只参与外键的列。达梦沿用原模板，即使所有者与表完全同名且含引号和占位符样式的字符，仍分别绑定和引用，备用列查询只覆盖当前用户。
- **方言分页与类型**　三种分页入口跨 32 位边界仍按复合主键排序。MySQL 系 64 个 `İ` 小写展开后与普通列重名会拒绝分页，少最后一个组合点时保留原名引用。全角符号原样保留，只双写当前方言的引号。达梦没有对应的语句扫描器。三种变长字符类型的显示保留原标签，长度超过建表上限但未超过 `u32` 时可映射为 `VarChar`，建表拒绝，超过 `u32` 后映射回退为 `Text`。首尾带制表符或换行类字符的数值标签显示为 `TEXT`，同名表或排序列被拒绝。U+00A0 和 U+3000 包围可见文字时保留。

**方言分支内存假目录抽查（另计）**　Node.js 内置 SQLite 执行 **58 次查询**（MySQL 系 6、PG 系 48、达梦 4），另做 6 次移除过滤条件的对照。MySQL 系主键序号为 `[2, 0, 1]`、索引 4 行，移除过滤后为 `[2, 1, 1]`、6 行。PG 系适配函数前缀、类型转换及参数语法，达梦模拟当前用户。以上均为分支记录，未在目标数据库执行，未计入 Cargo 测试数。

**Session 26 本地复算（另计）**　Node.js 按 Unicode 16.0 遍历 1,112,064 个标量值，默认可忽略字符 4,174 个，集合外的格式字符 32 个，并集 4,206 个。逐个对照 12 个双向控制字符，核对 64 个 `İ` 小写展开为 128 个字符，去掉最后一个组合点余 127 个。用多字节字符结尾的合成文本复算 8,388,608 和 8,388,609 字节。十六进制文本含 2 字节前缀时，4,194,303 个源字节恰好到限，再加一个源字节为 8,388,610 字节。每页 499 行，第 4,303,575 页及下一页偏移为 2,147,483,426 和 2,147,483,925，第 8,607,149 页及下一页为 4,294,966,852 和 4,294,967,351。仅复算样本和数值，未调用 Rust 接口或执行 SQL。

**Session 26 文档检查**　核对 4 组功能与合并提交、分支测试数与巡检增量、错误码、目录类型、构建数字和未验收范围。变更行涉及的 20 处本地链接、7 张表格的列数、行内代码及加粗标记和 `git diff --check` 均通过。

本次仅使用假数据，未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 25 第四十轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,205 项通过、2 项忽略**。较上轮 1,158 项通过增加 **47 项**，与四个分支新增的 1 项分帧单元测试和 46 项集成测试（`10 + 6 + 14 + 16`）一致。Session 25 未重跑 Cargo 工作区测试。

**Session 25 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 CARGO_BUILD_JOBS=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **31.19 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　各行均为独立分支的结果。三个 `db-mcp` 分支共用 189 项基线，定向测试已计入各自整包，不能累加整包通过数。

| 分支 | 包 | 基线 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MCP 工具 | `db-mcp` | 189 | 0 | 10 | 199 | 0 | 0 |
| MCP 分帧 | `db-mcp` | 189 | 1 | 6 | 196 | 0 | 0 |
| MCP SQL 拦截 | `db-mcp` | 189 | 0 | 14 | 203 | 0 | 0 |
| 核心 SQL 文本处理 | `db-core` | 285 | 0 | 16 | 301 | 0 | 0 |

各分支离线包构建均通过。工具分支共 55 项工具集成测试，分帧分支共 12 项分帧单元测试、35 项分帧集成测试，SQL 拦截分支共 78 项 SQL 集成测试。`db-core` 整包含单元 12、集成 278、文档 11。MCP 工具、MCP SQL 拦截和核心 SQL 分支的库及新增集成测试目标均通过 `-D warnings` 编译，核心 SQL 另通过无依赖文档的警告检查。分支工具链缺少 rustfmt，未做自动格式检查。

**分支独立进程抽查（另计）**　工具分支向无授权的 `db-mcp` 输入 228 帧，得到 227 条响应、192 条审计，两个输出流均无假标记。分帧分支保持 stdin 开启，收到超限响应后重试初始化。共 8 帧、7 条响应（2 成功、4 次解析错误、1 次超限），1 条通知静默，仅 1 条成功的 `list_connections` 审计。两个进程退出码均为 0。

### Session 25 第四十轮边界核对（历史结果，据四份并行说明）

- **MCP 工具**　128 个纯格式字符记 `invalid_value`，129 个优先记 `too_long`，127 个加 1 个可见字符原样交付。纯格式字符方法名报 `-32600`，混入格式字符的未知方法报 `-32601`，均无工具审计。改动工具名或多传变形键分别记 `unknown_tool`、`unexpected`。含 U+13430、含字面转义文本和去掉该字符的三个 ID 分别匹配只读、读写和未授权，目录不可用时撤权，恢复后不自动重授。10 组拼接的假 ID 未向审计写入假口令，另 6 组普通 ID 原样保留。授权后命中隐藏规则时仅将审计中的 `connection_id` 置空，授权前拒绝仍将 ID 和权限同时置空。
- **MCP 分帧**　上限 1,048,576 字节，含行尾。首次初始化的 CR 恰好到限，再加 LF 报 `-32600`，同块中的到限重试可成功。反斜杠处截断、四字节字符内部 3 处换行、正常 EOF 前的残缺 UTF-8 和键名中的非法序列均在到限时报 `-32700`，多 1 字节时报 `-32600`。帧尾完整请求不分派。错误响应刷新遇 `BrokenPipe` 时输入停在当前 LF 后。清空只将长度归零，保留容量且不擦除底层内存。
- **MCP SQL 拦截**　顶层结束分号后跨注释仍有词元或分号时优先报 `multiple_statements`。后续 CTE 写入和多余括号查询被拒绝。直接写入在只读权限下报 `read_only`，读写权限下赋值缺项、重复 `WHERE`、`NOT IN ()` 等报 `missing_where`，完整恒真分支或危险调用报 `unsupported_sql`。`NULL IS NULL` 命中，`NULL = NULL` 不按恒真处理。`LAST_INSERT_ID` 有参拒绝，无参或仅普通注释可读。65,536 字节样本覆盖超过 32,000 层括号和超过 16,000 项赋值。拒绝时零执行、一次拒绝审计，放行时执行一次，依次记录 `executing`、`ok`。
- **核心 SQL 文本处理**　SQLite 在新词元开头将 U+FEFF 与后续参数分开，参数后缀内的分号不切句，反斜杠不能转义右括号。PostgreSQL 的 `$1and`、`$002列`、`$1E'…'` 使两项接口返回“PostgreSQL 参数编号后不能紧接标识符”，`$1::text`、`$1$2` 和紧接美元引号仍逐个扫描。超过 1 MiB 的三组样本分别覆盖 PostgreSQL 的 1,048,576 个前导零、SQLite 参数后缀和 MySQL 的 `#` 注释，后两者各重复 131,072 组内容。成功时核对借用切片及分段与整份计数，出错时不交付部分结果，NUL 检查优先。

**Session 25 本地样本复算**　用 Node.js 的 Unicode 16.0 属性遍历 1,112,064 个标量值，默认可忽略字符 4,174 个，加上另外 32 个格式字符共 4,206 个。逐个核对新增字符的 128、129 个标量边界及 JSON 转义往返。复算四字节字符在 3 处拆分时到限和超限 1 字节的行长、CR 到限后追加 LF 的长度，以及反斜杠和残缺、非法 UTF-8 样本的字节数。另构造两份 65,536 字节样本（32,764 层括号、16,378 项赋值）和三份超过 1 MiB 的文本。仅核对合成样本，未调用 Rust 接口或执行 SQL，不计入 Cargo 测试数。

**Session 25 文档检查**　核对 4 组功能与合并提交、分支通过数与巡检增量、MCP 错误码、两份文档中的构建数字和未验收范围。变更涉及的 16 处本地链接、6 张表格的列数、行内代码及加粗标记和 `git diff --check` 均通过。

仅使用假数据，未跑全量浏览器回归。MCP 未接入真实驱动。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 24 第三十九轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,158 项通过、2 项忽略**。较上轮 1,112 项通过增加 46 项，与四个分支合计新增的 **46 项集成测试** 一致。本次未重跑 Cargo 工作区测试。

**Session 24 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 CARGO_BUILD_JOBS=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **45.00 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支单并发离线验证（据四份并行说明）**　各行均为独立分支的 `db-io` 结果。整包基线为 451 项，含单元 20、集成 420、文档 11。各分支整包已含本轮定向测试，不能把四行整包通过数相加。

| 分支 | 新增集成 | 该格式集成合计 | 整包通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSV | 9 | 78 | 460 | 0 | 0 |
| JSON | 11 | 84 | 462 | 0 | 0 |
| XML | 11 | 81 | 462 | 0 | 0 |
| xlsx | 15 | 110 | 466 | 0 | 0 |

四个分支的离线开发构建均通过。CSV、XML 和 xlsx 的库与新增测试目标均通过 `-D warnings` 编译，XML 另通过 `--no-deps` 文档警告检查。分支工具链缺少 `rustfmt`，未做自动格式检查。

### Session 24 第三十九轮边界核对（历史结果，据四份并行说明）

- **CSV**　限 3 列的表头 `"x","x","""雪","x"` 中，字段与记录分别限 1 和 11 字节时，第 12 字节同时超限，先报记录。记录限 12 字节时先报字段。字段限 4 字节时，记录限 15 字节会在第 16 字节的逗号处超限，限 16 字节才报第 4 列超限，列名未读。起始 `EF BB BE` 一次可见时，限 0 列不消费输入。若在 `EF BB` 后分块，零字节限额报错后底层从 `BE` 继续。另验 BOM 长度和原始额度各 0 至 3 字节、控制字符与字段限额的优先级、重名列和长数字原文。
- **JSON**　两个重名列的列名均由一个表情和 NUL 组成，各占 5 字节。若前两列已超出单值或记录限额，先报字节超限。四字节字符只允许读取前 1 至 3 字节时先报原始超限，读全后才可能报解码值超限。两种布局共验 96 组数字前缀，另验整数、小数、指数各 8,193 位。用 4,096 字节内存缓冲时，长键值样本调用 `fill_buf` 从 147,481 次降至 185 次，BOM 后仅有空白的样本从 61,444 次降至 20 次，跨块 CRLF 只计一次换行。调用次数不能换算为耗时或系统调用次数。
- **XML**　声明名称错位在赋值前报错，非法值在闭引号后报错。`named`、`true`、`false` 含字符引用时共验 66 个截断位置，区分真实 EOF、原始超限和底层 `UnexpectedEof`。宽度超限时保留名称后的空白，不扫描后续长属性。U+EFFFF 可作元素名首字符。U+F0000、U+10FFFF 和 U+0085 不能作为元素名或属性名首字符，前两者可作为数据值读入。两种布局均验证 12 个重名列的数字原文，末值 32,780 字节、整行 32,977 字节。长文本与命名标签单次写请求最多 8,192 字节。8 组第二行写入中断均保留已写前缀，不取下一行，回读残片只交付首行。
- **xlsx**　5 组带伪结束记录的 ZIP 注释均可正常回读，末尾截去 1 字节时均在回调前拒绝。在同一文本元素内核对代理对转义的 15 个切分位置，拒绝孤立代理项、转义的 29 个禁用 C0 字符及 U+FFFE、U+FFFF。解码后同名列按位置保留，重复坐标仍拒绝。富文本跨段累计，注音单独计数。4,681 个字面量 `_x0000_` 恰占 32,767 个 UTF-16 代码单元，再多 1 个代码单元即超限。含 15 位有效数字的长小数规范化指数为 ±307 时导出为数值，±308 时导出为内联文本。转义不能绕过数值、布尔和共享索引检查。

**Session 24 本地样本复算**　用 Node.js 在内存中核对 CSV 的字节位置及加前缀后的 65,537 字节字段和 131,079 字节表头、JSON 的 73,728 字节长键和 5 字节列名、XML 的 65,538 字节列名和 32,780 字节数字文本、xlsx 的代理对长度、字面量总长与 4 个 32,767 字符小数的规范化指数。仅复算合成样本，未调用 Rust 接口，未计入 Cargo 测试数。

**Session 24 文档检查**　核对 4 组功能与合并提交、各分支测试数、两份文档的巡检和本地构建数字以及未验收范围。14 处链接、4 张表格的列数、行内代码与加粗标记及 `git diff --check` 均通过。

分支只用内存合成数据。本次未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 23 第三十八轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,112 项通过、2 项忽略**。本次未重跑 Cargo 工作区测试。上轮记录为 905 项通过，两轮相差 207 项，四份说明只确认本轮新增 59 项，无法据此解释全部差额。

**Session 23 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 CARGO_BUILD_JOBS=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，报告用时 **1 分 14 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支离线验证（据四份并行说明）**　三项驱动测试共用同一基线。各行是独立分支的整包结果，已包含单独运行的定向测试，不能累加为主线结果。

| 分支 | 包 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| MySQL | `db-drivers` | 10 | 6 | 158 | 0 | 2 |
| PostgreSQL | `db-drivers` | 6 | 6 | 154 | 0 | 2 |
| SQLite | `db-drivers` | 0 | 17 | 159 | 0 | 2 |
| 方言层 | `db-core` | 0 | 14 | 285 | 0 | 0 |

四个分支共新增 **59 项测试**，含 16 项单元和 43 项集成。三个驱动分支均忽略需要独立实例的 MySQL 和 PostgreSQL 服务测试各 1 项。四个分支离线包构建均通过。PostgreSQL、SQLite 和方言分支的库均通过 `-D warnings` 编译，方言分支还通过新增集成目标和 `--no-deps` 文档的警告检查。分支工具链缺少 `rustfmt`，未做格式化检查。

### Session 23 第三十八轮边界核对（历史结果，据四份并行说明）

- **MySQL**　ASCII 主机和含冒号地址原文上限 254 字节，多字节域名在 IDNA 转换前限 1,016 字节。误贴检查覆盖逗号分隔和多因素选项。服务端消息不能伪造断连信号。返回值、别名、目录字段、含分隔符的索引定义和每个更新参数分别限长。二进制与非法 UTF-8 先验长度再生成摘要。第 1,001 行起仍查行宽、长度和类型化值。拒绝非有限浮点数，时长的小时分量不超过 23，总小时数不超过 838。异常类型信息不开放编辑。
- **PostgreSQL**　检查主机和 IPv6 作用域中的默认可忽略字符，用户名和最终库名另拒绝 U+206A 至 U+206F。四种独立密码键带 `--` 前缀或夹入默认可忽略字符仍被识别。内存协议测试覆盖错误帧脱敏。库、表、列、索引行分别要求 1、3、6、3 个字段。四类标志只接受单字节二进制 `BOOL` 的 0 或 1。普通查询仍走文本协议，别名可空、重复、超过 63 字节，最多 8 MiB。
- **SQLite**　17 项集成覆盖 Unix 路径与权限 4 项、亲和力与主键 4 项、Unicode 与截断 3 项、写入解码及事务 3 项、长字段 3 项。悬空链接不建库，池中可写连接确认不了普通文件时拒写。STRICT 表的 ANY 主键和恰好等于 BLOB 摘要的键不能定位更新。覆盖 UTF-16LE、连续 NUL 和非法 UTF-8。保留的 TEXT、更新值和每个主键分量分别限长，大 BLOB 仍显示摘要。第 1,001 行只判断截断。返回行的写入在保存点内解码，失败回滚本条并保留外层先前写入，另验延迟外键和会话复用。切换日志模式的 PRAGMA 除外。
- **方言层**　PG 系备用查询排除临时表，MySQL 系主查询及备用查询均限制当前库和表类别，达梦核对所有者关联与列精度。五种类别标签首尾允许水平空白，拒绝八种换行或分隔形式。三个分页入口均拒绝排序列与普通列同名，普通列彼此重名仍可浏览。用倒序排列的 257 个合成主键成员、每页 499 行核对末两页，另验引用符旁的反斜杠和原名绑定。名称与类型判空增加 32 个格式字符。建表上限分别为达梦 `NUMBER(38,38)`、MySQL 系 `DECIMAL(65,30)`、PG 系及 SQLite `NUMERIC(1000,1000)`。精度或小数位再加一时，原标签仍可显示，显式转换后建表校验拒绝。

**Session 23 文档检查**　核对 4 组功能与合并提交、分支测试数、两份文档的巡检和构建数字。13 处新增链接、5 张新增表格的列数、行内代码标记及 `git diff --check` 均通过。

**Session 23 文档复算**　用 Node.js 的 Unicode 16.0 属性遍历 1,112,064 个标量值，默认可忽略字符 4,174 个，与格式字符的并集 4,206 个，与两份分支报告一致。另核对 63 与 64、253 与 254、1,016 字节样本，含 NUL 的 8,388,608 与 8,388,609 字节文本，`İ` 小写展开、八种分隔形式及每页 499 行的末两页偏移 2,143,188,679,207 和 2,143,188,679,706。只复算合成样本，未调用 Rust 接口，未计入 Cargo 测试数。

分支仅用假数据、内存协议样本和临时 SQLite 文件。方言测试未在服务器执行所生成的 SQL。本次未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 22 第三十七轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **905 项通过、2 项忽略**。比第三十六轮记录的 1,005 项通过少 100 项。四份并行说明只给出各分支整包结果，无法据此解释差异。Session 22 未重跑 Cargo 工作区测试，保留两轮原始数字。

**Session 22 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 CARGO_BUILD_JOBS=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **58.60 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，共 **9 个文件**，均非空，合计 **1,603,916 字节**。

**分支离线验证（据四份并行说明）**　下表各行独立，三个 `db-mcp` 分支共享同一基线。新增定向测试已包含在各分支整包结果内。

| 分支 | 包 | 基线 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MCP 工具 | `db-mcp` | 157 | 0 | 10 | 167 | 0 | 0 |
| MCP 分帧 | `db-mcp` | 157 | 1 | 6 | 164 | 0 | 0 |
| MCP SQL 拦截 | `db-mcp` | 157 | 0 | 15 | 172 | 0 | 0 |
| 核心 SQL 文本处理 | `db-core` | 255 | 0 | 16 | 271 | 0 | 0 |

四个分支共新增 **48 项测试**，其中 1 项单元测试、47 项集成测试（`10 + 6 + 15 + 16 = 47`）。各分支离线包构建、库和新增集成测试目标的 `-D warnings` 编译均通过。`db-core` 另通过无依赖文档的警告检查。下列 Unicode 对照和独立进程检查另计。

**Session 22 文档核对**　核对了 4 组功能与合并提交、各分支测试数、两份文档的构建数字和巡检口径。变更涉及的 18 处本地链接、6 张表格的列数、行内代码标记及 `git diff --check` 均通过。另用 Node.js 复算合成样本的 128 与 129 个标量边界、补充平面字符的 JSON 往返、5 种帧尾长度、65,536 字节的整数等式和 65,537 个片段的文本长度与数量。仅核对文档样本，未调用 Rust 接口，不计入 Cargo 测试数。

### Session 22 第三十七轮边界核对（据四份并行说明）

- **MCP 工具**　127 个变体选择符加 1 个可见字符可通过，128 个全为默认可忽略字符时无效，再加 1 个可见字符优先报 `too_long`。空名方法返回 `-32600`，非法名称参数在查授权前返回 `-32602`，PostgreSQL 空串模式名仍在授权后记 `missing`。不同选择符的 ID 分别匹配授权。执行前审计在一对代理项之间持续写失败时无执行、无响应，可能留下残缺末行。分支比对 1,112,064 个 Unicode 标量值，命中 4,174 个，差异 0。独立进程输入 20,875 帧，收到 20,874 条响应、16,697 条审计。
- **MCP 分帧**　1 MiB 含行尾。1,048,575 字节的请求补右花括号后正常 EOF 可成功，再加 LF 超限。非法 UTF-8 恰好到限报 `-32700`，多 1 字节报 `-32600`。超限排空遇 `Interrupted` 重试，至 LF 或正常 EOF 只拒绝一次。同块下一帧可读。首块即有 1,048,577 字节的样本中，空行缓冲容量保持 0。`UnexpectedEof` 透传，既不交付末帧也不补报超限。独立进程输入 10 帧，9 条响应中 3 条成功、4 条解析错误、2 条超限，1 条通知静默，仅 1 条清单审计。
- **MCP SQL 拦截**　顶层结束分号后跨过普通注释仍有词元或分号时优先报 `multiple_statements`。直接写入在只读授权下报 `read_only`。读写授权下，外层过滤错位或分支缺操作数报 `missing_where`，简单恒真分支、独立查询拼接和危险调用报 `unsupported_sql`。分支覆盖左右两种嵌套方向、超过 9,300 层的 `OR` 和恰好 65,536 字节的长整数等式。拒绝只审计一次、零执行。读写下 `WHERE 2 > 1` 仍可进入假执行器。
- **核心 SQL 文本处理**　只去掉整份输入开头的一个 BOM，保留各段代码前的其余 BOM。`SELECT ?0, ?12, ?, ??` 在 MySQL 计 3 次、SQLite 计 5 次。SQLite 独立连续冒号按对处理。长样本分别覆盖 MySQL 的 131,072 组转义、SQLite 的 1 MiB 连续冒号、PostgreSQL 的 65,537 个非空借用片段和 65,537 次计数。尾部未闭合时两个接口均拒绝整份输入。计数只看出现次数，不推断绑定槽位或语法有效性。

仅用内存假执行器、无连接的独立程序和合成 SQL，未在数据库上执行 SQL。本轮未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 21 第三十六轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **1,005 项通过、2 项忽略**。Session 21 未重跑 Cargo 工作区测试。

**Session 21 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **57.99 秒**。Vite 列出 8 项产物，另有 `dist/mark.svg`。核对 `dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。

**分支离线验证（据四份并行说明）**　各分支的 `db-io` 基线相同，均为 20 项单元、371 项集成、11 项文档测试，共 402 项。下表各行是同一基线上的独立结果，新增的定向测试已计入对应分支整包。

| 分支 | 该格式原有集成 | 新增集成 | 该格式合计 | 分支整包通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| CSV | 58 | 11 | 69 | 413 | 0 | 0 |
| JSON | 61 | 12 | 73 | 414 | 0 | 0 |
| XML | 60 | 10 | 70 | 412 | 0 | 0 |
| xlsx | 79 | 16 | 95 | 418 | 0 | 0 |

四个分支共新增 **49 项集成测试**（`11 + 12 + 10 + 16 = 49`）。据此推算合入后的 `db-io` 为 `402 + 49 = 451` 项。工作区通过数从上轮的 956 增至 1,005，与巡检一致。

四个分支的离线开发构建和库编译 `-D warnings` 均通过。CSV、XML、xlsx 分支另对新增测试目标做了同样的警告检查，JSON、XML 分支另通过无依赖文档构建的警告检查。

**Session 21 文档核对**　按 Git 摘要核对了 4 组功能提交与合并提交，检查了分支增量、工作区合计和两份文档的构建数字。对照并行说明核对 30 处格式细节和 20 处交接样本，另用合成数据复算 CSV 宽行、JSON 字符串、XML 长列名和 xlsx 的长度边界。变更行中的 15 处本地链接、4 张表格的列数、行内代码标记及 `git diff --check` 均通过。这些文档检查不计入 Cargo 测试数。

### Session 21 第三十六轮边界核对（历史结果，据四份并行说明）

- **CSV**　逗号和包围引号只计记录字节，双写引号到第二个才计字段字节，保护前缀占字段和记录各 1 字节。同一字节触发两个限额时先报记录超限。16,384 列空串与 NULL 交替时，字段限 0、记录限 32,767 字节恰好通过。少 1 字节时，物理行检查保留末尾逗号，CSV 记录检查消费它。13 字节末字段覆盖 14 个截断位置，尾逗号后 EOF 表示 NULL。电子表格模式识别小型标点，保留前导字符，已有单引号不叠加。分支另核对 Unicode 16.0 的 1,112,064 个标量值，4,174 个匹配默认可忽略属性，差异 0，未计入 Cargo 测试数。
- **JSON**　两种布局逐字节截断，首次 EOF 后追加的字节保持未读，读取器主动报错仍透传。`columns` 或 `rows` 后多出转义时在起始引号报错，直接到 EOF 则报截断。重复键按解码结果判断，代理对不能用转义出的反斜杠拼接。指数含 4,096 个前导零仍保留原文。记录额度耗尽后 NULL 和空串仍可读，嵌套值仍报错。列名和值每次请求写入最多 8,192 字节，分支的 262,176 字节转义样本从 163,852 次写入降至 45 次。写入器返回零时保留前缀并报 `WriteZero`，不取下一行。
- **XML**　首次 EOF 后不再读取，完整文档正常结束，截断报 `InvalidData`。重复声明属性读完名称即拒绝，已有三个属性时不读第四个名称。重复的 `format`、`null` 不读第二个名称。原始 CR 归一后占 1 字节，超限或 NULL 禁止正文时不读后续 LF。单值和记录同时超限时先报剩余额度较少者，持平先报单值。实体、长 CDATA 与四字节字符组合覆盖单名 65,542 字节、表头 65,544 字节恰好到限。另验混合换行的 167 个分块位置和两种导出布局的 140 个写入截断位置，仅已闭合的行可交付。
- **xlsx**　未使用的条目也检查两处 DOS 日期和时间，目录条目不得携带数据。覆盖含伪结束记录的 22 字节注释和末条 65 字节中央目录记录的逐字节截断，均在首次回调前拒绝。共享字符串索引按解码片段累计，前导零与首尾空白计长。索引与四类缓存各验 32,767 个 UTF-16 代码单元到限通过、多 1 个拒绝。共享公式必须带组号 `si`，其他公式禁止带组号。只读本格缓存，不跨格验证。14 组公式缓存覆盖 15 与 16 位有效数字、规范化指数 ±307 与 ±308、2⁵³ 及相邻整数。限行 `Some(1)` 可跳过后续错误，检查整个工作表需传 `None`。

四个分支只用内存合成数据。本轮未做全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 20 第三十五轮验证（历史结果）

**主线巡检（已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **956 项通过、2 项忽略**。

**Session 20 本地构建**　使用 Node.js 22.14.0、npm 10.9.2 和项目已有依赖运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **25.50 秒**。Vite 列出 8 项产物，另有 `dist/mark.svg`。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。

**Session 20 本地测试**　使用项目 `.local/cargo` 缓存，设置 `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true`。两次运行 `cargo test --workspace --offline --locked` 的退出码均为 0。按单次运行汇总，含文档测试，共 **956 项通过、0 失败、2 忽略**。两项忽略均为外部服务测试，MySQL 和 PostgreSQL 各 1 项。

| 工作区包 | 单元 | 集成通过 | 文档 | 通过合计 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `db-core` | 12 | 232 | 11 | 255 | 0 |
| `db-drivers` | 63 | 79 | 0 | 142 | 2 |
| `db-io` | 20 | 371 | 11 | 402 | 0 |
| `db-mcp` | 36 | 121 | 0 | 157 | 0 |
| **合计** | **131** | **803** | **22** | **956** | **2** |

**分支离线验证（据四份并行说明）**　各分支整包测试均为 0 失败，离线构建均通过。三个驱动分支共用 102 项通过的基线，定向测试均已计入整包。下表只用新增数核对主线增量。

| 分支 | 包 | 基线通过 | 新增单元 | 新增集成 | 整包通过 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| MySQL | `db-drivers` | 102 | 6 | 5 | 113 | 2 |
| PostgreSQL | `db-drivers` | 102 | 8 | 5 | 115 | 2 |
| SQLite | `db-drivers` | 102 | 0 | 16 | 118 | 2 |
| 国产数据库方言 | `db-core` | 244 | 0 | 11 | 255 | 0 |

共新增 **51 项测试**，含 14 项单元测试和 37 项集成测试，与主线通过数从 905 增至 956 一致。MySQL 修正后的 5 项复验没有额外计数。PostgreSQL 和 SQLite 分支的库编译另通过 `-D warnings` 检查，方言分支的库、新增集成测试目标和无依赖文档也通过该检查。

**文档核对**　对照 Git 摘要检查了四个功能提交、合并顺序及 MySQL 后续修正。两份文档的构建数字、测试分项与合计一致。变更行中的 19 处本地链接、6 张改动表格的列数、行内代码标记和 `git diff --check` 均通过。

### Session 20 第三十五轮边界核对（历史结果）

- **MySQL**　主机和 IPv6 区域标识在 IDNA 转换前共用检查。用户名和实际库名拦截独立的 `password`、`pwd` 赋值，保留可见名称中的连接符和组合字符。排序规则编号 63 的枚举、集合显示字节数。内存样本覆盖超过 65,535 字节的文本、残缺 UTF-8、零日期、跨天负时长和微秒精度。普通查询的日期时间文本不重新解析。
- **PostgreSQL**　域名段、去掉末尾单点的域名及完整主机输入分别限 63、253、254 个 UTF-8 字节。全数字或十六进制段组成的地址仅接受标准点分十进制 IPv4。用户名和最终库名的误贴检查可能误拒形似凭据的名称。SQLSTATE `22021`、`22P05`、`22P03` 映射为本地编码或二进制格式提示。单值恰好 8 MiB 通过，多 1 字节或含 NUL 时报错。第 1,001 行起仍检查 UTF-8、NUL 和长度。限额不覆盖整行、整个结果集或接收缓冲。协议测试使用内存流，目录 SQL 只核对语句与绑定。
- **SQLite**　拒绝 `file:` URI，保留普通文件名中的百分号和井号。只读空文件和损坏文件都保持原字节，恢复权限并关闭 `query_only` 也不能让原只读连接写主库。核对 BLOB 摘要与同名文本主键、STRICT 表 ANY 列及类型错误回滚。SQL 和表名含 NUL 时整次拒绝，绑定值中则保留。覆盖跨 1 MiB 的四字节字符、NUL 之后的非法 UTF-8 和超限 `zeroblob` 失败后无写入且连接可复用。
- **国产数据库方言**　九种目标均核对目录主语句及可用的备用语句。PG 系表清单保留 `pgXtoast`。分页拒绝主键缺号、重号、异常大序号和重复排序列，无法识别末尾缺失的主键成员。紧凑分页覆盖有符号和无符号 32 位偏移边界。方言分支另以 Node 比对 Unicode 16.0 的 1,112,064 个标量值，4,174 个匹配默认可忽略属性，差异 0，未计入 Cargo 总数。

本轮只用假数据和临时 SQLite 文件，方言分支未在目标库执行生成的 SQL。未做全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

### Session 19 第三十四轮验证（历史结果）

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **905 项通过、2 项忽略**。Session 19 未重跑 Cargo 工作区或分支测试。

**Session 19 本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和项目已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 CARGO_BUILD_JOBS=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **40.21 秒**。核对 Vite 列出的 8 项产物及 `dist/mark.svg`，`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。

**文档核对**　按 Git 摘要和四份并行说明逐项核对链接、基线、提交顺序和测试增量。检查名称字符集、帧长度、SQL 限额、错误码、引用与参数示例，以及两份文档的构建数字和未验收项。变更表格的列数、行内代码标记和 `git diff --check` 均通过。

**分支离线验证（据四份并行说明）**　四个分支的包构建均通过，库与新增集成测试目标另通过 `-D warnings` 编译。下表为各分支独立运行的结果，新增测试已计入整包。

| 分支 | 包 | 基线通过 | 新增单元 | 新增集成 | 整包通过 | 失败 | 忽略 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MCP 工具 | `db-mcp` | 125 | 0 | 11 | 136 | 0 | 0 |
| MCP 分帧 | `db-mcp` | 125 | 2 | 6 | 133 | 0 | 0 |
| MCP SQL 拦截 | `db-mcp` | 125 | 0 | 13 | 138 | 0 | 0 |
| 核心 SQL | `db-core` | 228 | 0 | 16 | 244 | 0 | 0 |

三个 MCP 分支共用 125 项基线。分帧单元测试从 8 项增至 10 项，只新增 2 项。四个分支合计新增 46 项集成测试、2 项单元测试，共 **48 项**，与主线通过数从 857 增至 905 一致。`db-core` 的无依赖文档生成也通过 `-D warnings` 检查。四个分支均缺少 rustfmt，未做自动格式检查。`db-core` 分支也未运行 Clippy。

**分支独立进程抽查（另计）**　工具分支向空授权的 `db-mcp` 输入 13 帧，得到 12 条响应、9 条审计，两个输出流均未出现假凭据标记。分帧分支输入 9 帧，得到 8 条响应（2 成功、4 条 `-32700`、2 条 `-32600`），1 条通知静默，stderr 为 0 字节。两次进程退出码均为 0。

### Session 19 第三十四轮边界核对（历史结果，据四份并行说明）

- **MCP 工具**　名称先查 128 个 Unicode 标量上限。仅含空白和指定 17 个不可见字符的组合无效，U+2028、U+2029 在任何位置都拒绝。非法方法名返回 `-32600`，合法未知方法返回 `-32601`，未知工具返回 `-32602` 并记 `unknown_tool`。JSON 解码后精确匹配，32 层嵌套值不能代替标量。对恰好 65,536 字节的 INSERT、UPDATE、DELETE，三个仅连接符有别的 ID 分别得到未授权、只读拒绝和一次读写执行。用过期快照重新授权失败后，原读写连接被移除，另一只读连接仍可用。错配响应统一报 `-32603`。执行后最终审计写出 64 字节即中断的样本没有响应，末行可能残缺，执行器未重试。
- **MCP 分帧**　一次读到整个超长头时，原本为空的行缓冲容量保持 0，恰好 512 KiB 后遇到 EOF 时容量仍为 524,288 字节。这只衡量行缓冲容量，分块到达时仍需保留未判定超限的前缀。异常长度头、CRLF 空白行、截断的代理项或越界 UTF-8 在 1,048,576 字节时报 `-32700`，多 1 字节报 `-32600`，ID 均为 `null`。粘包时排空止于首个 LF。到限的初始化确认通知静默生效，超限通知不会推进握手，后续 `tools/list` 返回 `-32002`。
- **MCP SQL 拦截**　空查询分支、用 `t.union` 连接查询、只读查询中命中危险调用均为 `unsupported_sql`。直接写入后违规拼接同层 `SELECT` 时，只读返回 `read_only`，读写返回 `unsupported_sql`。顶层结束分号后仍有词元或分号时，`multiple_statements` 优先。51 个原有名称加 47 个新增名称，逐名区分调用、普通列、别名和带后缀的名称。恰好 65,536 字节时，全空白记 `invalid_value`，已授权的纯注释记 `unsupported_sql`。超限优先记 `too_long`。到限样本还覆盖超过 3,100 个 `UNION ALL` 和超过 32,000 层括号。
- **核心 SQL**　PostgreSQL 转义字符串跨含 CR 或 LF 的空白续接，可夹行注释，块注释或单独的 Unicode 行分隔符不延续转义。美元标签与 SQLite 命名参数保留非 ASCII 空格。SQLite 的 `?NNN` 每次出现计一次，命名参数后缀内的控制字符全部拒绝。覆盖 0–7 个连续引用符、1–8 个反斜杠及超过 1 MiB 的长输入，含 256 个近似闭合符的美元字符串和 65,539 次占位符的 SQLite 样本。切片借用原文，分段计数之和与整体一致。末尾未闭合或含 NUL 时，两项接口均拒绝整份输入。

分支只用假数据，MCP 使用内存假执行器或无授权的独立程序，核心 SQL 只核对文本，未执行 SQL。本次未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

### Session 18 第三十三轮验证（历史结果）

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **857 项通过、2 项忽略**。Session 18 未重跑 Cargo 工作区或分支测试。

**Session 18 本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和项目已有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`，离线运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **43.04 秒**。按文件大小核对 Vite 列出的 8 项及 `dist/mark.svg`，`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。

**文档核对**　按 Git 摘要检查四份并行说明的链接、共同基线、功能提交和主线合并顺序。复算各分支的新增测试数、CSV 长字段和 JSON 双限额示例的字节数。两份文档的测试统计、未验收项、表格列数和新增行的行内代码标记检查通过。`git diff --check` 通过。

**分支离线结果（据四份并行说明）**　四个分支的 `db-io` 开发构建均通过。以下为修复后的测试数，格式集成测试包含本轮新增项，整包结果包含该格式的集成测试。

| 分支 | 新增集成 | 该格式集成通过 | `db-io` 整包通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSV | 11 | 58 | 364 | 0 | 0 |
| JSON | 8 | 61 | 361 | 0 | 0 |
| xlsx | 20 | 79 | 373 | 0 | 0 |
| XML | 10 | 60 | 363 | 0 | 0 |

四个分支共用 `db-io` 的 353 项基线，整包通过数不能相加。仅合计新增集成测试，11 + 8 + 20 + 10 = **49 项**，与主线通过数从 808 增至 857 一致。JSON、xlsx、XML 分支通过库的 `-D warnings` 检查，xlsx 和 XML 另查了新增测试目标，JSON 和 XML 另查了文档生成。四份记录均注明缺少 rustfmt，未做自动格式检查。

### Session 18 第三十三轮边界核对（历史记录）

- **CSV**　空文件和仅 BOM 返回零列零行，残缺 BOM 报表头第 1 字段编码错误。首次 EOF 后不再读取，底层 `UnexpectedEof` 透传。引号错误或超限时，已确定非法的 UTF-8 前缀优先报错。限额内仍可补全时先报超限。CSV 层消费首个超限字节，通用文本入口的原始字节限制会保留它。前缀处理后重名的两列可按原序回读。首列为 NULL，次列含 32,768 个双引号和一个四字节字符时，解码字段占 32,772 字节、编码记录占 65,543 字节。任一限额少 1 字节时，导入不交付该行，导出不写该行。
- **JSON**　首个成员名以 `r` 或 `\u0072` 开头时指向起始引号，意外分隔符优先于列数或行宽错误且未被消费。双向按剩余额度较少者报错，持平时单值优先。残缺 UTF-8 或未完代理对仍报截断。空输入在 `Some(0)` 下也要求主体，合法零行位置表可保留两个空列名。两个 65,536 字节重名列分别计费，长对象键以代理对转义重复时仍定位到第二次出现处，冒号未读。
- **xlsx**　空文件、空 XML 与合法空 `sheetData` 分别处理。检查四处 `extLst` 的位置和次数、富文本次序、XML 全名匹配，每段注音单独限 32,767 个 UTF-16 代码单元。直接写行允许跳号，重复或倒退会使 `finish` 也失败。写缓冲不足报 `WriteZero`，残片不能回读。扩展内 64 层和 128 个属性、ZIP 4,096 条目、共享字符串 1,048,576 项均覆盖恰好到限与超限。重复列名也计入 64 MiB 引用复制上限。归档本身另限 64 MiB，恰好到限仍须通过 ZIP 解析。
- **XML**　13 种非法 UTF-8 前缀覆盖正文、属性、CDATA、尾注释和名称等位置。可补全的前缀区分真实 EOF、底层读取故障与原始字节超限。即使 `Some(0)` 也要求根元素。两种布局的 DEL/C1 十进制引用均可经受限入口回读。解码额度耗尽时读到 `&` 即停。尚有额度时，含 65,536 个前导零的引用读完分号才按解码长度判断，原始上限若在分号前用尽则保留分号。显式重名列按序保留，重复属性在读值前即被拒绝。

分支验证仅用合成数据。限行会跳过后续内容，完整校验须传 `None`。已交付的行和已写出的字节不会自动回滚。本轮未跑全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

### Session 17 第三十二轮验证（历史结果）

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过。`cargo test --workspace` **808 项通过、2 项忽略**，忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。本次文档整合未重跑 Cargo 工作区或各分支测试。

**Session 17 本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和项目现有依赖，设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`，运行 `npm run build`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，Vite 报告用时 **1 分 19 秒**。按文件大小核对 `dist`，**9 个文件**均非空，共 **1,603,916 字节**。

**文档核对**　四份并行说明的链接、共同基线、功能提交和合并顺序均已核对。按说明逐项复算新增测试数，并与前后两轮工作区通过数的差值对照。两份文档的验证数字、未验收项、驱动与方言边界说明、表格列数及新增行的行内代码标记检查通过。`git diff --check` 通过。

**分支离线结果（据四份并行说明）**　下表均为修复后结果。四个分支的离线构建和库的 `-D warnings` 检查均通过。

| 分支 | 统计范围 | 通过 | 失败 | 忽略 | 其中新增 |
| --- | --- | ---: | ---: | ---: | --- |
| MySQL | `db-drivers` 整包 | 79 | 0 | 2 | 12 项单元、5 项集成 |
| PostgreSQL | PG 定向，单元 20 项、两组集成各 6 项 | 32 | 0 | 0 | 10 项单元、6 项集成 |
| SQLite | `db-drivers` 整包 | 69 | 0 | 2 | 7 项集成 |
| 国产方言 | `db-core` 整包 | 228 | 0 | 0 | 10 项集成、2 项文档 |

仅合计新增项，四个分支分别新增 17、16、7、12 项，共 **52 项**，与主线通过数从 756 增至 808 一致。分支测试范围有重叠，不能累加各行通过数或忽略数。方言分支的 52 项定向测试含此前的 19 和 23 项及本轮的 10 项集成，已计入 228 项。

### Session 17 第三十二轮边界核对（历史记录）

- **MySQL**　用户名含控制字符或 `://`、密码含 NUL、实际库名含路径分隔符时在本地拒绝。目录名称受限，空、重复、超长查询别名仍可保留。零行保留列头，截断后仍检查行宽。区分空二进制、空文本和 NULL。排序规则编号 63 下仍保留数字、时间和 JSON 的文本协议值。外部错误原文不回显，也不作为断连信号。
- **PostgreSQL**　检查名称字节数、空白与零宽字符、误贴连接信息。绑定文本含 NUL 时提前失败。覆盖 `bytea[]`、直接域、身份列、负主键序号和跨模式同名表。空目录可生成分页 SQL，不能授权编辑。缺少行描述或行宽不符时报错，末组零列零行清除旧结果和截断状态。内存流验证 SQLSTATE 提示与错误脱敏。
- **SQLite**　用临时文件检查空格和 Unicode 路径、换池键重开、零字节空库及内存标识拒绝后不创建文件。动态值按存储类型读取，声明类型按亲和力判断 BLOB 只读范围，保留 `INT`、`TEXT` 优先规则。非法 UTF-8 TEXT 返回固定错误，原始错误不泄露路径、SQL 或参数。
- **国产方言**　显示标签可去首尾 Unicode 空白并忽略 ASCII 大小写，未知标签使用显式备用值。对象名按原名引用与绑定，空白、五种零宽字符和 12 个方向控制符组成的空名被拒绝。可选分页覆盖 DM8、MySQL 系、PG 系和 SQLite 的首页与后续页，沿用每页 1–500 行、最大偏移 2,147,483,647,000 和主键排序规则。

本轮只用假数据，未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、真实 Excel 和 LibreOffice 均未验收。

### Session 16 第三十一轮验证（历史结果）

**工作区巡检**　使用项目 `.local/cargo` 离线缓存，设置 `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1`，运行 `cargo test --workspace --offline --locked`。工作区共 **756 项通过、0 失败、2 忽略**，忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。没有连接服务端。

**前端构建**　使用 Node.js 22.14.0、npm 10.9.2 和项目内 Node 路径运行 `npm run build`。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **37.67 秒**，退出码 0。`dist` 共有 **9 个文件**且全部非空，总计 **1,603,916 字节**，`index.html` 的 **4** 个本地 `src`/`href` 引用均存在。

**分支离线结果（据并行说明）**　四个分支均为 0 失败。`mcp-tools-hardening` 整包 106 项、`mcp-frame-hardening2` 整包 104 项、`mcp-sql-hardening` 整包 107 项、`core-sql-hardening2` 整包 216 项均为 0 忽略。这些分支共用 `1d54ca9` 基线，不能相加为工作区数字。定向新增测试分别为 10、7、11、18 项，均已计入各自整包。

**文档与边界核对**　四份说明的提交、接口、拒绝码、审计顺序和限额均与主线 Git 摘要一致。分帧仍按实际行字节计数，`Content-Length` 不触发长度模式。工具审计失败只暴露固定文本，执行前刷新失败阻止执行。SQL 拦截新增危险函数、集合运算和空查询体检查，词法分析仍不求值。核心 SQL 切分和参数计数不处理存储程序、`DELIMITER` 或 `COPY` 数据段。

本轮只用假数据。未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

### Session 15 第三十轮验证

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过，`cargo test --workspace` **708 项通过、2 项忽略**。MySQL、PostgreSQL 外部服务测试各忽略 1 项。本次文档整合未重跑 Cargo 工作区、分支测试或全量浏览器回归。

**Session 15 本地构建**　使用 Node.js 22.14.0、npm 10.9.2、已有依赖及 npm 离线模式，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。首次启动将 npm 的用户和全局配置同时指向 `/dev/null`，npm 因路径重复退出，未进入构建。改为项目内独立临时目录 `$out` 下两个不同的空路径后，运行 `npm run build -- --configLoader runner --outDir "$out/vite"`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **36.10 秒**。

**产物检查**　9 个文件均非空，共 1,603,916 字节。HTML 引用的图标、两份 JS 和 CSS 均存在，另确认演示 Worker 文件存在，`sql-wasm` 模块通过 Node 的 `WebAssembly.validate`。临时目录已清理，未覆盖共享 `dist`。

**文档复核**　两份文档的 99 处本地链接均有目标，48 张表格列数一致，9 个代码块均闭合，6 段 Bash 示例通过 `bash -n`。`git diff --check` 通过。核对了四次合并的双亲与文件清单、分支测试增量、两份文档的构建数字和未验收范围，另复算 CSV 字节数、JSON 控制字符数和 XML 截断前缀数。以上检查不计入 Cargo 测试数。

**分支离线测试（据四份并行说明）**　各分支的 `db-io` 整包基线均为 300 项通过。下表定向结果已计入各自整包，整包均为 0 失败、0 忽略。只累计增量，共新增 52 项集成和 1 项文档测试，13 + 11 + 11 + 18 = 53，与两轮主线巡检增量 708 − 655 一致。

| 分支 | 格式集成通过 | 新增测试 | 分支整包通过 |
| --- | ---: | --- | ---: |
| CSV | 35 + 12 = 47 | 12 项集成、1 项文档 | 313 |
| JSON | 42 + 11 = 53 | 11 项集成 | 311 |
| XML | 39 + 11 = 50 | 11 项集成 | 311 |
| xlsx | 41 + 18 = 59 | 18 项集成 | 318 |

四份记录均报告离线开发构建和库编译 `-D warnings` 通过。CSV、XML、xlsx 另报告新增测试目标通过 `-D warnings`，CSV、JSON、XML 另报告无依赖文档构建通过警告检查。各分支工具链未装 rustfmt，未做自动格式检查。

### Session 15 第三十轮边界核对（据四份分支记录）

- **CSV 导入**　普通导入在限额内消费 `C0`、`C1`、`F5` 至 `FF` 后立即报错，UTF-16/32 BOM 可早于后续引号报错。若此前已有坏序列，仍定位首个坏字节所在行。合法 UTF-8 中的控制字符由可选文本入口限制。单字节缓冲下，空输入或仅 BOM 为零列，BOM 后单个 CRLF 或 `""` 为一个空名列。引号内 U+FEFF 和换行保留。跨行样本第 3 条数据始于物理行 6，缺列和多列分别指向字段 3 和 4，`Some(2)` 停在该记录前。
- **CSV 导出**　旧实现复现 3 项前缀遗漏和 2 项编码错误被遮蔽。电子表格模式跳过开头空白、控制字符及指定不可见字符，检查半角和全角的等号、加号、减号和 @。单引号加在整段原文前，负数也受影响，回读后再次导出不重复添加。含 21,843 个 U+200B 的样本加前缀后字段为 65,536 字节，前置一列 NULL 后记录为 65,540 字节。恰好到限可往返，任一限额少 1 字节都不写失败行。表头超限时零输出且不取数据行。
- **JSON 编码与定位**　首批 4 项在旧实现均失败。U+007F 至 U+009F 共 33 个字符转义后可经受限入口回读，原始字节限额仍计转义开销。普通导入对 `E0 9F`、`ED A0`、`F0 8F`、`F4 90` 定位序列首字节。无法配对的代理项前缀立即报错，仍可补全时截断指向下一应读字节。另验 16 组合法代理对。两种布局在完整行后缺 `]` 只报物理位置，已读逗号才另报下一逻辑行号。
- **JSON 行与值**　单元格遇到容器起始符即拒绝。重复键按解码后的内容比较，值为 NULL 仍占键，报错指向重复键开头，冒号未读。两种布局各验 14 个原生数字，含 2⁵³ 附近、64 位边界、2¹²⁸ 和极端指数，再导出为字符串仍保留原文。缺键、空串、文本 `"null"` 与 NULL 分开。两个空行或空对象计两行零列，到限时保留分隔符，全读时第三行新增字段报错。
- **XML 语法**　旧实现首批 5 项有 3 项失败。外部或嵌套实体声明读到 `<!D` 时仅消费 `<!`。未知实体前缀和超过 U+10FFFF 的编号立即拒绝，可补全的编号在分号处检查。相邻 CDATA 可拼出字面 `]]>`。空名按位置保留，空元素与 `null="false"` 表示空串，`null="true"` 可含空 CDATA。无表头行混用属性与子元素在 `<` 停止。拒绝命名空间及名称中的冒号，保留表头文本中的冒号和普通列名 `xmlns_note`。
- **XML 截断**　必需字节缺失返回 `InvalidData` 和 `unexpected end of XML`，可继续解析时透传读取器的 `UnexpectedEof`。分支用单字节缓冲和 Expat 2.6.1 独立核对属性、子元素、命名布局三份样本。双方均接受 3 份完整文档，拒绝全部 131 + 124 + 168 = 423 个不完整前缀，各截断点的已闭合行数一致。独立核对不计入 Cargo 项数。
- **xlsx 归档与索引**　旧实现首批 7 项均失败，后续另复现工作表根下公式被跳过。首次回调前检查未使用条目、两处最低解压版本、条目名 NUL、标志位 11 下名称和注释的 UTF-8，以及描述符截断和目录多余字节。共享字符串索引仅允许 ASCII 数字及首尾 XML 空白，按实际 `si` 数量检查。覆盖虚高计数、末项、等于表长、`usize::MAX` 和百位整数。末行公式缓存索引越界时，全读报错，`Some(1)` 跳过该行。
- **xlsx 行、日期和公式**　表头位于第 7 行的样本跳至第 1,048,574 行，保留显式空行，跳号不补行。缺列和空日期缓存为 NULL，内联、字符串缓存和共享字符串的空串仍为空串。两种 `date1904` 设置各验 16 个序列值，含 59、60、61，均保留缓存原文。共享、数组和数据表公式只读各自缓存，不计算或传播。拒绝根下直属的 `f` 和单元格 `extLst` 后的公式、缓存或第二个扩展列表。公式正文按解码片段累计，与缓存独立计长，32,767 个 UTF-16 代码单元可读，32,768 即使无缓存也拒绝。导出第二行数据超限时只写至第一行数据末尾。

### Session 14 第二十九轮验证（历史结果）

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过，`cargo test --workspace` **655 项通过、2 项忽略**。默认忽略 MySQL 和 PostgreSQL 外部服务测试各 1 项。本次文档整合未重跑 Cargo 工作区或分支测试。

**本次本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，启用 npm 离线模式，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。用项目内的独立临时目录 `$out` 接收产物，在项目根目录运行 `npm run build -- --configLoader runner --outDir "$out/vite"`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **30.23 秒**。9 个文件均非空，共 1,603,916 字节。HTML 引用的图标、两份 JS 和 CSS 均存在，另确认演示 Worker 文件存在，`sql-wasm` 模块通过 Node 的 `WebAssembly.validate`。已清理临时目录，未覆盖共享 `dist`。

**本次文档复核**　两份文档的 90 处本地链接均有目标，45 张表格列数一致，9 个代码块均闭合，6 段 Bash 示例通过 `bash -n`。`git diff --check` 通过。核对四次合并的双亲与文件清单、各分支通过数增量、九种方言的标识、建议端口和引用符，以及两份文档的构建数字与验收范围。以上检查不计入 Cargo 测试数。

**分支离线测试（据四份并行说明）**　两条驱动分支共用第二十八轮的 30 项通过基线，两条核心库分支共用 179 项通过基线。按通过数之差计算，16 + 16 + 9 + 9 = 50，与两轮主线巡检的增量（655 − 605）一致。各定向测试已计入所在分支的整包结果。

| 分支 | 整包通过 / 忽略 | 相对基线增加 | 分项记录 |
| --- | ---: | ---: | --- |
| MySQL | `db-drivers` 46 / 2 | 16 | 巡检记录为单元 17、`mysql_hardening` 5、SQLite 集成 13 + 11。46 为这四组之和。 |
| PostgreSQL | `db-drivers` 46 / 2 | 16 | 单元 16（新增 10）、`postgres_hardening` 6、SQLite 集成 13 + 11。离线构建和库编译 `-D warnings` 通过。 |
| 数据库方言 | `db-core` 188 / 0 | 9 | 新增 9 项集成测试。`dialects` 19 和 `dialect_hardening` 23 共 42 项。并行说明中的 Rust 示例另验 1 项通过，未计入整包。 |
| 元数据缓存 | `db-core` 188 / 0 | 9 | 新增 2 项单元和 7 项集成测试。缓存相关共 40 项，含单元 5、集成 33、文档 2。 |

两条 `db-core` 分支均报告离线构建通过，库、对应集成测试目标和无依赖文档均通过 `-D warnings` 检查。MySQL 说明只记录了巡检整包测试。本次未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS、原生桌面及 IPC 闭环均未验收。

### Session 14 第二十九轮边界核对（历史记录）

- **MySQL**　建连前拒绝夹带连接串、端口后缀、控制字符、逗号分隔的多主机和非法 IPv4，同时校验用户名和数据库标识符。连接超时为零或超上限时拒绝，说明未给出具体上限。驱动和服务端错误不回显外部原文或假密码。覆盖 Unicode、含反引号的名称、复合主键分页及 UPDATE 引用和绑定顺序。
- **PostgreSQL 建连**　按请求、配置、`postgres` 的顺序选库。主机沿用单地址规则，合法 IPv6 外层方括号只在传给驱动时去除。端口为 1–65535，用户名、密码和库名分别传入 `Config`，拒绝 NUL。单套接字与整个异步建连期限均为 8 秒，后者含解析、多地址尝试、TLS 和认证，不含等池、同步初始化或 SQL 执行。已启动的阻塞解析可能继续。只有驱动报告连接关闭才判为断连，`57014` 不因错误文本触发重放。
- **PostgreSQL 目录和结果**　过滤模板库、禁止连接或无 CONNECT 权限的库。模式前缀按字面量排除 `pg_toast`，保留 `pgXtoast`。模式和表名各限 63 个 UTF-8 字节，列和索引查询依次绑定两个原名。目录空集不降级，解码失败报错。多语句只留最后一组。有行描述时零行保留列名，零列也不报告影响行数。无行描述时可报告影响 0 行。第 1,001 行标记截断，继续读完消息。集成测试只向 `run` 传入建连前就会被拒绝的输入。
- **数据库方言**　旧实现的 3 项测试在仅含 U+200B 的引用、目录和建表入口均失败，修复后通过。拒绝由空白与 U+200B 至 U+200D、U+2060、U+FEFF 单独或混合组成的必填名称，夹在其他文字中时保留并计长。区分无筛选 `None` 与空名 `Some("")`、受检名称与绑定值。另覆盖 1 MiB 未知种类标识、纯引用符达限与超限、九种目标的保留字和乱序复合主键、无主键首页及偏移 4,294,967,296。仅核对接口、SQL 文本和绑定值。
- **缓存计时**　旧实现跨过累计时间上限后应留 2 项却清空，禁用存储后使连接失效仍读时钟。两项修复后均通过。累计溢出时先清除到期项，再以最早存活项为时间原点，保留剩余寿命、LRU、待回填与统计。64 位 Linux 用回拨和四段正向计时抵达 `Duration::MAX`，相差 1 ns 写入的三个键依次过期。零容量或零 TTL 时跳过时钟，读取仍计未命中。失效返回 0 仍撤销同连接回调。
- **缓存键与并发**　覆盖满容量同键替换、旧回调拒绝、LRU 淘汰、空串与空格、同名表与视图，以及组合重音的编码差异。容量为 1 时两个线程每轮先准备同键，再竞争发布。64 轮共成功发布 64 次、读取命中 128 次、未命中 0 次。该结果只验证并发行为，未测实际命中率或延迟。

### Session 12 第二十八轮验证（历史结果）

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过，`cargo test --workspace` **605 项通过、2 项忽略**。本次文档整合未重跑 Cargo 工作区或分支测试。

**本次本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和现有依赖，启用 npm 离线模式，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。在项目内用独立临时目录 `$out` 运行 `npm run build -- --configLoader runner --outDir "$out/vite"`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **50.49 秒**。9 个文件均非空，共 1,603,916 字节。HTML 引用的图标、两份 JS 和 CSS 均存在，另确认 Worker 和 Wasm 文件。已清理临时目录，未覆盖共享 `dist`。

**本次文档复核**　两份文档的 82 处本地链接均有目标，42 张表格列数一致，9 个代码块均闭合，6 段 Bash 示例通过 `bash -n`。`git diff --check` 通过。依据 Git 摘要核对四次合并的双亲与文件清单，按分支记录重算各组测试数，并核对更新绑定与分页偏移、连接驱动标识与密码恢复、结构字段顺序与四种默认值记录、SQLite 主库限定与权限变化。以上为文档检查。

本次未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面及 IPC 闭环均未验收。

**分支离线验证（据四份并行说明）**　四个分支均构建通过，库均通过 `-D warnings` 编译。整包均为 0 失败。下表新增项都已计入各自整包，两个 `db-core` 分支共用 151 项基线。新增 15 + 13 + 15 + 11 = 54 项，与前后两次巡检通过数之差（605 − 551）一致。

| 分支 | 分支整包通过 / 忽略 | 新增集成测试 | 修复前后的定向结果 |
| --- | ---: | --- | --- |
| 核心 SQL | `db-core` 166 / 0 | `core_sql_hardening` 15 项 | 新增的 4 项主键序号和列名冲突测试在旧实现上均失败，修复后新增 15 项全过。 |
| 连接注册表 | `db-core` 164 / 0 | `registry_hardening` 13 项 | 原有注册表 16 项通过。首批新增 6 项中 4 项失败，修复后新增 13 项全过。 |
| 单表结构 | `db-io` 300 / 0 | `structure_hardening` 15 项 | 首批新增 5 项在旧实现均失败。修复后原有 24 项与新增 15 项共 39 项通过。 |
| SQLite 驱动 | `db-drivers` 30 / 2 | `sqlite_hardening` 11 项 | 修复前新增测试 9 项通过、2 项失败，修复后 11 项全过。整包忽略 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |

### Session 12 第二十八轮边界核对（历史记录）

- **核心 SQL**　MySQL 按 Unicode 小写、SQLite 按 ASCII 小写、PostgreSQL 按原文查重列名，请求中的列名和键名仍须精确匹配。覆盖主键缺号、重号、异常大序号、缺键、多键、错键、只读键和 NULL。新值在前，主键值按序号绑定，十列复合键核对 PostgreSQL 的 `$1` 至 `$11`。九种方言核对引用和最大页 SQL，覆盖偏移 0、4,294,967,294、4,294,967,296、2,147,483,647,000。仅检查 SQL 文本与绑定值。连续序号不能发现末尾缺失的键，仍需重读结构并在事务内检查行数。
- **连接注册表**　覆盖解码后 ID 重复、重复已知键、中文截断、孤立代理码、尾随内容和修复后重开。连接对象的 `password` 键去首尾空白、忽略 ASCII 大小写后识别，值为 `null` 也拒绝。六个国产数据库标识不能写入 `driver`。网络端口限 1–65535 的 JSON 整数，拒绝字符串、布尔、浮点和指数形式。覆盖 IPv4 前导零、IPv6 作用域及夹带端口。用临时假文件和内存假存储检查四次临时文件快照、创建失败、存储改值后报错、最终替换失败和恢复失败。恢复失败只阻止解析受影响的 ID，成功重设或清空密码后解除。
- **单表结构**　逐位置增删表头字段，逐项替换必填和保留单元格。解码后列名、索引名 256 字节通过、257 字节拒绝。类型名中的转义 NUL 被拒绝，整表指定文本恰好 16 MiB 通过，多 1 字节拒绝。覆盖首次与重复记录定位、导入器忽略回调错误和结构预检失败零写出。单字节读取下，CSV、JSON、xlsx、两种 XML 布局和四种 SQL 方言共 9 组结构相等，重新导出的字节一致。SQL 仅在内存编解码。
- **SQLite 驱动**　使用独立临时文件和假数据。覆盖建库与路径恢复、特殊名称、主表替换为大小写不同的同名视图、临时对象遮蔽、`WITHOUT ROWID` 复合键三页及空第四页、错误更新回滚、NULL 与空串。首次只读打开、入池后撤销权限、`PRAGMA query_only` 均能读取，表格更新、手写 UPDATE 和 DELETE RETURNING 均失败且数据不变。入池后转只读也会拦截可能写入临时库的语句，权限恢复后原可写连接可继续写。首次只读打开仍可创建临时表。分支另用 Node 内存 SQLite 抽查视图和名称，未计入 Cargo 数字。

SQLite 的两层入口仍须区分。`db_drivers::run` 要求 `Table.schema` 留空，驱动校验后才限定 `main`。直接调用 `Driver::Sqlite.update_sql` 时空模式会生成未限定表名，若要更新主表须显式传入 `main`。手写 SQL 沿用 SQLite 自身的名称解析规则。

### Session 12 第二十七轮验证（历史结果）

**本次本地复验**　Node.js 22.14.0、npm 10.9.2，复用已有依赖，启用 npm 离线模式，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。在项目内创建独立临时目录 `$out`，运行 `npm run build -- --configLoader runner --outDir "$out/vite"`，构建退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **37.97 秒**。9 个文件均非空，共 1,603,916 字节。HTML 引用的图标、两份 JS 和 CSS 均存在，另确认 Worker 和 Wasm 文件。

首次命令因清理方式被沙箱拦截，未启动构建。改用独立临时目录后，构建和产物检查均通过。随后 Python 自动清理因 `_rmtree` 不接受 `onexc` 参数而使外层命令退出码为 1。已单独复核产物数和字节数，清理该临时目录并确认移除，未覆盖共享 `dist`。本次未运行全量浏览器回归，国产数据库实机、真实主机、真实数据库、原生桌面及 IPC 闭环均未验收。

**本次文档复核**　两份文档的 73 处本地链接均有目标，36 张表格列数一致，9 个代码块均闭合，6 段 Bash 示例通过 `bash -n`。按 Git 摘要与四份说明核对合并双亲、分支分项合计、四组索引模式限定、元数据 13 个字段、文本限额参数和 RPC 校验顺序及 6 个错误码。按示例重算 CSV 字节数，读入 18 字节，最长物理行 6 字节，末尾 NUL 留在这 18 字节之外。`git diff --check` 通过。以上为文档检查，未重跑分支测试。

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过，`cargo test --workspace` **551 项通过、2 项忽略**。Session 12 未重跑 Cargo 工作区测试。

**分支离线验证（据四份并行说明）**　四个分支均构建通过，整包测试均为 0 失败、0 忽略。两份 `db-core` 报告共享 125 项基线。各行新增项已计入对应整包，不能把整包数字相加。四个分支分别新增 14、12、21、13 项，合计 60 项，与前后两轮巡检通过数之差一致。

| 分支 | 基线 → 分支整包通过 | 其中的定向结果 |
| --- | ---: | --- |
| 建表与索引 | `db-core` 125 → 139 | DDL 50 项，含集成 18 + 28 和文档 4。本轮新增集成 12、文档 2。 |
| 元数据模型 | `db-core` 125 → 137 | 新增 `metadata_hardening` 集成 12 项。 |
| 文本输入 | `db-io` 264 → 285 | 新增 `input_hardening` 集成 20 项、API 文档 1 项。 |
| MCP JSON-RPC | `db-mcp` 83 → 96 | 新增 `rpc_hardening` 集成 13 项。 |

### Session 12 第二十七轮边界核对（历史记录）

- **建表与索引**　九个目标核对 SQL 文本与错误路径。普通索引按输入顺序生成，最后一项失败也不返回部分 SQL。跨主键、唯一键、普通索引拒绝相同列序，允许换序。覆盖 SQLite 自增主键、索引保留名、原名到限与超限、引号及反斜杠。未知类型或参数无法解析时回退 `Text`，解析成功后仍校验长度和精度。未执行 SQL。
- **元数据模型**　四种类型的 13 个字段逐一缺失或传 `null` 均失败。直接读 JSON 时拒绝重复的已知字段，忽略额外字段。嵌套项损坏时整份读取失败。重名列、只读标志、索引定义和顺序往返保留。4,096 个“界”（12,288 字节）的名称能原样往返，受检方言入口仍拒绝超长名称。读取快照不授予编辑权限。
- **文本输入**　覆盖逐字节分块、双起始 BOM、相似前缀、2 至 4 字节字符截断、原始控制字符、零额度、前瞻与读取和回调错误。总量含 BOM 和换行，物理行不计结束符，逻辑行另计。无末尾换行的 1 MiB 单行恰好通过，第 1,048,577 个行内字节超限且未消费。另跑说明中的 CSV 示例 1 项通过，限行后末尾 NUL 未读，未计入整包。
- **MCP JSON-RPC**　方法名按解码后 127／128／129 个 Unicode 标量值核对。非法名称先报 `-32600`，合法未知名称在参数有效时返回 `-32601`。非法 `params` 或 `_meta` 先于握手状态检查，带 ID 返回 `-32602`，通知静默，不刷新授权或写工具审计。覆盖整数与字符串 ID、显式 `null`、通知与握手、拒绝后恢复、未授权和不存在的连接同报 `unauthorized`，以及假执行器失败与响应错配。

RPC 分支另用 Node 启动无授权的独立程序，21 帧输入得到 16 条响应（含 11 条 JSON-RPC 错误）、5 条静默通知和 3 条审计，退出码 0。恰好 1 MiB 的帧因方法名过长被拒绝，保留 ID，后续握手成功。无末尾换行的多字节字符串 ID 正确往返。该抽查未计入 Cargo 数字。

### Session 11 第二十六轮验证（历史结果）

**本次本地复验**　使用 Node.js 22.14.0、npm 10.9.2 和已有依赖，开启 npm 离线模式，设置 `CARGO_BUILD_JOBS=1 GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。在项目 `target/tmp` 下创建独立临时目录 `$out`，执行 `npm run build -- --configLoader runner --outDir "$out/vite"`，退出码 0。`tsc --noEmit` 通过，Vite 7.3.8 生产构建转换 **1,796 个模块**，用时 **11.78 秒**。用 Node 确认 9 个文件均非空，HTML 引用的图标、两份 JS 和 CSS 均存在，另确认 Worker 和 Wasm 文件。临时目录已清理，未覆盖共享 `dist`。

首次启动时 npm 因用户与全局配置路径相同而退出，改用两个独立的临时路径。中断前未收到完整结果的构建不计入通过次数。未运行全量浏览器回归，国产数据库实机、真实主机、真实数据库、原生桌面及 IPC 闭环均未验收。

**文档复核**　两份文档的 64 处本地链接均有目标，29 张表格的列数一致，9 个代码块均闭合，6 段 Bash 示例通过 `bash -n` 语法检查。核对了四组功能提交与主线合并关系、四份分支报告的分项合计，以及 README 中的接口名、限额和拒绝码。`git diff --check` 通过。

**主线巡检（沿用已提供的实跑结果）**　`npm run build` 通过，`cargo test --workspace` **491 项通过、2 项忽略**。Session 11 未重跑 Cargo 工作区测试。下表为四份并行说明记录的分支整包结果，各分支均为 0 失败、0 忽略。两个 `db-io` 分支基线相同，不能把两次整包结果相加。分支测试和独立抽查均不追加到巡检数字中。

| 分支 | 分支整包通过 | 其中的定向结果 |
| --- | ---: | --- |
| XML | `db-io` 242 | XML 集成 39，原有 18、新增 21 |
| SQL 脚本 | `db-io` 242 | SQL 集成 44，原有 23、新增 21 |
| 数据库方言 | `db-core` 125 | 新增方言集成 14，原方言集成 19 |
| MCP SQL 拦截 | `db-mcp` 83 | SQL 集成 25，原有 11、新增 14 |

### Session 11 边界核对（历史记录）

- **XML**　默认导入最多 16,384 列，16,385 列的两种导出布局均需调高导入宽度。双向按解码后 UTF-8 字节限制单个列名或值 8 MiB、表头或每行 16 MiB，恰好到限通过，多 1 字节拒绝。分支另测原始输入 256 MiB 恰好通过，末尾多 1 个空格时该字节未消费，之前 32 行已回调。覆盖重名、空名、属性换序、实体与 CDATA、拒绝外部实体和嵌套单元格。
- **SQL 脚本**　可选限额检查显式或推断列数，语句从 `INSERT` 首字节计至分号（含）或文件末尾，不计起始 BOM 和前置注释。四种方言均往返超过 1 MiB 的文本和含 81,930 位小数的数字。单条 INSERT 导入 32,769 行，导出 `batched(n)` 的 1–1,000 行限制不影响导入。截断测试中前 32,768 行已回调，后续错误不撤回。另测限行、回调中止、短写及首次超限字节留在输入中。
- **方言**　只接受规定的小写标识，未知值不回退。`page_sql_signed` 先检查两个 `i64` 能否转为 `u32`，再校验页码从 1 起、每页 1–500 行。最大页码下九种目标的 4,500 组分页计为一项测试。原名上限按 UTF-8 字节计，PG 系 63、达梦 128、SQLite 256。MySQL 系按 64 个基本多文种平面字符计，末尾不能有 ASCII 空格。覆盖到限、越界、复合主键、目录原值绑定和旧转义接口。未在数据库上执行生成的 SQL。
- **MCP**　以三种驱动标识、两档授权和内存假执行器核对 65,535／65,536／65,537 字节、注释与不可见字符、1,500 层 CTE、审计顺序及拒绝后恢复。参数超限先报 `-32602`，参数有效但未授权只报 `unauthorized`。读写授权下，直接 UPDATE 或 DELETE 缺少有效外层条件返回 `missing_where`，完整条件或顶层 `OR` 分支为 `TRUE`、`1` 或 `42=42` 这类简单恒真形式时返回 `unsupported_sql`。策略拒绝只审计一次、执行器零调用。`WHERE 2 > 1` 仍能进入假执行器。

### Session 10 主线单并发复验（历史结果）

使用 Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Rust 和 Cargo 1.101.0。命令见 [README](README.md) 第二十五轮。复用已有依赖和项目 `.local/cargo` 离线缓存，设置 `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1`，Node 测试使用 `--test-concurrency=1`。临时产物和假数据位于本项目 `target/tmp` 下，独立目录已清理。

- **Node 定向测试 8 项通过，0 失败，0 跳过。** 按名称筛选 `scripts/test-sql-format.mjs` 中 SQLite 引用符和显式别名 6 项、`scripts/test-grid-stats.mjs` 中整行复制 2 项。Node 提示类型剥离仍为实验功能。驱动修复由下表的 SQLite 集成测试验证。
- **前端构建通过。** 两次 `npm run build -- --configLoader runner --outDir "$out/vite"` 均完成 `tsc --noEmit` 和 Vite 7.3.8 生产构建，各转换 **1,796 个模块**，Vite 用时分别为 **46.00 秒、8.76 秒**。首次构建后附加检查因 Python 缺少 `html` 模块中止。改用 Node 复核第二次产物，9 个文件均非空（含 `mark.svg`），HTML 引用的图标、两份 JS 和 CSS 均存在，另确认 Worker 和 Wasm 文件。未覆盖共享 `dist`。
- **Rust 定向测试 142 项通过，0 失败，0 忽略。** 只选下表所列目标或过滤项。`cargo build -p db-core -p db-drivers -p db-io --offline --locked` 通过。

| 范围 | 主线通过 | 本次运行分项 |
| --- | ---: | --- |
| db-drivers | 19 | 库单元 6、临时文件 `sqlite` 集成 13。未选择 `server` 目标 |
| db-core 元数据缓存 | 31 | `meta_cache::` 单元 3、`meta_cache` 集成 10、`meta_cache_hardening` 集成 16、`meta_cache.rs` 文档 2 |
| db-io JSON | 48 | `json_` 单元 5、`json` 集成 24、`json_hardening` 集成 18、`json.rs` 文档 1 |
| db-io xlsx | 41 | `xlsx` 集成 23、`xlsx_hardening` 集成 18 |
| db-io SQL 数字语法 | 3 | `sql` 集成中筛选数字原文、非法类型值、错误数字语法各 1 项 |

**分支记录（本次未整包重跑）**　四个分支的最终测试均为 0 失败。

- SQLite 修复前 3 项定向复现均失败。修复后 db-drivers 通过 19 项，忽略 2 项外部服务测试（MySQL、PostgreSQL 各 1 项）。
- JSON 与 xlsx 两个分支各新增 18 项，db-io 整包通过数各从 184 增至 202。两份记录共用基线，不能相加或当作合并后整包实测。
- 元数据缓存分支的 db-core 整包通过数从 92 增至 111，新增 2 项单元测试、16 项集成测试和 1 项文档测试。

### Session 10 边界核对（历史记录）

- **SQLite**　同一会话中 `main.demo` 两行、`temp.demo` 一行，主键 1 两边都存在。浏览返回主表两行且总数为 2，结构仅含 `id, name` 和主库索引。更新后主键 1 的 `name` 在主表中变为 `edited`，临时表中仍为 `temporary`。另测仅一侧命中、主表删除或改成空视图、同名临时视图、显式与自动索引同名、临时表与三个 PRAGMA 函数重名、含引号的表名，以及拒绝显式 `main`、`temp`、`aux`。MySQL 和 PostgreSQL 只核对生成的 SQL 与参数。
- **JSON**　两种布局覆盖 16,384／16,385 列、单值 8 MiB 和每行 16 MiB 恰好到限及多 1 字节、零宽行、空名、转义后重键、NULL 占位、32 个控制字符和代理对。逐字节截断验证 UTF-8 字节列和逻辑行号，非法标量在词首报错，截断指向缺失字节。65,536 层嵌套样本在首个嵌套符处停止。限行保留分隔符和未校验后缀，底层读写及回调错误原样传递。
- **xlsx**　逐字节截断归档和 XML，检查两个 ZIP 头的扩展字段、未用条目的 CRC、混合 deflate、XML 声明和重复或错位公式。仅取公式缓存，日期和数值按原文读取。另验乱序稀疏列、重名空名、空串与 NULL、富文本跨片段累计 32,767／32,768 个 UTF-16 代码单元、坏表头零输出和坏行写入前拒绝。实际回读 16,384 列，末行用索引验证 `XFD1048576`，未生成百万行文件。
- **元数据缓存**　用可控时钟验证 TTL 临界过期、回拨后继续计时、累计时间溢出、覆盖和 LRU 淘汰、空快照与禁用缓存。另测同名表和视图、待回填名额、取消、直接写入、连接编辑和同 ID 重建。测试中由调用方显式失效。跨线程竞争 64 轮，发布和失效结束后目标键均未命中，其他连接保留。

### Session 10 独立抽查（历史记录，不计入上述测试数）

- **SQLite 与缓存**　从标准输入编译临时 Rust 程序，在同名主表和临时表上设置顺序相反的复合主键。按每页 1 行核对主表 3 页，将第 2 行的 `note` 更新为 NULL，首尾行与临时表保持原值。未限定的手写查询读到临时表。另由程序手动调用缓存，验证同键新请求取消后旧回调仍被拒绝、失效返回 0 也能撤销待回填请求、新请求可以发布。
- **JSON → xlsx → JSON**　Node 与临时 Rust 程序核对 6 组往返，包括 README 示例、前端复制、原生 NULL、换序对象、数字边界及恰好到限的 1 个汉字与 16,383 个表情字符。Node 独立检查 30 个 ZIP 条目的压缩方法和 CRC32，核对 8 个数值与 10 个内联文本的写法。另验 32,768 个 UTF-16 代码单元被拒，转义后重键定位到第 1 行第 14 字节。前端整行复制为 JSON 时把 NULL 转成文本 `"NULL"`，直接导入 JSON 的 `null` 保持为 NULL。
- **示例**　README 的结构 JSON 往返示例和缓存并行说明的回填示例各 1 项通过，均使用 `-D warnings`。首次独立运行 `rustdoc` 仅加入了 rlib 目录，报 E0463。按 Cargo 的 JSON 产物清单补全含过程宏动态库的依赖路径后通过。

文档复核通过。已核对两份文档的 55 处本地链接、24 张表格的列数、四份并行说明与对应合并提交、主线测试分项合计。README 第二十五轮命令与实际运行的测试和构建命令一致，`bash -n` 及 `git diff --check` 通过。

未连接真实主机或真实数据库，未运行外部服务或全量浏览器回归。国产数据库实机、原生桌面、IPC 闭环、TLS、安装包、Excel 和 LibreOffice 均未验收。

### Session 9 主线单并发复验（历史结果）

Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Rust 和 Cargo 1.101.0。当时的复验命令可用 `git show 5eae4df:README.md` 查阅。使用已有依赖和项目 `.local/cargo` 离线缓存，设置 `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true` 和 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true`。

- **Node 33 项通过，0 失败，0 跳过。** 用 `node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec` 依次运行 `scripts/test-connection-summary.mjs` 17 项和 `scripts/test-connection-search.mjs` 16 项。Node 提示类型剥离仍为实验功能。未重跑其余四个脚本。
- **前端构建通过。** `npm run build -- --configLoader runner --outDir "$out/vite"` 完成 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，耗时 **36.19 秒**，生成 8 个文件。核对 HTML 引用的 3 个入口资源均非空，入口脚本含 10 处汇总和筛选文案。已清理 `target/tmp` 下的独立产物，未覆盖共享 `dist`。
- **Rust 定向测试 94 项通过，0 失败，0 忽略。** 仅运行下表所列目标或过滤项。最右列来自三份并行说明，各自包含原包测试，未在本次主线整包重跑。未运行 db-drivers。

| 范围 | 主线通过 | 本次运行分项 | 分支整包通过（改前 → 改后） |
| --- | ---: | --- | ---: |
| db-io CSV | 40 | `csv_` 单元 3、`csv` 集成 20、`csv_hardening` 集成 15、`csv.rs` 文档 2 | 168 → 184 |
| db-core DDL | 36 | `ddl` 集成 18、`ddl_hardening` 集成 16、`ddl.rs` 文档 2 | 75 → 92 |
| db-mcp 分帧 | 18 | `frame` 匹配 8 个单元测试（分帧模块 7、原有超长帧恢复 1）、`frame_hardening` 集成 10 | 53 → 68 |

`cargo build -p db-core -p db-io -p db-mcp --offline --locked --message-format=json` 通过。分支记录中的连接汇总构建用时 24.20 秒、React 内存抽查 13 组，均与本次主线结果分开。

### Session 9 边界核对（历史记录）

- **连接汇总**　覆盖空清单、九种计数、国产别名、未知种类、同名不同 ID、更名删除、端口 1／65,535 与越界或非整数、空白或 `:memory:` 路径、10,000 条假连接。网络主机为空或含 `@`、`/` 会提示检查。按 ID 提供的独立布尔标志只有 `false` 算未填，`true` 算已填，缺失算未知，SQLite 与未知种类排除。多表命中保留路径且每个连接只计一次，目录失效后移出匹配，完整汇总不变。
- **CSV**　默认 16,384 列、编码记录 8 MiB，未另设单字段上限。新接口按列数、解码字段字节数、编码记录字节数依次传参。覆盖零上限、7 字节字段与 11 字节记录恰好到限及各少 1 字节、65,536／65,537 字节字段、BOM 和双写引号跨缓冲区、多行 UTF-8 错误、缺列和多列、读写及回调中止。导入和导出各用 4,096 行核对逐行交付与短写。到达行数上限后不再校验后缀。
- **DDL**　九种目标、四组策略均核对生成文本及错误。覆盖复合主键与多组唯一键的独立顺序、含逗号的单列名、未声明列、空键、键内重复和同序重复键、可空性及自增限制。列名比较在 MySQL 系按 Unicode 小写、SQLite 按 ASCII 小写、PG 系和达梦按原大小写。另验引用符加倍、名称长度、PG 系六个系统列名、SQLite 表名前缀、反斜杠、Ctrl+Z、NUL 和默认值类型。
- **MCP**　LF、CRLF 和无换行末帧均测 1,048,575／1,048,576／1,048,577 字节。恰到上限且无 LF 时需紧接 EOF。另测多字节与转义序列拆分、同一行双请求、空行、非法 UTF-8、截断、连续超长帧、读取或排空被中断、连接重置、单字节短写及写满。超长、EOF 或读失败时行缓冲区长度归零。写失败时不再处理下一帧。

### Session 9 独立抽查（历史记录，不计入正式测试数）

- **侧栏**　React 19.3.1 配合内存模拟 DOM 和假目录，9 组通过。核对初始计数、信息不全提示、收起保留清单、取消和切换、最近使用顺序、删除后自动选择、显式密码状态、零匹配清除、空列表。目录加载 0 次。未测真实窗口尺寸和布局。
- **库接口**　用 `rustdoc --test --edition=2021 -D warnings` 运行本轮 CSV 和 DDL 并行说明各 1 个示例，均通过。另从标准输入编译临时程序，验证空文件与仅 BOM 均为零列零行。在 3 字节记录上限下，裸文本 `名` 导入成功，导出加引号后需 5 字节，返回 `InvalidData` 且只写出表头。九种 DDL 目标逐一验证复合与单列唯一键并用、同序拒绝、换序接受、空键列表等价于旧入口。未执行建表语句。
- **独立 MCP 进程**　空环境启动本轮构建的 `target/debug/db-mcp`，在多字节字符内及 CRLF 中间拆分首帧。首帧恰好 1 MiB，未关闭 stdin 即收到响应。连续两个超长帧各拒绝一次，随后恰好到限的 LF 帧和无换行末帧均成功。共 12 帧输入、11 条响应（3 成功、5 条 `-32700`、3 条 `-32600`）、1 条通知静默，stderr 0 字节，退出码 0。

文档复核通过。核对两份文档的 47 处本地链接、22 张表格的列数、四份并行说明的引用及测试分项合计。README 第二十四轮的复验命令通过 `bash -n` 检查，`git diff --check` 通过。

本轮只用合成数据，未连接真实主机或真实数据库，未运行全量浏览器回归。国产数据库实机、原生桌面、IPC 闭环、TLS、安装包及电子表格软件均未验收。

### Session 8 主线单并发复验（历史结果）

Session 8 在 `main@cd12c84` 使用 Rust 1.101.0、Node.js 22.14.0、npm 10.9.2。使用项目 `.local/cargo` 离线缓存，`CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true`。前端设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true`。

`cargo test -p db-core -p db-io -p db-mcp --offline --locked --quiet` 共 **296 项通过，0 失败，0 忽略**。同三个包在 Session 7 共 241 项，本轮新增 54 项集成测试和 1 项结构文档测试。未运行 db-drivers，上一轮该包的 7 项通过、2 项忽略不计入本轮。

| 包 | 通过 | 分项 |
| --- | ---: | --- |
| db-core | 75 | 8 单元、18 DDL、19 方言、10 元数据缓存、16 注册表、4 文档 |
| db-io | 168 | 20 单元、20 CSV、24 JSON、23 SQL、10 流式、24 结构、23 xlsx、18 XML、6 文档 |
| db-mcp | 53 | 27 单元、11 SQL 拦截、1 stdio 进程、14 工具 |

`node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec` 逐个运行下列脚本，共 **96 项通过，0 失败，0 跳过**。Node 提示类型剥离仍为实验功能。格式化从 32 项增至 40 项，另外四个脚本合计 56 项。

| 脚本 | 通过 |
| --- | ---: |
| `scripts/test-sql-format.mjs` | 40 |
| `scripts/test-connection-search.mjs` | 16 |
| `scripts/test-grid-stats.mjs` | 16 |
| `scripts/test-history-filter.mjs` | 15 |
| `scripts/test-virtual-grid.mjs` | 9 |

- `npm run build -- --configLoader runner --outDir "$out/vite"` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,795 个模块**，耗时 **12.77 秒**。产物写入 `target/tmp` 下的独立目录，未覆盖共享 `dist`。
- `cargo build -p db-core -p db-io -p db-mcp --offline --locked` 通过。`rustdoc --edition=2021 -D warnings --test` 链接本轮 db-io，README 的结构、SQL、XML 示例和结构说明的 CSV 示例共 4 项通过，另计。

### Session 8 边界核对（历史记录）

- **表结构**　八字段按固定名称和顺序匹配，十字段另含 `has_default` 和 `default`。只有合法表头时可导入空结构，只有索引时拒绝。另测行宽、保留字段、布尔值、独立查重、交错列与索引、主键缺号和重复、损坏与截断、读写中止。单个列名或索引名 256 字节通过、257 字节拒绝。列和索引各 16,384 条通过，第 16,385 条拒绝。整表文本恰为 16 MiB 通过，多 1 字节拒绝。导入不提前限行，不返回部分结构。底层格式或写入器出错仍可能留下部分输出。
- **SQL 格式化**　`AS first`、`AS "first"` 分别配无注释、块注释和行注释。另测连续注释、CRLF、行尾空格、参数、MySQL `#`、PostgreSQL 嵌套块注释、`WINDOW` 和 `CREATE VIEW … AS SELECT`。选区可结束在别名后，切入别名或注释时不改动。还覆盖未闭合注释、正反向选区、撤销及重复排版。
- **MCP**　连接 ID、表名和非空模式名按 Unicode 标量值测 128／129，SQL 原文按 UTF-8 字节测 65,536／65,537。拒绝空白名、控制字符、空白 SQL、NUL、多余字段、显式 `null` 与类型错误。PostgreSQL 要求非空 `schema`，另两种驱动只接受省略或空串。`view` 默认 `false`。未授权时不暴露模式要求或 SQL 分类，拒绝时不执行。非法请求期间连接消失也会撤权。
- **注册表**　覆盖同名不同 ID、重复 ID、损坏 JSON、重复已知键、未知驱动、大小写变体的 `password` 字段、网络端口 0／1／65,535／65,536 及 SQLite 文件规则。省略密码时，仅改显示名或默认库可沿用原值，驱动、主机、端口、用户名、TLS 任一变化均清除旧值。先同步临时文件，再按需更新密码并替换配置。覆盖存储读写失败、替换失败、回滚失败及共享同一实例的并发更新与删除。回滚失败只阻止当前实例解析受影响 ID，成功重设或清空密码后恢复。

### Session 8 独立抽查（历史记录，不计入正式测试数）

- **生产前端**　核对 HTML 的 3 个入口资源和动态格式化模块。用 sql.js 内存 SQLite 3.54.1 比较原问题 6 组及 3 种注释组合 × 14 种分隔符、子句和末尾边界 42 组。源码与产物排版相同，列名、值和重复排版结果均一致。生产模块另验 CodeMirror 三种方言 × 两种注释 × 两种别名写法 × 正反选区共 24 组，参数、选区方向和外部文本均保留。
- **独立 MCP 进程**　空环境发送 18 帧，stdout 17 条响应、stderr 13 条审计。8 次工具参数拒绝覆盖 `missing`、`unexpected`、`wrong_type`、`invalid_value`、`too_long`、`unknown_tool`，另有 3 次未授权、2 次空列表成功。未知方法返回 `-32601`，非法外层 `params._meta` 返回 `-32602`，两者都未进入工具审计。工具参数拒绝为 `-32602`，细分原因只出现在审计中。未回显合成标记。
- **结构往返**　从标准输入编译临时 Rust 程序。CSV、JSON、xlsx、两种 XML 布局和四种 SQL 方言共 9 组往返一致，含复合主键、同名列与索引、未指定默认值、显式 NULL、空串与文本 `NULL`。十字段全部未设默认值时再导出为八字段。主键序号重复时导出失败，写出 0 字节。
- **注册表与 MCP 授权**　用临时注册表和假执行器检查 5 次授权列表。初始授权可见，只改密码后仍可见，显式撤权后为空。再授权并改显示名，下一次调用撤权，改回原名仍为空。删除 ID 后 `update` 拒绝过期编辑，`save` 可重新创建且不继承旧密码。全程没有驱动调用。

文档复核通过。核对了 4 个合并的双亲与 12 份文件、两份文档中的 39 处本地链接、19 张表格的列数和测试分项合计。README 的第二十三轮复验命令通过 `bash -n`，`git diff --check` 通过。已清理本轮独立临时目录中的前端产物、抽查程序和合成数据。

仅用假数据、项目内临时文件与内存 SQLite。未连接真实主机或真实数据库，未运行全量浏览器回归，国产数据库实机、原生桌面、IPC 闭环、TLS 和安装包均未验收。

### Session 7 单并发复验（历史结果）

Session 7 在 `main@af16ed1` 使用 Rust 1.101.0、Node.js 22.14.0、npm 10.9.2 和项目离线缓存，按单并发复验整个 Rust 工作区。

`cargo test --workspace --offline --locked` 共 **248 项通过，0 失败，2 忽略**。比 Session 6 增加 81 项。db-core 增加 1 项单元、9 项方言集成和 1 项文档测试。db-io 增加 67 项集成和 3 项文档测试。CSV、JSON、SQL 分支分别记录的 94、98、97 项均包含原有 73 项，合并后实测 143 项。

| crate | 通过 | 分项 |
| --- | ---: | --- |
| db-core | 59 | 8 单元、18 DDL、19 方言、10 元数据缓存、4 文档 |
| db-drivers | 7 | 5 单元、2 临时 SQLite 集成。另有 MySQL、PostgreSQL 外部服务测试各 1 项默认忽略 |
| db-io | 143 | 20 单元、20 CSV、24 JSON、23 SQL、10 流式、23 xlsx、18 XML、5 文档 |
| db-mcp | 39 | 27 单元、11 SQL 拦截、1 stdio 进程 |

用 `node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec` 依次运行 `scripts/` 下的五个脚本，共 **88 项通过，0 失败，0 跳过**。Node 提示类型剥离仍为实验功能。

| 脚本 | 通过 | 覆盖内容 |
| --- | ---: | --- |
| `test-connection-search.mjs` | 16 | 空清单、零匹配、多词同路径、字面特殊字符、九种计数、稳定排序、连接变更、失效目录与 10,000 条合成连接 |
| `test-grid-stats.mjs` | 16 | 空结果、全 NULL、混合列、有限十进制数、极值与相消、Unicode 码点、10 万行只读目标列、TSV 转义和 JSON 重名列 |
| `test-sql-format.mjs` | 32 | 三种方言、参数、引号与注释、异常输入、重复排版、CodeMirror 正反选区、多选区、保护边界及单独撤销 |
| `test-history-filter.mjs` | 15 | 历史搜索、状态、稳定排序和 50 条窗口 |
| `test-virtual-grid.mjs` | 9 | 空集、滚动边界、占位高度和键盘导航 |

`npm run build -- --configLoader runner --outDir "$out/vite"` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,795 个模块**，构建耗时 **49.59 秒**。产物放在 `target/tmp` 下的独立临时目录，未覆盖共享 `dist`。最初的只读沙箱无法打开 Cargo 构建锁，前端构建中断。以上数字均来自工作目录可写后完整运行的结果。

### Session 7 边界核对（历史记录）

- **CSV**　20 项集成测试覆盖单字节缓冲、起始 BOM 与相似前缀、混合换行、引号内换行、尾空字段、单列空行、行宽及物理行号、损坏的引号和 UTF-8。默认接受 16,384 列，拒绝 16,385 列。记录上限 8 MiB，包含逗号、双写引号及公式前缀，不计起始 BOM 和记录结束符。超限不截短记录。另验零上限、限行、回调中止、读写和数据源错误。
- **JSON**　24 项集成测试覆盖位置格式、对象键换序、缺键、多键、解码后重键、嵌套值拒绝、空表与零宽行、两种布局的截断前缀、代理对、32 个控制字符及错误位置。默认 16,384 列可往返，16,385 列被拒。单值限 8 MiB，表头和每行各限 16 MiB，对象键和值独立累计。累计上限用小额度验证等于、越界和逐行重置。另验 BOM 探测期间的读取错误及回调、写入失败。
- **SQL**　23 项集成测试覆盖四种方言的引用和转义、保留字、重名列、NUL、数字与布尔、时间文本、结构记录、空表、损坏语句及读写中止。导出批次 1、2、1,000 均验证整批和尾批，0、1,001、`usize::MAX` 被拒。单条输入 1,001 个元组可全部导入。显式列清单不能与推断列混用。更换目标、列序、混入其他语句或表达式会报错，已回调行不自动回滚。
- **方言元数据**　19 项方言集成测试覆盖九种目标、四组协议、空筛选与精确绑定、非法名称、同名表作用域、表和视图识别、未知类别拒绝、缺失类型显示为 `TEXT`、主键顺序和备用查询。权限降级仅供浏览，降级列的主键序号为 0。SQLite 没有备用查询。分页覆盖页码 0、页大小 0/1/500/501、最大合法偏移 2,147,483,647,000 和 SQLite 空模式限定 `main`。另有单元测试验证偏移超出有符号 64 位及乘法溢出。

### Session 7 独立抽查（历史记录，不计入正式测试数）

- `cargo build -p db-core -p db-io -p db-drivers --offline --locked` 通过。`rustdoc --test` 加 `-D warnings` 运行 README 的 SQL、XML 示例和四份并行说明各 1 个 Rust 示例，共 6 项通过。
- 用标准输入编译临时程序，链接本轮构建的库。1,001 行 × 8 列合成数据经 CSV、JSON 和四种 SQL 方言逐格往返，六组均一致。包含前导零、引号、反斜杠、CRLF、Unicode、31 位整数文本、时间、NULL 和空串。四种 SQL 方言按 1,000 行分批，各生成 2 条 INSERT。另验 SQL 默认导入不读输入、CSV 电子表格模式保留新增的单引号、JSON 转义键换序及 `1.2300E+4000`、`-0` 原文。
- 对 CSV、JSON 两种布局、SQL 显式列与推断列各构造一份尾部损坏的输入。5 份样本分别用 `Some(0)` 核对表头、`Some(1)` 核对未读后缀、`None` 核对已回调 1 行后返回 `InvalidData`。
- 核对生产 HTML 的 3 个入口资源和两处 CSV 下载文案。用模拟下载对象调用 `Grid.tsx` 的 CSV 函数，核对 70 字节样本中的 BOM、引号与 CRLF。NULL 和空串均写成 `""`，`-2` 原样保留，`=1+1` 前加单引号，带前导空格的同一文本原样保留。未启动浏览器。
- **当时复现的 SQLite 同名临时表问题（第二十五轮已修复）**　经 `db_drivers::run` 在临时文件库创建两行的 `main.demo(id, name)`，再在同一会话创建一行的 `temp.demo(id, name, extra)`，两表都有主键值 1。当时浏览仍取主表 2 行，总数却从 2 变为 1，结构多出 `extra`。按主键 1 更新返回成功，只有临时表被修改。移除该临时表后总数恢复为 2，主表数据未变。修复后的结果见 Session 10 边界核对。

文档复核通过。逐一核对四个合并提交的双亲，12 份相关文件与对应功能提交逐字节一致。检查两份文档的 31 处本地链接、表格列数、测试分项与合计，README 的单并发复验命令通过 `bash -n`，`git diff --check` 通过。已清理本轮独立临时目录中的前端产物、抽查程序和合成库。

只用合成数据和测试临时 SQLite 库。未连接真实主机或真实数据库，未做全量浏览器回归、桌面构建或原生窗口验收。

### Session 6 单并发复验（历史结果）

此前在 `main@661c2f0`，Rust 167 项通过、0 失败、2 忽略。db-core 48、db-drivers 7、db-io 73、db-mcp 39。Node 88 项通过、0 失败、0 跳过。前端构建通过，Vite 转换 1,795 个模块，耗时 28.65 秒。

### Session 6 边界核对（历史记录）

- **xlsx**　正式用例覆盖单字节缓冲、空表、稀疏坐标、重名表头、共享字符串、缓存值、损坏 ZIP、XML 错误、限行与回调中止。固定读取 `xl/worksheets/sheet1.xml`，首个实际行作表头。缺列补 NULL，跳号不补行，空字符串单独保留，公式只取缓存值。导入限制为归档 64 MiB、4,096 个条目、行号 1,048,576、列号 16,384、补齐后 16,777,216 个数据单元格。共享字符串最多 1,048,576 项，按引用累计复制最多 64 MiB。旧流式测试中 xlsx 的 `Unsupported` 对应可直接识别的非 ZIP 输入和零列导出。
- **MCP**　`crates/db-mcp/tests/sql_guard.rs` 经 `Server::serve` 覆盖三种驱动标识和两档权限。只读查询可含只读 CTE 与完整外层括号。直接 INSERT、UPDATE、DELETE 在只读权限下返回 `read_only`，读写授权仍拒绝无外层条件的 UPDATE、DELETE（`missing_where`）。注释、字符串、子查询中的 WHERE 和空条件均不能替代外层条件。另验 DROP、TRUNCATE、多语句、写入型 CTE、锁定读、SELECT INTO、替换写入、方言引号和 65,536 字节的 32,764 层括号。策略拒绝时审计一次、假执行器零调用，成功时按原文执行一次并记录 `executing` 和 `ok`。独立进程对未授权连接返回 `unauthorized`。
- **连接树**　前端按名称、主机和种类建索引，排除用户名、端口、内部 ID 与 SQLite 文件路径。加载失败时忽略旧子节点。下级命中可临时展开并手动收起，清除文字保留种类，无匹配时可清除两者并保留排序。保存连接后清除筛选并打开目标。上述交互已核对调用点，未实测窗口。
- **XML**　用例覆盖位置与命名布局、空名及重名、元数据、NULL 与空串、实体与 CDATA、属性按名对齐、截断、非法字符、错误行宽、回调和读写失败。拒绝 DTD、自定义实体、命名空间和混合行形态。显式注册 `Xml` 后默认最多导入 16,384 列，可用 `Xml::with_column_limit` 调整，已测 0、1、16,384 和 16,385 列。行列限制不约束单个字段字节数。

### Session 6 独立抽查（历史记录，不计入正式测试数）

- 通过标准输入编译临时程序，链接工作区 `db-io`。用 Node 内置 `zlib` 在内存中重打包本库导出的 5 个 ZIP 条目。原包、全 stored 重打包样本、含 4,096 个条目的样本各回读 4 列 1 行。全 deflate、仅工作表 deflate、仅附加条目 deflate 均返回带 `deflate` 的 `Unsupported`，回调 0 次。附加条目 CRC 损坏或条目数达到 4,097 时均返回 `InvalidData`，回调 0 次。Python 的 `zipfile` 因缺少 `shutil` 无法使用，未安装依赖。
- XML 两种导出布局在未注册导入器时均拒绝且未消费输入。注册后回读重名、空名、前导零、NULL、空串、中文、特殊字符和 CRLF 一致。无表头的属性换序可对齐。后一行截断时，`Some(1)` 成功并保留未读后缀，`None` 在首次回调后返回 `InvalidData`。xlsx 达到行上限也停止解析后续行，但归档已先读入。两种格式均不自动回滚已回调的行。
- 核对生产 HTML 引用了入口脚本，入口包含搜索、种类、升降序、零匹配和清除筛选等文案。用演示连接和合成目录核对 `电商 MySQL shop_db orders` 仅在加载后命中，同一连接的不同表不能拼出命中。切换为 SQLite 后结果为空，MySQL 计数仍为 1。未筛选时三种现有驱动各计 1，六种国产库均为 0。

文档复核通过。核对了四个合并提交的父提交、对应并行说明、两份文档的 23 处本地链接和实测分项合计。`bash -n` 检查了 README 的单并发复验命令，XML 注册代码放入 `main` 后通过 `rustc -D warnings` 编译检查。`git diff --check` 通过。

Session 6 只用假数据及测试创建的临时 SQLite 库，未连接真实主机或真实数据库，未运行全量浏览器回归、桌面构建或原生窗口验收。

### Session 5 验证与独立抽查（历史结果）

此前在 `1d338e0` 上，Rust 118 项通过、0 失败、2 忽略，Node 72 项通过、0 失败、0 跳过。前端构建通过，Vite 转换 1,794 个模块，耗时 6.25 秒。

- **xlsx 导出**　零列导出返回 `Unsupported`，未消费输入。16,384 列写到 `XFD`，16,385 列被拒。直接传入行索引验证末行 `A1048576`、下一行越界及 `usize::MAX` 溢出保护，未实际生成百万行。合成工作簿 5 个条目通过 `unzip -t`，XML 文本中逐一核对前导零、科学计数法、NULL、空串、特殊字符与公式样式文本。
- **DDL**　18 项集成测试核对九种目标的类型映射、引用和转义、名称长度与重复列、复合主键顺序、自增限制、默认值与精度、非法定义及视图拒绝。达梦自增返回错误。当时只核对生成文本和错误，未在目标库执行 DDL。
- **前端产物**　确认生产入口包含列统计、整行复制、格式化按钮文案和异步模块引用。加载生产模块，在三种方言下各查选区排版与幂等性、选区切入字符串、未闭合引号、纯注释四种情形。统计使用双精度，复制使用原文，剪贴板中的数据库 NULL 与文本 `NULL` 无法区分。
- **当时复现的别名问题（第二十三轮已修复）**　SQLite 的 `select 1 as first /* 保留 */ from (select 1);` 经旧格式化器处理后，列名变为 `FIRST`。当时 6 组对照中，未加引号且后接块注释或行注释的 2 组列名变化，6 组值均相同。Session 8 复验 6 组列名和值均保持不变。

### 此前的工作区构建与抽查（历史结果，本轮未重跑）

- 此前对同一工作区运行的 `cargo build --workspace --offline --locked` 通过。db-mcp 的 `--lib` 和 `--bin db-mcp` 分别以 `cargo rustc` 加 `-D warnings` 编译通过，`RUSTDOCFLAGS="-D warnings" cargo doc -p db-mcp -p db-io --no-deps --offline --locked` 也通过。
- 空环境启动 `target/debug/db-mcp`，发 `initialize`、`notifications/initialized`、`tools/list` 和 5 个工具请求。协议 `2025-11-25`，8 帧输入、7 条响应、5 条审计。四工具名称与必填参数符合预期，`list_connections` 返回 `[]`。`list_tables`、`describe_table` 和两次 `run_query`（SELECT、DROP）均返回 `unauthorized`。响应保留 JSON-RPC 请求 ID，审计未泄露未授权连接 ID、SQL 或表名。另开进程验证握手前拒绝、未知协议回退、恰好 1 MiB 帧、超长帧排空、无效 UTF-8、SQL 含 NUL、通知静默和无换行末帧恢复。
- 单独启动临时测试宿主，用真实 `db_mcp::Server` 和两个内存假连接，分别授予只读、读写。协议 `2025-06-18`，17 帧输入、16 条响应、17 条审计。四个工具都有成功调用。DROP 和 TRUNCATE 返回 `destructive_sql` 共 2 次。无外层 WHERE 的 DELETE、UPDATE 含注释和子查询变体共 4 次返回 `missing_where`。`multiple_statements`、`unsupported_sql`、`read_only`、`unauthorized` 各 1 次。10 次拒绝都未进入假执行器，末尾 SELECT 1 成功。未给正式程序添加测试授权入口。
- 临时 Rust 程序链接实际 db-core、db-io 库。2 行 Grid 分别经 CSV 和 JSON 往返，重名列、NULL、空串、前导零、中文、CRLF、引号与 64 位整数文本均一致。Structure 的列和索引导出为 2 条 8 列 JSON 记录，回读核对主键次序、只读、唯一性和定义。临时测试源码已清理，进程和互操作抽查不计入 Cargo 测试数。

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

下一步先运行 `git status --short && git diff --check && git log -7 --first-parent --oneline`，核对 Session 30 两份文档的提交状态。第四十五轮四项均已在 `bdd7700` 中，无需重新合并。

- **驱动仍有兼容性限制。** MySQL 未增加非 UTF-8 字符集转码，服务端账号上限也可能短于本地上限。PostgreSQL 目录名限 63 个 UTF-8 字节，多层域已递归解析，数组元素域和复合类型内部结构仍未展开。两种驱动的误贴检查都可能误拒合法名称。三种驱动的 8 MiB 单值限制不控制接收缓冲、整行或结果集总内存，仍需评估大字段，尤其是 PostgreSQL 的十六进制二进制文本。
- **元数据缓存尚未接入驱动、Registry、IPC 或 UI。** 后续宿主需协调连接解析、准备回填和失效。编辑成功（含仅改密码）、断开、删除时显式失效，避免同 ID 重建后收到旧快照。回调被拒绝后不要用直接写入重试。失效不取消驱动 I/O，展示前仍需确认连接，编辑前仍需从驱动重新检查结构。实际命中率、延迟和吞吐量未测。
- **通用导入导出 UI 和 IPC 未接入。** CSV、JSON、xlsx 默认双向，SQL、XML 导入需显式注册。后续需接入方言选择、目标列映射、完整校验、写入事务及失败清理。界面只导出已加载数据的 CSV，无法补回截断行。xlsx 仍限全条目 stored 的单卷 ZIP32，尚不支持 deflate、加密、分卷、ZIP64、选择活动表或合并多表。Excel、LibreOffice 文件兼容性及真实数据库往返均未验收。
- **外部输入需分层限额。** 宿主可用 `Registry::import_text_with_limits` 限制整份文本和物理行，叠加格式自身的限额。CSV 的电子表格前缀占字段和记录各 1 字节，JSON 转义和 XML 字符引用增加原始字节数。需另验解码后的值。CSV 正常 EOF 可能交付被截短的裸字段，回读成功无法证明输出完整。跨缓冲区探测 BOM 最多预读 2 字节，出错后不能仅凭底层读取位置恢复记录。完整校验时传 `None`，否则可能跳过 XML 尾部注释或 xlsx 后续行的索引、类型、公式和缓存错误。结构层的 16 MiB 只统计指定文本，以上限额均未涵盖全部缓冲和容器开销。调用方负责回滚已交付行和清理部分输出。
- **结构交换与 DDL 仍限库接口。** 需补齐默认值、自增、唯一键和普通索引的有序成员，核对原生类型回退，再接入建表及索引预览与执行。生成器不解析 `Index::definition`，不支持排序方向、前缀长度、表达式索引、命名约束、外键、生成列或任意默认表达式。执行前需查目录重名和隐式索引名，逐库确认索引长度、多个 NULL 的判重和多条 DDL 的事务语义。
- **桌面编辑仍用 `save`。** 需在 IPC 区分新增和编辑，用 `update` 防止过期编辑重建已删除连接。旧配置含不合规主机地址时须先修正该项才能重开。密码恢复只覆盖单实例内返回的错误，不能解决多实例写冲突。持久化钥匙串与跨进程崩溃恢复尚未实现。
- **SQLite 驱动只用临时文件验证。** 设备号和 inode 检查仅限 Unix，无法消除检查与写入之间的竞态。`Permissions::readonly()` 无法推断全部 ACL。替换文件后旧连接仍可能读到原文件，首次只读打开的连接恢复文件权限后仍须新建连接。原生桌面和其他操作系统尚需验证权限变化、连接复用、视图替换及拒绝歧义主键更新时的提示。
- 列统计、整行复制和格式化已接入前端，真实窗口的焦点、撤销、系统剪贴板权限及窄窗口布局仍需验收。显式别名修复没有覆盖所有省略 `AS` 的写法。
- **MCP 真实驱动未接入。** 宿主需按已批准快照执行，在每次编辑或删除时调用 `Server::revoke(id)`，包括仅改密码和两次检查之间改回原值的情况。继续使用非敏感 ID 和显示名。审计转义可逆，隐藏规则可能误判或漏判，白名单、执行器和 `list_connections` 仍使用原 ID。审计读取方需兼容已授权但 ID 为空的记录、代理项对、`reason`、可选的 `field` 和写入中断后的残缺末行。执行后未收到响应时不能据此推断操作未生效。超限排空仍无超时，宿主需考虑对端持续发送无 LF 数据的情况。
- **SQL 仍有词法边界。** MCP 不求值、不推断排序规则，读写授权下的 `WHERE 2 > 1` 仍可进入假执行器。MySQL 启用 `PIPES_AS_CONCAT` 后的合法拼接、危险函数同名表或 CTE 带列清单、普通函数用自定义转义时均可能误拒。数据库侧仍需落实最小权限、只读、单语句、超时与资源限制，并检查函数和触发器的副作用。`db-core` 不校验数值范围、服务器版本或绑定槽位，调用方需限制输入大小和返回的语句数。
- **国产数据库实机未验收。** 还需接入连接模型、认证、驱动、结果解码和前端。逐版本确认 KingbaseES、openGauss、GaussDB 的兼容模式和目录字段（如 `relpersistence`、`attgenerated`、`indnkeyatts`），OceanBase 租户和代理端口、TiDB 兼容性、DM 客户端绑定及 `FETCH FIRST`、`OFFSET … FETCH NEXT` 支持。核实系统视图权限、错误码和 MySQL 系 `SHOW FULL TABLES WHERE` 及参数绑定的可用性。若增加比 `kingbasees` 更长的种类标识，需同步核对 `DatabaseKind::from_str` 和 `from_label_or` 的长度检查。
- **目录兼容性待实机核对。** PG 系需验证 `pg_catalog` 权限函数、当前库函数、递归域查询及预备语句的参数和结果类型。达梦需确认索引视图的表所有者与表名字段。MySQL 系需核对 `REFERENCED_TABLE_NAME` 的可见性、取值、同名约束支持和表达式索引的表示与解码。内存假目录无法确认目标库行为。
- **方言目录的权限降级尚未接入驱动。** PostgreSQL 已复用库清单模板和索引主查询。后续仅在确认目录权限不足且存在备用语句时，才可用原参数重试一次。PG 事务若已中止，先恢复可查询状态。空结果、语法、超时和连接错误均不触发该降级。不能据降级结果开放编辑或断言没有普通索引。
- **连接汇总仍缺密码状态来源。** 如需准确列出未填项，需向侧栏提供按 ID 区分的有无标志，缺失时保持未知。不要向汇总传递密码或从连接失败推断是否已填。浏览器与原生窗口仍需实测清单和搜索联动、连续输入、临时展开、保存后定位、长名称和窄侧栏滚动。
- 查询历史筛选及虚拟滚动也需窗口实测。连接池已接入 `db_drivers::run`，尚未在真实主机验收。
- 原生桌面未验收。需在有完整 WebKitGTK 4.1 运行时的机器上验收保存连接、重启、分页编辑及错误提示。真实主机、真实数据库、TLS、安装包和其他操作系统尚未验收。

## 五、关键约束与排雷结论

- 遵守 AGENTS.md，工作与验证产物限定在项目目录。只用假数据，不读取凭据或配置目录，不记录真实密钥。涉及连接串或密码的假数据须用字符串拼接构造，代码、测试和文档中均不放完整的带密码连接串字面量。连接密码仅进程内保存，重启后需在编辑连接中重新输入。
- 根工作区排除 src-tauri，db-core 可独立测试。桌面依赖的 pkg-config 查找路径与 WebKitGTK 运行时查找辅助进程的路径不同。单独解压库可以完成编译，本环境启动仍查找 /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess。
- v1 验证时沙箱仅映射 root，原生 PostgreSQL 的 initdb 需要非 root 用户，当时使用 PGlite 配合 pglite-socket 验证协议。浏览器演示的所有连接均使用 SQLite 语法，刷新重置示例数据。桌面端通过 `db_drivers::run` 借还池化会话，查询最多返回 1,000 行；池不会主动清理跨请求会话状态。
- 本机 Cargo 1.101.0 将部分依赖放在 `target/debug/build` 的子目录。独立抽查程序首次按 `target/debug/deps` 链接时找不到依赖，改用 `cargo build --message-format=json` 报告的产物目录后编译与运行通过。
- Session 8 当时因 Git 元数据只读未能提交，两份文档后来已由 `bf6ffd3` 纳入主线。第二十四轮四项均已在 `fe8f546` 中，无需重放旧提交。
- Session 9 当时因 Git 元数据只读未能提交，两份文档后来已由 `5eae4df` 纳入主线。第二十五轮四项均已在 `23ee505` 中，无需重新合并。
- Session 10 当时因 Git 元数据只读未能提交，两份文档后来已由 `965c450` 纳入主线。第二十六轮四项均已在 `9316226` 中，无需重新合并。
- Session 11 当时因 Git 元数据只读未能提交，两份文档后来已由 `daba1aa` 纳入主线。第二十七轮四项均已在 `342fa5b` 中，无需重新合并。
- Session 12 第二十七轮文档当时因 Git 元数据只读未能提交，后来已由 `8b7bdad` 纳入主线。第二十八轮四项均已在 `3df5308` 中，无需重新合并。
- 第二十八轮文档当时因 Git 元数据只读未能提交，后来已由 Session 13 的 `ced06ca` 纳入主线。第二十九轮四项均已在 `7bd37e9` 中，无需重新合并。
- Session 14 当时因 Git 元数据只读未能提交，第二十九轮文档后来已由 `c080749` 纳入主线。第三十轮四项均已在 `1d54ca9` 中，无需重新合并。
- Session 16 当时因 Git 元数据只读未能提交，第三十一轮文档后来已由 `5a69dfb` 纳入主线。
- Session 17 当时因 Git 元数据只读未能提交，第三十二轮文档后来已由 `b065f5c` 纳入主线。
- Session 18 当时因 Git 元数据只读未能提交，第三十三轮文档后来已由 `796282c` 纳入主线。
- Session 19 当时因 Git 元数据只读未能提交，第三十四轮文档后来已由 `7245eed` 纳入主线。
- Session 20 当时因 Git 元数据只读未能提交，第三十五轮文档后来已由 `235d323` 纳入主线。
- Session 21 当时因 Git 元数据只读未能提交，第三十六轮文档后来已由 `53b48b2` 纳入主线。该提交标题写作第三十七轮，文档正文记录的是 Session 21 第三十六轮。
- Session 22 当时因 Git 元数据只读未能提交，第三十七轮文档后来已由 `f4b3abf` 纳入主线。该提交标题写作第三十八轮，正文记录的是 Session 22 第三十七轮。
- Session 23 当时因 Git 元数据只读未能提交，第三十八轮文档后来已由 `f08c4a8` 纳入主线。
- Session 24 当时因 Git 元数据只读未能提交，第三十九轮文档后来已由 `d4edc3d` 纳入主线。
- Session 25 当时因 Git 元数据只读未能提交，第四十轮文档后来已由 `663952c` 纳入主线。
- Session 26 当时因 Git 元数据只读未能提交，第四十一轮文档后来已由 `9a21aea` 纳入主线。
- Session 27 当时因 Git 元数据只读未能提交，第四十二轮文档后来已由 `704f9a2` 纳入主线。
- Session 28 当时因 Git 元数据只读未能提交，第四十三轮文档后来已由 `07243e5` 纳入主线。
- Session 29 当时因 Git 元数据只读未能提交，第四十四轮文档后来已由 `01587de` 纳入主线。
- **Session 30 第四十五轮文档尚未提交。** 工作区恢复写权限后，两份文档已落盘。按指定身份执行一次本地 `git commit --only`，仅指定 `README.md` 和 `HANDOFF.md`，排除 `node_modules` 软链。Git 元数据仍为只读，无法创建 `.git/index.lock`，退出码 128。改动留在工作区，未重试、未推送。
