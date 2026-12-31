# db-core 国产数据库方言边界

第二十九轮，分支 `parallel/dialect-hardening`，基线 `3df5308`。本轮只用假数据核对 Rust 接口、SQL 文本和绑定值。**未执行生成的 SQL，国产数据库实机、真实主机、真实数据库和原生桌面均未验收。** 第二十六轮的历史结果保留在文末。

## 第二十九轮改动

- 沿用九种目标、四组策略和公开签名。原实现会接受只含 U+200B 零宽空格的名称，引用、目录查询和建表三个入口均已复现。现在统一拒绝空串，以及仅由 Unicode 空白、U+200B 至 U+200D、U+2060、U+FEFF 组成的名称。这是客户端对这五个零宽字符的明确限制，未覆盖所有不可见字符。
- 有其他文字时保留这些字符，仍按原名计长。已有对象若只用上述空白或零宽字符命名，受检接口会报错。空模式 `""` 仍可表示未限定表名，目录查询的模式要求不变。`None` 表示不筛选，`Some("")` 报错。旧转义接口和更新时绑定的值保持原样。
- `DatabaseKind::from_str` 在进入 Serde 前拒绝比最长标识 `kingbasees` 更长的输入，避免为未知值构造包含整段输入的中间错误消息。新增更长的种类标识时需同步调整这项检查。直接使用 Serde 的行为不变。
- 分页按主键序号逐项引用并写入 `ORDER BY`，省去暂存所有已引用列名和拼接后的中间字符串。任一主键名无效则整条生成失败。保留字和普通名称使用相同的引用规则，目录参数始终绑定原名。

## 核对结果

`DatabaseKind::dialect()` 沿用九种目标、四组策略。表中端口为代码建议值，实际部署参数优先。国产库尚未接入连接配置、认证、驱动和结果解码。

| 目标 | 种类标识 | 协议或模式 | 建议端口 | 引用符 | 分页 |
| --- | --- | --- | ---: | --- | --- |
| 达梦 DM | `dm` | DM 原生 | 5236 | 双引号 | OFFSET / FETCH NEXT |
| 人大金仓 KingbaseES | `kingbasees` | PG 兼容模式 | 54321 | 双引号 | LIMIT / OFFSET |
| openGauss | `opengauss` | PG 系 | 5432 | 双引号 | LIMIT / OFFSET |
| GaussDB | `gaussdb` | PG 系产品 | 8000 | 双引号 | LIMIT / OFFSET |
| OceanBase | `oceanbase` | MySQL 租户直连 OBServer | 2881 | 反引号 | LIMIT / OFFSET |
| TiDB | `tidb` | MySQL 系 | 4000 | 反引号 | LIMIT / OFFSET |
| MySQL | `mysql` | MySQL | 3306 | 反引号 | LIMIT / OFFSET |
| PostgreSQL | `postgres` | PG | 5432 | 双引号 | LIMIT / OFFSET |
| SQLite | `sqlite` | 嵌入式 | 无 | 双引号 | LIMIT / OFFSET |

达梦模板面向支持标准行限制子句的 DM8 版本。OceanBase 未覆盖 Oracle 租户，代理端口需要另配。不同版本与兼容模式下的语法、标识符编码和长度、目录权限、认证与 TLS 仍需实机核对。

## 方言选择与分页

- `DatabaseKind` 的 `FromStr` 实现复用 Serde 的小写标识。空串、未知值、别名、大小写变体和多余空白均报错，无自动回退。已有明确的 `Driver` 时可用 `DatabaseKind::from(driver)`。连接配置仍只接受 MySQL、PostgreSQL 和 SQLite。未知列类型的显示值 `TEXT` 与目录权限不足时的备用查询都不会改变方言。
- `Request::Browse` 的页码和页大小为 `u32`。负数和超过 `u32::MAX` 的整数在反序列化时失败。零能反序列化，在 `page_sql` 生成 SQL 时被拒。`page_sql_signed` 接受两个 `i64`，先用 `u32::try_from` 检查范围，再调用同一个 `page_sql`，避免强制转换后落入其他合法页。
- 页码从 1 到 4,294,967,295，每页 1 到 500 行。偏移按 `(page - 1) * size` 做受检乘法，要求能放进 `i64`，当前最大偏移为 2,147,483,647,000。达梦输出 `OFFSET n ROWS FETCH NEXT m ROWS ONLY`，其他目标输出 `LIMIT m OFFSET n`。`pagination_clause(size, offset)` 只格式化已校验的参数。
- 沿用复合主键序号排序，无主键时不保证跨页顺序。SQLite 空模式分页仍限定到 `"main"`，显式模式按传入值引用。

```rust
use db_core::{DatabaseKind, Structure, Table};

fn main() -> db_core::Result<()> {
    let d = "kingbasees".parse::<DatabaseKind>()?.dialect();
    let t = Table { schema: "业务".into(), name: "订\"单".into(), view: false };
    let s = Structure::default();
    assert_eq!(
        d.page_sql_signed(&t, &s, 3, 25)?,
        r#"SELECT * FROM "业务"."订""单" LIMIT 25 OFFSET 50"#
    );
    assert_eq!(d.columns_query(&t)?.params, ["业务", "订\"单"]);
    assert!(d.page_sql_signed(&t, &s, -1, 25).is_err());
    assert!("oceanbase-oracle".parse::<DatabaseKind>().is_err());
    assert!(d.quote_identifier("\u{200b}").is_err());
    assert_eq!(d.quote_identifier("组\u{200d}织")?, "\"组\u{200d}织\"");
    assert_eq!(DatabaseKind::TiDb.dialect().quote_identifier("order")?, "`order`");
    assert_eq!(DatabaseKind::Dm.dialect().page_sql(&t, &s, 1, 5)?,
        r#"SELECT * FROM "业务"."订""单" OFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY"#);
    Ok(())
}
```

