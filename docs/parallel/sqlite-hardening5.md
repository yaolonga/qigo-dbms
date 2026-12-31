# SQLite 驱动第五轮加固

第四十一轮，分支 `parallel/sqlite-hardening5`，基线 `e4dcfbb`。接续[第四轮边界](sqlite-hardening4.md)。本轮只改 [SQLite 驱动](../../crates/db-drivers/src/sqlite.rs)、[第五轮集成测试](../../crates/db-drivers/tests/sqlite_hardening5.rs)和本说明。集成测试经 `db_drivers::run` 调用驱动，使用各自的临时文件库和合成数据。

## 新增边界

- **文件名**　路径额外拒绝 U+2028、U+2029 和 Unicode 的 12 个双向控制字符（U+061C、U+200E–U+200F、U+202A–U+202E、U+2066–U+2069）。普通从右向左书写的文字、零宽连接符和非连接符仍按原名打开。另验 Unix 符号链接循环、链接指向目录和修复后重开。
- **池中连接和只读打开**　Unix 记录打开时文件的设备号和 inode。可写连接在写入前核对 SQLite 解析后的路径及用户原路径，防止原址换成另一普通文件或符号链接改指后写入旧库。路径恢复原文件后仍可写。另验从只读硬链接打开，恢复权限后带 CTE 和 `RETURNING` 的删除仍无法修改主库，临时表的 `DELETE RETURNING` 可用。
- **亲和力与主键**　同一个 DOUBLE 主键列里，实数正无穷和文本 `inf` 的显示值相同。绑定字符串会命中文本行，负无穷同理。表格更新沿用二进制摘要的保守规则，拒绝任何主键分量恰为 `inf` 或 `-inf`，包括同名纯文本键。末尾带 NUL 的近似值、有限实数及把这两个字符串写入普通字段仍可用。另验带点和无点的非 ASCII 字母、全角字符不会被当作 ASCII 类型关键词。
- **解码**　目录中的表名、列名、声明类型、索引名和定义须为合法 UTF-8 TEXT，不能含 NUL。用临时库事务模拟异常目录记录，核对表清单、结构和更新失败后回滚并复用连接。普通绑定值保留 NUL。UTF-16BE 文件核对含 NUL 和辅助平面字符的主键、字段内容、控制字符以及重复和空别名。
- **超长字段**　将原有的单值 8 MiB（8,388,608 字节）限额扩展到查询列名、传入的表名和上述目录文本。按 UTF-8 字节计数，先验长度再解码目录文本及单元格。覆盖无结果行的列别名、外层事务内超长的 `RETURNING` 别名、超长表名和声明类型，以及包含完整建索引语句的定义。验证到限与多一字节时的行为，也验证含 NUL 和非法尾字节时长度错误优先。

设备号和 inode 检查限 Unix，无法消除检查和写入之间的竞态或推断所有 ACL。只读查询仍可读取池中原先打开的文件。单值限额不限制手写 SQL 的长度、结果集总量或 SQLite 内部缓冲。

## 单并发离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test sqlite_hardening5
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 本工作树实际结果 |
| --- | --- |
| 第五轮 SQLite 集成 | **16 通过，0 失败**。路径与只读打开 5 项（其中 4 项仅 Unix），亲和力与主键 2 项，UTF-16BE 与异常目录解码 3 项，长度边界 6 项。 |
| `db-drivers` 整包 | **203 通过，0 失败，2 忽略**。单元 79 项，MySQL 集成 21 项，PostgreSQL 集成 23 项，SQLite 集成 80 项（13 + 11 + 7 + 16 + 17 + 16），文档测试 0 项。已包含定向测试。忽略的是需要独立 MySQL 和 PostgreSQL 实例的两项服务测试。 |
| 离线构建与严格编译 | `cargo build` 和库的 `-D warnings` 编译均通过。 |
| 差异检查 | `git diff --check` 通过。两个新文件以 `git diff --no-index --check` 另验，无空白错误。当前工具链缺少 rustfmt，未自动格式化。 |

未运行全工作区测试或浏览器回归。原生桌面、Windows 真机、真实主机和真实数据库均未验收。

## 本地提交状态

提交流程只列出上述三个文件，排除 `node_modules` 软链。沙箱内 Git 工作树元数据只读，`git add` 无法创建 `index.lock`，退出码 128。流程停在暂存阶段，未执行后续提交命令，未重试、未推送。三份改动保留在工作树。
