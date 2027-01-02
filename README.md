# 栖构数据库 · qigo-dbms

面向栖构工作台的中文数据库管理工具。桌面端使用 Tauri 2 和 Rust 驱动，浏览器端使用内存示例库。左侧展开连接、数据库、表和视图，在顶部标签之间切换，底部查看当前连接、库和编辑器位置。支持 MySQL、PostgreSQL、SQLite 和 Redis，提供深海蓝、曜石黑、晴空白、竹青绿四套主题。

## Redis 连接 · 2027-01-02

在「新建连接」中选择 Redis，填写主机、端口、数据库索引，按需设置用户名、密码、TLS 和连接超时。桌面端只在当前会话的内存中保留密码，密码不落盘。浏览器 demo 使用假数据，不连接真实服务器。

- 中文「Redis 键浏览」面板通过 `SCAN` 分页查找键，可按模式筛选，查看键值、类型和剩余生存时间（TTL）。删除键和修改 TTL 前会要求确认。TTL 以毫秒显示，修改时输入秒数，`-1` 表示永久保留。
- 「Redis 命令」可执行 `PING`、`GET` 等命令。驱动会拦截 `FLUSHALL`、`FLUSHDB`、`SHUTDOWN`、`CONFIG`、`KEYS` 等危险命令。
- `db-mcp` 新增五个 Redis 工具，分别为 `list_keys`、`get_key`、`delete_key`、`expire_key` 和 `run_redis_command`。访问真实服务器需要宿主接入执行器。

**验证结果**　`CARGO_BUILD_JOBS=1 cargo test --workspace` 共 **1472 项通过、0 项失败、2 项忽略**。`npm run build` 通过（TypeScript 类型检查和 Vite 生产构建）。真实 Redis 服务器和原生桌面端尚未验证。

## 快速体验

本次使用 Node.js 22.14、npm 10.9 和 Rust 1.101。Vite 7 需要 Node.js 20.19+ 或 22.12+。在仓库根目录运行以下命令。

```bash
# 仅当前机器需要补充工具路径时使用
export PATH="$HOME/workspace/tools/node/bin:$HOME/.cargo/bin:$PATH"
npm ci
npm run dev
```

浏览器打开 <http://127.0.0.1:1420>。初次进入自动展示订单查询。点击左边的 `orders`，翻页后双击客户名、城市等字段修改，确认后刷新或重新运行查询可看到新值。点「表结构」查看列和索引。

浏览器中的 MySQL、PostgreSQL、SQLite 和 Redis 名称用于演示连接管理。实际 SQL 由 Web Worker 内的 sql.js 执行，Redis 面板使用独立的假键和值。配置写入 localStorage，密码被忽略。不同连接和数据库各有一份内存数据，刷新页面会重置数据。浏览器不会访问填写的服务器或 SQLite 文件。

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

桌面端首次启动为空。点击「新建连接」后填写主机、端口、用户名、可选默认库，或输入 SQLite 文件完整路径。Redis 连接可填写主机、端口、可选用户名和密码、数据库索引、TLS 与连接超时。Redis 默认端口为 6379，超时默认 8 秒且上限 120 秒。保存前可点击「测试连接」，测试不会写入配置。SQLite 会在已有目录中创建缺失的文件。MySQL 默认端口 3306，PostgreSQL 默认端口 5432。请求和配置都未指定库时，PostgreSQL 连接 `postgres`。新建网络连接默认启用 TLS 和证书验证。保存后尝试读取库表，失败时错误显示在树中，可通过连接右侧的「···」修改设置、重新输入密码或删除配置。删除连接保留数据库文件。

### 数据与密码

桌面配置位于 Tauri 的 `app_config_dir()/connections.json`，Linux 通常为 `~/.config/dev.qigo.dbms/connections.json`。主机、用户名等普通信息为明文。文件不存在时连接列表为空。已有文件必须是完整的 JSON 数组。任一记录无效、已知字段重复或解码后 ID 重复，注册表都会拒绝整份文件并保留原件。连接对象直接含 `password` 键也会被拒绝，即使值为 `null`。键名按 JSON 解码后去掉首尾空白、忽略 ASCII 大小写来检查。其他未知扩展字段忽略。

**旧配置打不开时，先检查主机与端口。** `Profile.driver` 接受 `mysql`、`postgres`、`sqlite` 和 `redis`，不会把国产数据库标识自动转换为兼容驱动。打开、保存和更新均执行相同的校验。

| 驱动 | 主机与端口规则 |
| --- | --- |
| MySQL、PostgreSQL | 主机只填一个地址，端口另填 1–65535 的 JSON 整数。允许本地别名、域名末尾单点、裸 IPv6 或带方括号的 IPv6，作用域标识须非空。拒绝夹带端口、空白、控制字符、连接串分隔符、空域名段及畸形 IP。四段纯十进制地址按 IPv4 校验，拒绝越界和多位前导零。地址原样保存，不查 DNS。 |
| Redis | 主机只填地址，端口为 1–65535。数据库索引为非负整数，超时为 0 或不超过 120000 毫秒。TLS 使用 `rediss`，密码只存在当前进程的会话密钥存储中。 |
| SQLite | 沿用文件路径规则，允许空主机和 0–65535 的整数端口。 |

- ID 和显示名不能是空串或全空白。ID 区分大小写，显示名可以重复。桌面端用互斥锁共享一个 `db_core::Registry`，新增和编辑都调用 `save`，新 ID 追加、已有 ID 原位替换。库另提供 `update`，ID 已删除时返回「连接不存在」。桌面编辑尚未切换到该接口，多个实例同时写同一文件也没有冲突检测。
- `SessionSecrets` 只在进程内保存密码，重启后需重新输入。编辑时省略密码，只有驱动、主机、端口、用户名和 TLS 全部不变才沿用原密码。显式空串清除密码，非空值替换密码。删除后重新添加同一 ID 不继承旧密码。
- 保存时先写入并同步同目录临时文件，按需更新密码，再原子替换配置并更新内存。配置和临时文件都不写密码。自定义 `SecretStore::set` 报错时先回读，值已变或无法回读时尝试恢复原值。替换文件失败时也尝试恢复。若恢复失败，当前实例只阻止解析受影响的 ID。仅改显示名不能解除保护，需成功重设或清空密码。系统钥匙串及跨进程崩溃恢复尚未实现。详见 [保存流程](docs/parallel/registry-hardening.md) 和 [地址校验与故障恢复](docs/parallel/registry-hardening2.md)。
- 查询编辑器会直接执行提交的 SQL，包括写入和 DDL。请使用权限合适的数据库账号。查询历史仅在当前窗口保留最近 50 条，勿在 SQL、连接名等字段内放置密码。

## 能力与边界

| 操作 | 行为 |
| --- | --- |
| 浏览 | 按需加载和刷新库表，支持多词搜索、按种类或汇总清单筛选、按连接名排序。PostgreSQL 表名包含模式。连接状态来自最近的目录加载结果。 |
| 表数据 | 默认每页 50 行，支持 10、20、50、100、200 行。按完整主键排序，执行 COUNT、LIMIT 和 OFFSET。无主键时只读，跨页顺序由数据库决定。 |
| 编辑 | 双击普通单元格，支持空字符串和可空列的 NULL。驱动重新读取元数据，校验列和所有主键，引用标识符并绑定参数。事务内检查恰好命中一行，异常时回滚。视图、主键、生成列和不支持的二进制类型只读。并发修改没有版本冲突检测。 |
| SQL | 多标签、语法高亮、按方言格式化选区或全文、拖动分隔条。Ctrl / ⌘ + Enter 运行选区或全文，显示结果、错误、耗时和影响行数。一次建议执行一条语句，原生 SQLite 要求单条，其他驱动多结果仅展示最后一组。 |
| 结果 | 查询结果只读，最多保留 1,000 行，超过会提示。行数上限不能保证降低服务器的执行开销。支持列头排序、筛选、列统计、复制单元格或整行、导出 CSV。 |
| 表结构 | 查看字段名、类型、可空性、主键次序、索引名、唯一性、字段或定义。 |
| Redis | 使用 `SCAN` 分页浏览键，支持按模式筛选、查看类型和 TTL。可分页查看值、删除键、修改 TTL 和执行命令。驱动会拦截危险命令。 |
| 查询历史 | 当前窗口保留最近 50 条，可按 SQL 或当前连接名做大小写不敏感的字面搜索，再筛选成功或失败，并按最近执行、时刻或耗时稳定排序。点击记录会在原连接和数据库下新建查询标签，关闭弹窗后筛选和排序重置。 |

### Redis 连接与操作

Redis 使用独立的同步驱动和连接池。连接地址由主机、端口、TLS 和数据库索引组成，密码不会写入 `connections.json`。连接测试和实际请求都使用同一套超时校验，错误只返回固定的中文提示。

Redis 面板使用 `SCAN`，不会执行 `KEYS`。键列表按游标分页并返回类型和毫秒 TTL。字符串、哈希、列表、集合和有序集合按页读取，单次展示最多 64 KiB，超出时可继续加载。删除键和修改 TTL 会弹出危险操作确认。命令输入支持引号和转义，`FLUSHALL`、`FLUSHDB`、`SHUTDOWN`、`CONFIG`、`KEYS`、脚本执行、跨库切换等危险命令在驱动层拦截。

### MySQL 与 PostgreSQL 的连接和错误

两个 Rust 驱动都在建连前检查主机和端口。主机栏只填一个地址，不能夹带端口、凭据或多个主机。**驱动的检查比配置保存更严格**，旧配置即使能打开，建连时也可能被拒绝。

- 主机原文及 IPv6 作用域均拒绝 Unicode 16.0 默认可忽略字符和格式字符，合计 4,206 个。用户名不能仅由空白和这些字符组成。若主机每段都是十进制或十六进制数字，只接受标准点分十进制 IPv4。
- 用户名和最终库名会检查误贴的连接串、无协议前缀但带口令的用户信息及独立密码选项。选项键忽略 ASCII 大小写，夹入上述不可见字符也会检查。这可能误拒形似凭据的合法名称，也无法识别任意编码或转义。
- 请在密码栏单独输入密码。PostgreSQL 驱动只检查 NUL。MySQL 驱动在构造连接选项前先检查 **8 MiB** 上限，再检查 NUL，限内其余字符原样传递。该上限不涵盖此前已创建的副本，服务端也可能有更短的限制。
- 驱动按错误类型或错误码返回本地提示，隐藏服务端错误原文。即使原文含有断连提示，也不会因此触发连接池重试。

#### MySQL

[建连时](docs/parallel/mysql-hardening.md)拒绝零值或超过上限的连接超时。驱动在 IDNA 转换前检查主机原文和 IPv6 区域标识，同时拒绝双向控制符和行段分隔符。ASCII 主机及含冒号的地址原文最多 **254 字节**。多字节域名转换前最多 **1,016 字节**，转换后每段最多 **63 字节**，去掉末尾单个根点后最多 **253 字节**。

- **用户名与库名**　用户名连同租户、集群后缀最多 **256 个 Unicode 标量值**，服务端可能限制得更短。允许空格，拒绝 `://`。请求指定的库优先，最终库名按 MySQL 方言限 64 个字符，不能含正斜杠或反斜杠。超限直接报错。
- **名称检查**　用户名和最终库名都拒绝控制字符、双向控制符、行段分隔符、U+206A 至 U+206F 及仅由空白和指定不可见字符组成的名称。可见名称中的连接符、变体选择符和租户后缀保留。
- **误贴检查**　拦截以 `@` 结尾且含非空口令的用户信息，以及独立的 `password`、`pwd`、`password1` 至 `password3`、`MYSQL_PWD`、`MYSQL_PASSWORD` 和 `MYSQL_ROOT_PASSWORD` 赋值。驱动只检查输入，不读取这些环境变量。逗号分隔、括号内、键带成对引号或分隔处与键内夹入不可见字符的选项也会检查。冒号赋值仅在键带引号时拦截，保留普通分组名和等号。普通空格分开的两个词不会拼成一个键。
- **错误提示**　字符集、排序规则、标识符过长和字段转换等错误显示本地提示。连接数超限、主机未获准、密码过期、账号锁定、安全连接要求、非空字段、日期和 JSON 转换错误只显示固定提示和数值错误码。未知认证插件只显示固定提示，隐藏插件名。驱动的 `PacketTooLarge` 与服务端错误码 1153 都提示数据包过大。
- **目录与列头**　库、表、列、索引及非 NULL 的索引列名须有可见内容，最多 64 个字符。含控制符（包括 NUL）、双向控制符、行段分隔符或 U+206A 至 U+206F 时，整次目录读取失败。正常组合字符、连接符和变体选择符保留。索引列名为 SQL NULL 时显示为表达式。目录名规则不适用于查询别名和单元格。别名可以为空、重复或超过 64 个字符，零行也保留列头。列名含非法 UTF-8 或结果行宽不符时报错，超过 1,000 行仍校验行宽。
- **索引完整性**　同一索引的 `NON_UNIQUE` 必须一致且只能为 0 或 1。`SEQ_IN_INDEX` 须从 1 连续递增，已结束的索引组不能再次出现。任一条件不满足时整次目录读取失败。
- **可编辑性**　表类别和可空标志只去掉首尾非控制类水平空白。未知类别按只读处理，可空标志只接受忽略 ASCII 大小写的 `YES` 和 `NO`。生成列属性按 Unicode 空白分词，单独的 `DEFAULT_GENERATED` 不影响编辑。属性含控制符或不可见字符时按只读处理。
- **显示与编辑**　依次选用可用的类型声明、基础类型和只读 `TEXT`。类型关键字夹入不可见字符，或标签含控制符、方向控制符或行段分隔符时，不开放编辑。枚举成员中的正常组合字符和变体选择符保留。BIT、二进制、空间和向量列只读。分页和按主键更新会双写名称内的反引号，更新值与复合主键值按顺序绑定。二进制主键的字节摘要不能用来定位更新。
- **结果解码**　按列序号和协议类型解码。BIT、空间、向量及排序规则编号为 63 的字符串、BLOB、枚举和集合显示字节数，空二进制、空文本和 NULL 可区分。同为编号 63 的数字、时间及 JSON 文本协议值保留原文。其他文本按 UTF-8 解码，非法字节显示长度。未增加字符集转换，其他编码的字节若恰好是合法 UTF-8，仍可能显示错误。详见 [MySQL 目录与结果集](docs/parallel/mysql-hardening2.md)。
- **类型检查**　类型化整数按协议位宽（8、16、24、32 或 64 位）和无符号标志检查范围，忽略显示宽度。`YEAR` 整数只接受 0 和 1901–2155，0 显示为 `0000`。文本协议保留原文。`FLOAT` 只接受单精度，`DOUBLE` 也接受双精度。两者均拒绝 NaN 和正负无穷，无符号列拒绝负数，保留负零。
- **字节值与 NULL**　NULL 类型列只接受 SQL NULL。二进制列、新旧 `DECIMAL` 和 `JSON` 只接受字节或 SQL NULL，不额外校验 JSON 语法。结果截断后仍逐行检查类型。
- **日期与时间**　日期列不能携带非零时间，日期时间与时长不能混用。类型化日期时间不带 SQL 引号，保留有效微秒，分量越界报错。时长的小时分量限 0–23，计入整天后总小时数最多 838。文本协议的数字和日期时间保持原文。详见 [MySQL 建连与解码边界](docs/parallel/mysql-hardening3.md)。

| MySQL 服务端错误码 | 本地提示 |
| --- | --- |
| 1043 | 握手失败 |
| 1071 | 索引键过长 |
| 1074 | 列定义过长 |
| 1118 | 行过长 |
| 1129 | 主机被阻止 |
| 1153 | 数据包过大 |
| 1251 | 认证方式不支持 |
| 1265 | 值被截断 |
| 1364 | 字段缺少默认值 |
| 1524 | 插件未加载 |
| 1690 | 数值越界 |
| 1698 | 认证失败 |
| 1819 | 密码策略不满足 |
| 1827 | 密码格式无效 |
| 1873 | 认证失败 |

详见 [MySQL 连接、索引与类型检查](docs/parallel/mysql-hardening5.md) 和 [目录名、类型化值与错误提示](docs/parallel/mysql-hardening6.md)。OceanBase 的 MySQL 租户和 TiDB 仅做了离线兼容逻辑检查。

#### PostgreSQL

[选库顺序](docs/parallel/postgres-hardening.md)为请求指定的库、连接配置中的库、默认库 `postgres`。合法 IPv6 地址的外层方括号只在传给驱动时去掉。启用 TLS 时要求加密，关闭时禁用 TLS。

主机按原始 UTF-8 字节计，单个域名段限 **63 字节**，去掉末尾单点后域名限 **253 字节**，完整主机输入（含 IPv6 作用域）限 **254 字节**。校验时拒绝双向控制符，不做 IDNA 转换或 DNS 查询。

用户名和最终库名各限 **63 个 UTF-8 字节**。拒绝控制字符、双向控制符、行段分隔符、U+206A 至 U+206F 及仅含空白、默认可忽略字符和格式字符的名称。合法名称中的引号、首尾空格、变体选择符、连接符和租户后缀原样保留并计长。

为识别误贴的凭据，驱动同时检查原文和还原一层 `%HH` 的副本，拦截 `://`、以 `@` 结尾且含非空口令的用户信息，以及独立的 `password`、`sslpassword`、`PGPASSWORD`、`pwd`、`oauth_client_secret` 赋值。协议分隔符、选项前缀 `--` 或键名被不可见字符拆开时也会检查。驱动不递归解码，建连仍用原文。普通百分号、不完整转义、单个斜杠和普通名称末尾的相似键名均保留。

PostgreSQL 的单套接字超时和整个异步建连期限均为 **8 秒**。后者覆盖地址解析、多地址尝试、TLS 协商和认证，不含等候连接池、同步初始化或 SQL 执行。超时后，已启动的阻塞式解析仍可能在后台完成。连接池只把驱动报告的连接关闭视为断连，语句取消或超时（`57014`）不会因错误文本触发重放。

报错隐藏服务端正文和详情。SQLSTATE `08P01`、`53300`、`57P03` 分别提示协议错误、连接数已达上限、暂时无法接受连接。`22023`、`22026`、`54000` 分别提示参数值无效、字符串长度不匹配、超出服务器处理上限。`42P02`、`42P08`、`42P18` 分别提示参数未定义、参数类型有歧义、无法确定参数类型，均不触发断连重试。详见 [PostgreSQL 误贴检查与目录解码](docs/parallel/postgres-hardening6.md)。

执行多条语句时只保留最后一组结果。每行必须有当前行描述且列数相符。有行描述时，即使返回零行也保留列名，零列结果也不报告影响行数。没有行描述的命令可以报告影响 0 行。读到第 1,001 行时标记截断，驱动仍会读完后续消息。末组零列零行时清除前组的行、命令计数和截断标记。详见 [PostgreSQL 参数、列类型和结果校验](docs/parallel/postgres-hardening2.md)。

普通查询用文本协议，保留布尔、数组、控制字符与 NULL 的区别。查询单元格、更新绑定值、类型显示名和索引定义含 NUL 时报错。绑定值的调试输出隐藏原文。十六进制表示的二进制值按含前缀的文本计长，可能较早达到 8 MiB 单值上限。详见 [PostgreSQL 连接、目录与解码边界](docs/parallel/postgres-hardening3.md)。

