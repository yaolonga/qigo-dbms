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
| 浏览 | 按需加载和刷新库表，支持多词搜索、按数据库种类筛选、按连接名排序。PostgreSQL 表名包含模式。连接状态来自最近的目录加载结果。 |
| 表数据 | 默认每页 50 行，支持 10、20、50、100、200 行。按完整主键排序，执行 COUNT、LIMIT 和 OFFSET。无主键时只读，跨页顺序由数据库决定。 |
| 编辑 | 双击普通单元格，支持空字符串和可空列的 NULL。驱动重新读取元数据，校验列和所有主键，引用标识符并绑定参数。事务内检查恰好命中一行，异常时回滚。视图、主键、生成列和不支持的二进制类型只读。并发修改没有版本冲突检测。 |
| SQL | 多标签、语法高亮、按方言格式化选区或全文、拖动分隔条。Ctrl / ⌘ + Enter 运行选区或全文，显示结果、错误、耗时和影响行数。一次建议执行一条语句，原生 SQLite 要求单条，其他驱动多结果仅展示最后一组。 |
| 结果 | 查询结果只读，最多保留 1,000 行，超过会提示。行数上限不能保证降低服务器的执行开销。支持列头排序、筛选、列统计、复制单元格或整行、导出 CSV。 |
| 表结构 | 查看字段名、类型、可空性、主键次序、索引名、唯一性、字段或定义。 |
| 查询历史 | 当前窗口保留最近 50 条，可按 SQL 或当前连接名做大小写不敏感的字面搜索，再筛选成功或失败，并按最近执行、时刻或耗时稳定排序。点击记录会在原连接和数据库下新建查询标签，关闭弹窗后筛选和排序重置。 |

### 连接树搜索与筛选

在「连接导航」中用空格分隔关键词。演示库加载后，输入 `电商 MySQL shop_db orders` 可找到「电商主库」下的订单表。搜索忽略大小写，按字面匹配。所有词都要在同一条路径上命中，不能拼接不同库或不同表的结果。

- 搜索范围包括连接名、主机、种类，以及已加载的库、表和视图名。用户名、端口、内部 ID 和 SQLite 文件路径不进入连接索引。搜索不会请求目录，找不到未加载的表时，先展开对应数据库。加载失败的旧子节点不参与匹配。
- 「数据库种类」按当前关键词统计连接数，再应用种类筛选。一个连接命中多张表只计一次。九种标签中，六种国产库仅支持检索和计数逻辑，当前连接窗口仍只提供 MySQL、PostgreSQL 和 SQLite。
- 默认按名称自然升序排列，可切换降序，同名保持原顺序。下级命中时临时展开路径，可手动收起。输入框的叉号只清文字，无匹配时「清除筛选」同时清除文字和种类，保留排序。保存连接后清除筛选并打开目标。详见 [连接树搜索说明](docs/parallel/conn-search.md)。

### SQL 格式化

在查询标签点击「格式化」，编辑器按当前 MySQL、PostgreSQL 或 SQLite 方言排版，关键字大写，每层缩进两空格。只处理 CodeMirror 的主选区，主选区为空时处理全文。可单独撤销，格式化不会执行查询或写入历史。

选区仅含空白或注释、边界切入字符串、引用标识符或注释时保留原文。遇到未闭合引号、解析失败或重复排版结果不稳定时也保留原文。格式化不校验 SQL 能否执行。详见 [选区与方言规则](docs/parallel/sql-format.md)。

**SQLite 用户需注意别名大小写。** 若 `AS first` 与 `FROM` 之间有行注释或块注释，格式化可能将结果列名改为 `FIRST`。需保留大小写时可写成 `AS "first"`。

### 列统计与整行复制

点击单元格或用方向键移动焦点，在工具栏点击「列统计」查看行数、NULL 数、数值个数、最小值、最大值、平均值和最长文本长度。统计和复制都在本地完成，不会请求更多数据。

| 视图 | 列统计与 CSV 的范围 | 整行复制 |
| --- | --- | --- |
| 查询结果 | 已加载结果经筛选和排序后的全部行，跨本地分页。截断的行不计入。 | 当前页的焦点行 |
| 表数据 | 服务端返回的当前页经筛选和排序后的行。 | 当前页的焦点行 |

