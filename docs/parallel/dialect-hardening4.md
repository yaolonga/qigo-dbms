# db-core 国产数据库方言加固第四轮

第三十八轮，分支 `parallel/dialect-hardening4`，基线 `fd93bbd`。本轮只改[方言实现](../../crates/db-core/src/dialect.rs)、[集成测试](../../crates/db-core/tests/dialect_hardening4.rs)和本文。沿用[第一轮](dialect-hardening.md)的九种目标与四组协议、[第二轮](dialect-hardening2.md)的紧凑分页和[第三轮](dialect-hardening3.md)的主键序号、名称长度及原文绑定规则。未新增驱动、连接类型或依赖。

## 表清单和对象类别

原先不带筛选的表清单可能返回解码器不支持的类别。例如 PG 系可能列出 `FOREIGN` 或 `LOCAL TEMPORARY`，而指定模式时只列出普通表和视图。现在传入和省略筛选条件时共用类别限制。目录参数仍按原值绑定。

| 目标 | 主查询与权限备用查询 |
| --- | --- |
| KingbaseES、openGauss、GaussDB、PostgreSQL | `information_schema.tables` 仅列出 `BASE TABLE` 和 `VIEW`。备用查询在 `relkind` 条件外加 `relpersistence <> 't'`，避免将临时表按普通表返回。保留原有的模式权限、表权限和字面前缀过滤。 |
| OceanBase MySQL 租户、TiDB、MySQL | 当前库的主查询和 `SHOW FULL TABLES` 备用查询均限定 `BASE TABLE`、`VIEW`、`SYSTEM VIEW`。有筛选时仍校验当前库，不切库。 |
| 达梦 DM | 模板未改。新增测试区分约束所有者、表所有者和索引所有者，核对索引按所有者和索引名关联、按表所有者和表名筛选。主查询和备用查询都保留列长度、精度和小数位。 |

`table_from_metadata` 仍接受类别标签首尾的水平空白，含制表符。原先 `trim()` 会把首尾换行一并去掉，现在拒绝 LF、CR、CRLF、VT、FF、NEL、U+2028、U+2029。五种已知类别均覆盖前后两端。显示标签选方言的 `from_label_or` 保持原规则。

## 分页与引用

- 当一个排序名同时匹配主键和普通列，`page_sql`、`page_sql_signed`、`page_sql_compact` 均拒绝生成 SQL。金仓等 PG 系及达梦按原文比较，MySQL 系按 Unicode 小写比较，SQLite 按 ASCII 小写比较。覆盖单键与复合键、普通列在前或在后、`İ` 小写展开为 `i` 加组合点等情况。客户端无法模拟全部服务端排序规则。
- 普通列之间重名或有无关的异常名称仍可浏览。只对排序名做完整的标识符校验。普通列超过各策略中最大的 256 字节上限时，直接跳过比较，避免对超长快照字段分配小写副本。无已知主键时跨页顺序仍无保证。
- 用倒序的 257 个合成主键成员核对每页 499 行时最后两页的排序和偏移。该数量只测试 Rust 序号处理。另验反斜杠紧接活动引用符和位于名称末尾的情形，目录绑定保留原名，引用后仅双写分隔符。兼容协议的词法扫描器确认名称内的参数标记未被计作绑定参数。

## Unicode 和类型显示

- 受检名称和 `column_type_or_text` 的空值判断纳入 Unicode 16.0 的格式字符（`General_Category=Format`）。在原有的空白与默认可忽略字符以外新增 32 个码位。仅由这些字符混合构成时，名称报错，类型显示为 `TEXT`。与可见文字混用时原样保留并计长，MySQL 系的名称仍限定在基本多文种平面。
- 原生精确数类型按原文显示。分别核对达梦 `NUMBER(38,38)`、MySQL 系 `DECIMAL(65,30)`、PG 系及 SQLite `NUMERIC(1000,1000)` 的建表上限。精度或小数位加一后仍显示原标签，显式转换后由建表校验拒绝。超过 1 MiB 的枚举标签原样借用，末尾追加 NEL 时显示回退。没有改 DDL 转换、列只读性或 NULL 处理。

## 离线验证

Cargo 和 rustc 1.101.0。本工作树没有独立的 `.local/cargo`，复用项目已有依赖缓存，构建与测试临时产物位于本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$CARGO_TARGET_DIR"
cargo test -p db-core --offline --locked --test dialect_hardening4
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening4 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 本工作树实测 |
| --- | --- |
| 修复前复现 | 首批新增 6 项均失败，修复后 6 项通过。另单独复现 1 项排序歧义，旧实现接受了达梦主键和普通列同名的结构。修复后该项通过。 |
| 最终整包 | **285 项通过，0 失败，0 忽略**。单元 12、集成 262、文档 11。 |
| 构建与警告 | `cargo build -p db-core --offline --locked` 通过。库、`dialect_hardening4` 集成测试目标和 `--no-deps` 文档构建均通过 `-D warnings` 检查。 |
| 方言集成 | `dialects` 19、`dialect_hardening` 23、`dialect_hardening2` 10、`dialect_hardening3` 11、本轮 `dialect_hardening4` 14，合计 77 项，已计入整包。本轮 14 项单独运行也全部通过。 |
| Unicode 属性 | 用本机 Node 的 Unicode 16.0 属性逐一核对实现中的 25 段码位。1,112,064 个标量值中 4,206 个属于默认可忽略字符或格式字符，差异 0。此项独立核对，未计入 Rust 测试数。 |

中断前未完成的测试及只读沙箱下未能启动的 Cargo 验证均未计入。工具链未安装 rustfmt，未运行格式化检查。

仅用合成数据核对 Rust 接口、SQL 文本和绑定参数。未执行生成的 SQL，未触发驱动重试，未运行浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库和国产库各兼容模式均未验收。PG 兼容目录的 `relpersistence`、MySQL 兼容产品的 `SHOW FULL TABLES WHERE` 及其参数绑定、达梦客户端均需实机核对。