表格更新会先查询结构，再在 `BEGIN` 前逐个检查新值和复合主键分量。含 NUL 或超长时返回具体的本地提示，不启动写事务。详见 [PostgreSQL 目录类型与更新校验](docs/parallel/postgres-hardening5.md)。

### SQLite 的主库、视图与只读文件

SQLite 驱动只接受文件名或路径。空格、中文、表情符号、百分号、井号、普通从右向左书写的文字、零宽连接符和非连接符按原样保留。拒绝 C0、DEL、C1 控制字符、U+2028、U+2029、12 个双向控制字符及 U+206A 至 U+206F。路径不能以分隔符、单独的 `.` 或 `..` 组件结尾。

精确的 `:memory:` 由配置校验拒绝。驱动在打开前识别 `:memory:` 和 `file:` 时忽略首尾空白及混入的 U+FEFF、U+200B、U+2060，`file:` 还忽略方案名的 ASCII 大小写。两类输入均拒绝，不能用 URI 参数设置只读。普通文件名内部的这三种字符仍按原样保留。

已有普通文件按当前权限打开，不附加创建标志。只有父目录存在且路径最后一项确实缺失时才允许建库。Unix 下悬空符号链接不会触发建库。已有零字节文件可作为空库打开，库清单只返回 `main`，表清单为空。只读时，空文件可列目录，损坏的非空文件报格式错误，二者都保持原字节。

查询按实际存储类型读取，BLOB 显示字节摘要。表格编辑还取决于主库中的声明类型和主键能否唯一定位一行。

- `BLOB(4)`、`VARBLOB` 和无声明类型的列只读。带引号且非空的全空白声明按 NUMERIC 处理。混合声明中，整数和字符类型优先于 BLOB，BLOB 优先于实数类型，与关键词出现顺序无关。`FLOATING POINT` 末尾的 `INT` 使其具有整数亲和力。不可见字符隔开的字母不会拼成 BLOB、INT 或 TEXT。详见 [SQLite 文件与类型边界](docs/parallel/sqlite-hardening2.md)。
- STRICT 表的 ANY 主键可同时存放显示相同的整数和文本，不能据此更新。普通表的 ANY 仍按原亲和力处理。
- 普通表的 TEXT 或 NUMERIC 主键也能存入 BLOB。任一主键分量与二进制摘要完全相同时，驱动拒绝更新，包括恰好同名的纯文本键。带前导零或末尾 NUL 的近似文本不受此规则影响。摘要仍可作为非主键列的新值。
- 实数无穷大和文本可能显示为相同的 `inf` 或 `-inf`。为避免误改文本行，任何主键分量恰为这两个字符串之一时都拒绝表格更新，即使键本身是纯文本。有限实数、末尾带 NUL 的近似值及把这两个字符串写入非主键列均不受此规则影响。

SQL 或表名含 NUL 时拒绝整个请求。目录中的表名、列名、声明类型、索引名和定义必须是合法的 UTF-8 TEXT，不能含 NUL。绑定的主键和字段值则保留 NUL 及其他控制字符。保留行的 TEXT 即使在 NUL 之后出现无效 UTF-8，查询和浏览也会报错。SQLite 原始错误映射到固定本地提示，不回显路径、SQL、表名或参数值。详见 [SQLite 路径、只读连接与长字段](docs/parallel/sqlite-hardening3.md)。

**返回行的写入语句**在保存点中执行并解码。即使多行 UPSERT 只在后续返回行出现无效 UTF-8 或超长 TEXT，驱动也会回滚整条语句及其触发器写入，保留外层事务此前的写入。切换日志模式的 PRAGMA 不使用该保存点。

对于没有建索引语句的**自动索引**，驱动按 `seqno` 读取主库索引成员。空列名仍占一个位置。追加每项前检查列名和分隔符的累计字节数，合计最多 8 MiB。

Rust 驱动的表清单、列和索引、分页、总行数及按主键更新都指向 `main`。同名临时表或视图不会接替已删除的主表。主表被换成视图后，驱动从 `main.sqlite_schema` 重查对象类型。即使旧表名为 `demo`、新视图名为 `Demo`，也会按 SQLite 的 ASCII 大小写规则识别视图并将所有列标为只读。手写 SQL 仍遵循 SQLite 的名称解析规则，访问主表时可写成 `SELECT * FROM main.demo`。

调用 `db_drivers::run` 时，SQLite 的 `Table.schema` 必须留空，填入 `main` 也会被拒绝。驱动校验后才补上库名。直接用 `db-core` 生成 SQL 时，空模式分页指向 `"main"`，但 `Driver::Sqlite.update_sql` 会生成未限定的表名，可能命中临时表。直接生成主表更新语句时应显式传入 `main`。

| 文件状态 | 写入行为 | 恢复文件写权限后 |
| --- | --- | --- |
| 首次打开时已只读 | 驱动以 `SQLITE_OPEN_READ_ONLY` 打开。主库只读，SQLite 仍允许创建临时表。 | 需要新连接。即使关闭 `query_only`，原连接仍不能修改主库数据、表结构或 `user_version`。 |
| 可写连接入池后文件转为只读 | 表格更新和 SQLite 判定可能写入的 SQL 执行前复查文件权限。拒绝写入，包括带 `RETURNING` 的写操作和可能写入临时库的语句。 | 原可写连接可继续写入。 |

两种情况下都可读取。池中可写连接在写入前若无法确认主库仍是普通文件，则拒绝写入。Unix 还会按打开时的设备号和 inode，核对用户原路径与 SQLite 解析后的路径。原址换成其他普通文件或符号链接改指时拒绝写入，恢复原文件和写权限后可继续使用。**只读查询仍可能读到连接原先打开的文件。** 详见 [SQLite 文件身份、主键与目录校验](docs/parallel/sqlite-hardening5.md)。

SQLite 将 `COMMIT`、`END` 和 `RELEASE` 标为只读，但它们可能提交此前的写入。**主库有写事务时**，驱动会在执行这些语句前复查权限和路径，Unix 还复查文件身份。释放内层保存点也要复查。若复查失败，事务仍在，可以回滚，或恢复原文件和写权限后重试。纯读事务和仅写临时表的事务可以提交。详见 [SQLite 路径、事务与自动索引](docs/parallel/sqlite-hardening6.md)。

`Permissions::readonly()` 无法判断全部 ACL，检查与写入之间仍可能发生路径替换或权限变化。浏览器演示使用独立的 sql.js Worker。详见 [同名临时对象处理](docs/parallel/sqlite-temp-table-fix.md) 和 [SQLite 驱动加固](docs/parallel/sqlite-hardening.md)。

### 三种 Rust 驱动的单值上限与结果截断

下表所列的每一项各限 **8 MiB（8,388,608 字节）**。恰好到限可用，多 1 字节报错，不截短。文本按 UTF-8 字节计，允许保留的 NUL 也计入。目录名称等另有更短限制。查询结果最多保留 1,000 行。

| 驱动与并行说明 | 单值上限适用范围 | 第 1,001 行起 |
| --- | --- | --- |
| [MySQL](docs/parallel/mysql-hardening4.md) | 连接密码、返回值、列别名、目录字段、拼接后的索引定义（含分隔符）。二进制和非法 UTF-8 在生成摘要前按原始字节检查。更新值和每个主键值在开启事务前检查。 | 继续检查行宽、字段长度和类型化值，不生成显示文本。 |
| [PostgreSQL](docs/parallel/postgres-hardening4.md) | 查询单元格、列别名、更新绑定值、类型显示名、索引定义。别名可以为空、重复或超过目录名的 63 字节限制。 | 继续检查编码、NUL 和长度，不保留文本副本。 |
| [SQLite](docs/parallel/sqlite-hardening4.md) | 查询和浏览保留的 TEXT、表格更新的新值和每个主键分量。限额也适用于查询列名（含零行结果）、传入的表名及目录中的表名、列名、声明类型、索引名和完整索引定义。大 BLOB 仍只显示摘要。 | 第 1,000 行完整解码，第 1,001 行只用于判断截断。 |

MySQL 和 PostgreSQL 在未保留的行中发现上述错误，整个查询仍会失败。SQLite 对目录文本和返回的文本单元格先验长度再解码，超长时优先报告长度错误。即使库使用 UTF-16LE，TEXT 也按返回的 UTF-8 字节数计。单值上限不限制整行、结果集总内存、协议接收缓冲或 SQLite 内部缓冲。SQLite 手写 SQL 和库中存储的值不受此限，可用 SQL 选取较短的文本片段。

### 连接树搜索与筛选

在「连接导航」中用空格分隔关键词。演示库加载后，输入 `电商 MySQL shop_db orders` 可找到「电商主库」下的订单表。搜索忽略大小写，按字面匹配。所有词都要在同一条路径上命中，不能拼接不同库或不同表的结果。

- 搜索范围包括连接名、主机、种类，以及已加载的库、表和视图名。用户名、端口、内部 ID 和 SQLite 文件路径不进入连接索引。搜索不会请求目录，找不到未加载的表时，先展开对应数据库。加载失败的旧子节点不参与匹配。
- 「数据库种类」按当前关键词统计连接数，再应用种类和清单筛选。一个连接命中多张表只计一次。九种标签中，六种国产库仅用合成数据验证了检索与汇总逻辑，连接窗口仍只提供 MySQL、PostgreSQL 和 SQLite。
- 默认按名称自然升序排列，可切换降序，同名保持原顺序。下级命中时临时展开路径，可手动收起。输入框的叉号只清文字。无匹配时「清除筛选」同时清除关键词、种类和清单，保留名称排序。保存连接后清除筛选并打开目标。详见 [连接树搜索说明](docs/parallel/conn-search.md)。

### 连接汇总

侧栏「连接汇总」标题显示**当前可见数 / 全部连接数**。展开后可查看完整列表中各非零种类的连接数。每份清单的「匹配 / 全部」分别表示该清单中符合关键词和种类的连接数、该清单的总数。

点击一份清单即可筛选连接树，其他清单的计数不变。收起汇总会保留筛选，再点同一清单或标题旁的叉号只取消清单筛选。汇总不会请求目录。

- **最近使用**　按本窗口选择连接、库、表或切换标签的顺序排列，同一 ID 再次选中移到最前，删除后移出。启动和删除当前连接后自动选中的首项不计入。退出清单恢复名称排序。记录随窗口重置，不能据此判断连接是否成功或何时执行过 SQL。
- **信息不全**　同一连接有多处问题也只计一次。选中清单后，连接名下会提示需检查的字段。所有连接检查 ID、名称和种类。网络连接另查主机、用户名及 1–65,535 的整数端口，默认库可空。SQLite 另查文件路径，空白和 `:memory:` 会提示检查。
- **密码待确认与未填密码**　当前应用没有提供密码状态，网络连接归入「密码待确认」，此时「未填密码」显示「未知」。可点「···」重新填写。只有显式标记为未填的网络连接才会进入「未填密码」。SQLite 和未知种类不参与密码统计。详见 [连接汇总与状态来源](docs/parallel/connection-summary.md)。

### SQL 格式化

在查询标签点击「格式化」，编辑器按当前 MySQL、PostgreSQL 或 SQLite 方言排版，关键字大写，每层缩进两空格。只处理 CodeMirror 的主选区，主选区为空时处理全文。可单独撤销，格式化不会执行查询或写入历史。

选区仅含空白或注释、边界切入字符串、引用标识符或注释时保留原文。遇到未闭合引号、解析失败或重复排版结果不稳定时也保留原文。格式化不校验 SQL 能否执行。详见 [选区与方言规则](docs/parallel/sql-format.md)。

已修复显式别名后紧跟注释时列名被改写的问题。例如 SQLite 的 `select 1 as first /* 保留 */ from (select 1);` 格式化后仍返回列名 `first`。判断 `AS` 后的别名边界时会跳过空白和连续注释，支持 MySQL 的 `#` 和 PostgreSQL 的嵌套块注释。选区可恰好在别名后结束，切入别名或注释则保留原文。详见 [显式别名修复与用例](docs/parallel/sql-format-alias-fix.md)。

### 列统计与整行复制

点击单元格或用方向键移动焦点，在工具栏点击「列统计」查看行数、NULL 数、数值个数、最小值、最大值、平均值和最长文本长度。统计和复制都在本地完成，不会请求更多数据。

| 视图 | 列统计与 CSV 的范围 | 整行复制 |
| --- | --- | --- |
| 查询结果 | 已加载结果经筛选和排序后的全部行，跨本地分页。截断的行不计入。 | 当前页的焦点行 |
| 表数据 | 服务端返回的当前页经筛选和排序后的行。 | 当前页的焦点行 |

- 空串、空白和文本 `NULL` 不计入 NULL。长度按原文的 Unicode 码点计。极值和平均值只统计有限十进制数（含科学计数法），无数值时显示「—」。双精度计算可能舍入大整数或高精度小数。
- 页脚「整行 TSV」用制表符分隔，必要时用双引号转义。「整行 JSON」用 `columns` 和 `rows` 数组保留列序和重名列。Ctrl / ⌘ + C 默认复制焦点单元格，有文本选区时复制选区。
- 复制保留原始文本，数据库 NULL 会变成文本 `NULL`（JSON 中为 `"NULL"`），与同名字符串无法区分。界面下载的 CSV 把 NULL 和空串都写成 `""`。将不可信 TSV 粘贴到电子表格时请按文本导入。详见 [统计与复制约定](docs/parallel/grid-stats.md)。

### 性能与交互功能状态

- **连接池（已接入驱动入口）**　`db_drivers::run` 按驱动、地址、端口、用户名、目标库、TLS 和进程内密码区分池键。每键最多 4 个、全局最多 16 个会话，空闲 5 分钟在下次借出时回收。连接池判定断连后丢弃会话，只重连一次。普通 SQL 错误保留健康会话。SQLite 按文件路径复用，`:memory:` 仍被配置校验拒绝。连接池不会主动清理临时表或 `SET` 状态，应用不要依赖跨请求的会话状态。连接池尚未在真实主机验收。
- **查询历史筛选与排序（已接入前端 UI）**：`查询历史` 弹窗提供 SQL 或连接名字面搜索、成功/失败筛选和稳定排序，计数取完整的 50 条窗口，未知或异常耗时排在末尾。数据只存在当前窗口，不写入持久化存储。
- **虚拟滚动网格（已接入前端 UI）**　筛选后的查询结果超过 200 行时，`DataGrid` 只挂载当前页的可见窗口和占位行。焦点行滚出窗口后仍可复制，统计和 CSV 的范围不变。表数据每页最多 200 行，数据库总行数不会直接触发虚拟滚动。
- **元数据缓存（仅 `db-core`）**　`MetaCache` 尚未接入 `db-drivers`、Registry、IPC 或前端。应用仍按原流程读取元数据，未测量缓存对实际请求的影响。

### 元数据缓存与并发回填

`db_core::MetaCache` 只保存库清单、整库表清单和结构快照，不保存连接配置、密码、会话、行数据或查询结果。库清单按连接 ID 区分，表清单再区分实际库名，结构还区分模式、表名和视图标志。键按字段原文比较，不做 Unicode 归一化。三类快照共用按条目数限制的 LRU。

- 成功写入、覆盖或回填时开始计算 TTL。命中只更新访问顺序，年龄等于 TTL 时即过期。时钟回拨不扣减已过时间，从回拨后的读数继续累计。
- 累计时间溢出时只清除到期项。缓存以最早存活项的写入时间为新原点，保留其余条目的剩余寿命、LRU 顺序、待回填请求和累计统计。
- 容量或 TTL 为零时关闭存储，读取仍计未命中，所有操作跳过时钟。没有快照时，查询统计和使连接失效也无需读取时钟。详见 [缓存计时、失效与并发验证](docs/parallel/meta-cache-hardening2.md)。

异步加载时可使用 [一次性回填接口](docs/parallel/meta-cache-hardening.md)。宿主需协调连接解析、准备回填和连接失效，避免将旧结果写入同 ID 的新连接。

1. 缓存未命中时，在发出请求前调用 `prepare_insert_databases`、`prepare_insert_tables` 或 `prepare_insert_structure`，取得一次性回调。待回填的不同键另有 `capacity` 个名额。返回 `None` 时跳过本次缓存。
2. 加载成功后将快照传给回调，失败或取消时丢弃回调以释放名额。同一个键再次准备回填或被直接写入后，旧回调会返回 `false`。此时不要再用 `insert_*` 强制写入。
3. 宿主在连接编辑成功（含仅改密码）、断开或删除时需显式调用 `invalidate_connection(id)`。即使移除的有效条目数为 0，也会撤销该连接先前的回调。失效不会取消驱动请求，显示结果前仍需核对连接。

## 代码分层

根 Cargo 工作区含 `db-core`、`db-drivers`、`db-io` 和 `db-mcp`，共用根目录的 `Cargo.lock` 和开发构建配置。`src-tauri` 保持独立。

- `crates/db-core` 独立 Rust crate，提供 Profile、Registry、SecretStore、Request、Response、表结构、主键更新和方言分页 SQL。建表 DDL 生成器和 `MetaCache` 目前仅提供库接口。使用有序行数组并区分文本和 NULL，保留重名列和 64 位整数精度。
- `crates/db-drivers` 对外提供同步入口 `db_drivers::run` 和进程内会话池。MySQL 使用 `mysql`，PostgreSQL 使用 `tokio-postgres` 的文本协议和类型推断，SQLite 使用内置 SQLite 的 `rusqlite`，Redis 使用 `redis` 的 RESP 客户端。网络驱动使用 native-tls，Linux 构建需要 OpenSSL 开发包。
- `crates/db-io` 提供按行导入导出和结构元数据转换，仅依赖标准库。xlsx 导入需先缓存有大小上限的 ZIP。
- `crates/db-mcp` 提供 MCP 服务库和 stdio 程序，复用 `db-core` 的连接快照、请求与结果类型。
- `src-tauri` 独立 Cargo 工程，管理应用配置目录、会话和五个 IPC 命令。数据库请求在阻塞线程运行，读取配置后释放注册表锁。根工作区无需桌面依赖，可直接嵌入 qigo 或单独测试。
- `src` 为 React 19、TypeScript、Vite 7 和 CodeMirror 6 前端。`Sidebar.tsx` 调用 `connectionSearch.ts` 搜索连接树，再用 `connectionSummary.ts` 将搜索结果与汇总清单取交集。查询和表标签在 `Workspace.tsx`，编辑器按需加载 `sqlFormat.ts`。查询历史筛选在 `historyFilter.ts` 与 `ui.tsx`。`Grid.tsx` 调用 `gridStats.ts` 统计与复制，调用 `virtualGrid.ts` 计算虚拟窗口。桌面 IPC 和演示 Worker 共用 `model.ts`、`api.ts` 的请求模型。

## 数据库方言策略

`db-core` 已实现 `DatabaseKind::dialect()`，返回可复用的 `&dyn Dialect`。它提供协议族、建议端口、分页、标识符引用、元数据模板和类型映射说明。桌面端接入 MySQL、PostgreSQL、SQLite 和 Redis。Redis 不使用 SQL 方言，面板通过独立请求模型浏览键和值。国产库暂未接入连接窗口、认证或结果解码。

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