## 标识符

模式、表、列按单个原名分别校验。引用前计算长度，超出限制报错，不截断或规范化 Unicode。只双写当前方言的引用符，连续出现的每一个都双写。仍拒绝全空白、控制字符、点号、星号、分号和 `--`。

| 策略 | 单个原名的应用限制 | 依据 |
| --- | --- | --- |
| PG 系 | 63 个 UTF-8 字节 | 沿用建表策略 |
| 达梦 | 128 个 UTF-8 字节 | 沿用建表策略 |
| MySQL 系 | 64 个 Unicode 基本多文种平面字符，末尾不能有 ASCII 空格 | 沿用建表策略，组合字符逐个计数 |
| SQLite | 256 个 UTF-8 字节 | 与 `db-io` 结构交换层 `MAX_IDENTIFIER_BYTES` 相同的应用上限 |

以上是客户端策略。受检接口拒绝超限名称，包括 SQLite 中超过 256 字节的名称。该值不代表 SQLite 引擎限制。

- `quote_identifier` 和 `Dialect::qualified` 负责引用。分页检查模式、表和参与排序的主键，建表和 `Driver::update_sql` 也通过受检入口引用名称。绑定的更新值和主键值不受名称限制。
- `databases_query`、`tables_query`、`columns_query`、`indexes_query` 和 `table_from_metadata` 应用相同的长度与字符范围检查。目录参数传原名，保留既有模式和所有者要求，见[方言元数据约定](dialect-meta.md)。
- 旧 `Driver::quote`、`Driver::qualified` 只转义。直接调用 `MetadataSql::table_params` 仍只检查通用名称语法和作用域。需要上述方言限制时使用受检接口。

## 第二十九轮离线验证

Rust 和 Cargo 均为 1.101.0。借用主线 Cargo 缓存，构建和测试临时文件在本工作树 `target/`。

| 检查 | 本工作树实测 |
| --- | --- |
| 改动前整包 `cargo test -p db-core --offline --locked --quiet` | 179 项通过，0 失败，0 忽略 |
| 原实现复现 `--test dialect_hardening -- blank_` | 首批 3 项全部失败，均在仅含 U+200B 的名称上复现。修复后全部通过 |
| 最终整包 `cargo test -p db-core --offline --locked` | **188 项通过，0 失败，0 忽略**。单元 10、集成 170、文档 8 |
| 方言集成 | `dialects` 19 项、`dialect_hardening` 23 项，共 42 项，均已计入整包。后者单独运行也全部通过 |
| 构建及警告检查 | 离线构建通过，库、`dialect_hardening` 测试和无依赖文档构建均通过 `-D warnings` 检查 |
| 本文 Rust 示例 | `rustdoc --test` 单独运行 1 项通过，未计入 188 项 |

新增 9 项集成测试。种类解析覆盖隐藏字符、未知 JSON 值和 1 MiB 未知标识。名称覆盖空串、混合空白、零宽字符、组合字符、纯引用符达到上限和超限、更新列名与绑定值的区别。九种目标逐字比对保留字出现在模式、表和乱序复合主键中的 SQL，核对无主键首页与偏移恰好为 4,294,967,296 的分页结果。

当前工具链未安装 rustfmt，未运行格式化检查。未安装系统包，未运行浏览器回归。

```bash
set -e
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
cargo test -p db-core --offline --locked --test dialect_hardening
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked

paths=()
for directory in "$CARGO_TARGET_DIR"/debug/build/*/*/out; do
  paths+=("-Ldependency=$directory")
done
rustdoc --edition=2021 -D warnings --test docs/parallel/dialect-hardening.md \
  --extern db_core="$CARGO_TARGET_DIR/debug/libdb_core.rlib" "${paths[@]}"
```

## 第二十六轮历史结果

基线 `23ee505`。以下数字仅对应第二十六轮，未与本轮相加。

| 检查 | 本工作树实测 |
| --- | --- |
| 改动前 `cargo test -p db-core --offline --locked --quiet` | 111 项通过，0 失败，0 忽略 |
| 首批 6 项新增集成测试在旧实现运行 | 2 项通过，4 项失败，复现引用、目录、更新入口未限长和 MySQL 系接受补充平面字符 |
| 改动后 `cargo test -p db-core --offline --locked` | **125 项通过，0 失败，0 忽略**。单元 10、DDL 34、原方言 19、新方言 14、元数据缓存 26、注册表 16、文档 6 |
| 构建和警告检查 | 离线构建通过，库编译和无依赖文档构建均通过 `-D warnings` |
| 本文 Rust 示例 | `rustdoc --test` 单独运行 1 项通过，未计入 125 项 |

新增测试覆盖原名刚好达限和多一字符或字节、1 MiB 连续混合引号、组合字符与补充平面字符、限定名和复合主键、目录原值绑定、建表与更新、旧转义接口、未知方言和非法分页参数。在最大页码下逐项检查九种目标的 1–500 行分页，共 4,500 组，计为一项集成测试。

本机 Cargo 将依赖分散在各包的 `out` 目录。单独编译本文示例时只加入含 `.rlib` 的路径曾报 E0463，改用包含过程宏在内的依赖路径后通过。
