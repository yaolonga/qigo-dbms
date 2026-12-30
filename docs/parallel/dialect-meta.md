# db-core 方言元数据查询

2026-12-30 在 `parallel/dialect-meta` 分支、基线 `661c2f0` 上离线验证。变更限于 `db-core` 方言层和集成测试。**国产库实机、原生桌面、真实主机和真实数据库均未验收。** 未接入驱动、认证、IPC 或界面，未运行浏览器回归。

## 九种目标的查询约定

`DatabaseKind::dialect()` 仍返回 `&dyn Dialect`。保留原 trait 签名、端口、`metadata_sql()` 和 `table_params()`。下表的参数用于查询列和索引。表名始终是单个名称，先选库的目标要求 `Table.schema` 为空。

| 目标 | 协议与建议端口 | 表清单筛选 | 列、索引绑定顺序 | 引用符 | 分页 |
| --- | --- | --- | --- | --- | --- |
| MySQL | MySQL 3306 | 当前库 | `?` 表 | 反引号 | LIMIT / OFFSET |
| PostgreSQL | PG 5432 | 模式 | `$1` 模式、`$2` 表 | 双引号 | LIMIT / OFFSET |
| SQLite | 嵌入式 | main | `?` 表 | 双引号 | LIMIT / OFFSET |
| 达梦 DM8 | DM 5236 | 所有者 | `?` 所有者、`?` 表 | 双引号 | OFFSET / FETCH NEXT |
| 人大金仓 KingbaseES | PG 兼容模式 54321 | 模式 | `$1` 模式、`$2` 表 | 双引号 | LIMIT / OFFSET |
| openGauss | PG 5432 | 模式 | `$1` 模式、`$2` 表 | 双引号 | LIMIT / OFFSET |
| GaussDB | PG 系产品 8000 | 模式 | `$1` 模式、`$2` 表 | 双引号 | LIMIT / OFFSET |
| OceanBase | MySQL 租户直连 2881 | 当前库 | `?` 表 | 反引号 | LIMIT / OFFSET |
| TiDB | MySQL 4000 | 当前库 | `?` 表 | 反引号 | LIMIT / OFFSET |

## 查询与权限不足时的处理

四个新方法返回主语句 `sql`、绑定值 `params` 和可选的降级语句 `on_permission_denied`。查询结构没有从 crate 根重新导出，调用端通过类型推断直接使用返回值的字段。这里只生成查询，执行和错误分类由驱动负责。

```rust
use db_core::DatabaseKind;

fn main() -> db_core::Result<()> {
    let d = DatabaseKind::KingbaseEs.dialect();
    let list = d.tables_query(Some("财务"))?;
    assert_eq!(list.params, ["财务"]);
    let view = d.table_from_metadata("财务", "O'Brien", "VIEW")?;
    let columns = d.columns_query(&view)?;
    assert_eq!(columns.params, ["财务", "O'Brien"]);
    assert!(view.view);
    assert_eq!(d.column_type_or_text(None), "TEXT");
    Ok(())
}
```

- `databases_query(None)` 和 `tables_query(None)` 使用原来的无参语句。`Some(name)` 用等号和一个绑定值精确过滤库名或上表中的范围。单引号、百分号、下划线和形似占位符的字符都按原值传递。拒绝空名、全空白名以及含控制字符、点号、星号、分号或双连字符的名称。MySQL 系不会自动切库，SQLite 只接受 `main`。
- `columns_query(&table)` 和 `indexes_query(&table)` 复用原模板与 `table_params` 校验。两个查询都不能在缺少模式或所有者时退回其他同名表。
- 仅当驱动确认是系统目录访问权限不足时，才用**同一组参数**执行一次降级语句。空结果、语法错误、超时和连接错误不触发重试。若无备选语句或重试失败，向调用者报告错误。PG 事务已因错误中止时，驱动需先回滚到可查询状态。