通过 `FromStr` 解析 `DatabaseKind` 时只接受表中的小写标识，如 `"kingbasees".parse::<DatabaseKind>()`。空串、别名、大小写变体、多余空白和未知值均报错，不自动回退。长度超过最长标识 `kingbasees` 的输入会在进入 Serde 前被拒绝，直接使用 Serde 的行为不变。已有驱动可用 `DatabaseKind::from(driver)`。

显示标签有明确备用值时，可用 `DatabaseKind::from_label_or(label, fallback)`。它去掉首尾 Unicode 空白，忽略 ASCII 大小写匹配上表九个标识。例如 `" KingbaseES "` 可匹配金仓。空串、超长或未知标签、内部空白、全角字母、BOM、零宽字符和 `oceanbase-oracle` 等均返回调用方指定的备用值。严格解析仍用 `FromStr` 或 Serde。标签回退不会改变连接配置，也不会在执行失败后换方言重试。

表中端口是建议值，以部署参数为准。OceanBase 的 ODP 代理常用 2883，Oracle 租户不在此策略内。GaussDB 指 PG 系产品。兼容协议仍需逐版本核对认证、TLS、系统视图和权限。

### 分页与标识符（`db-core`）

- `Request::Browse` 的页码和每页行数均为 `u32`，负数和越界值在反序列化时失败，零由 `page_sql` 拒绝。接收有符号输入时可用 `page_sql_signed`，它先检查两个 `i64` 能否转为 `u32`，再复用分页校验。
- 页码为 1–4,294,967,295，每页 1–500 行。按主键序号逐列引用并生成 `ORDER BY`，任一主键名无效则整条生成失败。无主键时顺序不保证。偏移量 `(page - 1) * size` 经过溢出检查，最大为 2,147,483,647,000。支持标准分页的 DM8 使用 `OFFSET … ROWS FETCH NEXT … ROWS ONLY`，其他策略用 `LIMIT … OFFSET …`。`pagination_clause` 只格式化已校验的参数。
- `page_sql`、`page_sql_signed` 和 `page_sql_compact` 要求主键序号从 1 开始，拒绝缺号、重号、异常大序号和重复排序列。**排序名同时匹配主键和普通列时也拒绝生成 SQL**，与列的先后次序无关。普通列彼此重名或有无关的异常名称仍可浏览，只有排序列名接受完整的标识符校验。
- MySQL 系按 Unicode 小写判重，SQLite 仅按 ASCII 小写判重，PG 系和达梦按原文比较。引用保留原拼写。规则不能模拟所有服务端排序规则，也无法从连续序号中发现末尾缺失的主键成员。
- 模式、表、列分别传原名，引用前按下表检查，不截断或归一化。拒绝 C0、DEL、C1、行分隔符 U+2028、段落分隔符 U+2029、点号、星号、分号和 `--`，双写当前方言的引用符。超限的已有对象名也会被拒绝。
- 必填名称不能为空，也不能仅由空白、Unicode 16.0 默认可忽略字符（`Default_Ignorable_Code_Point`）和格式字符（`General_Category=Format`）混合组成。通过其他检查的字符与可见文字混用时原样保留并计长。允许省略模式的入口仍可传空串。详见 [方言目录、分页和名称检查](docs/parallel/dialect-hardening3.md) 和 [目录类别与排序歧义](docs/parallel/dialect-hardening4.md)。

| 策略 | 客户端对单个原名的限制 |
| --- | --- |
| PG 系 | 63 个 UTF-8 字节 |
| 达梦 | 128 个 UTF-8 字节 |
| MySQL 系 | 64 个 Unicode 基本多文种平面字符，组合字符逐个计数，末尾不能有 ASCII 空格 |
| SQLite | 256 个 UTF-8 字节，按应用策略设置，SQLite 引擎可能接受更长名称 |

以上限制适用于 `quote_identifier`、`Dialect::qualified`、分页、建表、`Driver::update_sql` 和下节的目录查询及 `table_from_metadata`。目录参数仍绑定原名，更新值和主键值不受名称限长影响。旧 `Driver::quote`、`Driver::qualified` 只转义，直接调用 `MetadataSql::table_params` 只校验通用名称语法和作用域。详见 [方言选择、分页和名称边界](docs/parallel/dialect-hardening.md)。

可选的 `kind.dialect().page_sql_compact(&table, &structure, page, size)` 与默认分页共用校验、偏移计算、分段引用和主键排序。下表按每页 7 行展示生成的子句，第三页偏移 14。

| 目标 | 首页 | 第三页 |
| --- | --- | --- |
| 达梦 DM8 | `FETCH FIRST 7 ROWS ONLY` | `OFFSET 14 ROWS FETCH NEXT 7 ROWS ONLY` |
| MySQL、OceanBase MySQL 租户、TiDB | `LIMIT 7` | `LIMIT 14, 7` |
| PostgreSQL、KingbaseES、openGauss、GaussDB、SQLite | `LIMIT 7` | `LIMIT 7 OFFSET 14` |

分页子句单独生成，不改写名称中的同形文本。SQLite 省略模式时仍限定到 `main`。`page_sql`、`page_sql_signed` 和 `pagination_clause` 的输出不变。以上示例仅核对生成的 SQL 文本，国产库各版本和兼容模式仍待实机验证。详见 [显示标签与可选分页](docs/parallel/dialect-hardening2.md)。

`type_notes()` 给出显示建议。大整数和精确数值用文本保精度，保留 NULL 区别，二进制列按只读处理。PG 系保留 `format_type` 输出，MySQL 系保留 `COLUMN_TYPE`，DM 保留精度和小数位，SQLite 按实际存储类型读取。

### 按主键更新（`db-core`）

九种方言都能生成分页 SQL。按主键更新只覆盖 MySQL、PostgreSQL 和 SQLite。元数据快照可以保留重名列，但 `Driver::update_sql` 会检查全部列，遇到重名就拒绝生成更新语句。MySQL 按 Unicode 小写比较，SQLite 仅将 ASCII 字母转小写，PostgreSQL 按原文比较。这些规则无法模拟服务器的全部排序规则。请求中的目标列名和主键名始终须精确匹配原名。

- 主键序号须从 1 开始，连续且唯一。无主键、主键只读、缺键、多键或键名错误均拒绝更新。不能更新视图、主键列或只读列，也不能向非空列写 NULL。
- 新值排在绑定参数首位，之后按主键序号传值。例如列序为 `id, tenant, memo`，主键为 `(tenant, id)`，修改 `memo` 时依次绑定新值、`tenant`、`id`。PostgreSQL 使用 `$1`、`$2`、`$3`，MySQL 和 SQLite 使用 `?`。可空列区分 NULL、空串、空白和文本 `"NULL"`。主键值可为空串，不能是 JSON `null`。
- 若快照漏掉复合主键的末尾成员，剩余序号仍可能连续。编辑前须从驱动重读结构，更新时由驱动在事务中检查恰好命中一行。详见 [更新校验、参数与分页边界](docs/parallel/core-sql-hardening.md)。

### SQL 文本切分与占位符计数（`db-core`）

`Driver::split_statements` 和 `Driver::count_placeholders` 共用按驱动选择的词法扫描器。它们跳过字符串、引用标识符、行注释和块注释中的分号与占位符。切分时只裁掉词元外的首尾空白。返回的切片借用原文，保留语句附带的注释和内部换行，末句可以没有分号。

**只去掉整份输入起始的一个 BOM。** 每段首个代码词元前的其他 U+FEFF 保留在切片中，与后面的 `$1`、美元标签或转义字符串前缀 `E` 分开识别，使整份计数与分段计数之和一致。没有代码、仅含 BOM、空白或注释的段会略去。名称中间、字符串和美元标签内的 U+FEFF 保留原义。

| 驱动 | 占位符规则 | 额外边界 |
| --- | --- | --- |
| MySQL | `?` 后不能紧接名称字符 | 字母、数字、下划线、美元符和扫描器接受的非 ASCII 名称字符均会阻止计数。字符串支持反斜杠转义，反引号只接受双写，`#` 和带空白的 `--` 是行注释。 |
| PostgreSQL | `$` 后接连续 ASCII 数字，编号后不能紧接未引用名称的起始字符 | 支持标准字符串、转义字符串、美元引号和嵌套块注释，忽略 JSON `?` 运算符及标识符内部的 `$1`。 |
| SQLite | `?`、`?NNN`、`:name`、`@name`、`$name` | `?` 后的连续十进制数字属于同一个参数。命名参数允许非 ASCII 空格，保留参数名末尾的这类空格。`:域::甲　乙(x;?7)` 整体计一次。 |

- **问号与冒号**　`SELECT ?0, ?12, ?, ??` 在 MySQL 下计 3 次，在 SQLite 下计 5 次。SQLite 独立的连续冒号按对处理，`::名` 不引入参数，`:::名(x;?1)`、`$::域::键(x;?1)`、`@::名(x;?1)` 各计一次。缺少名称时仍扫描括号内的词元。详见 [片段 BOM 与参数边界](docs/parallel/core-sql-hardening4.md)。
- **SQLite 句中 BOM**　在新词元开头遇到 U+FEFF 时，扫描器将它与后面的参数分开。`SELECT 1 + \u{feff}$名(x;?1)` 中的转义代表实际的 U+FEFF，整句只计一个参数，后缀内的分号不切句。名称、参数和引号内的 U+FEFF 仍按原文保留。参数后缀遇首个右括号结束，反斜杠不能转义它，先遇 ASCII 空白或控制字符则报错。
- **PostgreSQL 编号参数**　`$1and`、`$002列` 和 `$1E'…'` 都使切分和计数返回“PostgreSQL 参数编号后不能紧接标识符”。`$1::text` 计一次，`$1$2` 计两次，编号后也可紧接美元引号。详见 [句中 BOM 与编号参数边界](docs/parallel/core-sql-hardening5.md)。
- **PostgreSQL 数字后的美元符号**　切分和计数都先读完整的数字字面量，识别小数、带可选正负号的指数、二进制、八进制、十六进制及数字分隔下划线。`1e2$1`、`0xCA_FE$2`、`1_000$3` 各计一个参数。`0xEE$段9$;$8junk$段9$$1` 只计末尾的 `$1`，美元引号内的分号不切句。参数编号仍只接受连续 ASCII 数字，`$1_000` 和 `$1e2` 均报错。扫描器不转换数值，也不验证这些片段能否执行。详见 [数字、美元引号与跨驱动切分](docs/parallel/core-sql-hardening6.md)。
- **PostgreSQL 跨行字符串**　`E'…'` 或 `e'…'` 与下一段单引号字符串之间的空白含 CR 或 LF 时，下一段沿用反斜杠转义。间隔可含 `--` 行注释。仅有横向空白、Unicode 行分隔符或块注释时不延续。美元标签逐字匹配，预组字符与组合序列不等价。标签可含全角空格和不换行空格，不能含 ASCII 空格。`$段　名$甲;$7$段　名$` 内的分号不切句，`$7` 不计数。
- **错误处理**　两项接口优先检查整份输入中的 NUL。未闭合的引号或块注释也会报错。出错时不返回部分结果，错误中不附原文。普通代码中的 C0、DEL、C1 仅允许 U+0009–U+000D 和 U+0085 作为空白。
- **适用范围**　重复编号按出现次数计，不推算绑定槽位或编号范围。调用方需自行限制输入大小和语句数。扫描器假定 MySQL 默认转义和 PostgreSQL 标准字符串模式，不解析客户端 `DELIMITER`、存储程序、触发器或 `COPY` 数据段。执行时仍需参数绑定和独立权限检查。详见 [基础切分规则](docs/parallel/core-sql-hardening2.md) 和 [跨行、引用与长输入边界](docs/parallel/core-sql-hardening3.md)。

### 方言元数据查询与 PostgreSQL 驱动

`DatabaseKind::dialect()` 提供四个查询方法，返回主语句 `sql`、绑定值 `params` 和可选的备用语句 `on_permission_denied`。**PostgreSQL 驱动已复用部分目录查询。** 驱动尚未接入权限不足时的备用查询。

- PostgreSQL 库清单使用 `db-core` 模板，只列出允许连接、非模板且当前用户有 `CONNECT` 权限的库。表清单仍查 `information_schema.tables`，排除 `pg_catalog`、`information_schema` 和以字面量 `pg_toast` 开头的模式，保留 `pgXtoast` 这类用户模式。
- 结构查询复用 `indexes_query` 的名称校验和索引主语句。列、索引查询都按 `$1` 模式、`$2` 表绑定原名。字段解码失败或主键序号为负时报错。空目录仍可生成限定模式的分页 SQL，但不能据此允许编辑。
- 目录中的二进制 `TEXT` 先验字节数，再验 UTF-8。库、模式、表、列和索引名限 63 字节，不能为空或含 NUL。类型显示名和索引定义各限 8 MiB。超长且编码损坏时优先报告长度或目录字段错误。
- 类型显示名保留 `format_type` 原文。含 NUL、仅含空白和指定不可见字符的类型名或无效 OID 都会报错。通过这些检查后，若类型名含控制字符、方向控制符或行段分隔符，该列只读，作为主键时也不能用于定位更新。正常组合字符、变体选择符和连接符不受影响。
- 列查询沿 `typbasetype` 递归解析多层域，合并各层 `typnotnull`，按最终 OID 识别只读的 `bytea` 和 `bytea[]`。缺失基础 OID 时解码失败。未展开数组元素域和复合类型内部结构。视图、物化视图、生成列和非主键的 `GENERATED ALWAYS` 身份列只读。身份主键仍可用于定位其他列的更新。

PostgreSQL 驱动在准备固定目录语句后、绑定前核对参数个数和类型，执行前还核对结果列数和类型，**零行也检查**。要求 `TEXT` 的位置不接受 `NAME`、`VARCHAR`、`BPCHAR` 或 `UNKNOWN`，绑定参数也不接受 `BYTEA`。兼容服务器也须满足此约定。

| 目录 | 参数（按绑定顺序） | 结果（按返回顺序） |
| --- | --- | --- |
| 库 | 无 | `TEXT` |
| 表 | 无 | `TEXT`、`TEXT`、`BOOL` |
| 列 | `TEXT` 模式、`TEXT` 表 | `TEXT`、`TEXT`、`BOOL`、`INT4`、`BOOL`、`OID` |
| 索引 | `TEXT` 模式、`TEXT` 表 | `TEXT`、`BOOL`、`TEXT` |

驱动继续逐行校验列数。视图、可空、只读、索引唯一性标志只接受二进制 `BOOL` 的单字节 0 或 1。类型错误、NULL、长度或字节值异常均导致整次读取失败。普通查询仍按文本协议解码。

直接使用 `db-core` 时，四个方法按下列规则处理参数。详见 [九种方言的目录查询与边界验证](docs/parallel/dialect-hardening5.md) 和 [域类型、关系类别与索引关联](docs/parallel/dialect-hardening6.md)。

- `databases_query(None)`、`tables_query(None)` 沿用 `metadata_sql()` 的无参模板。`Some("")` 报错。传入有效的 `Some(name)` 时分别按库名或下表范围做等值筛选，名称作为单个参数绑定，`%`、`_` 按原值处理，不会切库。
- PG 系库清单主查询使用 `pg_catalog.has_database_privilege(datname, 'CONNECT')`，仅列允许连接且有权限的非模板库。权限备用查询在返回值和筛选条件中都使用 `pg_catalog.current_database()`。函数名显式限定到系统目录，避免依赖会话的模式搜索顺序。
- 无论是否筛选，表清单都使用相同的类别限制。PostgreSQL、KingbaseES、openGauss 和 GaussDB 的主查询只列 `BASE TABLE` 和 `VIEW`，备用查询在 `relkind` 条件外用 `relpersistence <> 't'` 排除临时表。两种查询均用 `NOT LIKE 'pg!_toast%' ESCAPE '!'` 排除字面前缀 `pg_toast`，保留 `pgXtoast` 和 `pg中toast_42`。
- PG 系按名称查列时，主查询只取普通表、分区表、视图、物化视图和外部表（`relkind` 为 `r/p/v/m/f`）。表清单的范围不变。列自身或沿 `typbasetype` 递归找到的任一层域声明非空，列就不可空。查询用 `UNION` 去重，不沿数组元素传播约束，仍按原 OID 和修饰符显示类型。备用查询沿用 `information_schema.columns` 的可空性和通用类型。
- MySQL、OceanBase MySQL 租户和 TiDB 的主查询与 `SHOW FULL TABLES` 备用查询都只列当前库的 `BASE TABLE`、`VIEW` 和 `SYSTEM VIEW`。列主查询在 `LEFT JOIN` 的 `ON` 条件中用 `k.REFERENCED_TABLE_NAME IS NULL` 排除外键记录，仍保留只参与外键的列，主键序号为 0。索引备用查询用 `u.REFERENCED_TABLE_NAME IS NULL` 避免同名外键列混入主键或唯一键。
- MySQL 系索引主查询按索引名和序号排列，保留 `STATISTICS` 中列名为 NULL 的表达式位置。方言层未增加表达式解析或驱动解码。
- 达梦索引主查询关联索引所有者、索引名、表所有者和表名。当前用户的备用查询也同时核对索引名和表名。条件放在 `LEFT JOIN` 的 `ON` 中，缺少匹配列时仍返回索引，列名和位置为 NULL。两种查询都分别绑定表所有者和表名，即使二者同名。备用列查询只覆盖当前用户的对象。
- `columns_query(&table)`、`indexes_query(&table)` 复用 `table_params` 的校验和绑定次序。缺少必需的模式或所有者会报错，不能改查其他同名表。

| 策略 | 表清单筛选范围 | 列、索引绑定顺序 | 目录权限不足时可用的备用查询 |
| --- | --- | --- | --- |
| MySQL 系 | 当前库 | `?` 表，模式留空 | 当前库、`SHOW FULL TABLES`、省略主键联查的列、可见主键及唯一约束 |
| PG 系 | 模式 | `$1` 模式、`$2` 表 | 当前库、有权读取的表和视图、通用列类型、可见主键及唯一约束，索引定义留空 |
| 达梦 | 所有者 | `?` 所有者、`?` 表 | 当前库及当前用户的对象、列和索引，保留所有者限制 |
| SQLite | 仅 `main` | `?` 表，模式留空 | 无备用查询 |

调用方仅在确认系统目录访问权限不足时，才应以相同参数执行一次备用语句。空结果、超时、连接或语法错误均不触发降级。降级列的主键序号为 0，表示主键未确认。**降级结果只供浏览**，不能据此允许编辑或断定没有普通索引。

`table_from_metadata` 接受类别标签首尾的水平空白（含制表符），忽略 ASCII 大小写匹配完整标签。`SYSTEM VIEW`、`MATERIALIZED VIEW` 也标为视图。未知类别或夹带隐藏字符时报错。LF、CR、CRLF、VT、FF、NEL、U+2028、U+2029 即使在首尾也会被拒绝。显示标签选方言的 `from_label_or` 仍按原规则处理。详见 [方言元数据约定](docs/parallel/dialect-meta.md)。

### 元数据快照的 JSON 往返（`db-core`）

`Table` 原已支持双向 Serde。`Column`、`Index` 和 `Structure` 现在也能按原有字段名反序列化，目录 SQL 和序列化格式不变。`Response::Structure` 输出的 JSON 可直接读为 `Structure`。

