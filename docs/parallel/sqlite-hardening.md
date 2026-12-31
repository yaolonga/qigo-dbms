# SQLite 驱动加固

2026-12-30，第二十八轮，分支 `parallel/sqlite-hardening`，基线 `342fa5b`。

## 已核对的调用路径

- `db_drivers::run` 使用连接配置中的 SQLite 文件路径复用会话。新库可以在已有目录中创建，库列表只有 `main`。表清单来自 `main.sqlite_schema`，只含表和视图，排除 `sqlite_*`。对外的 `Table.schema` 必须为空。
- 结构查询用 `main.pragma_table_xinfo`、`main.pragma_index_list` 和 `main.pragma_index_info`，同时指定目标库 `'main'`。表名用参数绑定。隐藏列不展示，生成列和声明为 `BLOB` 的列只读。
- 沿用第二十五轮的[同名临时表修复](sqlite-temp-table-fix.md)。浏览和编辑先重新读取结构，`lib.rs` 的 `sql_target` 再给生成的分页、计数及更新语句限定 `main`。手写 SQL 仍按 SQLite 规则解析未限定的名称。
- 分页按主键序号排序。编辑由 `db-core` 校验列、完整主键和可空性，新值和主键值均用参数绑定。事务内要求恰好更新一行，否则回滚。没有主键的对象不能通过表格编辑。

## 本轮修复

1. **视图列的只读标记**　主表换成同名视图后，原有主键检查已经能阻止编辑，但列的 `read_only` 可能仍为假。结构查询现在使用同一个表名参数，从 `main.sqlite_schema` 读取实际对象类型。按 SQLite 的 ASCII 大小写规则匹配，旧描述中的 `demo` 也能识别新视图 `Demo`。
2. **池化连接上的文件权限变化**　实测先借出可写连接再撤销文件写权限，旧连接仍能更新主表。现在首次打开已标为只读的文件时显式使用 `SQLITE_OPEN_READ_ONLY`，SQLite 仍允许该连接创建临时表。已打开的可写连接在表格更新和执行 SQLite 判定可能写入的语句前复查文件权限，检测到文件转为只读就返回错误，覆盖带 `RETURNING` 的写入。

文件检查使用 `Permissions::readonly()`，不推断 ACL，也不能消除检查和写入之间的竞态。可写连接存续期间若文件转为只读，会一并拒绝可能写入临时库的语句，恢复权限后可继续写入。首次按只读模式打开的连接不会自动升级为可写，恢复权限后需要新连接。

## 临时文件集成测试

新增 [sqlite_hardening.rs](../../crates/db-drivers/tests/sqlite_hardening.rs)，每项使用独立临时目录和假数据，通过 `db_drivers::run` 请求驱动。

| 场景 | 项数 | 核对结果 |
| --- | ---: | --- |
| 创建和打开 | 2 | 空库仅列出 `main`。空表有列和主键，总数为 0，不列出 `sqlite_sequence`。把目录当作文件会返回错误，移除该目录后同一路径可建库。 |
| 标识符 | 1 | 含单双引号、空格、中文和表情的表名可列出、查结构、浏览和更新。核对带引号的键名、列名、索引名及绑定值。 |
| 主视图与临时表 | 1 | 同库不能创建同名表和视图。主表替换为非空视图后，新旧描述均返回主视图数据，所有列只读，未借用临时表主键或索引。 |
| 主表与临时视图、复合主键 | 2 | `WITHOUT ROWID` 表按 `(zone, id)` 分三页返回，第四页为空。只更新主表目标行。缺键、错名、多键、键组合不存在、改主键和唯一约束冲突均失败，原数据不变，后续合法编辑成功。 |
| NULL 与空串 | 2 | 用浏览结果和 `typeof` 区分 NULL、空串和文本 `NULL`。非空列拒绝 NULL、接受空串。普通 rowid 表中，空串键不会命中含 NULL 的复合键。 |
| 只读错误 | 3 | 首次打开只读文件、入池后撤销写权限、`PRAGMA query_only` 三种情况都能读取。表格更新、手写 UPDATE 和 DELETE RETURNING 均返回错误，数据保持原值，未发生 panic。 |

## 离线验证

在工作树根目录使用 Rust 和 Cargo 1.101.0，复用项目缓存，产物与临时库位于当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --lib --test sqlite
cargo test -p db-drivers --offline --locked --test sqlite_hardening
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 实际结果 |
| --- | --- |
| 修复前 | 原有单元与 SQLite 集成测试 19 项通过。新增测试 9 项通过、2 项失败，复现视图列标记和入池后撤销权限问题。 |
| 修复后定向验证 | 新增 11 项全部通过。 |
| 修复后 `db-drivers` 整包 | **30 项通过，0 失败，2 忽略**。单元 6、原 SQLite 集成 13、新增 SQLite 集成 11、文档 0。MySQL 和 PostgreSQL 外部服务测试各忽略 1 项。定向结果已包含在内。 |
| 构建 | 离线构建和库编译 `-D warnings` 均通过。工具链缺少 rustfmt，未自动格式化。 |

另用 Node 22.14.0 内置的 SQLite 3.47.2 在内存中核对视图标记、大小写和含引号的名称，未计入 Cargo 数字。未运行全量浏览器回归，原生桌面、真实主机、真实数据库和其他操作系统均未验收。