- 空串、空白和文本 `NULL` 不计入 NULL。长度按原文的 Unicode 码点计。极值和平均值只统计有限十进制数（含科学计数法），无数值时显示「—」。双精度计算可能舍入大整数或高精度小数。
- 页脚「整行 TSV」用制表符分隔，必要时用双引号转义。「整行 JSON」用 `columns` 和 `rows` 数组保留列序和重名列。Ctrl / ⌘ + C 默认复制焦点单元格，有文本选区时复制选区。
- 复制保留原始文本，数据库 NULL 会变成文本 `NULL`（JSON 中为 `"NULL"`），与同名字符串无法区分。界面导出 CSV 时 NULL 为空字段。将不可信 TSV 粘贴到电子表格时请按文本导入。详见 [统计与复制约定](docs/parallel/grid-stats.md)。

### 性能与交互功能状态

- **连接池（已接入驱动入口）**　`db_drivers::run` 按驱动、地址、端口、用户名、目标库、TLS 和进程内密码区分池键。每键最多 4 个、全局最多 16 个会话，空闲 5 分钟在下次借出时回收。常见传输错误会丢弃会话并只重连一次，普通 SQL 错误不会误剔除健康会话。SQLite 按文件路径复用，`:memory:` 仍被配置校验拒绝。连接池不会主动清理临时表或 `SET` 状态，应用不要依赖跨请求的会话状态。连接池尚未在真实主机验收。
- **查询历史筛选与排序（已接入前端 UI）**：`查询历史` 弹窗提供 SQL 或连接名字面搜索、成功/失败筛选和稳定排序，计数取完整的 50 条窗口，未知或异常耗时排在末尾。数据只存在当前窗口，不写入持久化存储。
- **虚拟滚动网格（已接入前端 UI）**　筛选后的查询结果超过 200 行时，`DataGrid` 只挂载当前页的可见窗口和占位行。焦点行滚出窗口后仍可复制，统计和 CSV 的范围不变。表数据每页最多 200 行，数据库总行数不会直接触发虚拟滚动。
- **元数据缓存（仅 `db-core` crate 层）**：`db_core::MetaCache` 提供按连接 ID、数据库、表和视图标志区分的有界 LRU、TTL、快照和连接失效接口。它不保存连接配置、密码、会话、行数据或查询结果，当前尚未接入 `db-drivers`、Registry、IPC 或前端，应用运行时元数据请求仍按原流程执行。

## 代码分层

根 Cargo 工作区含 `db-core`、`db-drivers`、`db-io` 和 `db-mcp`，共用根目录的 `Cargo.lock` 和开发构建配置。`src-tauri` 保持独立。

- `crates/db-core` 独立 Rust crate，提供 Profile、Registry、SecretStore、Request、Response、表结构、主键更新和方言分页 SQL。建表 DDL 生成器和 `MetaCache` 目前仅提供库接口。使用有序行数组并区分文本和 NULL，保留重名列和 64 位整数精度。
- `crates/db-drivers` 对外提供同步入口 `db_drivers::run` 和进程内会话池。MySQL 使用 `mysql`，PostgreSQL 使用 `tokio-postgres` 的文本协议和类型推断，SQLite 使用内置 SQLite 的 `rusqlite`。网络驱动使用 native-tls，Linux 构建需要 OpenSSL 开发包。
- `crates/db-io` 提供按行导入导出和结构元数据转换，仅依赖标准库。xlsx 导入需先缓存有大小上限的 ZIP。
- `crates/db-mcp` 提供 MCP 服务库和 stdio 程序，复用 `db-core` 的连接快照、请求与结果类型。
- `src-tauri` 独立 Cargo 工程，管理应用配置目录、会话和四个 IPC 命令。数据库请求在阻塞线程运行，读取配置后释放注册表锁。根工作区无需桌面依赖，可直接嵌入 qigo 或单独测试。
- `src` 为 React 19、TypeScript、Vite 7 和 CodeMirror 6 前端。`Sidebar.tsx` 调用 `connectionSearch.ts` 筛选连接树。查询和表标签在 `Workspace.tsx`，编辑器按需加载 `sqlFormat.ts`。查询历史筛选在 `historyFilter.ts` 与 `ui.tsx`。`Grid.tsx` 调用 `gridStats.ts` 统计与复制，调用 `virtualGrid.ts` 计算虚拟窗口。桌面 IPC 和演示 Worker 共用 `model.ts`、`api.ts` 的请求模型。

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

