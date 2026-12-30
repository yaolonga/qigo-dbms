# 栖构数据库 v1 后续 · Session 6 第二十一轮四功能文档整合交接 · 2026-12-30

## 一、目标与验收

Session 5 的文档已由 `929e943` 纳入主线。Session 6 在 `main@661c2f0` 对照第二十一轮四份并行说明、合并记录、实际调用点和测试，只更新 [README](README.md) 与本交接。复验四个 Rust crate、五个 Node 测试脚本和前端生产构建。验收限于离线测试、构建及假数据抽查。

## 二、已完成改动

### 第二十一轮四功能的接入状态

| 功能及并行说明 | 功能提交 → 主线合并 | 已接入的位置与边界 |
| --- | --- | --- |
| [xlsx 导入](docs/parallel/xlsx-import.md) | `6f14aa5` → `c5f9b47` | `crates/db-io/src/lib.rs` 的默认注册表已双向注册 `Xlsx`。导入先缓存并校验单卷 ZIP32，要求所有条目均为 stored（方法 0）。任一条目为 deflate（方法 8），即使不参与工作表读取，也在首次回调前返回含 `deflate` 的 `Unsupported`。 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-guard.md) | `8f897bf` → `6255dcd` | `crates/db-mcp/src/tools.rs` 处理 `run_query` 时，在参数和连接授权通过后调用 `sql::check`。按授权快照中的驱动和权限分类，拒绝时写审计并阻止执行。独立程序仍用 `Disconnected`，没有授权和真实驱动。应用内查询编辑器不走此检查。 |
| [连接树搜索](docs/parallel/conn-search.md) | `7d7706b` → `4ff4fc5` | `src/Sidebar.tsx` 调用 `connectionSearch.ts`，多词在同一路径上匹配连接名、主机、种类和已加载库表或视图，不触发加载。先按关键词统计匹配的连接数，再筛种类。支持按名称自然升降序排列，同名保持原顺序。九种检索标签中，六种国产库仅用合成数据验证，`Profile.driver` 仍只有三种。 |
| [XML 导入导出加固](docs/parallel/xml-io.md) | `1258433` → `661c2f0` | `crates/db-io/src/xml.rs` 保留默认位置导出。默认导入返回 `Unsupported` 且不消费输入。用 `registry.register_importer("xml", Xml)` 启用导入，用 `registry.register_exporter("xml", Xml::named())` 独立切换命名导出。两种布局共用导入器，也支持无表头的平面记录。 |

当前 `db_io::Registry::default()` 中 CSV、JSON、xlsx 双向，SQL 仅导出 INSERT，XML 默认仅导出。通用导入导出 UI 和 IPC 尚未接入。`src/Grid.tsx` 的 CSV 按钮仍在前端处理已加载结果或当前表页。旧 [db-io 说明](docs/parallel/db-io.md) 和 [xlsx 导出说明](docs/parallel/xlsx-export.md) 早于本轮导入实现。

### 第二十轮四功能（已合入）

| 功能及并行说明 | 功能提交 → 主线合并 | 已接入的位置与边界 |
| --- | --- | --- |
| [xlsx 导出](docs/parallel/xlsx-export.md) | `1b68e3c` → `506df02` | `Xlsx` 逐行写出未压缩的单张 `Sheet1`，保留表头和 NULL 与空串的区别。第二十一轮新增的导入器可回读符合导入上限的工作簿。 |
| [建表 DDL](docs/parallel/ddl-gen.md) | `43aaf7f` → `2a73afc` | 仅 `crates/db-core/src/ddl.rs` 提供 `create_table_sql`，按九种数据库、四组方言生成单条 `CREATE TABLE` 文本。不执行 SQL，尚未接入驱动、IPC 或 UI。 |
| [列统计与整行复制](docs/parallel/grid-stats.md) | `4c369be` → `2852f69` | `src/Grid.tsx` 已接入 `gridStats.ts`。工具栏展示焦点列七项统计，页脚可复制焦点行 TSV 或 JSON。统计与 CSV 使用筛选、排序后的全部已加载查询结果或当前服务端表页，虚拟滚动不缩小统计范围。 |
| [SQL 格式化](docs/parallel/sql-format.md) | `f094813` → `1d338e0` | `src/Workspace.tsx` 的「格式化」按需加载 `sqlFormat.ts`，按 MySQL、PostgreSQL、SQLite 方言处理 CodeMirror 主选区，主选区为空时处理全文。可独立撤销，不运行查询、不写历史。 |