| 类型 | JSON 必填字段 | 读取约定 |
| --- | --- | --- |
| `Table` | `schema`、`name`、`view` | 无模式时传空字符串，保留视图标志。 |
| `Column` | `name`、`dataType`、`nullable`、`pk`、`readOnly` | `pk` 为 0 表示主键位置未知或未指定，正数从 1 起算。 |
| `Index` | `name`、`unique`、`definition` | 定义按原文保留，允许显式空串。 |
| `Structure` | `columns`、`indexes` | 两个有序数组，空结构写作 `{"columns":[],"indexes":[]}`。 |

直接读取 JSON 文本时，已知字段缺失、为 `null` 或重复均报错。嵌套列或索引损坏时整份读取失败，额外字段忽略且不回写。重名列各自的位置、类型和只读标志均保留。`keys()` 按主键位置排序，不改变列序。

快照保留长名称和未知类型原文。标签缺失、为空或仅由空白、默认可忽略字符和格式字符组成时，`column_type_or_text` 显示 `TEXT`。标签中只要有 C0、DEL、C1、U+2028 或 U+2029，也会回退到 `TEXT`。正常标签逐字保留。显示回退不补齐缺失字段，也不改变原生类型、可空性、只读状态或 DDL 转换。生成 SQL 仍要按方言检查名称，编辑前仍需驱动重读结构。详见 [元数据模型往返与边界](docs/parallel/metadata-hardening.md)。

### 建表 DDL（仅 `db-core`）

通过 `DatabaseKind::dialect()` 或 `Driver::dialect()` 取得方言，调用 `create_table_sql(&table, &columns)` 生成一条不带末尾分号的 `CREATE TABLE`。仅生成 SQL 文本，尚未接入驱动、IPC 或建表界面。九种数据库共用上述四组方言策略，国产库实机语法尚未验收。

- 调用方需提供 `Table` 和一组 `DdlColumn`，显式选用逻辑类型 `DdlType` 和可选的字面量默认值 `DdlDefault`。生成器校验并引用标识符，拒绝视图、空列集、重复列名、非法长度或精度。复合主键按从 1 开始的连续序号生成。
- 需要唯一键时调用 `create_table_sql_with_unique_keys(&table, &columns, unique_keys)`。第三个参数类型为 `&[&[&str]]`，例如 `&[&["tenant", "code"], &["alias"]]` 依次生成一组复合和一组单列的匿名 `UNIQUE` 约束。传 `&[]` 与原入口等价。
- 每表至多一列整数自增，不能指定默认值。MySQL 系要求该列排在主键首位，PG 系用 `SERIAL` 或 `BIGSERIAL`，SQLite 要求单列整数主键，达梦暂不支持自增。声明唯一键或普通索引不会放宽这些要求。唯一键保留列的可空性，多行 NULL 的判重规则由目标库决定。
- PG 系拒绝与 `ctid`、`tableoid`、`xmin`、`xmax`、`cmin`、`cmax` 完全同名的列。文本默认值按转义前的字符数校验，拒绝 NUL，单引号双写。含反斜杠时 MySQL 系用 UTF-8 十六进制字面量，PG 系用显式转义字符串，SQLite 和达梦用标准字符串。MySQL 系遇到 Ctrl+Z 也用十六进制。详见 [唯一键、名称和默认值示例](docs/parallel/ddl-hardening.md)。

#### 普通索引与原生类型转换

`create_table_sql_with_indexes(&table, &columns, unique_keys, indexes)` 返回 `db_core::Result<(String, Vec<String>)>`。第一项为建表语句，第二项为按输入顺序生成的独立 `CREATE INDEX` 语句，均不带末尾分号。第四个参数 `&[(&str, &[&str])]` 提供索引原名和有序列名，传 `&[]` 得到空列表。即使仅最后一个索引校验失败，也不会返回部分 SQL。

| 策略 | 有模式时限定的对象 | 名称查重与列引用匹配 | 索引名限制 |
| --- | --- | --- | --- |
| MySQL 系 | 仅表名 | 按 Unicode 小写比较 | 禁用 `PRIMARY`，忽略 ASCII 大小写 |
| PG 系 | 仅表名 | 区分大小写 | 不能与本表同名 |
| SQLite | 仅索引名 | 仅忽略 ASCII 大小写 | 禁用 `sqlite_` 前缀，不能与本表同名 |
| 达梦 | 索引名和表名 | 区分大小写 | 按方言校验原名 |

每组唯一键或普通索引至少引用一列，拒绝未声明列、组内重复列、索引重名及主键、唯一键和普通索引之间的相同列序。允许共享部分列或换序。声明与引用均受方言长度限制，输出采用声明时的列名。MySQL 系和达梦禁止直接用 `Text`、`Binary` 作上述键或索引。

调用方可显式用 `DdlType::from_native_or_text` 转换完整类型名，忽略 ASCII 大小写。例如 `int8` 转为 `BigInt`，`VARCHAR2(40)` 转为 `VarChar(40)`，`NUMBER(17,4)` 转为 `Decimal { precision: 17, scale: 4 }`。只给精度时小数位为 0。空白、未知类型、数组、不支持的修饰符或无法解析的参数回退为 `Text`（达梦生成 `CLOB`，其余生成 `TEXT`），可能丢失语义。原始字符串不拼入 SQL，可解析的长度、精度和小数位仍须通过目标方言校验。详见 [索引语法与类型转换示例](docs/parallel/ddl-hardening2.md)。

例如，`VARCHAR2`、`varchar` 和 `character varying` 的长度超过方言建表上限时，显示仍保留原标签。超限长度在 4,294,967,295 以内时仍能解析为 `VarChar`，建表校验会拒绝该长度。从 4,294,967,296 起，显式映射回退为 `Text`。`NUMBER`、`DECIMAL`、`NUMERIC` 的精度和小数位也有这两个边界。参数中逗号后出现制表符或换行符时，显示回退为 `TEXT`，直接解析原文时仍会去掉参数首尾空白。

驱动返回的 `db_core::Structure` 缺少默认值和自增信息。`db_io::structure::Structure` 可保存调用方提供的默认值，但两者都不能直接还原建表语句。生成器不解析 `Index::definition`，不支持排序方向、表达式索引、前缀长度、命名约束、外键、生成列和任意默认表达式。执行前还需核对目录重名、隐式索引名及索引长度。详见 [DDL 类型映射](docs/parallel/ddl-gen.md)。

## MCP 服务

构建后运行 `target/debug/db-mcp`，每行收发一条 JSON-RPC 2.0 消息。先发 `initialize`，再发不带 ID 的 `notifications/initialized`，随后用 `tools/list` 发现工具。stdout 仅写响应，stderr 单独写审计。握手示例及参数见 [MCP 接口说明](docs/parallel/db-mcp.md)。默认独立程序仍使用无连接的 `Disconnected` 执行器，宿主接入真实执行器后可使用 Redis 工具。

| 工具 | `arguments` 必填字段 | 行为与可选字段 |
| --- | --- | --- |
| `list_connections` | 无 | 可省略 `arguments` 或传 `{}`。只列已授权连接的 ID、名称、驱动和权限。 |
| `list_tables` | `connection_id` | 列出默认库的表和视图，不能另传库名。 |
| `describe_table` | `connection_id`、`table` | 查看列和索引。PostgreSQL 另需非空 `schema`，MySQL 和 SQLite 只能省略或传空串。`view` 为布尔值，默认 `false`。 |
| `run_query` | `connection_id`、`sql` | 检查单条 SQL。原文含首尾空白最多 65,536 个 UTF-8 字节，拒绝全空白或含 NUL 的文本。 |
| `list_keys` | `connection_id` | Redis `SCAN` 分页，支持 `cursor`、`pattern` 和 `count`，返回键类型与 TTL。 |
| `get_key` | `connection_id`、`key` | 分页读取 Redis 键值，支持 `cursor` 和 `limit`，不执行 `KEYS`。 |
| `delete_key` | `connection_id`、`key` | 读写授权下删除单个键。只读授权拒绝。 |
| `expire_key` | `connection_id`、`key`、`ttl_seconds` | 读写授权下设置 TTL，`-1` 表示取消过期。 |
| `run_redis_command` | `connection_id`、`command` | 使用 Redis 命令策略执行。危险命令拦截，只读授权仅允许只读白名单。 |

**独立程序没有连接和授权，不读取桌面配置，不打开数据库。** `list_connections` 返回 `[]`，其余工具通过通用参数校验后均返回 `unauthorized`。宿主需实现 `Executor` 并显式授权，默认权限为只读。工具层每次调用先刷新授权，发现连接消失或快照不符即撤权。宿主还需在编辑或删除时调用 `Server::revoke(id)`，包括只改密码或两次检查之间改回原值的情况。

### MCP 标准输入分帧与恢复

每帧是以 LF 分隔的 UTF-8 JSON 文本。服务不实现 `Content-Length` 模式，也不按声明长度预分配、等待或跳过正文。单独的 CR 不分帧。**每个输入帧最多 1 MiB（1,048,576 字节），包括行尾**。LF 占 1 字节，CRLF 占 2 字节。恰好到限且以 LF 结束时立即处理。无换行的非空末帧在 EOF 时处理一次，空输入不产生响应。

| 输入 | 处理结果 |
| --- | --- |
| 超长帧，包括仅因追加 LF 超限 | 排空至 LF 或 EOF，整帧只返回一次 `-32600`，ID 为 `null`。帧尾不作为新请求执行。 |
| 未超限的空行、纯空白、非法 UTF-8、截断 JSON 或同一行两个 JSON 值 | 该帧返回一次 `-32700`，ID 为 `null`。 |

例如 `Content-Length: 0`、随后的空行和下一条 JSON 会分别按三行处理，前两行返回 `-32700`，下一条请求仍可正常响应。长度检查先于解析。握手等待确认时，恰好到限的有效 `notifications/initialized` 通知静默生效。超出 1 字节则返回 `-32600`，后续 `tools/list` 仍返回 `-32002`。

读取器在每个输入块中只扫描当前帧剩余额度内的字节。若额度内没有 LF，且同块还有字节，**立即清空已缓存的帧前缀**，从首个未扫描字节开始排空。即使额度用在四字节字符中间，也先判超限。到首个 LF 或正常 EOF 才报告一次超限，同块中 LF 后的字节留给下一帧。排空没有超时。

若到块尾时恰好用完额度且仍未遇到 LF，读取器会等下一次读取。此时正常 EOF 会交付末帧，追加一个 LF 则超限。若最后 2 字节正好容纳 CRLF，该帧立即交付。详见 [同块超限判定与末帧恢复](docs/parallel/mcp-frame-hardening6.md)。

超限前仍需缓存前缀。只有实际写入将超过 512 KiB 且容量不足时才预留至 1 MiB。`Vec::clear` 将长度归零，保留容量供下一帧复用，不擦除底层内存。详见 [超限清空与跨帧恢复](docs/parallel/mcp-frame-hardening5.md)。

每条响应追加 LF 并刷新。读取或排空时遇到 `Interrupted` 会重试。若读取器返回 `UnexpectedEof`，即使已收到恰好到限或超限的无换行数据，也会透传 I/O 错误，不交付末帧或补发错误响应。读取、排空或响应写入失败时清空当前行缓冲并停止处理。详见 [分帧边界与恢复](docs/parallel/mcp-frame-hardening2.md)、[缓冲容量](docs/parallel/mcp-frame-hardening3.md) 和 [逐块排空与 EOF](docs/parallel/mcp-frame-hardening4.md)。

### MCP 请求、通知与握手

每帧只接受一个 JSON-RPC 2.0 对象，不支持批量。服务按下表顺序检查。响应只含 `result` 或 `error` 之一，并回传 `jsonrpc` 和 `id`。错误也可能回传合法 ID，请使用不含敏感信息的关联值。

| JSON 解析成功后的条件 | 处理结果 |
| --- | --- |
| 顶层非对象，或显式 `id` 类型非法 | `-32600`，ID 为 `null`。 |
| `jsonrpc` 不是字符串 `"2.0"`，方法名缺失或非法，或含 `result`、`error` 任一字段（即使为 `null`） | `-32600`，保留合法 ID，缺失则为 `null`。 |
| `params` 或其中的 `_meta` 存在但不是对象 | 请求返回 `-32602`，通知静默。此检查先于分派和握手状态检查，不刷新授权、不写工具审计。 |
| 格式合法且省略 `id` | 通知静默，不调用工具。仅在等待确认时收到有效的 `notifications/initialized` 通知才进入就绪状态。 |
| 未就绪时请求 `tools/list` 或 `tools/call` | `-32002`。 |
| 方法名合法但未知，或带 ID 调用 `notifications/initialized` | `-32601`，不进入工具层。 |

- **请求 ID**　接受字符串（含空串）和 `serde_json` 解码为 `i64` 或 `u64` 的整数，保留类型和值。显式 `null`、布尔值、数组、对象及浮点数均非法。当前版本将 `-0`、`1.0`、`1e0` 解码为浮点数，返回 `-32600`。`1e999` 在 JSON 解析阶段返回 `-32700`。
- **方法名**　解码后适用下节的名称校验，保留大小写和首尾空格。仅由空白、默认可忽略字符和格式字符组成，或夹有 U+2028、U+2029 的方法名会返回 `-32600`，不写工具审计。请求的其他字段合法时，`"Ping"`、`"ping "` 和 128 个表情字符会得到 `-32601`，129 个表情字符得到 `-32600`。
- **握手**　省略 `params` 等价于空对象。分派前移除对象形式的 `_meta`，`ping`、`tools/list` 和初始化确认通知要求其余参数为空。无 ID 的 `initialize` 不启动握手。首次初始化字段错误返回 `-32602`，可重试。成功后重复初始化返回 `-32600`。详见 [JSON-RPC 校验顺序与错误边界](docs/parallel/rpc-hardening.md)。

### MCP 参数校验与审计

- **工具名和参数**　`tools/call` 的字符串 `params.name` 在 JSON 解码后须精确匹配四个工具名之一。其他字符串返回 `-32602`，审计记 `unknown_tool`。提供 `arguments` 时必须是对象，拒绝多余字段、显式 `null` 和错误类型。`_meta` 对象只放在外层 `params`，嵌套值不能补齐必填项或改变权限。
- **名称校验**　方法名、连接 ID、表名和非空模式名各限 128 个 Unicode 标量值，拒绝空名称、控制字符、行分隔符 U+2028 和段落分隔符 U+2029。判空时忽略空白、Unicode 16.0 默认可忽略字符（`Default_Ignorable_Code_Point`）和格式字符（`General_Category=Format`），后者额外覆盖 32 个字符。与可见文字混用时原样保留并计长。工具名和参数键仍须精确匹配。
- **授权匹配**　`Server::grant` 同样检查连接 ID，匹配时不做归一化。工具参数中的非法名称在查授权前返回 `-32602`，审计原因优先记 `too_long`，长度合规但名称非法时记 `invalid_value`。PostgreSQL 的 `schema` 省略或传空串时，仍在授权后判为缺失。SQL 文本使用独立规则。详见 [名称、授权和审计边界](docs/parallel/mcp-tools-hardening3.md)。
- 已就绪的 `tools/call` 通过 RPC 校验后先刷新授权，再校验通用参数、查询连接授权，最后检查驱动的模式要求或 SQL 策略。未授权与不存在的连接统一返回 `result.isError=true` 和 `unauthorized`。调用宿主执行器前须成功写入并刷新 `executing` 审计。执行器报错时只返回工具错误 `execution_failed`，响应类型不符返回 `-32603`，不回显原始错误或错配数据。
- 未知工具和非法工具参数返回 JSON-RPC `-32602`。工具层的 `invalid_params` 审计含 `reason` 和可选的固定字段名 `field`，不记录 SQL、表名或多余键名。授权前 `connection_id` 和 `access` 均为 `null`，授权后可记录已批准的连接 ID 和权限。详见 [工具校验与六类拒绝原因](docs/parallel/mcp-tools-hardening.md)。
- **审计中的连接 ID**　精确匹配白名单后、首次审计前检查已授权 ID。若最后一个 `@` 前有 `:`，或含独立的口令赋值键，审计将 `connection_id` 置为 `null`，保留 `access`、工具名和结果分类。共检查 11 个键，含 `password`、`passwd`、`pwd`、`pgpassword`、`mysql_pwd`、`password1` 至 `password3`、`sslpassword`、`MYSQL_PASSWORD` 和 `MYSQL_ROOT_PASSWORD`。忽略 ASCII 大小写差异，不读取环境变量。
- **键名边界**　从每个等号向前检查，跳过键尾空白和不可见字符。默认可忽略字符和格式字符既可分隔前一个单词，也可出现在键内。普通空格不能把两个词拼成键，紧邻键首的字母、数字和下划线仍算键的一部分。详见 [口令键边界与空格转义](docs/parallel/mcp-tools-hardening6.md)。
- **审计转义与限制**　保留的 ID 中，默认可忽略字符、格式字符和 16 个非 ASCII 空格分隔符（`Zs`）写为 JSON 的 `\uXXXX` 转义，补充平面字符用一对代理项表示。普通空格原样保留。转义可逆。置空规则可能隐藏合法 ID，也可能漏掉自定义密钥或其他编码。白名单、执行器和 `list_connections` 仍使用原 ID，宿主须提供非敏感 ID 和显示名。详见 [审计转义](docs/parallel/mcp-tools-hardening4.md) 和 [格式字符与误贴凭据的处理](docs/parallel/mcp-tools-hardening5.md)。
- 审计写入或刷新失败时，工具层只向宿主报告固定的 `MCP audit write failed`，不传递底层错误文本。执行前的 `executing` 刷新失败会阻止执行。若随后审计恢复，服务记录 `internal_error` 并返回 `-32603`。若最终审计也失败，请求可能没有响应，审计末行可能不完整。执行后的审计错误不会撤销已生效的操作，也不会自动重试。

### MCP 的 SQL 拦截

`run_query` 刷新授权后先校验参数。SQL 原文含首尾空白最多 65,536 个 UTF-8 字节。恰好到限的全空白文本记 `invalid_value`，超限优先记 `too_long`。两者均返回 JSON-RPC `-32602`，审计为 `invalid_params`、`field=sql`，连接 ID 和权限为空。参数有效但未授权时只返回 `unauthorized`。通过授权后才按已批准的驱动和权限检查 SQL，此时恰好到限的纯注释返回 `unsupported_sql`。此策略不作用于应用内查询编辑器。

下表列出已授权请求的常见结果。词法检查优先于命令分类。策略拒绝时返回 `result.isError=true`，记录一次拒绝原因，执行器零调用。放行时先写入并刷新 `executing` 审计，向宿主执行器交付一次 SQL 原文，执行成功后记录 `ok`。

