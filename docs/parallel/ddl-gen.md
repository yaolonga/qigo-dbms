# db-core 建表 DDL 生成

2026-12-30 在 `parallel/ddl-gen` 分支、基线 `8f2c020` 上验证。仅生成单条 `CREATE TABLE`，不执行 SQL。**尚未接入 UI、IPC 或驱动，国产库实机语法未验收。**

## 调用方式

`DatabaseKind::dialect()` 和现有三种 `Driver::dialect()` 返回的 `&dyn Dialect` 都可以调用 `create_table_sql(&Table, &[DdlColumn]) -> db_core::Result<String>`。成功时返回不带结尾分号的完整语句，失败时只返回错误。没有新增依赖或修改连接类型。

```rust
use db_core::{DatabaseKind, DdlColumn, DdlDefault, DdlType, Table};

let table = Table { schema: "业务".into(), name: "订单".into(), view: false };
let mut id = DdlColumn::new("序号", DdlType::BigInt);
id.pk = 1;
id.auto_increment = true;
let mut label = DdlColumn::new("名称", DdlType::VarChar(50));
label.nullable = false;
label.default = Some(DdlDefault::Text("O'Brien".into()));
let sql = DatabaseKind::Postgres.dialect().create_table_sql(&table, &[id, label])?;
```

```sql
CREATE TABLE "业务"."订单" ("序号" BIGSERIAL NOT NULL, "名称" VARCHAR(50) NOT NULL DEFAULT 'O''Brien', PRIMARY KEY ("序号"))
```

现有 `Structure` 中的 `Column.data_type` 是原库类型文本，`Column` 缺少默认值和自增信息。调用方需显式选择 `DdlType` 并补齐列属性。生成器不解析或拼接原生类型文本、索引定义、任意默认表达式。普通索引、外键和生成列暂不生成。

## 方言范围

沿用 `Dialect::protocol()` 的四组策略。MySQL 系含 MySQL、OceanBase 的 MySQL 租户和 TiDB。PG 系含 PostgreSQL、KingbaseES 的 PG 兼容模式、openGauss、GaussDB 的 PG 系产品。SQLite 和达梦 DM 分别处理。

| 逻辑类型或选项 | MySQL 系 | PG 系 | SQLite | 达梦 DM |
| --- | --- | --- | --- | --- |
| Integer / BigInt | INT / BIGINT | INTEGER / BIGINT | INTEGER / INTEGER | INTEGER / BIGINT |
| Char / VarChar | CHAR(n) / VARCHAR(n) | CHAR(n) / VARCHAR(n) | CHAR(n) / VARCHAR(n) | CHAR(n) / VARCHAR2(n) |
| Text / Binary | TEXT / BLOB | TEXT / BYTEA | TEXT / BLOB | CLOB / BLOB |
| Decimal | DECIMAL(p,s) | NUMERIC(p,s) | NUMERIC(p,s) | NUMBER(p,s) |
| Date / Time / DateTime | DATE / TIME / DATETIME | DATE / TIME / TIMESTAMP | 均为 TEXT | DATE / TIME / TIMESTAMP |
| Boolean | TINYINT(1) | BOOLEAN | INTEGER | BIT |
| 自增 | AUTO_INCREMENT，要求主键首列 | SERIAL / BIGSERIAL，可独立于主键 | INTEGER PRIMARY KEY AUTOINCREMENT，限单列主键 | 返回错误，暂不推断 IDENTITY 语法 |

- 新列默认可空，`nullable = false` 生成 `NOT NULL`。主键和自增列强制非空。列按切片顺序输出，`pk` 与 `Column.pk` 一致，0 表示非主键，正数必须从 1 连续排列且不能重复。MySQL 系和 DM 拒绝直接用 Text 或 Binary 作主键。
- 每表最多一个自增列，仅接受 Integer / BigInt，不能同时指定默认值。SQLite 自增时只输出行内主键。普通单列整数、大整数或布尔主键使用 `INT NOT NULL` 和表级主键，避免成为 rowid 的别名而自动分配值。
- SQLite 只依据声明类型决定亲和性，不强制字符长度或小数精度。NUMERIC 存储可能转成浮点数，生成 SQL 时保留的有效位未必能在入库后完整回读。

