# db-core 国产数据库方言加固第五轮

第四十一轮，分支 `parallel/dialect-hardening5`，基线 `e4dcfbb`。改动限于[方言策略](../../crates/db-core/src/dialect.rs)、[本轮集成测试](../../crates/db-core/tests/dialect_hardening5.rs)和本文。沿用[第四轮](dialect-hardening4.md)的九种目标和四组协议，未新增驱动、连接类型或依赖。

## 目录查询

- **金仓 KingbaseES、openGauss、GaussDB、PostgreSQL** 的库清单主查询共用 `pg_catalog.has_database_privilege(datname, 'CONNECT')`，保留可连接、非模板条件。无筛选时按库名排序，有筛选时原名绑定到 `$1`。权限备用查询的返回值和筛选条件均使用 `pg_catalog.current_database()`。显式限定这两个函数的来源，避免依赖会话的模式搜索顺序。
- **OceanBase MySQL 租户、TiDB、MySQL** 的 `KEY_COLUMN_USAGE` 可能包含与目标键同名的外键行。列主查询在 `LEFT JOIN` 的 `ON` 内增加 `k.REFERENCED_TABLE_NAME IS NULL`。只参与外键的列仍保留，主键序号为 0。索引备用查询增加 `u.REFERENCED_TABLE_NAME IS NULL`，防止仅按约束名和表关联时，把外键列混入主键或唯一键。列与索引的字段顺序和参数数量不变。
- **达梦 DM** 沿用原模板。用完全同名且包含双引号、百分号、下划线和问号的所有者与表核对主查询、备用查询。两个位置参数分别借用所有者和表名，`qualified` 分别双写两段名称中的双引号。切换到同表名的其他所有者时，当前用户的备用列查询不能返回该表。

权限备用查询仍只供浏览。本轮未接入驱动重试，也未改变原有分页、名称校验、显示回退或建表规则。

## 新增边界

| 范围 | 验证内容 |
| --- | --- |
| 分页 | 每页 499 行，分别从第 4,303,575 和 8,607,149 页起核对相邻两页。首个偏移仍在 32 位有符号或无符号范围内，下一页分别达到 2,147,483,925 和 4,294,967,351。标准、有符号和紧凑入口均保留复合键顺序。 |
| 排序名 | MySQL 系以 64 个 `İ` 作为主键名。小写展开为 128 个字符后，即使普通列标签本身超过引用上限，完全相同仍会产生歧义。只少最后一个组合点时可以分页，引用保留 64 个原字符。 |
| 引用与 Unicode | 全角引号、句点、星号、分号、双连字符和占位符样式的文字均原样绑定。与半角引号混用时只双写当前分隔符，兼容驱动的词法扫描确认生成一条语句且无绑定参数。达梦没有对应扫描器。 |
| 类型 | `VARCHAR2`、`varchar`、`character varying` 在各自建表上限、上限加一、4,294,967,295 和 4,294,967,296 均借用原标签显示。上限加一和 4,294,967,295 仍能解析为 `VarChar`，建表时拒绝。超过 `u32` 后显式映射回退为 `Text`。 |
| 首尾字符 | 数值类型标签两端分别加入 TAB、LF、VT、FF、CR、NEL、U+2028、U+2029 时显示 `TEXT`，用同一文本作表名或排序名也被拒绝。U+00A0 和 U+3000 包围可见文字时原样保留。 |

## 离线验证

Cargo、rustc 1.101.0。复用项目的离线缓存，构建与临时文件位于本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test dialect_hardening5
cargo build -p db-core --offline --locked
cargo test -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening5 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 本工作树实测 |
| --- | --- |
| 修改前 | 首批 4 项目录模板断言均失败，分别覆盖 PG 系主查询与备用查询、MySQL 系的列主查询与索引备用查询。 |
| 最终整包 | **311 项通过，0 失败，0 忽略**。单元 12、集成 288、文档 11。 |
| 方言集成 | `dialects` 19、`dialect_hardening` 23、第二至第五轮依次为 10、11、14、10，共 **87 项**，均计入整包。本轮 10 项单独运行也全部通过。 |
| 编译 | 离线构建通过。库、本轮集成测试目标和无依赖文档构建均通过 `-D warnings` 检查。工具链未安装 rustfmt，未执行格式化检查。 |

### 内存假目录抽查

从编译后的 `db-core` 导出 SQL 和实参，用 Node.js 22.14.0 内置的 SQLite 3.47.2 在内存执行。共 **58 次查询通过**，另有 **6 次去掉过滤条件的对照**，均未计入 Cargo 测试数。

- MySQL 系 6 次，用函数模拟 `DATABASE()`，直接执行列主查询和索引备用查询。假数据包含跨库同名表、外键与主键或唯一键同名、列序与复合键序不同。三种目标的列主键序号都是 `[2, 0, 1]`，索引共 4 行。另做的 6 次对照只移除新增条件，序号变为 `[2, 1, 1]`，索引增至 6 行。
- PG 系 48 次，模拟当前库和连接权限函数，适配函数的模式前缀、类型转换与参数语法，核对无筛选、当前库、其他可见库、无权限库、模板库和禁止连接库。函数限定名由 Rust 测试单独核对。
- 达梦 4 次，把 `USER` 表达式映射到模拟当前用户的函数。两个所有者的同名表分别返回各自的列，备用查询仅命中当前用户，主键序号为 0。

初次抽查用 JavaScript 对象枚举提取行，列名 `0` 被排在首位，导致索引列顺序断言失败。改为按投影字段取值后完整复验，上述数字仅计最终结果。

只使用合成数据，未连接真实主机或真实数据库，未运行全量浏览器回归。原生桌面、Windows 真机、国产库各版本及兼容模式均未验收。仍需实机核对 PG 系函数、MySQL 系 `REFERENCED_TABLE_NAME` 字段的可见性和取值、同名约束的实际支持情况及达梦客户端绑定。
