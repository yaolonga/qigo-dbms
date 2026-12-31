# db-core 国产数据库方言加固第二轮

第三十二轮，分支 `parallel/dialect-hardening2`，基线 `77bd135`。改动限于[方言实现](../../crates/db-core/src/dialect.rs)、[集成测试](../../crates/db-core/tests/dialect_hardening2.rs)和本文。

[上一轮方言加固](dialect-hardening.md)已覆盖严格标识解析、原名限长、五种零宽字符、混合引号、保留字和最大页码下的所有合法页大小。[目录查询](dialect-meta.md)和[核心 SQL](core-sql-hardening.md)已说明参数绑定、主键排序及默认分页。本轮保留这些入口和 SQL 写法，增加两种可选用法，并补上仅含方向控制符的空名称检查。

## 方言选择

`DatabaseKind::from_label_or(label, fallback)` 用于调用方已确定备用方言的显示标签。先去除首尾 Unicode 空白，按 ASCII 大小写不敏感匹配原有九个标识。去除外部空白后，超过最长标识 `kingbasees` 的输入在分配小写副本前即返回备用值。

- 例如 `" KingbaseES "` 选中金仓，`"openGauss"` 选中 openGauss。空串、未知值、内部空白、全角字母、BOM、零宽字符、别名和 `oceanbase-oracle` 都使用传入的备用值。不会按名称前缀猜测租户或协议。
- 需要发现拼写错误时使用严格的 `FromStr` 或 Serde。两者仍只接受原有小写标识，不自动回退。未调整 `Driver`、连接配置或认证，也不会在执行失败后换方言重试。

## 标识符与分页

通过 `kind.dialect().page_sql_compact(&table, &structure, page, size)` 选择下表写法。示例每页 7 行，第三页偏移 14。原有 `page_sql`、`page_sql_signed` 和 `pagination_clause` 的输出不变。

| 目标 | 每段引用符 | 新入口首页 | 新入口第三页 |
| --- | --- | --- | --- |
| 达梦 DM8 | 双引号 | `FETCH FIRST 7 ROWS ONLY` | `OFFSET 14 ROWS FETCH NEXT 7 ROWS ONLY` |
| KingbaseES、openGauss、GaussDB、PostgreSQL | 双引号 | `LIMIT 7` | `LIMIT 7 OFFSET 14` |
| OceanBase MySQL 租户、TiDB、MySQL | 反引号 | `LIMIT 7` | `LIMIT 14, 7` |
| SQLite | 双引号 | `LIMIT 7` | `LIMIT 7 OFFSET 14` |

- 两种分页共用页码、大小、偏移、引用和排序逻辑。页码从 1 起，每页 1–500 行，最大偏移 2,147,483,647,000。无已知主键时不保证跨页顺序。SQLite 未指定模式时仍限定到 `main`。
- 模式、表、主键按原名分段，仅双写当前引用符。分页子句单独生成，即使表名是 `LIMIT 7 OFFSET 0` 也不会被改写。显示标签的大小写与空白处理不用于对象名。MySQL 系拒绝以 ASCII 空格结尾的原名。
- 受检名称若仅由空白、原有五种零宽字符和 Unicode 方向控制符中的任意字符组成，均视为空名。新增的 12 个方向控制符为 U+061C、U+200E–U+200F、U+202A–U+202E、U+2066–U+2069。与可见文字混用时保留并计长。此规则未穷举所有不可见字符。允许省略模式时仍可传空串，空表名、空主键名和空筛选名仍报错。
- `Dialect` 没有新增必需方法。旧 `Driver::quote`、`Driver::qualified` 仍只转义。直接使用 `MetadataSql::table_params` 仍只检查通用语法及作用域。方言目录查询会检查原名并按原值绑定。

## 离线验证

Cargo、rustc 1.101.0，使用项目依赖缓存。构建及测试临时产物位于本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$CARGO_TARGET_DIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening2 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 本工作树实测 |
| --- | --- |
| 改动前整包 | 216 项通过，0 失败，0 忽略 |
| 首批 3 项集成测试在旧实现上运行 | 1 项通过，2 项失败。达梦接受了仅含 U+061C 的标识符，也接受了只含方向控制符和空格的库名筛选。修复后 3 项均通过。 |
| 最终整包 | **228 项通过，0 失败，0 忽略**。单元 12、集成 205、文档 11，较基线新增 10 项集成和 2 项文档测试。 |
| 方言集成 | `dialects` 19 项、`dialect_hardening` 23 项、`dialect_hardening2` 10 项，共 52 项，已计入整包。 |
| 构建与警告 | 离线构建通过，库、新增集成测试目标和无依赖文档构建均通过 `-D warnings` 检查。工具链缺少 rustfmt，未运行格式化检查。 |

仅用合成数据核对 Rust 接口、SQL 文本及绑定值。未执行生成的 SQL，达梦及其他国产数据库各版本与兼容模式的语法仍需实机核对。未运行浏览器回归，原生桌面、真实主机、真实数据库均未验收。
