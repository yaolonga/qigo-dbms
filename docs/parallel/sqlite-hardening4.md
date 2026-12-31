# SQLite 驱动第四轮加固

第三十八轮，分支 `parallel/sqlite-hardening4`，基线 `fd93bbd`。本轮接续[主库与文件权限](sqlite-hardening.md)、[动态类型与错误处理](sqlite-hardening2.md)和[路径、只读连接与长字段](sqlite-hardening3.md)。[新增集成测试](../../crates/db-drivers/tests/sqlite_hardening4.rs)通过 `db_drivers::run` 使用独立临时目录、文件库和假数据。

## 行为与取舍

- **路径与只读打开**　已有普通文件只按当前权限打开，不附加创建标志。只有父目录存在、最后一项确实缺失时才允许建库。Unix 测试覆盖无效中间组件接 `..`、合法的上级目录、悬空符号链接及修复、指向只读库的链接。首次只读打开的连接仍允许写临时表。池中的可写连接在写入前若无法确认主库仍为普通文件，就返回固定错误。文件移回后可以继续写入。权限位不能反映全部 ACL，检查也无法排除路径替换和权限变化的竞态。
- **类型亲和与定位**　带引号、非空且全为空白的声明类型按 NUMERIC 处理。无声明类型仍只读。STRICT 表的 ANY 主键允许整数和同形文本并存，无法只凭显示字符串区分，因此不能用于表格更新。普通表的 ANY 仍按原亲和力处理，判断只看主库。
- **二进制主键**　普通表的 TEXT 或 NUMERIC 主键也可以存入 BLOB。绑定前检查每个主键分量，拒绝与驱动二进制摘要完全相同的字符串，避免改到同名文本行。这也会拒绝恰好是摘要的纯文本主键。含前导零的近似名称、末尾带 NUL 的文本和作为新值写入的摘要不受影响。
- **Unicode 与行数**　核对 UTF-16LE 文件中的辅助平面字符、连续 NUL、行分隔符与控制字符。UTF-8 TEXT 拒绝过长编码、代理码点、越界码点和错误续字节，BLOB 只显示字节数。保留的第 1,000 行仍完整解码，第 1,001 行只用于判断截断。
- **长字段**　参照[PostgreSQL 驱动](postgres-hardening3.md)，对查询及浏览保留的 TEXT、表格更新的新值和每个主键分量采用 **8 MiB（8,388,608 字节）** 的单值上限。按 UTF-8 字节数计算，包含 NUL。到限可用，多 1 字节报错，不截短。大 BLOB 仍返回摘要。手写 SQL 本身和数据库中存储的值不受这个客户端限额约束，可用 SQL 选取较短片段。此限额不控制 SQLite 内部缓冲或整个结果集的内存。
- **写入结果解码**　对于返回行的写入语句，在保存点中执行并解码。遇到无效 UTF-8 或超长 TEXT 时回滚本条语句，保留调用方外层事务中的先前写入。覆盖带注释、空语句、CTE 的写入、延迟外键检查失败及后续会话复用。切换日志模式的 PRAGMA 不包进保存点。

## 单并发离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test sqlite_hardening4
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 本工作树实际结果 |
| --- | --- |
| 第四轮 SQLite 集成测试 | **17 通过，0 失败**。路径与文件权限 4 项（仅 Unix），亲和力与主键定位 4 项，Unicode 与截断 3 项，写入解码及事务 3 项，长字段 3 项。 |
| `db-drivers` 整包 | **159 通过，0 失败，2 忽略**。单元 63 项，MySQL 集成 15 项，PostgreSQL 集成 17 项，SQLite 集成 64 项（13 + 11 + 7 + 16 + 17），文档测试 0 项。定向测试已包含在内。忽略的是各需独立实例的 MySQL 和 PostgreSQL 服务测试。 |
| 离线构建与严格编译 | `cargo build` 与库的 `-D warnings` 编译均通过。 |
| 差异检查 | `git diff --check` 通过，两个新文件另用 `git diff --no-index --check` 核对。当前工具链未安装 rustfmt，未自动格式化。 |

未运行全工作区测试或浏览器回归。原生桌面、Windows 真机、真实主机和真实数据库均未验收。
