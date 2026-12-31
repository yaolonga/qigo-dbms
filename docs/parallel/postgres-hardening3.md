# PostgreSQL 驱动第三轮加固

2026-12-30 · 第三十五轮 · `parallel/postgres-hardening3` · 基线 `368d067`

对照[第一轮](postgres-hardening.md)和[第二轮](postgres-hardening2.md)，本轮修改 [pg.rs](../../crates/db-drivers/src/pg.rs)，新增[离线集成测试](../../crates/db-drivers/tests/postgres_hardening3.rs)。选库顺序、连接期限、TLS 模式和连接池重试条件保持不变。

## 连接与错误

- 驱动按原始 UTF-8 字节检查主机。单个域名段限 63 字节，去掉末尾单点后限 253 字节，整个主机输入含 IPv6 作用域最多 254 字节。拒绝零宽字符和双向控制符。全部段都是十进制或十六进制数字时必须符合标准点分十进制 IPv4，避免系统将缩写、整数或十六进制写法解析到意外地址。未做 IDNA 转换或 DNS 查询。这些驱动限制比注册表更严，部分旧别名需调整。
- 用户名和最终库名额外拒绝 Unicode 双向控制符、行分隔符和段落分隔符。拦截无协议前缀但含口令的用户信息，以及独立的 `sslpassword`、`password` 赋值，识别分号、逗号、问号、与号和零宽分隔。误贴检查是启发式规则，形似凭据的合法名称也可能被拒绝。保留租户后缀、组合字符和可见名称中的连接符，不做规范化。独立密码仍只检查 NUL。
- SQLSTATE `22021`、`22P05` 和 `22P03` 分别映射到本地字符编码或二进制格式错误。使用拼接的假凭据检查错误详情、提示及内部查询不会进入返回消息。

## 目录与结果解码

- 列查询递归跟随域的 `typbasetype`，合并各层 `typnotnull`。保留原生显示名，按最终 OID 识别只读的 `bytea`、`bytea[]`。递归使用 `UNION` 去重，左联接保留未解析的列，缺失基础 OID 时解码失败。未展开数组元素域或复合类型内部结构。
- 库、模式、表、列和索引的目录名称拒绝空串、NUL 和超过 63 个 UTF-8 字节的值。类型显示名不套用名称长度限制，空白类型、零 OID、错误协议类型、NULL 或长度异常的 OID 均报错。查询别名仍可为空、重复或较长。
- 参照项目 JSON 和 XML 的单值预算，驱动对查询单元格、更新绑定值、类型显示名和索引定义采用 **8 MiB** 上限，按传输文本的 UTF-8 字节计算。恰好到限通过，多 1 字节或含 NUL 时拒绝，不截断、不追加半行。该客户端限制可能拒绝服务端允许的大值，尤其是十六进制表示的二进制值。它不限制协议层接收缓冲、整行或整个结果集的总内存。
- 第 1,001 行起不保留文本副本，仍检查 UTF-8、NUL 和长度。非法数据使查询返回错误。合法换行、制表、DEL、C1、组合字符及数值原文保持不变，空串与 NULL 分开。

## 离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$PWD/target/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 整包测试分组 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 单元测试（含 PostgreSQL 28 项） | 57 | 0 | 0 |
| PostgreSQL 三轮集成（6 + 6 + 5） | 17 | 0 | 0 |
| MySQL 集成（5 + 5） | 10 | 0 | 0 |
| SQLite 集成（13 + 11 + 7） | 31 | 0 | 0 |
| 外部服务（MySQL、PostgreSQL 各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **115** | **0** | **2** |

PostgreSQL 相关 **45 项**全部通过，其中本轮新增单元 8 项、集成 5 项，均已计入整包数字。离线构建和库编译 `-D warnings` 均通过。工具链未安装 `rustfmt`，未安装额外组件。

集成测试调用 `run` 时固定使用带空段的主机，确保在解析地址前停止。驱动单元测试用 Tokio 内存流模拟启动响应、文本查询、二进制目录行和错误帧。目录 SQL 仅核对语句和绑定参数，未在 PostgreSQL 上执行。整包测试沿用临时 SQLite 文件。未跑全量浏览器回归，原生桌面、真实主机、真实数据库、国产兼容库和 TLS 均未验收。