`db_io::structure` 导出的列与索引记录不能直接重建表。生成 DDL 需调用方另行提供 `DdlColumn`、`DdlType` 及可选的 `DdlDefault`，未支持普通索引、外键、生成列或任意默认表达式。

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
- 已只读核对 `db-drivers` 的 run、dispatch 和三种 Session。run 穷举匹配三个 `Driver`，所以扩展的是 SQL 种类枚举 `DatabaseKind`。连接配置、Registry 和 Session 的实际元数据查询保持原样。没有将国产库自动映射为可用的网络驱动。

### v1 基础

- db-core、db-drivers 将配置 JSON 与密码存储分离，接口支持后续替换成系统钥匙串。后端根据最新结构生成参数化 UPDATE，支持复合主键和 NULL，检查受影响行数。
- src-tauri 管理配置目录、会话和 IPC。src 实现连接树、标签、CodeMirror 编辑器、数据和结构视图、查询历史筛选与排序、CSV 导出、分页、虚拟滚动网格、状态栏及主题。
- 浏览器通过 sql.js Worker 在内存中执行 SQL。scripts/browser-smoke.js 驱动生产预览、检查交互和保存截图。README 收录操作说明、构建步骤和已知边界。

## 三、验证与真实结果

### Session 6 单并发复验

Rust 1.101.0、Node.js 22.14.0、npm 10.9.2。使用项目离线缓存 `CARGO_HOME="$PWD/.local/cargo"`，设置 `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true TMPDIR="$PWD/target/tmp"`。Node 工具链设置 `GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1`。完整复验命令见 [README](README.md)。

`cargo test --workspace --offline --locked` 共 **167 项通过，0 失败，2 忽略**。相比 Session 5 的 118 项通过，增加 19 项 xlsx 集成、18 项 XML 集成、1 项 XML 文档和 11 项 MCP SQL 拦截集成测试。两个并行分支的 db-io 各 54 项都包含原有的 35 项，合并后实测 73 项。

| crate | 通过 | 分项 |
| --- | ---: | --- |
| db-core | 48 | 7 单元、18 DDL、10 方言、10 元数据缓存、3 文档 |
| db-drivers | 7 | 5 单元、2 临时 SQLite 集成。另有 MySQL、PostgreSQL 外部服务测试各 1 项默认忽略 |
| db-io | 73 | 20 单元、10 流式、23 xlsx、18 XML、2 文档 |
| db-mcp | 39 | 27 单元、11 SQL 拦截、1 stdio 进程 |

用 `node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec` 依次运行 `scripts/` 下的五个脚本，共 **88 项通过，0 失败，0 跳过**。Node 提示类型剥离仍为实验功能。

| 脚本 | 通过 | 覆盖内容 |
| --- | ---: | --- |
| `test-connection-search.mjs` | 16 | 空清单、零匹配、多词同路径、字面特殊字符、九种计数、稳定排序、连接变更、失效目录与 10,000 条合成连接 |
| `test-grid-stats.mjs` | 16 | 空结果、全 NULL、混合列、有限十进制数、极值与相消、Unicode 码点、10 万行只读目标列、TSV 转义和 JSON 重名列 |
| `test-sql-format.mjs` | 32 | 三种方言、参数、引号与注释、异常输入、重复排版、CodeMirror 正反选区、多选区、保护边界及单独撤销 |
| `test-history-filter.mjs` | 15 | 历史搜索、状态、稳定排序和 50 条窗口 |
| `test-virtual-grid.mjs` | 9 | 空集、滚动边界、占位高度和键盘导航 |

`npm run build -- --configLoader runner --outDir "$out"` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,795 个模块**，构建耗时 **28.65 秒**。`$out` 是 `target/tmp` 下的独立临时目录，抽查后已清理，未覆盖共享 `dist`。

### Session 6 边界核对