### 建表 DDL（仅 `db-core`）

通过 `DatabaseKind::dialect()` 或 `Driver::dialect()` 取得方言，调用 `create_table_sql(&table, &columns)` 生成一条不带末尾分号的 `CREATE TABLE`。仅生成 SQL 文本，尚未接入驱动、IPC 或建表界面。九种数据库共用上述四组方言策略，国产库实机语法尚未验收。

- 调用方需提供 `Table` 和一组 `DdlColumn`，显式选用逻辑类型 `DdlType` 和可选的字面量默认值 `DdlDefault`。生成器校验并引用标识符，拒绝视图、空列集、重复列名、非法长度或精度。复合主键按从 1 开始的连续序号生成。
- 每表至多一列整数自增，不能指定默认值。MySQL 系要求该列排在主键首位，PG 系用 `SERIAL` 或 `BIGSERIAL`，SQLite 要求单列整数主键，达梦暂不支持自增。
- 原库 `Structure` 缺少默认值和自增信息，无法直接还原建表语句。普通索引、外键、生成列和任意默认表达式尚不支持。详见 [DDL 示例与类型映射](docs/parallel/ddl-gen.md)。

## MCP 服务

MCP 尚未接入真实数据库驱动。构建后运行 `target/debug/db-mcp`，每行收发一条 JSON-RPC 2.0 消息。先发 `initialize`，再发不带 ID 的 `notifications/initialized`，随后用 `tools/list` 发现工具。stdout 仅写响应，stderr 单独写审计。单帧上限 1 MiB，含换行。握手示例及参数见 [MCP 接口说明](docs/parallel/db-mcp.md)。

| 工具 | 用途 | 独立程序的默认行为 |
| --- | --- | --- |
| `list_connections` | 仅列出已授权连接 | 返回 `[]` |
| `list_tables` | 列出默认库的表和视图 | 指定未授权连接时返回 `unauthorized` |
| `describe_table` | 查看列和索引 | 同上 |
| `run_query` | 按权限检查并执行单条 SQL | 同上，包括危险 SQL |

**独立程序没有连接和授权，不读取桌面配置，不打开数据库。** 宿主需要实现 `Executor` 并显式授权，默认权限为只读。连接快照发生变化时会撤权，宿主在编辑、删除或仅修改密码时也应主动调用 `revoke`。

### MCP 的 SQL 拦截

`run_query` 先校验参数（SQL 最多 65,536 个 UTF-8 字节），再核对连接授权，最后按已批准的驱动和权限检查 SQL。下表只适用于已授权的 MCP 请求。「放行」表示把原文交给宿主执行器。此策略不作用于应用内查询编辑器。

| 单条 SQL 或输入情形 | 只读授权 | 读写授权 |
| --- | --- | --- |
| 普通 `SELECT`、只读 `WITH … SELECT`，可用括号包裹整条查询 | 放行 | 放行 |
| 普通 `INSERT`（含 `INSERT INTO … SELECT`），或带外层条件的直接 `UPDATE`、`DELETE` | `read_only` | 放行 |
| `UPDATE`、`DELETE` 缺少外层 `WHERE` 或条件为空 | `read_only` | `missing_where` |
| `DROP`、`TRUNCATE` | `destructive_sql` | `destructive_sql` |
| 写入型 CTE、`WITH` 后接写入、`REPLACE`、`SELECT INTO`、锁定读、`CREATE`、`ALTER`、授权命令 | `unsupported_sql` | `unsupported_sql` |
| `INSERT OR REPLACE` 或插入的查询源另含 `INTO` | `read_only` | `unsupported_sql` |
| 顶层结束分号后还有语句或第二个分号 | `multiple_statements` | `multiple_statements` |

注释、引号、限定列名和子查询里的 `WHERE` 不能充当外层过滤条件。可执行注释、嵌套块注释、未闭合引号和有歧义的转义会被拒绝。策略拒绝会记录原因，不调用执行器。词法检查无法判定恒真条件、完整语法或任意函数与触发器的副作用。真实驱动仍需在数据库侧落实只读权限、单语句、超时和资源限制。详见 [SQL 拦截规则](docs/parallel/mcp-sql-guard.md)。

