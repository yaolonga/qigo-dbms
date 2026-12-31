# PostgreSQL 驱动第四轮加固

2026-12-30 · 第三十八轮 · `parallel/postgres-hardening4` · 基线 `fd93bbd`

对照[第一轮](postgres-hardening.md)、[第二轮](postgres-hardening2.md)和[第三轮](postgres-hardening3.md)，本轮修改 [PG 驱动](../../crates/db-drivers/src/pg.rs)，新增[离线集成测试](../../crates/db-drivers/tests/postgres_hardening4.rs)。选库顺序、端口与连接期限、TLS 设置和连接池重试条件不变。

## 连接参数与错误

- 主机及 IPv6 作用域拒绝 Unicode 16.0 默认可忽略字符，范围与 `db-core` 的名称空白检查一致。用户名和最终库名不能只含空白和这类字符，另拒绝嵌入的 U+206A 至 U+206F 废弃格式控制符。可见名称中的组合字符、变体选择符和连接符原样保留，仍按原始 UTF-8 字节计长。
- 误贴检查新增独立的 `PGPASSWORD` 和 `pwd` 赋值，四种密码键均识别可选的 `--` 前缀、ASCII 大小写变化及键内夹入的默认可忽略字符。普通名称中仅作为后缀的键名不触发检查。规则可能误拒形似选项的合法名称，不保证识别任意编码或转义形式。单独传入的密码仍只检查 NUL。
- SQLSTATE `22023`、`22026`、`54000` 分别提示参数值无效、字符串长度不匹配、超出服务器处理上限。查询错误帧中模拟含假凭据的正文、详情、提示、内部查询、上下文和对象名称，检查只返回固定本地消息。即使正文含断连提示也不触发重试。

## 类型与文本

- 逐行检查固定目录查询的列数，库、表、列、索引依次应有 1、3、6、3 个字段。视图、可空、只读和索引唯一性标志只接受二进制 `BOOL` 的单字节 0 或 1。错误类型、NULL、错误长度或其他字节都会让整个读取失败。类型显示名仅含空白和默认可忽略字符时也报错。
- 普通查询仍用文本协议，保留布尔、数组、控制字符和 NULL 的区别。查询别名沿用单值 **8 MiB** 上限，按 UTF-8 字节计，恰好到限通过，多 1 字节报错。别名可为空、重复或超过目录名的 63 字节限制。此检查发生在驱动复制到结果之前，无法限制协议接收缓冲、整行或整个结果集的总内存。

## 离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test postgres_hardening4
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 整包测试分组 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 单元测试（含 PostgreSQL 34 项） | 69 | 0 | 0 |
| PostgreSQL 四轮集成（6 + 6 + 5 + 6） | 23 | 0 | 0 |
| MySQL 集成（5 + 5 + 5） | 15 | 0 | 0 |
| SQLite 集成（13 + 11 + 7 + 16） | 47 | 0 | 0 |
| 外部服务（MySQL、PostgreSQL 各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **154** | **0** | **2** |

PostgreSQL 相关 **57 项**全部通过，本轮新增单元 6 项、集成 6 项。单独运行的 `postgres_hardening4` 也通过 6 项，已包含在整包结果中。离线构建和库编译 `-D warnings` 均通过。工具链缺少 `rustfmt`，未安装额外组件。

集成测试固定使用带空域名段的主机，调用 `run` 时在地址解析前停止。协议单元测试只用 Tokio 内存流和拼接的假数据，目录 SQL 未在服务器执行。整包测试沿用临时 SQLite 文件，两个外部服务测试保持默认忽略。未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实 PostgreSQL、国产兼容库、其他真实数据库及 TLS 协商均未验收。