## 输入检查

使用 `Dialect::qualified` 和 `quote_identifier`。表名、可选模式名和列名分别传原值，内部反引号或双引号按方言加倍。空模式名省略限定，实际建表位置由执行环境决定。后续元数据查询仍遵守 `MetadataSql::table_params` 的选库和模式要求。拒绝视图、空列集、空白名、控制字符、点号、星号、分号、双连字符和重复列。MySQL 系按小写列名去重，SQLite 忽略 ASCII 大小写，PG 系和 DM 按引用后的大小写区分。

以下为生成器采用的范围，长度和精度从 1 开始，小数位从 0 开始且不得大于精度。服务器版本、字符集、排序规则、页大小、整行字节数及索引长度可能另有限制。

| 策略 | 单个标识符 | Char / VarChar 上限 | 精度 / 小数位上限 |
| --- | --- | ---: | ---: |
| MySQL 系 | 64 个基本多文种平面字符，末尾不能有空格 | 255 / 16,383，变长按 utf8mb4 估算 | 65 / 30 |
| PG 系 | 63 个 UTF-8 字节，避免静默截断 | 10,485,760 / 10,485,760 | 1,000 / 1,000 |
| SQLite | 拒绝以 sqlite_ 开头的表名，忽略大小写 | 与 PG 系相同 | 1,000 / 1,000 |
| DM | 128 个 UTF-8 字节 | 2,000 / 4,000 | 38 / 38 |

## 默认值

- `None` 省略 DEFAULT。可空列的 `Some(DdlDefault::Null)` 输出 `DEFAULT NULL`，与空串、字符串 `'NULL'` 分开。
- `Integer(i64)` 用于整数和大整数，普通整数限制为有符号 32 位。`Decimal(String)` 接受可选负号、ASCII 整数位和可选小数部分，精度和小数位必须能容纳原值。拒绝指数、空白、表达式和需要舍入的值。PG 系布尔默认值用 TRUE / FALSE，其余用 1 / 0。
- `Text(String)` 用于字符、文本和日期时间，单引号加倍，拒绝 NUL，定长和变长列按字符数检查。日期时间语义由目标库校验。遇到反斜杠时，MySQL 系用 UTF-8 字节的十六进制字面量，PG 系用显式转义字符串，SQLite 与 DM 按标准字符串处理。目标字符集和兼容模式需另行核对。
- Binary 列以及 MySQL 系和 DM 的 Text 列暂不支持非 NULL 默认值。类型冲突会报错。

## 离线验证

在本工作树根目录只读借用主线 Cargo 缓存。构建及临时产物放在本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test ddl --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked
```

| 测试组 | 改动前通过 | 改动后通过 |
| --- | ---: | ---: |
| 单元测试 | 7 | 7 |
| DDL 集成测试 | 0 | 18 |
| 原方言集成测试 | 10 | 10 |
| 元数据缓存集成测试 | 10 | 10 |
| 文档测试 | 2 | 3 |
| 合计 | 29 | 48 |

两次均为 **0 失败、0 忽略**。新增 19 项，覆盖九种数据库的类型映射、引用符、主键顺序、自增限制、默认值转义与精度、非法名称、重复列、长度和序号边界。离线构建通过，库、DDL 测试和 API 文档通过 `-D warnings` 检查。工具链缺少 rustfmt 和 Clippy，未执行这两项检查。

另用临时 Rust 程序链接本次构建的 db-core，将实际生成的 3 条语句送入项目已有的 sql.js 内存 SQLite 3.54.1。带双引号的中文表名和列名、含单引号和反斜杠及 CRLF 的默认值、空串与 NULL 回读、自增删除后不复用、普通整数主键拒绝缺值、复合主键顺序和唯一性、非空约束与完整性检查均通过。该抽查未计入 48 项。

仅用假数据，未连接真实主机或已有数据库。除上述内存 SQLite 外，其他方言仅核对生成文本，未验收国产数据库、原生桌面或真实数据库，未运行浏览器回归。