| 单条 SQL 或输入情形 | 只读授权 | 读写授权 |
| --- | --- | --- |
| 普通 `SELECT`、只读 `WITH … SELECT`，可用括号包裹整条查询 | 放行 | 放行 |
| 普通 `INSERT`（含只读查询源），或外层条件通过下述检查的直接 `UPDATE`、`DELETE` | `read_only` | 放行 |
| `UPDATE`、`DELETE` 的目标、来源、赋值或条件残缺，外层 `WHERE` 缺失、错位或重复，或 `IN`、`NOT IN` 清单为空 | `read_only` | `missing_where` |
| `UPDATE`、`DELETE` 的整个条件或完整的 `OR` 分支命中下述简单恒真形式 | `read_only` | `unsupported_sql` |
| `DROP`、`TRUNCATE` | `destructive_sql` | `destructive_sql` |
| 写入型 CTE、`WITH` 后接写入、`REPLACE`、`SELECT INTO`、锁定读、`CREATE`、`ALTER`、授权命令 | `unsupported_sql` | `unsupported_sql` |
| 查询分支为空、同层查询直接拼接，或只读查询中命中危险函数调用 | `unsupported_sql` | `unsupported_sql` |
| `INSERT OR REPLACE` 或直接 `INSERT` 的查询源含写入型 CTE 或额外 `INTO` | `read_only` | `unsupported_sql` |
| 直接写入的表达式、谓词、来源或 `RETURNING` 含危险调用、写入型 CTE 或拼接查询，或直接写入后拼接独立查询 | `read_only` | `unsupported_sql` |
| 顶层结束分号后还有语句或第二个分号 | `multiple_statements` | `multiple_statements` |

- **目标与赋值**　检查 PostgreSQL 的 `ONLY` 目标及 `FROM`、`USING` 来源，拒绝空括号或只剩别名的写法。MySQL 的 `LOW_PRIORITY IGNORE` 和 SQLite 的冲突动作不能代替更新目标。按同层逗号逐项检查 `SET` 赋值两端，跳过行目标、函数和子查询内部的逗号及等号，区分 `IS DISTINCT FROM` 和来源表。
- **外层条件**　注释、引号、限定列名和子查询中的 `WHERE` 不算外层过滤。外层 `WHERE` 须在 `UPDATE … SET` 的赋值或 `DELETE … FROM` 的目标之后，检查到外层 `RETURNING`、`ORDER`、`LIMIT` 之前为止。拒绝重复的 `WHERE`、空组、空 `EXISTS`、缺少操作数的比较或 `OR` 分支，以及空的 `IN` 清单。SQLite 的 `NOT IN ()` 可能匹配全部行，也会被拒绝。
- **过滤条件缺项**　拒绝缺少游标名的 `CURRENT OF`，以及分支开头缺少左操作数的 `IN`、`IS`、`LIKE`、`BETWEEN`。SQLite 的 `like(pattern, value[, escape])` 函数形式仍可用。
- **简单恒真条件**　逐层拆开括号嵌套的完整 `OR` 分支。MySQL 也按逻辑或检查连续的 `||`，PostgreSQL 和 SQLite 仍按拼接处理。整个条件或一个完整分支为 `TRUE`、整数 1，或命中相同字面量比较时会被拒绝。`(id=1 OR TRUE) AND tenant=3` 仍有其他约束，不触发此规则。
- **字面量比较**　除十进制整数的 `=`、`==` 比较外，还检查布尔值比较，以及 `IS`、`IS NOT DISTINCT FROM`、`<=>` 的恒等比较。`NULL IS NULL` 会被拒绝，`NULL = NULL` 不按恒真处理。整数可带括号、前导加号和前导零，按数字文本比较，不受机器整数范围限制。单引号字符串按原文字节比较，`'a'='a'` 命中，`'a'='A'`、字符串与整数比较、引号标识符比较不按恒真处理。
- **CTE**　逐层检查查询体和主查询。可选列清单必须非空，每项只允许一个普通或带引号的词元。后续的只读查询不能抵消内层写入。
- **查询分支**　同层相邻查询须用独立的 `UNION`、`INTERSECT` 或 `EXCEPT`（可带 `ALL` 或 `DISTINCT`）连接，`t.union` 不算连接符。拒绝缺失的分支、空查询头、空括号投影、仅剩 `ALL` 或 `DISTINCT` 的 `SELECT`，以及 CTE 或集合分支中含空行的 `VALUES`。仍允许标量子查询和 `VALUES ROW(…)`。读写授权下也允许 `INSERT … SELECT` 和 MySQL 直接插入默认行的 `INSERT INTO t VALUES ()`。
- **同层拼接**　查询后直接接 `VALUES`、`TABLE` 或主查询带括号的 CTE 会被拒绝。显式别名、嵌套的 `VALUES`、`TABLE` 或已分组查询后也不能直接拼接另一查询。`INSERT … VALUE (…)`、`INSERT … TABLE …` 之后另接 `SELECT` 也会被拒绝。数字、集合分支、`VALUES` 行或带括号的 `INSERT` 查询源后，不能直接拼接另一条括号查询。仍允许目标和表别名的列清单、标量子查询、带引号函数的子查询参数、`WITH ORDINALITY`、`WITH TIES` 和 PostgreSQL 的 `DISTINCT ON (…) (SELECT …)`、`OVERRIDING … VALUE`。
- **危险函数**　三种驱动共用 **130 个**精确匹配的名称，包括 PostgreSQL 大对象操作 `lo_get`、`lo_open`、`lo_close`、`loread`、`lo_lseek`、`lo_lseek64`。完整名称的下一个词元为左括号才命中，支持混合大小写、模式限定、方言引号和中间的普通注释。字符串、注释、同名普通列和别名不触发。另按参数检查 `LAST_INSERT_ID`，有参时拒绝，无参或括号内只有普通注释时允许读取。详见 [括号查询、写入条件与危险调用](docs/parallel/mcp-sql-hardening5.md)。
- **自定义转义**　对 PostgreSQL 的 `U&"…"` 后接 `UESCAPE` 和调用括号的形式直接拒绝，不解码函数名。转义字符串跨行拼接时仍检查后面的调用括号。普通转义列名可通过。详见 [嵌套条件与转义函数名](docs/parallel/mcp-sql-hardening4.md) 和 [嵌套查询、恒等比较与大对象调用](docs/parallel/mcp-sql-hardening6.md)。
- **多语句优先**　顶层结束分号后仍有词元或分号时，即使首句不完整或含危险调用，仍优先返回 `multiple_statements`。详见 [分支检查、函数匹配与拒绝顺序](docs/parallel/mcp-sql-hardening3.md)。
- **分隔和注释**　只允许一个可选的顶层末尾分号，之后可有普通注释和 ASCII 空白。拒绝开头或括号内的分号、嵌套或可执行块注释、优化器提示、美元引号、未闭合引号和歧义转义。MySQL 的 `--` 后须有 ASCII 空白。拒绝行注释中的 U+0085、U+2028、U+2029，未加引号的词中的非 ASCII 空白和指定的不可见格式字符，以及任何位置的 U+FEFF。

**仍可能放行影响全部行的操作。** 分支测试中，读写授权下的 `WHERE 2 > 1` 仍进入假执行器。MySQL 开启 `PIPES_AS_CONCAT` 后的合法拼接、带列清单的同名表或 CTE、使用自定义转义的普通函数都可能被误拒。词法检查不求值，也不推断排序规则，不能保证语法正确、影响行数受限或函数与触发器无副作用。真实接入时仍需数据库侧的最小权限、只读约束、单语句、超时和资源限制。详见 [SQL 拦截规则](docs/parallel/mcp-sql-guard.md) 和 [第二十六轮的判断边界与审计结果](docs/parallel/mcp-sql-guard-hardening.md)。

## 导入导出库

**界面目前只提供已加载数据的 CSV 文件导出。** `Grid.tsx` 独立生成带 UTF-8 BOM 的文件，无法区分 NULL 和空串，公式前缀规则也与 Rust 库不同。通用导入导出 UI 和 IPC 尚未接入。下表说明 `db_io::Registry::default()` 的默认行为和可选注册项。导出可以借用 `Grid` 的列和行，导入按行回调。

| 格式 | 导出 | 导入 | 数据约定 |
| --- | --- | --- | --- |
| CSV | 默认保留原文，可选电子表格模式及限额 | 默认支持 | 裸空字段为 NULL，`""` 为空字符串。 |
| JSON | 默认按位置导出 | 默认支持位置格式和对象数组 | 位置格式保留重名列与列序，NULL 导出为 `null`。 |
| SQL | 默认每行一条标准 INSERT，可选批量 | 需显式注册对应方言的 `Sql` | 仅解析同一目标的 `INSERT INTO … VALUES`，不执行脚本。 |
| XML | 默认按位置，可选命名标签 | 需显式注册 `Xml` | 支持两种导出布局和无表头的平面记录。 |
| xlsx | 支持 | 默认支持未压缩 ZIP32 | 固定读取 `xl/worksheets/sheet1.xml`，不支持 Excel 常用的 deflate 压缩。 |

[基础格式说明](docs/parallel/db-io.md) 和 [xlsx 导出说明](docs/parallel/xlsx-export.md) 记录了早期实现，当前注册状态见上表。

### 文本导入的可选限额

对 CSV、JSON、SQL 和 XML，显式调用 `registry.import_text_with_limits(format, &mut reader, limit, max_input_bytes, max_line_bytes, on_row)` 才启用这层流式检查。沿用已注册的导入器、格式自身的限额和行回调。SQL、XML 仍需先注册。`Registry::import` 行为不变，二进制 xlsx 继续走原入口。

| 参数 | 计量方式 |
| --- | --- |
| `limit: Option<usize>` | 只计逻辑数据行。引号内换行不增加行数。`Some(0)` 仍可读表头，内置文本格式需完整校验时传 `None`。 |
| `max_input_bytes: u64` | 从本次输入起点累计原始字节，包含起始 BOM、换行、空白、引号、转义、注释和标记。 |
| `max_line_bytes: usize` | 每个物理行单独计原始字节。首行计入 BOM，CR、LF、CRLF 均分行，行结束符不占行内额度。跨行字段逐行计算。 |

两个字节上限都允许恰好到限，0 也生效。解析器前瞻同样受限，重复查看同一字节只计一次。超限返回 `InvalidData`，报告限额及从 1 开始的字节位置，首个超限字节留在读取器中。限行或回调提前停止时，未请求的后缀不触发错误。读取和回调错误原样传递，已交付的行不撤回。

此入口校验原始 UTF-8，拒绝连续两个起始 BOM、残缺或非法序列、UTF-16/32 BOM，保留字段内的 U+FEFF。内置解析器移除一个起始 BOM，自定义导入器需自行处理。空输入或仅有 BOM 时，CSV 和 SQL 返回零列零行，JSON 和 XML 仍要求文档主体。

原始 NUL、其余 C0 控制字符（TAB、CR、LF 除外）、DEL 和 C1 控制字符会被拒绝。JSON 的 `\u0000` 等转义仍由格式解析器解码，写入前需另验解码后的值。[跨行 CSV 示例](docs/parallel/input-hardening.md) 中，带 BOM 的表头占 6 字节，CRLF 占 2 字节，一条跨行记录含末尾 LF 共 10 字节。总量限 18 字节、物理行限 6 字节并设 `Some(1)` 时，恰好读完一条数据，末尾的 NUL 留在输入中。

### 单表结构导入导出（仅 `db-io`）

`db_io::structure::Structure` 复用上表的格式策略。`from_rows` 校验已有记录，`import` 读取完整输入，失败时不返回部分结构。`export` 先校验整表，再按列、索引的顺序分别写出，组内保持原序。下面用 JSON 回读一个复合主键和一个索引。

```rust
use db_io::{structure::{self, DefaultValue, Structure}, Registry};

fn main() -> std::io::Result<()> {
    let registry = Registry::default();
    let mut table = Structure::from_rows(&structure::headers(), [
        structure::column("id", "integer", false, 2, false),
        structure::column("tenant", "integer", false, 1, false),
        structure::column("memo", "text", true, 0, false),
        structure::index("by_id", false, "id"),
    ])?;
    table.columns[2].default = Some(DefaultValue::Null);
    let mut bytes = Vec::new();
    assert_eq!(table.export(&registry, "json", None, &mut bytes)?, 4);
    let decoded = Structure::import(&registry, "json", &mut bytes.as_slice())?;
    assert_eq!(decoded.keys()[0].name, "tenant");
    assert_eq!(decoded, table);
    Ok(())
}
```

表头按顺序使用八字段 `kind, name, data_type, nullable, pk, read_only, unique, definition`。只要有一列指定默认值，导出时就追加 `has_default, default`。十字段记录必须保留末尾两个单元格，即使值为 NULL。所有列都未指定默认值时重新导出八字段。

| 十字段记录 | `has_default` | `default` |
| --- | --- | --- |
| 列未指定默认值 | `false` | NULL |
| 列显式默认 NULL | `true` | NULL |
| 列默认空串或文本 `NULL` | `true` | 对应原文 |
| 索引 | NULL | NULL |

- 导入可交错排列列与索引。允许只有合法表头的空结构，拒绝缺表头或只有索引的结构。主键序号从 1 开始且连续、唯一，0 表示非主键。`keys()` 按主键次序返回列。
- 列名和索引名在各自组内按原文查重，可跨组同名。保留大小写、首尾空格和 Unicode 组合形式。重名错误给出首次和重复出现的逻辑记录号，从 1 开始。单名最多 256 个 UTF-8 字节，列和索引各限 16,384 条。
- `data_type` 必填且不能为 NULL，空串、全空白和未知类型照原文保留。解码后拒绝除 TAB、CR、LF 外的 C0、DEL 和 C1 控制字符，包括 JSON 转义引入的 NUL。类型名不受单名上限约束，与名称、默认文本、索引定义合计最多 16 MiB。结构层不解析方言类型语法。
- `from_rows`、`import` 和 `export` 共用结构检查。即使自定义导入器忽略回调错误继续送行，首次结构校验失败仍会使整次导入失败。格式解析和行宽错误由导入器负责上报。结构预检失败写出 0 字节，格式处理或写入中途失败仍可能留下部分输出。
- SQL 导出需提供目标表，如 `Some(SqlOptions::new("metadata"))`，且结构不能为空。回读 SQL 和 XML 需先注册导入器。SQL 只表示元数据 INSERT，类型、默认文本和索引定义都不执行，也不生成建表 DDL。详见 [结构交换接口](docs/parallel/structure-io.md) 和 [结构校验与格式往返](docs/parallel/structure-hardening.md)。

### CSV

以下规则适用于 Rust 库的 `db_io::Csv`。首条记录是表头，允许空名和重名。空文件或仅有 BOM 时返回零列零行。导入只去掉文件开头的一个 UTF-8 BOM，接受 CRLF、CR、LF 混用及无末尾换行的文件。导出不写 BOM，用 CRLF 结束记录，表头和所有非 NULL 文本都加双引号，内部双引号写两次。

- `,"",NULL,` 依次表示 NULL、空串、文本 `NULL`、NULL。额外空行是一条单列 NULL 记录，多列文件会报行宽错误。引号内换行保留。
- 默认最多 16,384 列，表头和每条数据记录各限 8 MiB。`Csv::with_limits(列数, 记录字节数)` 限制编码后的记录，计入逗号、引号、转义、前缀和字段内换行，排除起始 BOM 和记录结束符。例如单列裸文本 `名` 占 3 字节，导出为 `"名"` 时占 5 字节，记录上限为 3 字节时只能导入。
- `Csv::with_field_limits(列数, 字段字节数, 记录字节数)` 另限每个列名和值解码后的 UTF-8 字节数。双写引号算 1 字节，CRLF 算 2 字节，NULL 和空串均为 0 字节。三个上限均允许恰好到限，设为 0 也生效。需要双向限制时将同一策略分别注册为导入器和导出器。
- 导入行宽错误报告记录起始物理行、数据行号、期望和实际列数及首个缺失或多余的字段位置，均从 1 起算。导出先校验整条记录，宽度或长度错误不会写出该条，底层写入失败仍可能留下部分输出。详见 [CSV 限长示例与错误定位](docs/parallel/csv-hardening.md)。
- **读取中断与结束**　底层 `fill_buf` 返回 `Interrupted` 时重试，取得缓冲区后才探测 BOM、复制和计数。其他读取错误（含 `UnexpectedEof`）原样返回。行回调或导出行源返回 `Interrupted` 时立即停止，避免重复交付或多取一行。一次导入只认首次 EOF，包括探测 BOM、识别单独的 CR 和结束字段时。残缺的起始 BOM 报表头第 1 字段编码错误。
- **双写引号与分块**　引号内的正文可成段读取，跨缓冲区仍区分双写引号和闭引号。每对双写引号占记录 2 字节、解码字段 1 字节。导出预检通过后，按该条编码长度（含 CRLF）分配最多 8,192 字节的缓冲区，合并分隔符、引号、前缀、短文本和转义。长文本沿 UTF-8 字符边界分块，每次写入请求最多 8,192 字节。写完本条才取下一行，短写后失败仍可能留下残缺字符。
- **编码与引号**　普通 `Registry::import` 保留合法 UTF-8 中的控制字符。字段正文在限额内遇到 `C0`、`C1` 或 `F5` 至 `FF` 字节立即返回 `InvalidData`。其他坏序列可能到字段解码或出错时才被发现。已收集的字节确定非法时，编码错误优先于引号错误，位置指向首个坏序列的起始物理行和字段。
- **超限时的读取位置**　CSV 层会消费首个超出字段或记录字节限额的字节，只用限额内的字节判断编码。前缀已非法时先报编码错误，仍能补全时先报超限。若已读到引号，残缺字符就无法补全。另用 `import_text_with_limits` 限制原始字节和控制字符时，该入口会保留首个超限字节。详见 [CSV 停读与报错示例](docs/parallel/csv-hardening3.md)。
- **起始 BOM 探测**　当前缓冲区足以排除 BOM 时，探测不消耗输入。例如开头的 `EF BB BE`（U+FEFE）一次可见时，限 0 列保留全部输入，单独将字段或记录限为 0 字节只消费 `EF`。若缓冲区恰在 `EF` 或 `EF BB` 后结束，探测须提前消费至多 2 字节。排除 BOM 后只在解析器内重放，底层读取器无法回退。
- **列数与字节限额**　导入和导出预检都按列推进。首列先查列数，后续先将分隔逗号计入记录，再检查下一列是否允许出现。前一字段或逗号的字节超限会先于下一列超限报错。直接调用 `write_row` 也会预检。详见 [CSV 列数、字节限额与分块读取](docs/parallel/csv-hardening5.md)。
- **字段和记录同时超限**　导出按编码顺序预检，和导入一样，先报最早超限的一项。同一字节触发两项时先报记录超限。逗号和包围引号只占记录额度，双写引号到第二个引号才占 1 字节字段额度。例如首列写作 `"a"`，字段限 0 字节，记录限 2 字节时在 `a` 处报字段超限，记录限 1 字节时则报记录超限。表头预检失败时不写出任何字节，也不取数据行。

**回读成功不能证明导出完整。** 写入器在一对双写引号之间停止接收数据时，导出返回 `WriteZero`。回读残片时，第一个引号可以充当闭引号。未加引号的末列若从 `-1.25e-324` 截到 `-1.25e-`，正常 EOF 也会按文本交付这一行。相同位置若遇到读取器的 `UnexpectedEof` 或原始字节超限，则只交付此前完整的行。详见 [双写引号中断](docs/parallel/csv-hardening6.md) 和 [CSV 裸数字截断与宽表写入](docs/parallel/csv-hardening7.md)。

