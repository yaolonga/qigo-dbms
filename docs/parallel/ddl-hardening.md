# 第二十四轮 · db-core 建表 DDL 加固

2026-12-30，分支 `parallel/ddl-hardening`，基线 `cd12c84`。核对 `DatabaseKind::dialect()` 后确认有九个目标、四组协议策略。本轮只生成一条没有结尾分号的 `CREATE TABLE` 文本，未接入驱动、IPC 或 UI。

## 如何声明唯一键

原有 `create_table_sql(&table, &columns)` 和 `DdlColumn` 的字段保持不变。新增 `create_table_sql_with_unique_keys(&table, &columns, unique_keys)`，第三个参数为 `&[&[&str]]`。每个内层切片对应一个匿名 `UNIQUE` 约束，传 `&[]` 与原入口等价。

```rust
use db_core::{DatabaseKind, DdlColumn, DdlDefault, DdlType, Table};

fn main() -> db_core::Result<()> {
    let table = Table { schema: "业务".into(), name: "order".into(), view: false };
    let mut id = DdlColumn::new("id", DdlType::BigInt);
    id.pk = 2;
    let mut tenant = DdlColumn::new("tenant", DdlType::Integer);
    tenant.pk = 1;
    let mut code = DdlColumn::new("code", DdlType::VarChar(20));
    code.default = Some(DdlDefault::Text("O'Brien".into()));
    let alias = DdlColumn::new("alias", DdlType::VarChar(20));
    let sql = DatabaseKind::KingbaseEs.dialect().create_table_sql_with_unique_keys(
        &table,
        &[id, tenant, code, alias],
        &[&["tenant", "code"], &["alias"]],
    )?;
    assert_eq!(sql, concat!(
        r#"CREATE TABLE "业务"."order" ("id" BIGINT NOT NULL, "tenant" INTEGER NOT NULL, "#,
        r#""code" VARCHAR(20) DEFAULT 'O''Brien', "alias" VARCHAR(20), "#,
        r#"PRIMARY KEY ("tenant", "id"), UNIQUE ("tenant", "code"), UNIQUE ("alias"))"#
    ));
    Ok(())
}
```

- 列按声明顺序输出。主键按 `pk` 从 1 连续排列，0 表示非主键。跳号、重号、超大序号报错。主键和自增列强制非空。
- 唯一键按传入顺序输出，键内列顺序独立于表列和主键顺序。允许多组键共享列。唯一键不强制非空，允许可空列使用 `DEFAULT NULL`。多行 NULL 的唯一性语义由目标库决定。
- 每个键至少有一列，引用必须匹配已声明的列。键内重复引用、与主键或其他唯一键列序完全相同均报错，包括 SQLite 行内主键。生成器不对列排序。同一组列换序后按不同列序处理，部署前应确认目标库是否允许冗余约束。
- 键成员传原始列名。输出复用声明时引用好的列名。`&["a, b"]` 引用一列，`&["a", "b"]` 引用两列。不会解析索引定义、表达式、前缀长度或排序方向。普通索引、命名约束、外键、生成列和自动推断源库类型仍未接入。

## 九个目标的生成规则

| 目标 | 标识符 | 类型和自增策略 | 兼容范围 |
| --- | --- | --- | --- |
| MySQL | 反引号 | `INT`、`TINYINT(1)`、`AUTO_INCREMENT` | 自增要求主键首列 |
| OceanBase | 反引号 | 沿用 MySQL 系 | 仅 MySQL 租户，不覆盖 Oracle 租户 |
| TiDB | 反引号 | 沿用 MySQL 系 | 不推断 `AUTO_RANDOM` 或聚簇索引选项 |
| PostgreSQL | 双引号 | `INTEGER`、`BOOLEAN`、`SERIAL` / `BIGSERIAL` | 自增可独立于主键 |
| 人大金仓 KingbaseES | 双引号 | 沿用 PG 系 | 按 PostgreSQL 兼容模式生成 |
| openGauss | 双引号 | 沿用 PG 系 | 不生成分布键或存储选项 |
| GaussDB | 双引号 | 沿用 PG 系 | 仅 PG 系产品 |
| 达梦 DM | 双引号 | `VARCHAR2`、`NUMBER`、`BIT`、`CLOB` | 遇到自增返回错误，未推断 `IDENTITY` |
| SQLite | 双引号 | 自增用行内 `INTEGER PRIMARY KEY AUTOINCREMENT` | 自增限单列整数主键，普通单列整数主键用 `INT` 避免隐式分配 rowid |

