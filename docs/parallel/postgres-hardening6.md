# PostgreSQL 驱动第六轮加固

2026-12-30 · 第四十四轮 · `parallel/postgres-hardening6` · 基线 `8fb11b2`

对照[第五轮](postgres-hardening5.md)，本轮改动限于 [pg.rs](../../crates/db-drivers/src/pg.rs)、[离线集成测试](../../crates/db-drivers/tests/postgres_hardening6.rs)和本说明。选库顺序、连接超时、TLS 模式、查询文本协议和连接池重试条件保持不变。

## 连接参数与错误

- 用户名和最终库名仍按原文限制为 63 个 UTF-8 字节。误贴检查同时检查原文和还原一层 `%HH` 的副本，识别协议分隔符、带口令的用户信息和独立密码选项。新增 `oauth_client_secret` 选项检查。覆盖大小写混用、编码后的分隔符和不可见字符、无效转义后跟有效转义等组合。
- 检查用副本不会传入连接配置。普通百分号、未完成的转义、租户后缀和含相似选项名的普通单词保留原始拼写。独立密码仍只检查 NUL。误贴检查可能拒绝形似凭据的合法名称，不递归解码，不覆盖任意转义。
- SQLSTATE `42P02`、`42P08` 和 `42P18` 分别提示参数未定义、参数类型有歧义和无法确定参数类型。内存流测试在错误正文、详情、提示和对象字段中加入拼接的假数据，核对只返回固定提示，且不会被连接池当成断连。

## 目录与字段解码

- 除结果列外，预备语句还须在绑定前核对参数描述。库、表清单无参数，列、索引查询依次绑定模式名和表名，均要求 `TEXT`。参数数目错误、任一位置返回 `NAME`、`VARCHAR`、`BPCHAR`、`UNKNOWN` 或 `BYTEA` 都会拒绝本次读取。兼容服务器需满足这一约定。
- 目录二进制 `TEXT` 先按字节检查长度，再校验 UTF-8。目录名称限 63 字节，类型显示名和索引定义各限 8 MiB。损坏的编码恰好在限额内时报告解码失败，超限时优先报告目录字段无效或文本过长。测试覆盖 63、64、8,388,608 和 8,388,609 字节。普通查询仍由客户端库先解码文本，单值限额不限制协议接收缓冲或结果集总内存。
- 类型显示名仍拒绝 NUL 和仅含空白或不可见字符的值。通过这些检查后，若含控制字符、方向控制符、行分隔符或段落分隔符，驱动保留原文，将列标为只读。这样的主键也不能用于表格更新定位。组合字符、变体选择符和正常连接符仍可用。测试覆盖 8 MiB 类型名末尾的方向控制符。此规则可能限制带特殊字符的合法自定义类型，不改写查询值或索引定义。

## 离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test postgres_hardening6
cargo test -p db-drivers --offline --locked --lib pg::tests
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 整包测试分组 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 单元测试（含 PostgreSQL 47 项） | 101 | 0 | 0 |
| PostgreSQL 六轮集成（6 + 6 + 5 + 6 + 4 + 5） | 32 | 0 | 0 |
| MySQL 集成（5 + 5 + 5 + 6 + 6） | 27 | 0 | 0 |
| SQLite 集成（13 + 11 + 7 + 16 + 17 + 16） | 80 | 0 | 0 |
| 外部服务（MySQL、PostgreSQL 各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **240** | **0** | **2** |

PostgreSQL 相关 **79 项通过**，本轮新增 6 项单元、5 项集成。修改连接校验前，新集成测试 2 项通过、3 项失败，复现了编码连接串、编码密码选项和 OAuth 客户端密钥选项的漏检。修复后单独运行 5 项集成和 47 项 PostgreSQL 单元测试均通过，已计入整包。离线构建和库编译 `-D warnings` 均通过。工具链未安装 `rustfmt`，未安装额外组件。

新增集成测试使用含空域名段的主机，在 DNS 解析前停止。协议测试仅使用 Tokio 内存流。整包沿用临时 SQLite 文件，两个外部服务测试保持默认忽略。目录 SQL 未在服务器执行。未运行全量浏览器回归。原生桌面、Windows 真机、真实主机、真实 PostgreSQL、国产兼容库、其他真实数据库及 TLS 协商均未验收。

## 本地提交状态

本工作树的 Git 元数据目录不可写，两个新文件未能加入索引。按指定身份对三个目标路径执行了一次 `git commit --only`，Git 因两个新路径尚未跟踪而退出，退出码 1。改动保留在工作区，未重试、未推送，未包含 `node_modules` 软链。