**电子表格导出**　默认保留原文。用 `registry.register_exporter("csv", Csv::spreadsheet())` 启用前缀检查。表头和值均检查半角 `= + - @`、全角 `＝ ＋ － ＠` 和小型标点 `﹦ ﹢ ﹣ ﹫`。判断时跳过开头连续的 Unicode 空白、控制字符和 Unicode 16.0 默认可忽略字符（`Default_Ignorable_Code_Point`），包括软连字符和变体选择符。遇到已有单引号、字面双引号或其他可见文字就停止检查。

命中时在整段原文前加一个 ASCII 单引号，保留所有前导字符。负数也会改变，回读保留单引号，再次导出不会重复添加。此选项只能降低公式注入风险，不可信数据仍应按文本导入。详见 [CSV 预检顺序与前缀检测](docs/parallel/csv-hardening4.md)。

同时限长时，导出注册 `Csv::spreadsheet_with_limits(列数, 解码字段字节数, 编码记录字节数)`，回读可用相同参数的 `Csv::with_field_limits`。前缀占用字段和记录各 1 字节。例如 `＝1` 原文占 4 字节，加前缀后占 5 字节，单列记录含包围引号共 7 字节，不计 CRLF。详见 [CSV 示例](docs/parallel/csv-io.md) 和 [前缀与限额边界](docs/parallel/csv-hardening2.md)。

### JSON

导出一个 UTF-8 文档，如 `{"columns":["值","值"],"rows":[[null,""],["001","false"]]}`。导入可带起始 BOM，支持两种布局。

- **列与行**　位置格式要求依次给出 `columns` 和 `rows`，允许空列名和重名列，每行宽度须与表头一致。对象数组按首行键序建列，后续可换序。键按解码后的字符串精确匹配，区分大小写，不做 Unicode 归一化。缺键、多键或重复键均报错，值为 `null` 也占用该键。根容器算第 1 层，位置格式最多 3 层，对象数组最多 2 层。单元格即使是空对象或空数组也拒绝。不支持 NDJSON。
- **值与精度**　只有 `null` 变成 NULL。数字边读边校验，和布尔值一样按原文保存。大整数、`-0` 和 `1.2300E+004` 均不经过浮点转换。带前导零的编号须写成字符串，如 `"001"`。再导出时所有非 NULL 值都是字符串。
- **控制字符往返**　导出将列名和值中的 DEL 和 C1（U+007F 至 U+009F）写为 `\uXXXX`，可经 `import_text_with_limits` 回读。转义增加文件和物理行字节数，解码后文本长度不变。
- **错误位置**　物理行和行内 UTF-8 字节列从 1 起算，完整的起始 BOM 不占列，残缺的 BOM 报错在文件开头。CR、LF 和 CRLF 各算一次换行。非法数字或关键字指向词首，重复键指向重复处的起始引号。普通导入一旦能判定 UTF-8 非法就指向序列首字节，无法配对的代理项转义也立即报错。仍可能补全的标量截断时指向下一个应读字节。读取器及回调错误原样传递。
- **行间截断**　数据行内另报逻辑行号。行数组刚开始或一行已闭合时缺少 `]`，只报物理位置。读过行间逗号才进入下一行。例如 `[{}` 和 `[{},` 均已交付一行，前者报第 4 字节，后者报第 5 字节并标明逻辑第 2 行。详见 [JSON 往返与截断示例](docs/parallel/json-hardening2.md)。
- **首次 EOF**　两种布局的逐字节预读和批量读取在同一次导入中只认首次 EOF。之后追加的字节既不会补全截断的行，也不会被当成已结束文档的尾随数据。读取器主动返回的 `UnexpectedEof` 仍原样传递。
- **分块读取**　普通字符串片段和密集转义每次最多检查 8,192 字节。只复制完整合法的 UTF-8 前缀，跨界或损坏的字符逐个处理。代理项对转义占 12 字节，可跨块解码，出错时只消费已解析的前缀。按缓冲区跳过空格、TAB、CR、LF，保留首个非空白字节供后续校验。跨块的 CRLF 只算一次换行。字符串内的 U+2028、U+2029 不换行。
- **数字与关键字**　每次最多检查 8,192 字节。文本额度用尽时可再查看一个字节。分隔符不占额度，非法续字节报语法错误，合法但超限的续字节留在输入中。`null` 在记录文本额度耗尽后仍可读入，仍须检查结束符。
- **固定成员名**　解码完位置格式的 `columns` 或 `rows` 后必须紧接结束引号。多出的字节留在输入中，错误指向起始引号。直接遇到 EOF 则报截断。只有完整匹配且引号闭合后才判断是否重复。
- **成员与分隔符**　位置表的首个成员名若以 `r` 或 `\u0072` 开头，解码首字符即报期望 `columns`，指向起始引号，后缀未读。表头、位置行或对象中应有下一项时，意外的 `,`、`:`、`]`、`}` 优先于列数或行宽超限报错，并留在输入中。合法的空容器仍可正常结束。
- **文本上限**　默认 16,384 列，单个列名、键或值限 8 MiB，表头和每行各限 16 MiB。按解码后的 UTF-8 字节计，NULL 和空串各计零字节，对象的键和值分开累计。引号、转义开销和格式空白不计入限额。可用 `Json::with_limits(列数, 单值字节数, 记录字节数)` 调整。详见 [JSON 布局](docs/parallel/json-io.md) 和 [解析与限额示例](docs/parallel/json-hardening.md)。
- **列数预检**　导出逐列先检查列数，再累计该列的文本字节。NULL 占一列，计零字节。前一列已超出单值或记录限额时，优先报告该错误。表头失败时不写内容、不取行，直接调用 `write_row` 也在写行间逗号前完成预检。详见 [JSON 预检与分块读取](docs/parallel/json-hardening5.md)。
- **同时超限**　导入和导出均报剩余额度较少的一项，相等时先报单值超限。例如单值限 4 字节，首列 `abcd`，次列 `a🙂`。记录限 5 字节时次列只剩 1 字节，报记录超限。记录限 8 字节时两项均剩 4 字节，报单值超限。失败行不会写出。详见 [JSON 报错顺序与长键示例](docs/parallel/json-hardening3.md)。
- **重复键与限额**　对象键须解码并读完闭引号，才能判定重复。若键的文本额度先耗尽，先报超限。数字原文与等值的转义字符串也可能停在不同位置，例如末位数字超过记录额度时，裸数字的末位未读，转义形式则读完该转义后才报错。详见 [JSON 转义、重复键与宽表](docs/parallel/json-hardening6.md)。
- **分块导出**　单个表头或数据行内合并短字段、引号、逗号和 NULL。行间逗号随下一行的开头一起写出，零列行也如此。长文本按字符边界分块，每次请求写入最多 8,192 字节。写完一行才取下一行。若还有数据待写而写入器返回零字节，导出返回 `WriteZero`，已写前缀保留。详见 [JSON 首次 EOF 与分块写入](docs/parallel/json-hardening4.md) 和 [短标量与多行导出](docs/parallel/json-hardening7.md)。

### SQL 脚本

默认导出器是 `Sql::Standard`，每行一条 INSERT。默认导入返回 `Unsupported`，不消费输入。仅需标准 SQL 导入时调用 `registry.register_importer("sql", Sql::Standard)`。下例为 PostgreSQL 同时启用导入和批量导出。

```rust
use db_io::{ExportOptions, Registry, Sql, SqlOptions};

fn main() -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Postgres);
    registry.register_exporter("sql", Sql::Postgres.batched(100)?);
    let columns = ["备注".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("logs"));
    let rows = [[Some("001".into())], [None]];
    let mut script = Vec::new();
    registry.export("sql", &options, &rows, &mut script)?;
    let mut decoded = Vec::new();
    let report = registry.import("sql", &mut script.as_slice(), None, |_, row| {
        decoded.push(row);
        Ok(())
    })?;
    assert_eq!(report.columns, columns);
    assert_eq!(decoded, rows);
    Ok(())
}
```

- 导出需指定目标表和至少一列，目标列名不能空白或重复。默认按文本写出，保留前导零和时间原文。`SqlType::Number` 要求 JSON 数字语法并保留数字拼写。`SqlType::Boolean` 接受 `1/0`、`t/f` 和 `true/false`，字母忽略大小写。导入裸布尔值返回 `true` 或 `false` 文本，裸 `1/0` 按数字读取。区分 `NULL`、`''` 和 `'NULL'`，双向拒绝 NUL。
- 两个方向应选相同方言。`Sql::Postgres` 用 `E'…'` 处理含反斜杠的文本，`Sql::Mysql` 使用反引号和默认反斜杠转义，要求关闭 `NO_BACKSLASH_ESCAPES`。`Sql::Sqlite` 用 `char(13)`、`char(10)` 拼接换行。
- 只解析 `INSERT INTO [schema.]table [(columns)] VALUES (...), (...)`，不执行脚本。语句间用分号分隔，最后一个分号可省。多条语句须保持目标与列序一致。省略列清单时按首行推断 `column1` 等位置名，不能混用两种写法。值只接受字面量和上述 SQLite 换行拼接。拒绝其他语句、子查询、可执行注释和额外子句。MySQL 的 `--` 后须有空白。
- **按语句限制导入**　直接注册 `Sql` 不设置这两项限额。处理外部脚本时可将上例的导入器改为 `Sql::Postgres.with_import_limits(2, 1024)`，最多 2 列、每条语句最多 1,024 字节，均含边界。列数覆盖显式列清单和推断列。按编码后的 UTF-8 字节从 `INSERT` 首字节计到分号（含），省略分号时计至文件末尾。引号、转义、语句内空白和注释计入，起始 BOM 和语句前空白、注释不计。每条重新计数，首个超限字节留在输入中。可叠加 `import_text_with_limits` 控制整份脚本和物理行的字节数。
- **截断与错误定位**　引号或块注释未闭合、数字截断等返回 `InvalidData`。遇到超限或缺少必要字节时，错误位置从文件第 1 字节算起，含起始 BOM。若输入恰好在合法末元组后结束，无法据此判断是否缺少后续语句。
- **按行数分批导出**　`batched(n)` 的 n 取 1–1,000，越界返回 `InvalidInput`。单条输入可超过 1,000 行。空表默认输出零字节，批量模式只写注释，两者均无法还原列名。导出先校验整行，再分块写入，每块最多 8,192 字节。若单元格无效，导出器不会写入该行或它前面的批次分隔符。详见 [SQL 方言和批量示例](docs/parallel/sql-io.md) 与 [语句限额和截断处理](docs/parallel/sql-io-hardening.md)。

### xlsx 工作簿

**仅接受所有条目均为 stored（方法 0）的单卷 ZIP32。** 即使工作表未压缩，只要其他条目使用 deflate（方法 8），导入也会在首次回调前返回带 `deflate` 提示的 `ErrorKind::Unsupported`。加密、分卷、ZIP64 和其他压缩方法也不支持。

**旧文件兼容性**　旧版直接写入工作表的字面量 `_x0041_` 与 SpreadsheetML 表示的 `A` 无法区分，现在都会读成 `A`。新版导出会保护表头和值中这类字面量的起始下划线，例如写成 `_x005F_x0041_`，回读一次得到原文 `_x0041_`。

- **导出**　逐行写入单张 `Sheet1`，表头始终为文本。零列返回 `Unsupported`，有列无数据保留表头。先校验表头再写 ZIP，每行先校验宽度、长度和 XML 字符再写行标签。NULL 写为空单元格，空串写为内联文本。
- **数字与文本**　符合 JSON 数字语法的非零值，从尾数首个非零位起最多 15 位（含尾零），且规范化十进制指数在 −307 至 307 之间，才写为数值。零按原指数判断。`-1.230E+4` 保持数值，`1234567890123456`、`001`、ISO 日期和类似公式的文本写为 `inlineStr`。尚未用 Excel 或 LibreOffice 验收显示效果和兼容性。
- **导入顺序**　调用 `registry.import("xlsx", &mut reader, limit, on_row)`。先缓存并检查 ZIP，再解析可选的共享字符串表，随后逐行读取 `xl/worksheets/sheet1.xml`。不跟随活动表、不合并多表，也不验证完整 OOXML 包或样式。
- **分块与报错顺序**　普通文本和 CDATA 按 UTF-8 字符边界分段解码，每段最多 8,192 字节。CRLF、字符引用、CDATA 结束符和 SpreadsheetML 转义可跨段，未闭合的实体不能借用后续实体或标签中的分号。片段跨过 32,767 个 UTF-16 代码单元时先检查限额内的前缀。导入时非法数值前缀、导出时限额内的 XML 禁用字符均先于超长报错。
- **ZIP 探测**　起始探测、跨块读取 `PK` 和 64 MiB 边界探测遇到 `Interrupted` 会重试。首次即可排除 ZIP 时返回 `Unsupported`，不消费输入。首块只有 `P` 时消费该字节并计入总量，下一字节若非 `K` 则留在输入中。超出 64 MiB 的首字节也保留。只有 `P` 或 `PK` 时正常 EOF 报 `InvalidData`，读取器的 `UnexpectedEof` 原样返回。
- **归档校验**　首次回调前检查所有条目的中央目录、本地头、扩展字段、大小和 CRC32。即使条目未用到，两处声明的最低解压版本、DOS 修改时间和日期也须一致。时间戳只比对原始字节。以 `/` 结尾或由 DOS、NTFS、Unix 目录属性标识的条目不得携带数据。
- **名称与结束记录**　条目名不能含 NUL。通用标志位 11 置位时，文件名和条目注释必须是 UTF-8，未置位时允许旧编码。遇到形似结束记录的归档注释时，除注释长度、卷号、条目数和目录范围外，还按每条至少 31 字节本地记录、47 字节中央记录及首个目录签名筛选，中央目录只解析一次。归档截断或条目损坏返回 `InvalidData`，分卷和 ZIP64 仍返回 `Unsupported`。
- **空输入**　零字节文件报 `empty xlsx ZIP input`。截断的 ZIP、空工作表 XML 和存在但为空的共享字符串 XML 均报 `InvalidData`。合法的空 `sheetData` 返回零列零行。
- **行与单元格**　首个实际行作表头，可有空名和重名。按 A1 坐标对齐，缺列补 NULL，显式空行保留，跳号不补行。若表头行没有任何单元格，列数为零，后续只允许空行。行号无论显式给出还是推算得到，一旦确定倒退或越界就报错。重复坐标在解析该格类型前即被拒绝，越过表头宽度也报 `InvalidData`。
- **空行也占额度**　读完数据行的开始标签即按表头宽度扣减单元格额度，再解析单元格和复制共享文本。表头宽 16,383 列时，1,024 个空行后仅余 1,024 格。下一行即使首格类型未知，也先报额度不足（`InvalidData`）。详见 [xlsx 分块解码与整行限额](docs/parallel/xlsx-hardening7.md)。
- **直接写行**　调用 `Xlsx.write_row` 时行索引必须严格递增，允许跳号。重复或倒退返回 `InvalidInput`，该行不写出，之后 `finish` 也不能封装残缺文件。通过注册表导出仍连续编号。
- **写入中断**　工作表 XML 用 8,192 字节缓冲区合并小片段，分块写出长字段，每行结束前清空缓冲。CRC32 和偏移量按实际写出字节更新。写入失败后不取下一行，`finish` 也无法补全文件。调用方仍需刷新外层写入器并清理残片。详见 [xlsx 分块、坐标与缓存检查](docs/parallel/xlsx-hardening6.md)。
- **字符串转义**　内联、共享和注音文本的每个 `t` 及 `t="str"` 的缓存 `v`，先做 XML 换行规范化和实体解码，再解码一层 `_xHHHH_`。小写 `x` 后的四位十六进制数表示一个 UTF-16 代码单元。同一元素内可跨注释、处理指令、CDATA 和字符引用拼接，不能跨元素拼接。数值、布尔值和共享字符串索引仍按各自语法校验。
- **解码示例**　`_xD83D__xDE42_` 读成 `🙂`，占两个 UTF-16 代码单元。`_x000D_` 读成回车，缺少结尾下划线的 `_x0041` 保留原文。孤立代理项或解码出 XML 禁用字符（如 `_x0000_`）返回 `InvalidData`，未引用的共享字符串和注音也会检查。详见 [xlsx 字符串兼容性与归档边界](docs/parallel/xlsx-hardening5.md)。
- **共享字符串**　`t="s"` 的索引只接受 ASCII 数字，首尾可带空格、TAB、CR、LF。按 XML 解码片段累计，CDATA、注释、处理指令和字符引用不会重置索引。数字前缀一旦达到或超过实际 `si` 项数就报越界，声明的 `count` 和 `uniqueCount` 不能放宽上限。前导零和首尾空白也计入长度。
- **数值与布尔缓存**　`n`（含省略类型）的非空缓存须为十进制数，允许 `+001.` 和 `.5`，拒绝非有限值、非数字和残缺指数。`b` 只接受 `0`、`1`、`true`、`false`。校验时忽略首尾 XML 空白，返回解码原文。导出另按上面的精度和语法规则判定，`+001.` 和 `.5` 会写成内联文本。
- **缓存报错顺序**　数值和布尔值按 XML 解码片段检查，前缀已确定非法时立即拒绝，在 `</v>` 处检查是否完整。只有 XML 空白的缓存无效，零长度缓存为 NULL。全角数字、Unicode 负号、U+0085 和 U+00A0 均不能替代相应的 ASCII 符号或 XML 空白。
- **空值与日期**　空数值、布尔和日期缓存为 NULL，内联空串、字符串空缓存和共享空串仍为空串。日期和错误值保留原文，不按样式或 `date1904` 换算，再导出不保留原样式。未知单元格类型返回 `Unsupported`。
- **公式类型与组号**　公式类型默认为 `normal`，也支持 `array`、`dataTable` 和 `shared`。`shared` 必须带组号 `si`，其他类型禁止带组号。组号为 0 至 4,294,967,295 的十进制整数，与共享字符串索引无关。重复或错位的公式、工作表根下直属的 `f` 均被拒绝。
- **公式结果**　只读本格缓存，缺失时为 NULL。不求值、不传播结果，也不跨单元格核对组关系。再导出只写值，以 `=` 开头的文本写为内联文本。详见 [xlsx 归档、公式与缓存类型](docs/parallel/xlsx-hardening4.md)。
- **扩展与名称**　工作表、行、共享字符串表和单元格各自只允许一个末尾的 `extLst`，扩展内容不作数据读取。XML 名称按 XML 1.0 第五版检查，限定名至多含一个冒号，开闭标签须全名匹配。工作表元素仍按局部名识别，不解析命名空间绑定。
- **富文本与注音**　每个 `r` 可有一个 `rPr`，随后必须有且仅有一个 `t`。每段 `rPh` 只含一个 `t`，注音之后不能追加显示文本，`phoneticPr` 如有须放在最后。内联和共享字符串的每段注音解码后各限 **32,767 个 UTF-16 代码单元**，不保留注音，也不占显示值的额度。详见 [xlsx 文本、归档与写行边界](docs/parallel/xlsx-hardening3.md)。
- **长度与规模**　导入和导出每个表头字段和单元格最多 **32,767 个 UTF-16 代码单元**，普通汉字计 1，`🙂` 计 2，超限返回 `InvalidData`，不截断。导入按 XML 换行规范化和实体解码后的内容计长，富文本片段合并计数。最大行号为 1,048,576（含表头），最大列号为 16,384（XFD）。
- **公式正文限额**　导入器按解码片段累计每条公式正文的长度，上限也是 32,767 个 UTF-16 代码单元，与缓存独立计数。即使没有缓存，正文超限也会报错。库不保存公式正文。详见 [xlsx 归档、索引与公式边界](docs/parallel/xlsx-hardening2.md)。
- **导入限制**　归档最多 64 MiB、4,096 个条目，补齐后最多 16,777,216 个数据单元格。共享字符串最多 1,048,576 项，按引用累计复制最多 64 MiB。XML 采用 UTF-8 编码，校验 XML 1.0 声明和根元素边界，拒绝 DTD 和自定义实体。最多嵌套 64 层，每个元素最多 128 个属性。详见 [xlsx 导入约定](docs/parallel/xlsx-import.md) 和 [归档校验与精度边界](docs/parallel/xlsx-hardening.md)。

