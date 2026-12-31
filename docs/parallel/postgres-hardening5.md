# PostgreSQL 驱动第五轮加固

2026-12-30 · 第四十一轮 · `parallel/postgres-hardening5` · 基线 `e4dcfbb`

对照[第四轮](postgres-hardening4.md)，本轮仅改动 [PostgreSQL 驱动](../../crates/db-drivers/src/pg.rs)，新增[离线集成测试](../../crates/db-drivers/tests/postgres_hardening5.rs)和本说明。选库顺序、连接期限、TLS 模式、连接池重试条件和普通查询的文本协议保持不变。

## 连接参数与错误

- 与 `db-core` 方言层的判空范围对齐，在 Unicode 16.0 默认可忽略字符之外补入 32 个格式字符。主机和 IPv6 作用域拒绝这些字符，用户名、最终库名和目录类型显示名不能只由空白与这些字符组成。合法名称中的格式字符保留原始字节，启动名称仍按 63 字节检查。单独传入的密码仍仅检查 NUL。
- 拦截被不可见字符拆开的 `://`、密码选项的双连字符前缀，以及以 `@` 结尾且含非空口令的用户信息。四种密码键的匹配也覆盖新增的格式字符。保留普通的租户后缀、单个斜杠及键名出现在普通单词末尾的名称。这类误贴检查可能误拒相似名称，无法识别任意转义或编码。
- SQLSTATE `08P01`、`53300`、`57P03` 分别返回协议错误、连接数已达上限、暂时无法接受连接的固定提示。用内存流模拟建连失败，在错误正文、详情和未知错误码中放入拼接的假数据，核对返回值不含原文。

## 目录与长字段

固定目录查询在准备语句后、执行前核对结果列数和类型，零行也会检查。SQL 中已明确返回 `TEXT` 的位置拒绝 `NAME`、`VARCHAR`、`BPCHAR`、`UNKNOWN` 等其他类型。兼容服务器若返回不同的类型描述，目录读取会失败。原有的逐行宽度、二进制布尔字节、主键序号、OID 和文本内容检查继续生效。

| 目录 | 依次要求的类型 |
| --- | --- |
| 库 | `TEXT` |
| 表 | `TEXT`、`TEXT`、`BOOL` |
| 列 | `TEXT`、`TEXT`、`BOOL`、`INT4`、`BOOL`、`OID` |
| 索引 | `TEXT`、`BOOL`、`TEXT` |

- 编辑时在 `BEGIN` 前逐一检查新值和复合主键分量，含 NUL 或超过 8 MiB 时保留具体的本地提示。内存流测试验证失败后首条应答仍能供下一次查询读取。更新前的结构查询仍会执行。
- 类型显示名与索引定义分别测试 8,388,608 和 8,388,609 字节。第 1,001 行的十六进制 `bytea` 按含前缀的文本计长，恰好到限只标记截断，再增加一个源字节则拒绝整次查询。单值限制不控制接收缓冲、整行或整个结果集的总内存。

## 离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test postgres_hardening5
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 整包测试分组 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 单元测试（含 PostgreSQL 41 项） | 86 | 0 | 0 |
| PostgreSQL 五轮集成（6 + 6 + 5 + 6 + 4） | 27 | 0 | 0 |
| MySQL 集成（5 + 5 + 5 + 6） | 21 | 0 | 0 |
| SQLite 集成（13 + 11 + 7 + 16 + 17） | 64 | 0 | 0 |
| 外部服务（MySQL、PostgreSQL 各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **198** | **0** | **2** |

PostgreSQL 相关 **68 项通过**。本轮新增 7 项单元、4 项集成。单独运行的 `postgres_hardening5` 通过 4 项，已计入整包。离线构建和库编译 `-D warnings` 均通过。工具链缺少 `rustfmt`，未安装额外组件。

另用 Node.js 的 Unicode 16.0 属性逐一核对 1,112,064 个标量值。驱动的字符范围与默认可忽略字符和格式字符的并集一致，匹配 4,206 个，差异 0 个。此项未计入 Cargo 测试数。

新增集成测试固定使用含空域名段的主机，在 DNS 解析前返回。协议测试只用 Tokio 内存流，整包沿用临时 SQLite 文件。目录 SQL 未在服务器执行。未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实 PostgreSQL、国产兼容库、其他真实数据库和 TLS 协商均未验收。
