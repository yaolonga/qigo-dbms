# db-core 建表 DDL 第二轮加固

2026-12-30，分支 `parallel/ddl-hardening2`，基线 `9316226`。本轮沿用[逻辑类型与建表规则](ddl-gen.md)和[匿名唯一键](ddl-hardening.md)，新增普通索引生成和可选的原生类型转换。仅生成 SQL 文本，未接入驱动、IPC 或 UI。

## 建表与普通索引

`create_table_sql` 和 `create_table_sql_with_unique_keys` 仍返回单条建表语句。新增的 `create_table_sql_with_indexes` 通过同一方言入口调用，返回 `db_core::Result<(String, Vec<String>)>`。第一项是建表语句，第二项是按输入顺序生成的独立索引语句。各条均不附带末尾分号。任一项校验失败时只返回错误，调用方不会收到部分 SQL。

```rust
use db_core::{DatabaseKind, DdlColumn, DdlType, Table};

let table = Table { schema: "main".into(), name: "商品".into(), view: false };
let columns = [
    DdlColumn::new("code", DdlType::Char(8)),
    DdlColumn::new("group", DdlType::Integer),
];
let (create, indexes) = DatabaseKind::Sqlite.dialect().create_table_sql_with_indexes(
    &table, &columns, &[&["code"]], &[("分组", &["group", "code"])],
)?;
```

```sql
CREATE TABLE "main"."商品" ("code" CHAR(8), "group" INTEGER, UNIQUE ("code"))
CREATE INDEX "main"."分组" ON "商品" ("group", "code")
```

第四个参数为 `&[(&str, &[&str])]`，每项提供索引原名和有序列名。传空切片时索引列表为空。第三个参数仍是匿名唯一键。调用方需提供结构化的成员清单，生成器不解析 `Index::definition`、排序方向、表达式或前缀长度。

| 目标 | 非空模式下的索引语法 | 重名及引用匹配 | 原名长度上限 |
| --- | --- | --- | --- |
| MySQL、OceanBase MySQL 租户、TiDB | `CREATE INDEX i ON s.t (c)`，各部分用反引号 | Unicode 小写 | 64 个基本多文种平面字符，禁尾部空格 |
| PostgreSQL、KingbaseES、openGauss、GaussDB 的 PG 系模式 | `CREATE INDEX "i" ON "s"."t" ("c")` | 区分大小写 | 63 个 UTF-8 字节 |
| SQLite | `CREATE INDEX "s"."i" ON "t" ("c")` | 仅忽略 ASCII 大小写 | 256 个 UTF-8 字节，沿用项目上限 |
| 达梦 DM | `CREATE INDEX "s"."i" ON "s"."t" ("c")` | 区分大小写 | 128 个 UTF-8 字节 |

- 拒绝视图、空列集和重名列。保留内部空格、Unicode 和保留字，双写方言的引用符。声明和键引用均走方言校验，包括 SQLite 唯一键引用的字节上限。输出采用声明时的列名。
- 主键按连续序号排列。唯一键和索引各自至少有一列，禁止未声明列、组内重复列和跨主键、唯一键、索引的相同列序。允许共享部分列和换序。SQLite 自增行内主键同样参与查重。普通索引不改变可空性、自增或默认值限制。
- 普通索引名按目标规则查重。MySQL 系拒绝索引名 `PRIMARY`，SQLite 拒绝以 `sqlite_` 开头的索引名，均忽略 ASCII 大小写。PG 系和 SQLite 拒绝索引与本表同名。未查询目录或预测数据库为匿名约束自动分配的名称，执行前仍需核对名称冲突和索引长度。

## 原生类型与默认值

`DdlType::from_native_or_text(&str)` 由调用方显式选用。它按完整类型名匹配，忽略 ASCII 大小写，例如 `int8` 映射到 `BigInt`、`VARCHAR2(40)` 到 `VarChar(40)`、`NUMBER(17,4)` 到 `Decimal { precision: 17, scale: 4 }`。只给精度时小数位为 0。可解析的长度、精度和小数位仍须通过目标方言校验。

空白、未知类型、数组、未支持的修饰符及无法解析的参数回退到 `DdlType::Text`，达梦生成 `CLOB`，其余生成 `TEXT`。原始字符串不进入 SQL。回退可能丢失原类型语义，不能推断默认值、自增或可编辑性。MySQL 系和达梦仍禁止直接用大文本或二进制列作主键、唯一键和普通索引。

文本默认值按转义前的字符数校验，拒绝 NUL。单引号按字面量规则双写。含反斜杠的值在 MySQL 系按 UTF-8 字节写为十六进制，PG 系使用显式转义字符串，SQLite 和达梦按标准字符串处理。MySQL 系含 Ctrl+Z 时也用十六进制。

## 离线验证

在本工作树根目录借用主线 Cargo 缓存。只使用假数据，单并发执行。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1
cargo build -p db-core --offline --locked
cargo test -p db-core --offline --locked
cargo rustc -p db-core --offline --locked --lib -- -D warnings
cargo rustc -p db-core --offline --locked --test ddl_hardening -- -D warnings
```

构建和两项拒绝警告的编译均通过。完整测试 **139 项通过，0 失败，0 忽略**。

| 套件 | 通过 |
| --- | ---: |
| 单元测试 | 10 |
| `ddl`、`ddl_hardening` | 18 + 28 |
| `dialects`、`dialect_hardening` | 19 + 14 |
| `meta_cache`、`meta_cache_hardening` | 10 + 16 |
| `registry` | 16 |
| 文档测试 | 8，其中 DDL 4 |

改动前单独运行的 DDL 集成测试为 18 + 16 项。本轮保留原用例，新增 12 项集成测试和 2 项文档测试。最终 DDL 共 50 项，已计入 139 项。覆盖九个目标的 SQL 文本和错误路径，包括末项索引失败、相邻引号与反斜杠、恰好达到和超过名称上限、未知类型及非法参数。

未执行生成的 SQL。国产数据库实机、其他真实数据库、真实主机及原生桌面均未验收。各版本的兼容模式、字符集、隐式索引命名和执行事务语义仍需实机核对。