### XML 表格

默认导出带原始表头的 `<table>`，各行按位置写 `<cell>`。默认导入返回 `Unsupported`，不消费输入。两个方向可独立注册。

```rust
use db_io::{Registry, Xml};

let mut registry = Registry::default();
registry.register_importer("xml", Xml);
// 可选。省略此行保留按位置导出。
registry.register_exporter("xml", Xml::named());
```

- 同一个导入器读取两种布局。命名标签带列序号，按原始表头校验，空名、重名和零宽行可往返。单元格 `null="true"` 只允许零长度内容，可含空 CDATA。未标记或标记 `null="false"` 的空元素表示空串。文本保留前导零，导出将 CR 写成 `&#13;` 以便回读。
- 无表头的 `<rows>` 由首行确定列。子元素须同名同序同宽，行属性按名称对齐，可换序，拒绝重名、缺项和多项。同行混用属性和子元素时，在子元素的 `<` 处停止，二者同名也不例外。行属性均为文本，`<row null="true"/>` 中的 `null` 是列名。
- 仅处理 UTF-8 XML 1.0，支持 CDATA、预定义实体和字符引用。实体只解码一层。拒绝 DTD、自定义实体、命名空间、非法字符和嵌套单元格，不加载外部资源。带表头时最多 4 层，无表头时最多 3 层。
- 名称中的冒号和命名空间声明会被拒绝。表头文本可含冒号，普通列名 `xmlns_note` 可用。实体前缀无法匹配五种预定义实体，或字符引用编号超过 U+10FFFF 时立即报错。仍可能合法的编号读到分号再检查 XML 字符范围。
- UTF-8 前缀已不可能组成合法码点时，立即返回 `InvalidData`。空白、ASCII 扫描与逐字节解析共用首次 EOF，之后不再读。完整文档正常结束，声明、属性、表头、CDATA 或标签截断时报 `unexpected end of XML`（`InvalidData`）。首次 EOF 前的底层错误（含 `UnexpectedEof`）原样传递。仅已闭合的行会交付。详见 [XML 引用与截断检查](docs/parallel/xml-hardening2.md)。
- 空输入或只有完整 BOM 时，即使限零行也报缺少根元素，`<rows/>` 可表示空表。空白、注释中的普通 ASCII、字符引用前导零和名称可分块读取，仍受原始字节限额约束。已知标签按字节比对，首个不匹配的字节留在输入中，即使它位于多字节字符内部。
- 注释、推断名称的后续字符、属性值、正文和 CDATA 也可成段读取多字节 UTF-8，每次最多扫描 8,192 字节。分块扫描只消费完整合法的字符，跨块、非法或额度不足时逐字符判定。后续行已填满首行推断的属性列时，在多余键名开始前报 `extra XML attribute`。若同时达到显式列数上限，先报 `XML column limit exceeded`。
- 声明按 `version`、`encoding`、`standalone` 的顺序校验。错位或重复的名称在赋值前报错，非法值在闭引号后立即报错。已有三个声明属性时，在第四个名称前停止。重复的 `format` 或 `null` 在第二个名称前停止。
- 格式标记 `named` 和 NULL 标记 `true`、`false` 逐字符解码，一旦无法匹配就停止，完整关键词后只接受配对的闭引号。无表头行属性中的同名列仍为普通文本。
- 显式表头、推断列名的子元素和位置单元格在读完名称后检查列数，位置单元格还受表头宽度限制。超限时会读完紧邻的 `>`，若名称后是空白则保留该空白和后续属性。
- 两种导出布局均将列名和值中的 DEL 和 C1（U+007F 至 U+009F）写成十进制字符引用，便于经 `import_text_with_limits` 回读。转义增加原始总字节数和物理行长度。XML 1.0 禁用字符仍会被拒绝。
- 单值或记录的文本额度耗尽时，读到 `&` 即报错，引用余下部分未读。尚有额度时按解码后的 UTF-8 字节数计一次。NULL 单元格不接受引用产生的正文。详见 [XML 编码与引用限额示例](docs/parallel/xml-hardening3.md)。
- 原始 CRLF 和 CR 在正文与 CDATA 中归一为 LF，属性中的原始换行和 TAB 转为空格，字符引用保留原值。读到原始 CR 时先检查归一后的 1 字节能否容纳，超限或 NULL 禁止正文时不查看后续 LF。
- 单值与记录均超限时，导入和导出都先报剩余额度较少的一项，持平时先报单值。详见 [XML 重复属性、换行与限额顺序](docs/parallel/xml-hardening4.md)。
- 两种布局都按列预检导出内容。前一列已有错误时，后续多出的列不会掩盖它。若首个放不下的完整字符本身被 XML 禁用，先报字符错误。超限位置之后的非法字符不改变已确定的错误。详见 [XML 分块读取与导出预检](docs/parallel/xml-hardening6.md)。
- 两种导出布局都在同一表头或行内合并标签、短字段与转义文本。长文本和长标签沿 UTF-8 字符边界分块，每次请求写入最多 8,192 字节。每行结束前写完暂存字节，失败时保留已写前缀，不再取下一行，析构时不重试。调用方负责刷新写入器。详见 [XML 停读位置](docs/parallel/xml-hardening5.md) 和 [多字节读取与分块写入](docs/parallel/xml-hardening7.md)。

| 默认限额（含边界） | 适用范围和计量方式 |
| --- | --- |
| 16,384 列 | 仅导入，含两种无表头格式。默认导出允许更宽的表，回读时需相应调高上限。 |
| 8 MiB | 导入和导出的单个列名或值，按解码后 UTF-8 字节计，空串和 NULL 均占 0 字节。 |
| 16 MiB | 导入和导出的表头与每行分别累计。推断列名与首行值分开计，不计标签、注释和 CDATA 定界符。 |
| 256 MiB | 仅导入，从起始 BOM 到末尾空白按原始字节计，含标签、注释及转义写法。导出不设文件总长上限。 |

`Xml::with_column_limit(n)` 只调整导入列数。`Xml::with_limits(列数, 单值字节, 记录字节)` 可用于导入和位置导出，`Xml::named_with_limits` 用于命名导出。`Xml::with_import_limits` 的第四个参数另设原始输入字节上限。零额度也生效。超限或格式错误返回 `InvalidData`。导出在写表头或当前行前校验宽度、长度和字符。详见 [XML 注册与示例](docs/parallel/xml-io.md)，限额以 [第二十六轮 XML 说明](docs/parallel/xml-hardening.md) 为准。

### 限行与失败处理

`Registry::import` 和 `ExportOptions.limit` 的 `Some(n)` 只计数据行。`Some(0)` 不拉取导出行，导入可读取显式表头。JSON 对象数组和无表头 XML 此时无法推断列名，SQL 只读到首个 `VALUES`，省略列清单时返回空列。

达到行数上限后，CSV 停在记录末尾，JSON 和 SQL 在下一分隔符之前停止，XML 保留未读后缀。xlsx 此时已检查 ZIP、共享字符串表及工作表的 UTF-8 编码，但不再解析后续行。例如 `Some(1)` 会跳过后续行中越界的共享字符串索引、错误的类型、公式或缓存。需要检查完整输入时使用 `None`。后续错误不会撤回已交付的行和已写出的字节。调用方需负责事务、检查输出刷新结果并清理失败文件。

## 第四十五轮四项整合验证 · 2026-12-30（历史结果）

Session 30 在 `main@bdd7700` 核对 `db-io` 的第七轮加固，新增 **47 项集成测试**。注册方式、默认限额和界面范围不变。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [CSV](docs/parallel/csv-hardening7.md) | `ab993c4` → `e9ffd40` | 8 | 读取中断重试、裸数字截断、重名宽表合并写入 |
| [JSON](docs/parallel/json-hardening7.md) | `b25c794` → `385e74f` | 10 | 短标量预读、重复键、行间逗号随下一行写出 |
| [XML](docs/parallel/xml-hardening7.md) | `c7480f9` → `8339903` | 12 | 多字节分块、额外属性的停读位置、两种布局合并写入 |
| [xlsx](docs/parallel/xlsx-hardening7.md) | `b8f64ca` → `bdd7700` | 17 | 跨段解码、限额内前缀校验、按表头宽度预扣单元格额度 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,444 项通过、2 项忽略**。 |
| Session 30 本地构建 | 离线 `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **31.67 秒**。核对的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支测试、边界和内存样本的接口调用次数见 [交接文档](HANDOFF.md)。本次未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第四十四轮四项整合验证 · 2026-12-30（历史结果）

Session 29 在 `main@0310321` 核对三种 Rust 驱动和 `db-core` 方言策略的第六轮加固。共新增 **49 项测试**，其中 13 项单元测试、36 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MySQL](docs/parallel/mysql-hardening6.md) | `6619490` → `d6bfefe` | 6 单元 + 6 集成 | 误贴检查、密码限长、目录名、类型化值、截断后报错 |
| [PostgreSQL](docs/parallel/postgres-hardening6.md) | `5958b13` → `3e7f4db` | 6 单元 + 5 集成 | 单层百分号解码、参数描述、目录文本限长与只读类型 |
| [SQLite](docs/parallel/sqlite-hardening6.md) | `bde2a54` → `55d1b54` | 1 单元 + 15 集成 | 路径、提交前复查、歧义主键、语句回滚、自动索引 |
| [方言策略](docs/parallel/dialect-hardening6.md) | `db2e964` → `0310321` | 10 集成 | PG 系关系类别与域、达梦索引关联、MySQL 系表达式位置、分页和类型边界 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,397 项通过、2 项忽略**。 |
| Session 29 本地构建 | 离线 `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **19.59 秒**。核对的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支测试、内存假目录抽查与本地样本复算见 [交接文档](HANDOFF.md)。Session 29 未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第四十三轮四项整合验证 · 2026-12-30（历史结果）

Session 28 在 `main@8fb11b2` 核对了三项 `db-mcp` 加固和一项 `db-core` 加固。共新增 **45 项测试**，其中 1 项分帧单元测试、44 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening6.md) | `ef773da` → `4db3d4b` | 8 集成 | 口令键边界、审计空格转义、原始 ID 授权与撤权 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening6.md) | `a5b9401` → `a719e70` | 1 单元 + 5 集成 | 同块超限、UTF-8 与 CRLF 边界、截断末帧与后续请求恢复 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening6.md) | `e2895f5` → `ca54750` | 15 集成 | 嵌套查询拼接、写入条件、字符串比较、逻辑或与大对象调用 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening6.md) | `3b2b93b` → `8fb11b2` | 16 集成 | PostgreSQL 数字后的参数与美元引号、三种驱动的切分及长输入 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,348 项通过、2 项忽略**。 |
| Session 28 本地构建 | 离线 `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **31.48 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支测试和本地样本复算见 [交接文档](HANDOFF.md)。Session 28 未重跑 Cargo 工作区测试或全量浏览器回归。MCP 未接入真实驱动。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第四十二轮四项整合验证 · 2026-12-30（历史结果）

Session 27 在 `main@3b3f93f` 核对了 `db-io` 四种格式的分块读写和错误处理，共新增 **46 项集成测试**。公开接口、注册方式和默认限额沿用原约定。通用导入导出尚未接入 UI 和 IPC。

| 并行说明 | 功能提交 → 主线 | 新增集成测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [CSV](docs/parallel/csv-hardening6.md) | `f0d037f` → `08bffec` | 9 | 跨块双写引号、字段与记录限额、写入中断后的残片回读 |
| [JSON](docs/parallel/json-hardening6.md) | `d588a4f` → `cc051a5` | 10 | 密集转义、代理项对、重复键、宽表写入与数字原文 |
| [XML](docs/parallel/xml-hardening6.md) | `910a8bf` → `6ad3e38` | 12 | 长标签与补零引用、截断位置、按列预检和字符报错顺序 |
| [xlsx](docs/parallel/xlsx-hardening6.md) | `6f754a6` → `3b3f93f` | 15 | ZIP 探测与超限、行列坐标、数值和布尔缓存、写入中断 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,303 项通过、2 项忽略**。 |
| Session 27 本地构建 | 离线 `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **18.37 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支样本使用内存合成数据，读写器调用次数不代表系统调用次数或耗时。分支测试和边界复算见 [交接文档](HANDOFF.md)。Session 27 未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第四十一轮四项整合验证 · 2026-12-30（历史结果）

Session 26 在 `main@80a5433` 核对了三项 Rust 驱动加固和一项 `db-core` 方言加固。共新增 **52 项测试**，其中 16 项单元测试、36 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MySQL](docs/parallel/mysql-hardening5.md) | `6e1d452` → `f910d6b` | 9 单元 + 6 集成 | 连接参数与错误提示、索引完整性、协议类型及截断后的行 |
| [PostgreSQL](docs/parallel/postgres-hardening5.md) | `3e6f355` → `fdcf2f7` | 7 单元 + 4 集成 | 连接参数、零行目录类型、事务前绑定值校验、十六进制长字段 |
| [SQLite](docs/parallel/sqlite-hardening5.md) | `20101d1` → `1ee48e1` | 16 集成 | Unix 文件替换、无穷大主键歧义、目录解码、查询列名和目录文本限长 |
| [数据库方言](docs/parallel/dialect-hardening5.md) | `862f3a1` → `80a5433` | 10 集成 | PG 系目录函数、MySQL 系同名外键、达梦所有者、分页与类型边界 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,257 项通过、2 项忽略**。 |
| Session 26 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **19.53 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支只用合成数据、内存模拟和临时 SQLite 文件。方言层仍覆盖九种目标，桌面驱动仍为三种。各分支的测试数和抽查结果见 [交接文档](HANDOFF.md)。Session 26 未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第四十轮四项整合验证 · 2026-12-30（历史结果）

Session 25 在 `main@e4dcfbb` 核对了三项 `db-mcp` 加固和一项 `db-core` 加固。共新增 **47 项测试**，其中 1 项分帧单元测试、46 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening5.md) | `78ae7c2` → `2fe8596` | 10 集成 | 格式字符判空与转义、授权匹配、审计中隐藏疑似含凭据的连接 ID |
| [MCP 分帧](docs/parallel/mcp-frame-hardening5.md) | `74c61a7` → `6984e31` | 1 单元 + 6 集成 | 超限即清空前缀、跨块 UTF-8 与 CRLF、刷新失败后的读取位置 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening5.md) | `f3e5c2f` → `8e04512` | 14 集成 | 括号查询拼接、写入条件、恒等比较和危险调用 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening5.md) | `3e8af66` → `e4dcfbb` | 16 集成 | SQLite 句中 BOM、PostgreSQL 编号参数右边界、三种驱动的长输入 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,205 项通过、2 项忽略**。 |
| Session 25 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **31.19 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

各分支只用假数据，测试与边界记录见 [交接文档](HANDOFF.md)。Session 25 未重跑 Cargo 工作区测试或全量浏览器回归。MCP 未接入真实驱动。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十九轮四项整合验证 · 2026-12-30（历史结果）

Session 24 在 `main@b1ee31c` 核对了 `db-io` 四种格式的加固，共新增 **46 项集成测试**。默认注册方式和前端 CSV 下载路径不变。

| 并行说明 | 功能提交 → 主线 | 新增集成测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [CSV](docs/parallel/csv-hardening5.md) | `ba8889e` → `70d3714` | 9 | 列数与字节限额的先后顺序、起始 BOM 分块探测、未读后缀 |
| [JSON](docs/parallel/json-hardening5.md) | `539c998` → `5b4ce73` | 11 | 逐列预检、长字符串与数字分块读取、跨块换行和错误定位 |
| [XML](docs/parallel/xml-hardening5.md) | `f079f7a` → `ad53135` | 11 | 声明和标记的停读位置、列数与行宽、分块导出及部分写入 |
| [xlsx](docs/parallel/xlsx-hardening5.md) | `6d1e62d` → `b1ee31c` | 15 | SpreadsheetML 转义与字面量保护、ZIP 伪结束记录、长度和数值边界 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,158 项通过、2 项忽略**。 |
| Session 24 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **45.00 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

四个分支均用内存合成数据做离线验证，整包结果见 [交接文档](HANDOFF.md)。Session 24 未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十八轮四项整合验证 · 2026-12-30（历史结果）

Session 23 在 `main@e6f5788` 核对了三种 Rust 驱动和 `db-core` 方言层的加固。四个分支共新增 **59 项测试**，其中 16 项单元测试、43 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MySQL](docs/parallel/mysql-hardening4.md) | `b846a82` → `64b77d6` | 10 单元 + 6 集成 | 主机与误贴检查、错误提示、单值大小与类型化解码 |
| [PostgreSQL](docs/parallel/postgres-hardening4.md) | `b02f7c3` → `e39643a` | 6 单元 + 6 集成 | 连接参数、错误帧、目录字段数与布尔标志、别名长度 |
| [SQLite](docs/parallel/sqlite-hardening4.md) | `6760de3` → `3cb56b9` | 17 集成 | 路径与只读打开、主键歧义、长文本、写入解码失败回滚 |
| [方言层](docs/parallel/dialect-hardening4.md) | `0324796` → `e6f5788` | 14 集成 | 目录类别、主键排序歧义、Unicode 名称与类型显示 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检（已提供的实跑结果） | `npm run build` 通过。`cargo test --workspace` **1,112 项通过、2 项忽略**。 |
| Session 23 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **1 分 14 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支离线验证使用合成数据、内存协议样本和临时 SQLite 文件。各分支整包结果见 [交接文档](HANDOFF.md)，其中已包含定向测试。Session 23 未重跑 Cargo 工作区测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十七轮四项整合验证 · 2026-12-30（历史结果）

Session 22 在 `main@fd93bbd` 核对了三项 `db-mcp` 加固和一项 `db-core` 加固。四个分支共新增 **48 项测试**，其中 1 项单元测试、47 项集成测试。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening4.md) | `0fa2bcb` → `3a19642` | 10 集成 | 名称判空、授权匹配、审计转义与写入中断 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening4.md) | `d2a2b0e` → `a039342` | 1 单元 + 6 集成 | 逐块排空、行尾计长、正常 EOF 与读取错误 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening4.md) | `16637f5` → `85b30e6` | 15 集成 | 查询拼接、嵌套条件和危险调用 |
| [核心 SQL 文本处理](docs/parallel/core-sql-hardening4.md) | `56d44d3` → `fd93bbd` | 16 集成 | 片段 BOM、问号右边界、连续冒号和长输入 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。按提供的实跑记录，`cargo test --workspace` **905 项通过、2 项忽略**。 |
| Session 22 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **58.60 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

