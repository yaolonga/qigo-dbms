# db-core 核心 SQL 生成加固

第二十八轮，分支 `parallel/core-sql-hardening`，基线 `342fa5b`。改动限于 [SQL 生成器](../../crates/db-core/src/sql.rs)、[集成测试](../../crates/db-core/tests/core_sql_hardening.rs) 和本文。公开方法签名、请求模型和依赖保持不变。

## 按主键更新

原实现按名称取首个目标列，再核对主键数量并逐列查值。当结构里两个主键成员同名时，数量相符的输入仍可能被重复取值，另一个输入被忽略。同名列也可能掩盖只读或主键标记。

- `Driver::update_sql` 现在拒绝含重复列名的结构。判重沿用建表层的比较规则，MySQL 转 Unicode 小写，SQLite 仅转 ASCII 小写，PostgreSQL 按原文比较。编辑列和主键名称仍须精确匹配原名，输出保留原拼写。该规则没有模拟服务器的全部排序规则。
- `Structure::keys()` 仍按 `pk` 升序返回主键列，不重排原列。更新时检查序号从 1 开始、连续且唯一，拒绝缺号、重复和极大异常序号。无主键、空键集合、缺键、多键、错键、只读键均不能更新。视图、主键列、只读列以及向非空列写 NULL 仍被拒绝。
- 通过全部检查后才复制绑定值。第一个参数为新值，后续按主键序号排列，与列顺序和映射的字典序无关。可空列的 `None`、空串、空白和文本 `"NULL"` 分别保留。主键值为字符串，允许空串，JSON 的 `null` 主键值在反序列化时被拒绝。十列复合主键测试核对 PostgreSQL 的 `$1` 至 `$11`。
- 调用方仍须使用刚从驱动读取的结构。生成器无法发现元数据末尾缺失且剩余序号仍连续的主键成员，也不检查受影响行数。事务和行数检查由驱动负责。

## 引用与分页

`Driver::page_sql` 委托给现有方言实现。下表列出九种 SQL 目标，按主键更新只覆盖现有三个 `Driver`。

| 目标 | 标识符引用 | 分页 | 更新占位符 |
| --- | --- | --- | --- |
| MySQL、OceanBase 的 MySQL 租户、TiDB | 反引号 | `LIMIT … OFFSET …` | 仅 MySQL 使用 `?` |
| PostgreSQL、KingbaseES、openGauss、GaussDB | 双引号 | `LIMIT … OFFSET …` | 仅 PostgreSQL 使用 `$1`、`$2` 等 |
| SQLite | 双引号 | `LIMIT … OFFSET …` | `?` |
| 达梦 DM | 双引号 | `OFFSET … ROWS FETCH NEXT … ROWS ONLY` | 未接入 |

- 模式、表、列按原名分开引用。保留空格、Unicode 和保留字，只双写当前引用符。受检入口沿用[方言名称限制](dialect-hardening.md)，拒绝空白名、控制字符、点、星号、分号和 `--`。旧 `Driver::quote`、`Driver::qualified` 仍只转义。
- 页码从 1 到 `u32::MAX`，每页 1–500 行。按主键序号排序，无主键时不生成 `ORDER BY`，跨页顺序不保证。覆盖偏移 0、4,294,967,294、4,294,967,296 和最大值 2,147,483,647,000。九种方言均核对最大页的完整 SQL。
- SQLite 空模式分页指向 `"main"`。为兼容已有调用，直接调用 `Driver::Sqlite.update_sql` 时空模式仍生成未限定表名，同名临时表可能优先匹配。要与分页一致，应显式传入 `main`。[桌面驱动](sqlite-temp-table-fix.md) 已在读取结构后补齐该模式。

## 离线验证

使用 Cargo 和 rustc 1.101.0，借用主线依赖缓存，构建产物保留在当前 worktree 的 `target`。构建和测试均限制为单并发。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
cargo test -p db-core --offline --locked
cargo test -p db-core --offline --locked --test core_sql_hardening
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test core_sql_hardening --offline --locked -- -D warnings
```

| 检查 | 实跑结果 |
| --- | --- |
| 改动前整包 | 151 项通过，0 失败，0 忽略 |
| 先复现后修复 | 新增的 4 项主键序号和列名冲突测试在旧实现全部失败，修复后全部通过 |
| 最终整包 | **166 项通过，0 失败，0 忽略**。单元 10、原有集成 133、新增集成 15、文档 8 |
| 新增集成单独复跑 | 15 项全部通过，已计入整包 |
| 构建及警告检查 | 库构建通过，库和新增集成测试均通过 `-D warnings` 编译 |

当前工具链缺少 rustfmt 和 Clippy，未安装或运行这两项检查。仅使用假数据核对 Rust 接口、SQL 文本与绑定值，未执行生成的 SQL。**国产数据库实机、真实主机、真实数据库和原生桌面均未验收**，未运行浏览器回归。
