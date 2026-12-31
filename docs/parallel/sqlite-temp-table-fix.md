# SQLite 同名临时表修复

2026-12-30，第二十五轮，分支 `parallel/sqlite-temp-table-fix`，基线 `fe8f546`。

## 复现与修复结果

通过 `db_drivers::run` 在独立的临时文件库中顺序执行请求。在同一池化会话中创建两行的 `main.demo(id, name)` 和一行的 `temp.demo(id, name, extra)`，两表均含主键 1。更新后用显式限定库名的联表查询核对写入位置。

| 操作 | 修复前 | 修复后 |
| --- | --- | --- |
| 浏览第一页 | 返回主表 2 行，总数 1 | 返回主表 2 行，总数 2 |
| 查看结构 | `id, name, extra` | `id, name`，只列主表索引 |
| 将主键 1 的 `name` 改为 `edited` | 返回成功，主表仍为 `first`，临时表变成 `edited` | 返回成功，主表变成 `edited`，临时表仍为 `temporary` |

## 生效范围

- SQLite 库表清单和索引定义读取 `main.sqlite_schema`。列、索引列表和自动索引的列名分别使用 `main.pragma_table_xinfo`、`main.pragma_index_list`、`main.pragma_index_info`。函数名前缀避免临时表遮住函数，第二参数 `'main'` 指定被查询的对象所在库。表名仍绑定传入。
- 对外的 SQLite `Table.schema` 保持为空。先用原请求校验并重新读取结构，再在驱动内部为生成 SQL 的目标补上 `main`。分页、COUNT 和按主键 UPDATE 因此使用相同的限定名。保留标识符转义、参数绑定、只读检查和事务内影响行数检查。
- MySQL 和 PostgreSQL 继续使用原表描述。公开 API 和 `db-core` 未改动。直接调用 `Driver::update_sql` 时，空模式仍生成未限定的表名。驱动不会重写 `Request::Query` 中的手写 SQL，也不会自动清理临时对象。

## 边界验证

| 场景 | 已验证行为 |
| --- | --- |
| 无临时表 | 含中文、空格和双引号的表名可查看索引、分页和更新。原有复合主键、生成列、唯一约束及 NULL 测试通过。 |
| 主键只存在于一侧 | 仅临时表命中时更新失败，仅主表命中时更新成功，临时值保持原样。 |
| 删除主表，只剩同名临时表 | 表清单为空，旧表描述查不到列和索引，浏览及更新失败，临时行不变。 |
| 主表被同名临时视图遮住 | 创建视图前、存在期间、移除后主表总数一致。编辑写入主表，未限定的手写查询仍读临时视图。 |
| 主表换成空视图，临时表仍存在 | 总数为 0，不借用临时表的主键和索引。视图描述和旧表描述均不能写入。 |
| 显式索引与自动索引均同名 | 唯一性、DDL 和自动索引列序 `name, id` 来自主库。临时表与三个 PRAGMA 函数同名时也能读取结构。 |
| 显式传入模式名 | SQLite 的结构、浏览、更新请求继续拒绝非空 `Table.schema`，覆盖 `temp`、`main`、`aux`。 |
| 网络驱动离线对照 | 核对 MySQL 当前库和 PostgreSQL 的 `public` 模式，检查表名引用、分页目标、UPDATE 语句、占位符和绑定值顺序。 |

## 离线验证

在本工作树根目录使用 Rust 和 Cargo 1.101.0。前两条测试命令在只添加测试、尚未修复驱动时运行。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"

# 修复前
cargo test -p db-drivers --offline --locked --test sqlite -- temp
cargo test -p db-drivers --offline --locked --test sqlite

# 修复后
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
git diff --check
```

| 检查 | 实际结果 |
| --- | --- |
| 修复前 | 3 项定向复现全部失败。SQLite 集成测试共 4 项通过、9 项失败，包含这 3 项。 |
| 修复后 `db-drivers` | **19 项通过，0 失败，2 忽略**。单元 6 项、临时文件 SQLite 集成 13 项、文档 0 项。MySQL 和 PostgreSQL 外部服务测试各忽略 1 项。 |
| 构建与检查 | 单并发离线构建、库编译 `-D warnings`、`git diff --check` 通过。工具链未安装 rustfmt，未运行自动格式化。 |

另用 Node 22.14.0 内置 SQLite 在内存中核对同名索引、表值 PRAGMA 和主对象缺失时的查询结果，未计入 Cargo 测试数。全程仅使用假数据。未运行浏览器回归，原生桌面、真实主机和真实数据库均未验收。