- **xlsx**　正式用例覆盖单字节缓冲、空表、稀疏坐标、重名表头、共享字符串、缓存值、损坏 ZIP、XML 错误、限行与回调中止。固定读取 `xl/worksheets/sheet1.xml`，首个实际行作表头。缺列补 NULL，跳号不补行，空字符串单独保留，公式只取缓存值。导入限制为归档 64 MiB、4,096 个条目、行号 1,048,576、列号 16,384、补齐后 16,777,216 个数据单元格。共享字符串最多 1,048,576 项，按引用累计复制最多 64 MiB。旧流式测试中 xlsx 的 `Unsupported` 对应可直接识别的非 ZIP 输入和零列导出。
- **MCP**　`crates/db-mcp/tests/sql_guard.rs` 经 `Server::serve` 覆盖三种驱动标识和两档权限。只读查询可含只读 CTE 与完整外层括号。直接 INSERT、UPDATE、DELETE 在只读权限下返回 `read_only`，读写授权仍拒绝无外层条件的 UPDATE、DELETE（`missing_where`）。注释、字符串、子查询中的 WHERE 和空条件均不能替代外层条件。另验 DROP、TRUNCATE、多语句、写入型 CTE、锁定读、SELECT INTO、替换写入、方言引号和 65,536 字节的 32,764 层括号。策略拒绝时审计一次、假执行器零调用，成功时按原文执行一次并记录 `executing` 和 `ok`。独立进程对未授权连接返回 `unauthorized`。
- **连接树**　前端按名称、主机和种类建索引，排除用户名、端口、内部 ID 与 SQLite 文件路径。加载失败时忽略旧子节点。下级命中可临时展开并手动收起，清除文字保留种类，无匹配时可清除两者并保留排序。保存连接后清除筛选并打开目标。上述交互已核对调用点，未实测窗口。
- **XML**　用例覆盖位置与命名布局、空名及重名、元数据、NULL 与空串、实体与 CDATA、属性按名对齐、截断、非法字符、错误行宽、回调和读写失败。拒绝 DTD、自定义实体、命名空间和混合行形态。显式注册 `Xml` 后默认最多导入 16,384 列，可用 `Xml::with_column_limit` 调整，已测 0、1、16,384 和 16,385 列。行列限制不约束单个字段字节数。

### Session 6 独立抽查（不计入正式测试数）

- 通过标准输入编译临时程序，链接工作区 `db-io`。用 Node 内置 `zlib` 在内存中重打包本库导出的 5 个 ZIP 条目。原包、全 stored 重打包样本、含 4,096 个条目的样本各回读 4 列 1 行。全 deflate、仅工作表 deflate、仅附加条目 deflate 均返回带 `deflate` 的 `Unsupported`，回调 0 次。附加条目 CRC 损坏或条目数达到 4,097 时均返回 `InvalidData`，回调 0 次。Python 的 `zipfile` 因缺少 `shutil` 无法使用，未安装依赖。
- XML 两种导出布局在未注册导入器时均拒绝且未消费输入。注册后回读重名、空名、前导零、NULL、空串、中文、特殊字符和 CRLF 一致。无表头的属性换序可对齐。后一行截断时，`Some(1)` 成功并保留未读后缀，`None` 在首次回调后返回 `InvalidData`。xlsx 达到行上限也停止解析后续行，但归档已先读入。两种格式均不自动回滚已回调的行。
- 核对生产 HTML 引用了入口脚本，入口包含搜索、种类、升降序、零匹配和清除筛选等文案。用演示连接和合成目录核对 `电商 MySQL shop_db orders` 仅在加载后命中，同一连接的不同表不能拼出命中。切换为 SQLite 后结果为空，MySQL 计数仍为 1。未筛选时三种现有驱动各计 1，六种国产库均为 0。

文档复核通过。核对了四个合并提交的父提交、对应并行说明、两份文档的 23 处本地链接和实测分项合计。`bash -n` 检查了 README 的单并发复验命令，XML 注册代码放入 `main` 后通过 `rustc -D warnings` 编译检查。`git diff --check` 通过。

本轮只用假数据及测试创建的临时 SQLite 库，未连接真实主机或真实数据库，未运行全量浏览器回归、桌面构建或原生窗口验收。

### Session 5 验证与独立抽查（历史结果）

此前在 `1d338e0` 上，Rust 118 项通过、0 失败、2 忽略，Node 72 项通过、0 失败、0 跳过。前端构建通过，Vite 转换 1,794 个模块，耗时 6.25 秒。