巡检通过数低于第三十六轮记录的 1,005 项，差异原因待核对。各分支整包结果见 [交接文档](HANDOFF.md)，不能累加为工作区结果。Session 22 未重跑 Cargo 工作区测试或全量浏览器回归。分支验证只用假数据，MCP 未接入真实驱动。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十六轮四项整合验证 · 2026-12-30（历史结果）

Session 21 在 `main@e75a813` 核对了四项 `db-io` 加固。四个分支共新增 **49 项集成测试**。默认注册方式不变，界面仍只提供已加载数据的 CSV 下载，未接入这些 Rust 导入导出策略。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [CSV](docs/parallel/csv-hardening4.md) | `3eb5634` → `65546e0` | 11 | 字段和记录的超限顺序、宽行与截断、电子表格前缀 |
| [JSON](docs/parallel/json-hardening4.md) | `0a0bc18` → `36eb303` | 12 | 首次 EOF、固定成员名、长字符串分块写入与数字精度 |
| [XML](docs/parallel/xml-hardening4.md) | `9efab52` → `80c8bd6` | 10 | 首次 EOF、重复属性、CR 归一化与剩余文本额度 |
| [xlsx](docs/parallel/xlsx-hardening4.md) | `e2066d4` → `e75a813` | 16 | ZIP 条目与结束记录、共享字符串索引、公式和缓存类型 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **1,005 项通过、2 项忽略**。 |
| Session 21 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **57.99 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

本次未重跑 Cargo 工作区测试或全量浏览器回归。各分支使用内存合成数据，整包结果和边界样例见 [交接文档](HANDOFF.md)。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十五轮四项整合验证 · 2026-12-30（历史结果）

Session 20 在 `main@2a013ef` 核对了三个驱动和方言库的合并记录。四项共新增 **51 项测试**，含 14 项单元测试和 37 项集成测试。桌面连接类型仍为 MySQL、PostgreSQL 和 SQLite。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MySQL](docs/parallel/mysql-hardening3.md) | `dcc7728` → `63941d3` | 11 | 主机原文、租户用户名、枚举与集合、日期时间和错误提示 |
| [PostgreSQL](docs/parallel/postgres-hardening3.md) | `4201410` → `80a693f` | 13 | 主机字节数、多层域、单值 8 MiB 限制及保留行数以外的校验 |
| [SQLite](docs/parallel/sqlite-hardening3.md) | `258f7dd` → `8910a6b` | 16 | 文件路径、只读连接、类型亲和力、NUL 与长字段 |
| [国产数据库方言](docs/parallel/dialect-hardening3.md) | `bfc734e` → `46de06c` | 11 | PG 系表清单、复合主键分页、不可见字符和类型显示 |

方言合入后，库名中的 U+2028 和 U+2029 会先触发方言校验。MySQL 后续提交 `4f21ac2` → `2a013ef` 只修正测试预期和说明，原有 5 项集成测试复验全过。分支整包结果和复验经过见 [交接文档](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **956 项通过、2 项忽略**。 |
| Session 20 本地构建 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **25.50 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |
| Session 20 本地测试 | 单并发运行 `cargo test --workspace --offline --locked`，**956 项通过、0 失败、2 忽略**。MySQL 和 PostgreSQL 外部服务测试各忽略 1 项。 |

测试只用假数据和临时 SQLite 文件。方言测试只核对接口、SQL 文本与绑定参数，未在目标库执行生成的 SQL。本轮未做全量浏览器回归。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、Windows 真机、真实 Excel 和 LibreOffice 均未验收。

## 第三十四轮四项整合验证 · 2026-12-30（历史结果）

Session 19 在 `main@368d067` 核对了四份并行说明与合并记录。四项共新增 **48 项测试**，其中 46 项集成测试、2 项分帧单元测试。分支整包结果有重叠，分项统计和独立进程抽查见 [交接文档](HANDOFF.md)。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MCP 工具](docs/parallel/mcp-tools-hardening3.md) | `59ce263` → `075fcef` | 11 | 名称校验、精确授权、错误脱敏与审计中断 |
| [MCP 分帧](docs/parallel/mcp-frame-hardening3.md) | `fca4649` → `a5c3ad4` | 8 | 行缓冲容量、超限排空、损坏帧与握手恢复 |
| [MCP SQL 拦截](docs/parallel/mcp-sql-hardening3.md) | `fda2be9` → `e6864be` | 13 | 集合分支、同层拼接、危险调用与拒绝顺序 |
| [核心 SQL](docs/parallel/core-sql-hardening3.md) | `41639cc` → `368d067` | 16 | 跨行转义、美元标签、SQLite 参数、引用和长输入 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **905 项通过、2 项忽略**。 |
| Session 19 本地复验 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **40.21 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

分支只用假数据，未执行真实数据库查询。本次文档整合未重跑 Cargo 测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

## 第三十三轮四项整合验证 · 2026-12-30（历史结果）

Session 18 在 `main@856a1a5` 核对了四份 `db-io` 并行说明与合并记录。四项共新增 **49 项集成测试**。分支各自的整包结果有重叠，详见 [交接文档](HANDOFF.md)。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [CSV](docs/parallel/csv-hardening3.md) | `597bae2` → `bd02e36` | 11 | 首次 EOF、UTF-8 与引号或超限错误的优先顺序、重名列与长字段 |
| [JSON](docs/parallel/json-hardening3.md) | `3591490` → `bc8c5e9` | 8 | 首个成员名、意外分隔符、双向超限报错、截断与长键 |
| [xlsx](docs/parallel/xlsx-hardening3.md) | `bb825d4` → `e08b783` | 20 | 扩展列表、富文本与注音、XML 名称、写行顺序、ZIP 与共享字符串上限 |
| [XML](docs/parallel/xml-hardening3.md) | `2e92192` → `856a1a5` | 10 | 非法 UTF-8 前缀、控制字符引用、原始与解码字节上限、重名列 |

**主线巡检**　`npm run build` 通过。`cargo test --workspace` **857 项通过、2 项忽略**。

**Session 18 本地复验**　`npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **43.04 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。

分支测试使用合成数据。本次文档整合未重跑 Cargo 测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

## 第三十二轮四项整合验证 · 2026-12-30（历史结果）

Session 17 在 `main@c269439` 核对了三个驱动和方言库的四份并行说明与合并记录。各分支新增测试共 **52 项**，分支测试范围与主线巡检结果分别记录在 [交接文档](HANDOFF.md)。

| 并行说明 | 功能提交 → 主线 | 新增测试 | 主要覆盖范围 |
| --- | --- | ---: | --- |
| [MySQL](docs/parallel/mysql-hardening2.md) | `65afef8` → `56f1205` | 17 | 建连参数、目录名与查询别名、二进制与文本解码、本地错误提示 |
| [PostgreSQL](docs/parallel/postgres-hardening2.md) | `da07f5b` → `7c05b95` | 16 | 连接名称限长、直接域和只读列、绑定值脱敏、模式限定与空结果 |
| [SQLite](docs/parallel/sqlite-hardening2.md) | `618e426` → `519d6ab` | 7 | 临时文件与空库、拒绝内存标识、类型亲和力、非法 UTF-8 和错误脱敏 |
| [国产数据库方言](docs/parallel/dialect-hardening2.md) | `f9d724b` → `c269439` | 12 | 显示标签回退、可选分页、方向控制符与空名称，含 2 项文档测试 |

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **808 项通过、2 项忽略**。忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| Session 17 本地复验 | `npm run build` 通过。`tsc --noEmit` 通过，Vite 7.3.8 转换 **1,796 个模块**，用时 **1 分 19 秒**。`dist` 的 **9 个文件**均非空，共 **1,603,916 字节**。 |

本次文档整合未重跑 Cargo 测试或全量浏览器回归。驱动分支使用假数据和临时文件，方言分支未执行生成的 SQL。国产数据库实机、真实主机、真实数据库、TLS 协商、原生桌面、真实 Excel 和 LibreOffice 均未验收。

## 第三十一轮四项整合验证 · 2026-12-30（历史结果）

Session 16 在 `main@77bd135` 核对四份并行说明、对应 Git 摘要和主线合并关系，新增内容只涉及 `db-core` 与 `db-mcp` 的库接口、测试和说明。

| 功能及并行说明 | 功能提交 → 主线 | 接口与接入边界 |
| --- | --- | --- |
| [MCP 工具审计脱敏](docs/parallel/mcp-tools-hardening.md) | `fa7e1ce` → `fa7e1ce` | 四工具、授权白名单和校验顺序不变。审计写入或刷新失败只向宿主报告固定错误文本，执行前审计失败阻止执行，执行后审计失败不自动重试。 |
| [MCP 分帧加固二](docs/parallel/mcp-frame-hardening2.md) | `f57e15b` → `63ca33a` | `Content-Length` 仅按普通输入行处理，不触发长度模式。读取器在接近 512 KiB 且未见 LF 时才预留至 1 MiB，继续沿用按实际字节的 LF 分帧和超限排空。 |
| [MCP SQL 拦截加固](docs/parallel/mcp-sql-hardening.md) | `50e109f` → `7744c25` | `run_query` 增加 51 个危险函数的精确词元检查、同层 `SELECT` 的集合运算要求、空查询体拒绝和逐层 CTE 检查。原授权顺序、拒绝码和审计字段不变。 |
| [核心 SQL 切分与占位符](docs/parallel/core-sql-hardening2.md) | `f2cbb1f` → `77bd135` | `db-core` 新增 `split_statements` 和 `count_placeholders`，按 MySQL、PostgreSQL、SQLite 词法边界处理引号、注释、BOM、分号和参数标记。只处理普通 SQL 文本，不接入 MCP 策略或执行路径。 |

四项仍只用假数据。MCP 独立程序没有连接、授权或真实驱动，应用内 SQL 编辑器不经过 MCP 拦截。核心 SQL 只核对切分结果、SQL 文本与绑定规则，不执行生成的 SQL。

| 验证来源 | 结果 |
| --- | --- |
| 工作区 Cargo | `cargo test --workspace --offline --locked` 单并发通过 **756 项**，失败 0 项，忽略 **2 项**。忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| 前端构建 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **37.67 秒**。 |
| 构建产物 | `dist` 共 **9 个文件**，9 个非空，总计 **1,603,916 字节**。`index.html` 的 **4** 个本地引用均存在。 |

四份并行说明中的分支整包结果分别为 `db-mcp` 106、104、107 和 `db-core` 216 项通过，均为 0 失败、0 忽略，不能相加为工作区总数。本次没有运行全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

## 第三十轮四项整合验证 · 2026-12-30

Session 15 在 `main@1d54ca9` 核对了 `db-io` 的 CSV、JSON、XML 和 xlsx 并行说明与合并记录。四个分支共新增 52 项集成测试和 1 项文档测试。分支结果与边界样本见 [交接记录](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **708 项通过、2 项忽略**。忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| Session 15 本地复验 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **36.10 秒**。9 个产物均非空，HTML 的 4 处本地引用均有效。 |

四个分支仅用假数据验证库接口。通用导入导出尚未接入 UI 或 IPC。本次文档整合未重跑 Cargo 测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库、原生桌面、真实 Excel 和 LibreOffice 均未验收。

### 第二十九轮整合验证（历史结果）

Session 14 在 `main@7bd37e9` 核对了 MySQL 驱动、PostgreSQL 驱动、数据库方言和元数据缓存的并行说明与合并记录。分支测试与接入边界见 [交接记录](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **655 项通过、2 项忽略**。忽略的是 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| Session 14 本地复验 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **30.23 秒**。9 个产物均非空，HTML 的 4 处本地引用均有效。 |

仅用假数据。方言分支核对 Rust 接口、SQL 文本与绑定值，未执行生成的 SQL。缓存测试只覆盖进程内库接口。本次文档整合未重跑 Cargo 测试或全量浏览器回归。国产数据库实机、真实主机、真实数据库和原生桌面均未验收。

### 第二十八轮整合验证（历史结果）

Session 12 在 `main@3df5308` 核对了核心 SQL、连接注册表、单表结构导入导出和 SQLite 驱动的四份并行说明与合并记录。四个分支共新增 54 项集成测试。各分支的整包结果、测试范围和提交编号见 [交接记录](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **605 项通过、2 项忽略**。本次文档整合未重跑 Cargo 测试。 |
| Session 12 本地复验 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **50.49 秒**。9 个产物均非空，HTML 的 4 处本地引用均有效。 |

仅用假数据。核心 SQL 分支检查生成文本与绑定值，结构分支在内存中编解码，SQLite 驱动分支使用临时文件。本次未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库和原生桌面均未验收。

### 第二十七轮整合验证（历史结果）

Session 12 在 `main@342fa5b` 核对了建表与普通索引、元数据 JSON 往返、文本导入限额、MCP JSON-RPC 的四份并行说明和合并记录。分支测试数字、边界样本与提交编号见 [交接记录](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **551 项通过、2 项忽略**。Session 12 未重跑 Cargo 工作区测试。 |
| Session 12 本地复验 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **37.97 秒**。9 个产物均非空，HTML 的 4 处本地引用均有效。 |

仅用假数据。分支验证未执行生成的 SQL，MCP 使用内存假执行器和无授权的独立程序。本次未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库和原生桌面均未验收。

### 第二十六轮整合验证（历史结果）

Session 11 在 `main@9316226` 核对了 XML、SQL 脚本、数据库方言和 MCP SQL 拦截的四份并行说明与合并记录。各分支的测试范围、边界样本和提交编号见 [交接记录](HANDOFF.md)。

| 验证来源 | 结果 |
| --- | --- |
| 主线巡检 | `npm run build` 通过。`cargo test --workspace` **491 项通过、2 项忽略**。本次文档整合未重跑 Cargo 工作区测试。 |
| Session 11 本地复验 | `npm run build` 通过，含 `tsc --noEmit` 和 Vite 7.3.8 生产构建。Vite 转换 **1,796 个模块**，用时 **11.78 秒**。9 个产物均非空，HTML 的 4 处本地引用均有效。 |

仅用假数据。方言分支只核对接口、SQL 文本和绑定值，MCP 分支使用内存假执行器。本次未运行全量浏览器回归。国产数据库实机、真实主机、真实数据库和原生桌面均未验收。

### 第二十五轮整合验证（历史结果）

Session 10 在 `main@23ee505` 复验了 SQLite 同名临时表修复、JSON 和 xlsx 导入导出、元数据缓存。下表仅统计当时在主线运行的项目。各功能提交、分支整包结果及独立抽查见 [Session 10 交接](HANDOFF.md)。

| 检查 | 主线实测 |
| --- | --- |
| Rust 定向测试 | **142 项通过，0 失败，0 忽略**。db-drivers 19、元数据缓存 31、JSON 48、xlsx 41、共用数字语法的 SQL 用例 3。未选择外部服务测试。 |
| Node 定向测试 | **8 项通过，0 失败，0 跳过**。SQLite 格式化 6、网格复制 2。仅覆盖前端行为。 |
| `npm run build` | 两次 TypeScript 检查及生产构建均通过。Vite 7.3.8 每次转换 **1,796 个模块**，耗时分别为 46.00 秒和 8.76 秒。第二次核对 9 个非空文件和 HTML 的 4 处资源引用。 |
| Rust 构建 | db-core、db-drivers、db-io 单并发离线构建通过。 |

仅用合成数据和临时 SQLite 文件。未运行全量浏览器回归。真实主机、真实数据库、国产数据库实机、原生桌面、IPC 闭环、TLS、安装包及 Excel、LibreOffice 兼容性均未验收。

<details>
<summary>复现第二十五轮的定向测试和构建</summary>

在仓库根目录串行运行。命令使用现有依赖与项目离线缓存，前端产物写入独立临时目录，退出时清理。

```bash
(
set -euo pipefail
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export CARGO_HOME="$PWD/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true
mkdir -p "$TMPDIR"
node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec \
  --test-name-pattern='SQLite|JSON 保留|三种复制' scripts/test-grid-stats.mjs scripts/test-sql-format.mjs
out=$(mktemp -d "$TMPDIR/session10.XXXXXXXX")
trap 'rm -r -- "$out"' EXIT
npm run build -- --configLoader runner --outDir "$out/vite"
cargo test -p db-drivers --offline --locked --lib --test sqlite
cargo test -p db-core --offline --locked --lib -- meta_cache::
cargo test -p db-core --offline --locked --test meta_cache --test meta_cache_hardening
cargo test -p db-core --offline --locked --doc -- meta_cache.rs
cargo test -p db-io --offline --locked --lib -- json_
cargo test -p db-io --offline --locked --test json --test json_hardening --test xlsx --test xlsx_hardening
cargo test -p db-io --offline --locked --doc -- json.rs
cargo test -p db-io --offline --locked --test sql -- explicit_numbers invalid_typed_cells out_of_grammar_numbers
cargo build -p db-core -p db-drivers -p db-io --offline --locked
)
```

</details>

### 第二十四轮整合验证（历史结果）

Session 9 在 `main@fe8f546` 复验了连接汇总、CSV 限长与错误定位、建表唯一键和 MCP 分帧。Rust 定向测试 94 项通过，Node 连接汇总和搜索 33 项通过。Vite 转换 1,796 个模块，耗时 36.19 秒。db-core、db-io、db-mcp 离线构建通过。

### 第二十三轮整合验证（历史结果）

Session 8 在 `main@cd12c84` 复验了表结构导入导出、SQL 显式别名修复、MCP 工具校验和连接注册表。Rust 三个相关包 296 项通过，Node 五个脚本 96 项通过。Vite 转换 1,795 个模块，耗时 12.77 秒。另验 4 个 Rust 示例及 6 组 SQLite 别名用例，均通过。

### 第二十二轮整合验证（历史结果）

Session 7 在 `main@af16ed1` 复验了 CSV、JSON、SQL 脚本及方言元数据。Rust 工作区 248 项通过、2 忽略（含 db-drivers，忽略两项外部服务测试），Node 88 项通过。Vite 转换 1,795 个模块，耗时 49.59 秒。当时用临时 SQLite 库复现的同名临时表问题已于第二十五轮在 Rust 驱动中修复。

### 第二十一轮整合验证（历史结果）

Session 6 在 `main@661c2f0` 复验了 xlsx 导入、MCP SQL 拦截、连接树搜索和 XML 导入导出。Rust 167 项通过、2 忽略，Node 88 项通过。Vite 转换 1,795 个模块，耗时 28.65 秒。xlsx 全压缩和两种混合 deflate 样本均在首次回调前被拒绝，XML 两种布局均可在注册后往返。

### 第二十轮整合验证（历史结果）

Session 5 在 `main@1d338e0` 复验了 xlsx 导出、建表 DDL、列统计与整行复制、SQL 格式化。Rust 118 项通过、2 忽略，Node 72 项通过。Vite 转换 1,794 个模块，耗时 6.25 秒。合成工作簿 5 个条目通过 `unzip -t`，当时复现的 SQLite 显式别名问题已于第二十三轮修复。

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
