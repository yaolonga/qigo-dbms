# db-core 国产数据库方言加固第三轮

第三十五轮，分支 `parallel/dialect-hardening3`，基线 `368d067`。本轮改动限于[方言实现](../../crates/db-core/src/dialect.rs)、[集成测试](../../crates/db-core/tests/dialect_hardening3.rs)和本文。沿用[第一轮](dialect-hardening.md)的协议、原名长度和分页范围，以及[第二轮](dialect-hardening2.md)的标签选择和紧凑分页。未新增连接类型或驱动。

## 目录查询

- 金仓 KingbaseES、openGauss、GaussDB 和 PostgreSQL 的表清单使用 `NOT LIKE 'pg!_toast%' ESCAPE '!'`。旧模板把下划线当作单字符通配符，会误排除 `pgXtoast`、`pg中toast_42`。现在仅匹配字面前缀 `pg_toast`，继续排除 `pg_catalog` 和 `information_schema`。无参、有参及对应的权限备用查询均使用相同转义。PG 方言只覆盖 `metadata_sql().tables`，其余字段沿用原模板。
- 九种目标都核对库、表、列、索引主语句和可用的备用语句。带引号、变体选择符及类似占位符的名称原样绑定。PG 系、MySQL 系（含 OceanBase MySQL 租户、TiDB）和 SQLite 用对应驱动的词法扫描器核对单条语句和参数数量。达梦走独立协议，直接核对模板中的位置参数。没有触发驱动重试。
- `table_from_metadata` 对去掉首尾空白的标签原地比较，忽略 ASCII 大小写，避免为超长未知标签分配大写副本。内部换行、相似字形、隐藏字符和超过 1 MiB 的未知类别均报错。

## 分页与引用

- `page_sql`、`page_sql_signed`、`page_sql_compact` 对已知主键按序号排序，拒绝缺号、重号、异常大序号和重复的排序列。主键名判重沿用建表策略，MySQL 系按 Unicode 小写，SQLite 仅按 ASCII 小写，PG 系和达梦按原文。引用使用原拼写。这些规则无法模拟服务器的全部排序规则。
- 仅检查参与排序的列。无主键仍可浏览，跨页顺序无保证。无法从连续序号中识别末尾缺失的主键成员。新增紧凑分页用例核对乱序复合主键及偏移 2,147,483,647、2,147,483,648、4,294,967,295、4,294,967,296、4,294,967,298。
- 受检标识符若仅由空白和 Unicode 16.0 的 `Default_Ignorable_Code_Point` 组成，视为空名。与可见文本混用时保留原字符并计长。测试核对变体选择符与末尾引用符恰好达限及再多一个字符的情况。除 C0、DEL、C1 外，受检名称还拒绝行分隔符 U+2028 和段落分隔符 U+2029。旧的只转义接口和直接使用 `MetadataSql::table_params` 的行为未变。

## 类型显示

`column_type_or_text` 将缺失、仅含空白或默认可忽略字符、含上述控制字符或行段分隔符的标签显示为 `TEXT`。正常标签逐字保留，包括达梦负小数位、PG 数组和带模式的自定义类型、MySQL 无符号精确数和枚举。只改变显示回退，不改原生类型、NULL、只读标志或 DDL 类型转换。

## 离线验证

Rust、Cargo 1.101.0。单并发借用主线依赖缓存，构建和测试临时文件放在本工作树。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$CARGO_TARGET_DIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening3 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 本工作树实测 |
| --- | --- |
| 修改实现前的原有测试 | 排除新增目标后，单元 12、集成 221、文档 11，共 244 项通过，0 失败，0 忽略 |
| 新增回归 | 首批 6 项在旧实现全部失败，修复后全部通过。补充边界用例后，`dialect_hardening3` 11 项通过 |
| 最终整包 | **255 项通过，0 失败，0 忽略**。单元 12、集成 232、文档 11，较基线增加 11 项集成测试 |
| 方言集成 | `dialects` 19 项、`dialect_hardening` 23 项、`dialect_hardening2` 10 项、`dialect_hardening3` 11 项，合计 63 项，已计入整包 |
| 构建与警告 | `cargo build -p db-core --offline --locked` 通过。库、`dialect_hardening3` 测试目标和无依赖文档均通过 `-D warnings` 检查 |
| Unicode 属性 | 用本机 Node 的 Unicode 16.0 属性逐个比对实现中的 17 段码位，1,112,064 个 Unicode 标量值中 4,174 个匹配，差异 0。独立核对，未计入 Rust 测试数 |

本轮只用假数据核对接口、SQL 文本和绑定参数。未执行生成的 SQL，未运行浏览器回归。原生桌面、真实主机、真实数据库及国产库各版本和兼容模式均未验收。工具链未安装 rustfmt，未运行格式化检查。