## 导入导出库

**界面目前只提供已加载数据的 CSV 文件导出。** 通用导入导出 UI 和 IPC 尚未接入。下表说明 Rust 库 `db_io::Registry::default()` 的默认行为和可选注册项。导出可以借用 `Grid` 的列和行，导入按行回调。

| 格式 | 导出 | 导入 | 数据约定 |
| --- | --- | --- | --- |
| CSV | 支持 | 支持 | 裸空字段为 NULL，`""` 为空字符串。 |
| JSON | 支持 | 支持 | 位置数组保留重名列与列序，NULL 导出为 JSON `null`。 |
| SQL | 仅 INSERT | 不支持 | 每行生成一条 INSERT，需指定目标表，不执行脚本。 |
| XML | 默认按位置，可选命名标签 | 需显式注册 `Xml` | 支持两种导出布局和无表头的平面记录。 |
| xlsx | 支持 | 默认支持未压缩 ZIP32 | 固定读取 `xl/worksheets/sheet1.xml`，不支持 Excel 常用的 deflate 压缩。 |

`db_io::structure` 可将列和索引导出为元数据记录。索引定义按文本保存，建表 DDL 由 `db-core` 单独生成。CSV、JSON 和 SQL 约定见 [基础格式说明](docs/parallel/db-io.md)。该文档和 [xlsx 导出说明](docs/parallel/xlsx-export.md) 均早于本轮导入实现，xlsx 和 XML 的注册状态以本页为准。

### xlsx 工作簿

**仅接受所有条目均为 stored（方法 0）的单卷 ZIP32。** 即使工作表未压缩，只要其他条目使用 deflate（方法 8），导入也会在首次回调前返回带 `deflate` 提示的 `ErrorKind::Unsupported`。加密、分卷、ZIP64 和其他压缩方法也不支持。

- **导出**　逐行写入单张 `Sheet1`，首行为表头。零列返回 `Unsupported`，有列无数据保留表头。符合 JSON 数字语法的值写为数值，`001` 保留前导零。NULL 写为空单元格，空串写为内联文本。非法 XML 字符会中止导出。电子表格软件可能舍入长数字，尚未用 Excel 或 LibreOffice 实机验收。
- **导入**　调用 `registry.import("xlsx", &mut reader, limit, on_row)`。导入器先缓存归档并校验目录、本地头、大小和 CRC32，再解析共享字符串和工作表。固定读 `sheet1.xml`，不跟随活动表、不合并多表，也不验证完整的 OOXML 包结构。
- **行与单元格**　首个实际行作表头，可有空名和重名。空 `sheetData` 返回零列零行。按 A1 坐标对齐，缺列补 NULL，显式空行保留，跳号不补行。空字符串与 NULL 分开，数值等保留缓存文本。公式只取缓存值，无缓存为 NULL，不执行公式。
- **边界**　最大行号为 1,048,576（含表头），最大列号为 16,384（XFD）。导入另限归档 64 MiB、4,096 个条目、补齐后 16,777,216 个数据单元格。共享字符串最多 1,048,576 项，按引用累计复制上限为 64 MiB。CRC 错误、重复坐标、越过表头宽度或行号倒退返回 `InvalidData`。详见 [xlsx 导入限制](docs/parallel/xlsx-import.md)。

### XML 表格

默认导出带原始表头的 `<table>`，各行按位置写 `<cell>`。默认导入返回 `Unsupported`，不消费输入。两个方向可独立注册。

```rust
use db_io::{Registry, Xml};

let mut registry = Registry::default();
registry.register_importer("xml", Xml);
// 可选。省略此行保留按位置导出。
registry.register_exporter("xml", Xml::named());
```

- 同一个导入器读取两种布局。命名标签带列序号，按原始表头校验，空名和重名可往返。单元格 `null="true"` 只允许空内容，未标记的空元素表示空串。文本保留前导零和空白。
- 无表头的 `<rows>` 由首行确定列。子元素按顺序匹配，行属性按名称对齐且均为文本。两种形态不能混用。仅处理 UTF-8 XML 1.0，支持 CDATA、预定义实体和字符引用。拒绝 DTD、自定义实体、命名空间、非法字符、嵌套单元格和错误行宽，不加载外部资源。
- 显式注册的 `Xml` 默认最多导入 16,384 列，可改用 `Xml::with_column_limit(n)`。超限报错，列数和行数限制不约束单字段字节数。详见 [XML 注册与示例](docs/parallel/xml-io.md)。

