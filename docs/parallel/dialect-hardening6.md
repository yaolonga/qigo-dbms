# db-core 国产数据库方言加固第六轮

第四十四轮，分支 `parallel/dialect-hardening6`，基线 `8fb11b2`。在[第五轮](dialect-hardening5.md)基础上修改[方言策略](../../crates/db-core/src/dialect.rs)，新增[集成测试](../../crates/db-core/tests/dialect_hardening6.rs)和本文。仍是九种目标、四组协议。驱动、端口、连接配置、依赖和公共接口均未改动。

## 元数据查询

- **KingbaseES、openGauss、GaussDB、PostgreSQL** 的列主查询按模式和表名绑定 `$1`、`$2`。`pg_attribute` 也保存索引、序列和独立复合类型的属性。现在只从普通表、分区表、视图、物化视图和外部表读取列（`relkind` 为 `r/p/v/m/f`）。这是按名称查列的规则，表清单的可见范围保持不变。
- PG 系过去只看列自身的 `attnotnull`。现在沿域类型的 `typbasetype` 递归查找，列或任一层域声明非空时返回不可空。`UNION` 对已访问的类型行去重，不沿数组元素类型传播约束。类型仍按原始 OID 和修饰符调用 `pg_catalog.format_type`，主键序号与结果列顺序不变。权限备用查询沿用 `information_schema.columns` 的 `is_nullable` 和通用类型。
- **达梦** 索引主查询保留索引所有者与索引名的关联，增加表所有者和表名匹配。当前用户的备用查询在索引名之外也核对表名。新条件放在 `LEFT JOIN` 的 `ON` 内，缺少匹配列时仍返回索引，列名和位置为 NULL。两个查询均按表所有者、表名绑定。
- **OceanBase MySQL 租户、TiDB、MySQL** 的索引模板仍按索引名和序号排列。如果 `STATISTICS` 对表达式位置返回 NULL 列名，模板保留该位置。未新增表达式解析或驱动解码。各组权限备用查询仍仅供浏览，未接入自动重试。

## 本轮边界

| 范围 | 新增验证 |
| --- | --- |
| 分页 | 第 3,221,225,473 页，每页 4 或 500 行，偏移分别为 12,884,901,888 和 1,610,612,736,000。低 32 位均为零，紧凑分页仍须保留偏移。三个入口都按主键序号分别引用数字列名 `1`、`01`。 |
| Unicode 判重 | MySQL 系主键名以希腊大写 Σ 和组合重音结尾，小写时得到词尾 ς。与同名主键或普通列冲突时拒绝分页，另用 σ 的对照项通过。仅核对现有 Rust 小写规则，未模拟服务端排序规则。 |
| 引用与控制字符 | 三个活动引用符之间的 U+200B、U+2060 在绑定与排序时均原样保留，引用符分别双写。将中间字符替换为 NUL、TAB、DEL、NEL、U+2028 或 U+2029 时，引用、索引查询和排序均报错。 |
| 数值类型 | 对 `NUMBER`、`DECIMAL`、`NUMERIC` 的精度和小数位分别验证 4,294,967,295 和 4,294,967,296。显示借用原标签。前者可解析但超出建表限制，后者显式转换回退为 `Text`。 |
| 参数内空白 | 参数内部的 U+00A0、U+2007、U+202F、U+3000 保留。逗号后的 TAB、LF、CR、NEL、行或段分隔符让显示回退为 `TEXT`。直接对原文调用 DDL 解析器仍会去掉参数首尾空白。 |

## 离线验证

Cargo、rustc 1.101.0。使用项目已有缓存，产物与临时文件位于当前工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test dialect_hardening6
cargo build -p db-core --offline --locked
cargo test -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test dialect_hardening6 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 检查 | 本工作树结果 |
| --- | --- |
| 修改前 | 首批 4 项目录模板断言均失败，覆盖 PG 系可空性和关系类别、达梦主查询和备用查询。 |
| 整包首跑 | 169 项通过、1 项失败后停止。达梦模板在表名参数与 `ORDER BY` 之间换行，触发已有文本断言。恢复原空格后该项单独复验通过，原测试未改。 |
| 最终整包 | **337 项通过，0 失败，0 忽略**。单元 12、集成 314、文档 11。 |
| 方言集成 | `dialects` 19、`dialect_hardening` 23，第二至第六轮依次为 10、11、14、10、10，合计 **97 项**，已计入整包。本轮 10 项单独运行全部通过。 |
| 构建 | 离线构建通过。库、本轮集成测试目标和无依赖文档构建均通过 `-D warnings` 检查。当前工具链未安装 rustfmt，未执行格式化检查。 |

### 内存假目录抽查

从编译后的 `db-core` 导出 SQL 与实参，用 Node.js 22.14.0 内置的 SQLite 3.47.2 在内存执行。**46 次查询和 10 次对照通过**，未计入 Cargo 测试数。

| 策略 | 查询 | 对照 | 结果 |
| --- | ---: | ---: | --- |
| PG 系 | 40 | 8 | 四种目标分别切换十种关系类别，五种返回预期列，五种无行。覆盖直接非空、嵌套域、数组、合成循环域、已删除列和跨表同名主键。去掉域检查后漏判非空，去掉类别限制后索引也返回列。 |
| 达梦 | 3 | 2 | 主查询返回 4 行，当前用户备用查询返回 3 行，其他所有者的备用查询返回 0 行。移除新增关联条件后，分别混入错表或错所有者的列。 |
| MySQL 系 | 3 | 0 | 三种目标的混合索引均按 1、2、3 排序，第 2 项保留 NULL 列名。排除了不同库或不同表的同名索引。 |

PG 系抽查替换了类型转换、占位符和类型显示函数，达梦用内存函数模拟当前用户，MySQL 系模拟 `DATABASE()`。达梦主查询的对照最初预期 7 行，实际 6 行，因为缺失列的 NULL 占位行会被错表列替代。改为核对实际列名后全部重跑通过。

只用合成数据，未连接真实主机或真实数据库，未执行全量浏览器回归。原生桌面、Windows 真机、国产库实机和各兼容模式均未验收。仍需实机核对 PG 系递归查询及目录字段、达梦索引视图字段、MySQL 系表达式索引的表示与解码。

## 本地提交状态

本次沙箱的 Git 元数据只读，`git add` 无法创建 `index.lock`。按指定身份仅尝试一次 `git commit --only`，因两个新文件未能加入索引而失败。实现、集成测试和本文均保留在工作树中，未暂存。未包含 `node_modules` 软链，未重试或推送。