| 策略 | 库和对象清单降级 | 列和索引降级 |
| --- | --- | --- |
| MySQL 系 | `DATABASE()` 仅返回已选库，`SHOW FULL TABLES` 保留表类型 | 列只读 `information_schema.COLUMNS`，省略主键联查。索引按列顺序返回可见的主键、唯一约束 |
| PG 系 | `current_database()` 仅返回当前库。用 `pg_class`、`pg_namespace` 筛选有模式 USAGE、表 SELECT 权限的普通表、分区表和视图 | 从 `information_schema.columns` 取通用类型，精度或原生类型细节可能缺失。仅列出可见主键、唯一约束，索引定义留空 |
| 达梦 | 从 `V$DATABASE` 退到 `SYS_CONTEXT('USERENV', 'DB_NAME')`。从 `ALL_OBJECTS` 退到 `USER_OBJECTS` | 使用 `USER_TAB_COLUMNS`、`USER_INDEXES` 和 `USER_IND_COLUMNS`。请求所有者必须与当前用户一致 |
| SQLite | 固定 main，无服务器用户目录，权限拒绝时不重试 | 沿用 main 下的表值 PRAGMA，不绕过授权器 |

降级列查询的主键序号统一为 0，表示未确认主键。降级结果仅供浏览，不能据此开放编辑或断定没有普通索引。实机仍需核对各版本的系统视图、字段类型、DM 的上下文函数与位置绑定、MySQL 兼容产品对带参数 `SHOW FULL TABLES WHERE` 的支持。

## 对象、类型和分页

- `table_from_metadata` 识别 `TABLE`、`BASE TABLE` 和视图标签，忽略标签首尾空白和英文大小写。`VIEW`、`SYSTEM VIEW`、`MATERIALIZED VIEW` 均设置 `Table.view`，未知类别报错。识别标签不保证目录能列出所有物化视图。
- 驱动把缺失或未映射的列类型作为 `None` 传给 `column_type_or_text`。空串和全空白也显示为 `TEXT`，已映射的原生类型保留精度、符号、数组等信息。这只影响显示标签，数据 NULL、二进制和生成列的只读判断仍由驱动处理。
- `page_sql` 从第 1 页开始，大小限 1–500。按复合主键顺序排序，无主键时不保证顺序。偏移使用受检乘法，并限制在有符号 64 位范围。当前 `u32` 页码最大合法偏移为 2,147,483,647,000。单元测试额外用 `u64` 输入触发两种溢出。
- 分页沿用单个标识符校验，模式、表和每个主键分别双写内部引用符。内存抽查发现同名临时表会遮蔽 SQLite 主库表，已将空模式名的分页限定为 `"main"."表"`，显式模式保持原样。旧 `Driver::update_sql` 仍按原规则生成未限定的名称，存在同名临时表时需另行核对写入目标。

## 离线验证

Rust 1.101.0，主线 Cargo 缓存只读，产物与临时文件在本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1
export CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1 TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 实际结果 |
| --- | --- |
| 修改前方言集成测试 | 10 项通过 |
| 修改后 db-core 测试 | **59 项通过，0 失败，0 忽略**。单元 8、DDL 18、方言 19、元数据缓存 10、文档 4 |
| 构建与警告检查 | 构建、库编译和无依赖文档构建通过。工具链未安装 rustfmt，未运行格式化 |
| 假目录抽查 | **52 次查询执行通过**。SQLite 7、达梦模板 17、TiDB 模板 12、KingbaseES 模板 16。未计入 Cargo 测试数 |

抽查从编译后的 `db-core` 取出 SQL 和绑定值，用 Node 22.14.0 内置的 SQLite 3.47.2 在内存执行。SQLite 原句覆盖同名临时表、视图、生成列、索引和第 2 页。模拟目录检查跨模式同名表、权限范围、复合键顺序和主键信息缺失。DM 模拟当前用户及上下文函数，TiDB 只执行兼容的 SELECT，PG 模拟函数并适配类型转换与占位符。以上没有验证厂商服务器语法、协议、权限错误码或真实驱动解码。