- **xlsx 导出**　零列导出返回 `Unsupported`，未消费输入。16,384 列写到 `XFD`，16,385 列被拒。直接传入行索引验证末行 `A1048576`、下一行越界及 `usize::MAX` 溢出保护，未实际生成百万行。合成工作簿 5 个条目通过 `unzip -t`，XML 文本中逐一核对前导零、科学计数法、NULL、空串、特殊字符与公式样式文本。
- **DDL**　18 项集成测试核对九种目标的类型映射、引用和转义、名称长度与重复列、复合主键顺序、自增限制、默认值与精度、非法定义及视图拒绝。达梦自增返回错误。当时只核对生成文本和错误，未在目标库执行 DDL。
- **前端产物**　确认生产入口包含列统计、整行复制、格式化按钮文案和异步模块引用。加载生产模块，在三种方言下各查选区排版与幂等性、选区切入字符串、未闭合引号、纯注释四种情形。统计使用双精度，复制使用原文，剪贴板中的数据库 NULL 与文本 `NULL` 无法区分。
- **已知问题**　初次抽查发现 SQLite 未加引号的别名 `first` 后紧跟注释时被改成 `FIRST`。源码和生产模块均可复现。用 sql.js 内存 SQLite 3.54.1 比较 6 组格式化前后的结果。以 `select 1 as first /* 保留 */ from (select 1);` 为例，块注释或行注释（后接换行）两组的列名变化，无注释和使用 `AS "first"` 的其余 4 组均保留列名，6 组值均相同。现有 32 项格式化测试未覆盖此组合，当时未改源码或测试。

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

下一步第一条指令是 `git status --short && git diff --check && git log -7 --first-parent --oneline`，核对 Session 6 文档提交和之后的并行合并，再按最新主线确认剩余工作。

- **通用导入导出 UI 和 IPC 未接入。** xlsx 默认双向，XML 导入需显式注册。后续还需接入写入事务和失败清理。界面只导出已加载数据的 CSV，无法补回截断行。xlsx 尚不支持 deflate、加密、分卷、ZIP64、选择活动表或合并多表。Excel、LibreOffice 文件兼容性及真实数据库往返均未验收。
- 建表 DDL 需补齐原库元数据到类型化列定义的映射，再接入预览和执行流程。九种方言目标的离线文本测试不能替代实机验证。
- 后续修复 SQLite 格式化时别名后接注释的大小写问题，补行注释、块注释和引号别名对照用例。列统计、整行复制和格式化已接入前端，真实窗口的焦点、撤销、系统剪贴板权限及窄窗口布局仍需验收。
- **MCP 真实驱动未接入。** 宿主需按已批准快照执行，在修改、删除或仅更改密码时撤权。词法检查无法判断恒真条件、任意函数和触发器的副作用，数据库侧仍需落实只读、单语句、超时与资源限制。使用相同离线环境运行 `cargo test -p db-mcp --test sql_guard --offline --locked` 可复验假执行器的授权后检查。
- 国产数据库实机未验收，还需接入连接模型、认证、驱动、结果解码和前端。实机验收要逐版本确认 PG 兼容模式、OceanBase 租户和代理端口、DM 客户端绑定方式、系统视图权限与 `OFFSET … FETCH NEXT` 支持。
- 连接搜索、种类筛选和排序已接入前端，仍需在浏览器与原生窗口实测连续输入、临时展开、保存后定位和窄侧栏布局。查询历史筛选及虚拟滚动也需窗口实测。元数据缓存目前只在 `db-core` crate 层，尚未接入驱动、Registry、IPC 或 UI。连接池已接入 `db_drivers::run`。系统钥匙串尚未实现。
- 原生桌面未验收。需在有完整 WebKitGTK 4.1 运行时的机器上验收保存连接、重启、分页编辑及错误提示。真实主机、真实数据库、TLS、安装包和其他操作系统尚未验收。

## 五、关键约束与排雷结论

- 遵守 AGENTS.md，工作与验证产物限定在项目目录。只用假数据，不读取凭据或配置目录，不记录真实密钥。连接密码仅进程内保存，重启后需在编辑连接中重新输入。
- 根工作区排除 src-tauri，db-core 可独立测试。桌面依赖的 pkg-config 查找路径与 WebKitGTK 运行时查找辅助进程的路径不同。单独解压库可以完成编译，本环境启动仍查找 /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess。
- v1 验证时沙箱仅映射 root，原生 PostgreSQL 的 initdb 需要非 root 用户，当时使用 PGlite 配合 pglite-socket 验证协议。浏览器演示的所有连接均使用 SQLite 语法，刷新重置示例数据。桌面端通过 `db_drivers::run` 借还池化会话，查询最多返回 1,000 行；池不会主动清理跨请求会话状态。
- 主线已包含 Session 5 文档提交 `929e943` 和第二十一轮四项合并，无需重放旧提交。Session 6 只修改 README.md 与 HANDOFF.md，未改源码、测试、脚本、样式、Cargo 清单或锁文件。提交范围排除 `node_modules` 和并行工作树。
- **Session 6 的文档改动保留在工作区。** 按指定身份对这两份文档尝试了一次 `git commit --only`。沙箱中的 Git 元数据只读，无法创建 `.git/index.lock`，退出码 128。未重试，HEAD 仍为 `661c2f0`。