MySQL 系和 DM 拒绝直接把 `Text` 或 `Binary` 放入主键或唯一键。唯一键不改变已有自增限制。完整逻辑类型映射见 [原 DDL 说明](ddl-gen.md)。表中各项描述生成器输出，服务器版本、兼容模式、字符集、排序规则、行宽和索引长度仍需实机核对。

## 名称和字面量边界

- 模式、表、列分别传入未引用的原名。包括 `order`、`select` 在内的保留字一律引用，连续出现的当前方言引用符逐个加倍。拒绝空白名、控制字符、点号、星号、分号、`--` 和重复列。列名错误标明列号，唯一键错误标明键号和相关成员位置，均从 1 开始，不回显输入值或部分 SQL。
- 列去重和键查找共用比较规则。MySQL 系按 Unicode 小写比较，限 64 个基本多文种平面字符，拒绝末尾空格。SQLite 只忽略 ASCII 大小写，`sqlite_` 保留前缀仅限制表名。PG 系和 DM 按原大小写区分，分别限 63 和 128 个 UTF-8 字节。长度在引用前计算。
- PG 系保守拒绝与系统列完全同名的 `ctid`、`tableoid`、`xmin`、`xmax`、`cmin`、`cmax`。大写 `"CTID"` 和同名表仍可使用。
- 默认值只接收 `DdlDefault`。普通字符串的单引号加倍。含反斜杠时，MySQL 系用 UTF-8 字节十六进制 `X'…'`，PG 系用 `E'…'` 并双写反斜杠，SQLite 和 DM 保留反斜杠。MySQL 系遇到 Ctrl+Z 也用十六进制，避免客户端把原始字符当作文件结束。所有目标拒绝 NUL，区分省略默认值、空串、文本 `'NULL'` 和 `DEFAULT NULL`。

## 离线验证

本工作树使用项目已有的离线缓存，Rust 和 Cargo 均为 1.101.0。构建与临时产物在本工作树的 `target/` 下。单并发复验命令如下。

```bash
export CARGO_HOME="$PWD/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test ddl_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked
```

| 测试组 | 基线通过 | 加固后通过 |
| --- | ---: | ---: |
| 单元测试 | 8 | 8 |
| `ddl` | 18 | 18 |
| `ddl_hardening` | 0 | 16 |
| `dialects` | 19 | 19 |
| `meta_cache` | 10 | 10 |
| `registry` | 16 | 16 |
| 文档测试 | 4 | 5 |
| **合计** | **75** | **92** |

两次均为 **0 失败、0 忽略**。新增 16 项离线集成测试和 1 项 API 文档测试。原实现可复现 PG 系接受系统列名、MySQL 系原样输出 Ctrl+Z 两项问题，修复后对应测试通过。离线构建通过，库、新增集成测试、API 文档均通过 `-D warnings` 检查。工具链未安装 rustfmt 和 Clippy，未运行这两项。

另用 `rustdoc --test --edition=2021 -D warnings` 链接本次构建的 db-core，独立运行本文的 KingbaseES 示例，1 项通过，未计入上表。核对了生成的 `trait.Dialect.html` 中新方法的链接和目标锚点。

仅用假数据核对 SQL 文本和错误，未执行建表语句。原生桌面、真实主机、真实数据库及各国产库实机语法均未验收，未运行浏览器回归。
