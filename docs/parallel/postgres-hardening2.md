# PostgreSQL 驱动第二轮加固

2026-12-30 · 第三十二轮 · `parallel/postgres-hardening2` · 基线 `77bd135`

对照[第一轮记录](postgres-hardening.md)，保留原有选库顺序、主机与端口校验、建连期限、断连判定、目录参数绑定和行数上限。本轮改动在 [pg.rs](../../crates/db-drivers/src/pg.rs)，新增[离线集成测试](../../crates/db-drivers/tests/postgres_hardening2.rs)。

## 新增边界

- **连接参数**　建连前检查用户名和最终选中的库名，按标准 PostgreSQL 的 63 个 UTF-8 字节上限拒绝超长输入，避免服务端截短后命中其他名称。拒绝控制字符、仅由空白和 U+200B 至 U+200D、U+2060、U+FEFF 组成的名称，以及含 `://` 或独立 `password` 键赋值的误贴内容。键名忽略 ASCII 大小写，允许等号两侧有空白。这是客户端限制，少数服务器允许的名称也会被拒绝。合法名称中的点、引号、首尾空格和大小写保持原样。密码仍单独传入，保留 NUL 检查，不套用名称长度限制。
- **列类型**　保留 `format_type` 的显示名，按 OID 将 `bytea` 和 `bytea[]` 标为只读。直接域使用 `pg_type.typbasetype`，并考虑域的 `typnotnull`。未递归解析多层域。视图、物化视图、生成列和非主键的 `GENERATED ALWAYS` 身份列只读。身份主键仍可用于定位其他列的更新。负主键序号返回本地错误，避免转为极大的无符号数。
- **文本与脱敏**　绑定值的调试输出隐藏原文。含 NUL 的值在写入绑定缓冲区前失败。检查 int8 下界、高精度 numeric、特殊数值、带时区时间、UUID、数组、JSONB、未知类型、空串和 NULL 的文本编码。按 `3F000`、`22001`、`22003`、`22007`、`22008`、`42804`、`428C9` 增加本地提示。内存流注入已知及未知 SQLSTATE 的错误帧，核对错误正文、详情、提示和内部查询均不回显，消息中的断连字样不触发断连判定。
- **模式限定与空结果**　核对同名表在大小写不同的模式中分别绑定、引用，覆盖双引号、通配字符、形似占位符的名称和乱序复合键。空目录仍能生成限定模式的分页 SQL，不能据此授权编辑。结果行须有当前行描述且列数相符。末组零列零行时，旧行、命令计数和截断状态均不保留。

## 离线验证

分步修复时，PG 单元首次运行 17 过、3 失败，分别复现调试输出泄漏、无行描述仍接收行、缺少细分提示。新集成首批 2 过、3 失败，另补键值式密码误贴用例单跑 1 失败。无效名称均曾落到兜底主机校验。下表仅统计修复后的最后一次运行。

| 检查 | 最终结果 |
| --- | --- |
| `pg::tests::` | 20 通过（新增 10），过滤其他单元 17 |
| `postgres_hardening` | 6 通过 |
| `postgres_hardening2` | 6 通过（新增 6） |
| PG 定向合计 | **32 通过，0 失败，0 忽略** |
| `db-drivers` | 离线构建、库编译 `-D warnings` 均通过 |

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$PWD/target/tmp"
mkdir -p "$TMPDIR"
cargo test --offline --locked -p db-drivers --lib pg::tests:: -- --test-threads=1
cargo test --offline --locked -p db-drivers --test postgres_hardening --test postgres_hardening2 -- --test-threads=1
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

仅用假数据。新集成测试调用 `run` 时固定使用带空段的无效主机，建连前即停止。协议错误用 Tokio 内存流模拟。目录 SQL 只核对语句和绑定参数，未在服务器执行。工具链缺少 `rustfmt`，未安装组件。未运行外部服务测试或全量浏览器回归。原生桌面、真实主机、真实 PostgreSQL、国产兼容库、其他真实数据库及 TLS 均未验收。