### 限行与失败处理

xlsx 和 XML 的 `Some(n)` 只计数据行，`Some(0)` 可读取显式表头。达到上限后不再校验后续行。XML 保留未读后缀，xlsx 已读取归档。需检查所有数据行时使用 `None`。已回调的行和已写出的字节不会自动撤销，调用方需负责事务和失败输出清理。

## 第二十一轮四功能整合验证 · 2026-12-30

Session 6 在 `main@661c2f0` 核对了 xlsx 导入、MCP SQL 拦截、连接树搜索和 XML 导入导出。以下命令使用项目已有的依赖和离线缓存，在根目录串行执行。构建输出写入独立临时目录，避免覆盖共享的 `dist`。

```bash
(
set -e
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export CARGO_HOME="$PWD/.local/cargo" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true TMPDIR="$PWD/target/tmp"
export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true
mkdir -p "$TMPDIR"
cargo test --workspace --offline --locked
for file in scripts/test-{connection-search,grid-stats,sql-format,history-filter,virtual-grid}.mjs; do
  node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec "$file"
done
out=$(mktemp -d "$TMPDIR/session6-vite.XXXXXXXX")
npm run build -- --configLoader runner --outDir "$out"
)
```

| 检查 | 本轮实测 |
| --- | --- |
| Rust 工作区 | **167 项通过，0 失败，2 忽略**。db-core 48、db-drivers 7、db-io 73（含 xlsx 集成 23、XML 集成 18）、db-mcp 39（含 SQL 拦截集成 11）。默认忽略 MySQL、PostgreSQL 外部服务测试。 |
| Node 功能脚本 | **88 项通过，0 失败，0 跳过**。连接搜索 16、列统计与整行复制 16、SQL 格式化 32、查询历史 15、虚拟滚动 9。Node.js 22.14.0 提示类型剥离仍为实验功能。 |
| `npm run build` | `tsc --noEmit` 通过。Vite 7.3.8 转换 **1,795 个模块**，生产构建耗时 **28.65 秒**。核对了入口脚本中的搜索、种类、排序和清除筛选文案。 |

独立抽查确认 xlsx 全压缩和两种混合 deflate 样本均在首次回调前被拒绝，XML 两种布局均可在注册后往返。抽查不计入正式测试，详见 [Session 6 交接](HANDOFF.md)。

本轮仅使用假数据和临时 SQLite 库，未连接真实主机或真实数据库。国产库实机、原生桌面、TLS 和安装包均未验收，未运行全量浏览器回归。MCP 真实驱动、通用导入导出 UI 和 IPC 尚未接入。

### 第二十轮整合验证（历史结果）

Session 5 在 `main@1d338e0` 复验了 xlsx 导出、建表 DDL、列统计与整行复制、SQL 格式化。Rust 118 项通过、2 忽略，Node 72 项通过。Vite 转换 1,794 个模块，耗时 6.25 秒。合成工作簿 5 个条目通过 `unzip -t`，另用 sql.js 内存库复现了上文的 SQLite 别名问题。

### 工作区整合抽查（历史结果）

| 检查 | 此前实测，本轮未重跑 |
| --- | --- |
| 独立 MCP 进程 | 协议 `2025-11-25`，8 帧输入、7 条响应、5 条审计。核对四工具、空列表和 4 次未授权拒绝。另验初始化顺序、版本回退、1 MiB 边界、超长帧、无效 UTF-8、NUL、通知和末行无换行恢复。 |
| 临时假执行器进程 | 协议 `2025-06-18`，17 帧输入、16 条响应、17 条审计。四工具均有成功调用。9 次 SQL 策略拒绝、1 次未授权拒绝均未进入执行器，随后安全查询成功。 |
| IO 互操作 | 临时程序直接链接工作区的 db-core 和 db-io。2 行合成 Grid 经 CSV、JSON 分别往返，保留重名列、NULL、空串、中文、CRLF 和 64 位整数文本。Structure 的列和索引转成 2 条 8 列 JSON 记录后回读通过。 |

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
