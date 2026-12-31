# SQLite 驱动第三轮加固

2026-12-30，第三十五轮，分支 `parallel/sqlite-hardening3`，基线 `368d067`。

在[第一轮](sqlite-hardening.md)的主库限定、视图、复合键和文件权限检查，以及[第二轮](sqlite-hardening2.md)的内存标识、空文件、动态类型和 UTF-8 校验基础上，补测以下边界。集成测试通过 `db_drivers::run` 使用独立临时文件和假数据。

## 行为与覆盖

- **文件路径**　驱动只接受文件名或路径。拒绝 C0、DEL、C1 控制字符，以 `file:` 起始的 URI 和以分隔符、`.` 或 `..` 目录组件结尾的路径。识别 URI 时忽略首尾空白和方案名的 ASCII 大小写，避免把 `mode=ro` 当成可写文件名的一部分。正常文件名中的空格、组合字符、表情连接符、百分号和井号保持原样。超长路径组件打开失败时不创建截短文件。
- **只读连接**　只读空文件仍可列出空目录，损坏的非空文件返回格式错误，二者都保持原字节。以只读方式打开后，即使恢复文件权限并关闭 `query_only`，原连接仍不能修改主库数据、表结构和 `user_version`。换新连接后可写。只读判断仍受文件权限位和检查时点限制。
- **类型亲和**　混合声明中，整数和字符类型优先于 BLOB，BLOB 优先于实数类型，声明顺序不改变结果。用二进制值和显示摘要恰好相同的文本值构造两个主键，核对表格更新不会误改文本行。STRICT 表的 ANY 列按实际存储类型显示，整数列拒绝非整数后仍可编辑。
- **文本与解码**　区分 SQL、表名和绑定值中的 NUL。SQL 和表名含 NUL 时拒绝整个请求。主键、字段值中的 NUL 和其他控制字符按原字节传递。核对组合字符、预组字符、带制表符的列别名，以及整数下界、超过精确浮点整数范围的整数、负零、无穷、NULL 和次正规数。
- **长字段**　核对跨过 1 MiB 边界的四字节字符及其后的 NUL 与中文，检查大 BLOB 字节摘要。长前缀和 NUL 后出现不完整 UTF-8 时，查询和浏览均报错。通过 zeroblob 请求超出 SQLite 长度上限的值，在分配前触发错误，核对没有写入且会话可复用。

## 离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test sqlite_hardening3
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 实际结果 |
| --- | --- |
| [第三轮 SQLite 集成测试](../../crates/db-drivers/tests/sqlite_hardening3.rs) | **16 通过，0 失败**。路径 4 项，只读文件 2 项，SQL 与表名 NUL 2 项，亲和力与数值 4 项，Unicode 绑定 1 项，长字段与超限 3 项。 |
| `db-drivers` 整包 | **118 通过，0 失败，2 忽略**。单元 49 项，MySQL 10 项，PostgreSQL 12 项，SQLite 47 项（13 + 11 + 7 + 16），文档测试 0 项。上述定向结果已计入。忽略项为 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| 离线构建与库编译 | `cargo build` 与 `-D warnings` 均通过。 |

未运行全量工作区测试或浏览器回归。原生桌面、真实主机、真实数据库和其他操作系统均未验收。
