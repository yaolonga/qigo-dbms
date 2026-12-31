# PostgreSQL 协议驱动加固

2026-12-30 · 第二十九轮 · `parallel/postgres-hardening` · 基线 `3df5308`

## 连接与错误

- [公共入口](../../crates/db-drivers/src/lib.rs)先调用 `Profile::validate`，请求未指定库时采用配置中的库。两处都为空时，[PG 驱动](../../crates/db-drivers/src/pg.rs)连接 `postgres`。用户名、密码和库名分别交给 `Config`，不拼接连接串，拒绝其中的 NUL。TLS 开启选 `Require`，关闭选 `Disable`。
- 端口为 `u16`，有效范围 1–65535，0 在建连前被拒绝，负数和 65536 无法用该类型表达。直接调用 `run` 也按[注册表的单地址规则](registry-hardening2.md)检查主机，拒绝夹带端口或凭据、分隔符、空白、控制字符、空域名段及畸形 IP。保留本地别名、域名末尾单点及 IPv6 作用域。合法 IPv6 外层方括号仅在传入驱动时去除。此处不验证域名是否可解析。
- 保留单套接字 8 秒超时，另给整个异步 `Config::connect` 设 8 秒期限，涵盖解析、多地址尝试、TLS 协商和认证。超时后释放运行时，已开始的阻塞解析可能在后台完成。计时不含等池、同步初始化或 SQL 执行。Tokio 不能抢占不让出执行权的同步工作。
- 服务端错误按已知 SQLSTATE 返回本地提示，其他错误按类型归类。原始消息、错误链文本、未知状态码和连接参数不回显，代价是部分错误只有通用提示。连接池仅把驱动报告的连接关闭识别为断连。语句取消或超时（57014）不会因错误文本触发重放。

## 目录、标识符与空结果

- 库清单复用 `db-core` 的 PG 模板，筛选允许连接、非模板且有 CONNECT 权限的库。表清单仍查 `information_schema.tables`，按模式和表名排序，`table_type = 'VIEW'` 标记视图。排除 `pg_catalog`、`information_schema` 和字面前缀 `pg_toast`，转义下划线以免漏掉 `pgXtoast` 一类用户模式。
- 结构查询复用 PG 的 `indexes_query` 校验和索引主语句。列查询保留驱动自己的主键序号、生成列和 `bytea` 只读判断。两次都绑定 `$1` 模式原名、`$2` 表原名，禁止空名和超出 PG 方言 63 个 UTF-8 字节的单个名称，其他限制沿用 [db-core](dialect-hardening.md)。模式和表名里的双引号与 Unicode 保留原样。分页、计数和更新分别引用名称的每个部分，内部双引号双写，更新值与主键值另行绑定。
- 目录空结果保留空集合，不触发备用查询。目录字段和文本行使用 `try_get`，解码失败返回错误。多语句仅保留最后一组结果。有行描述时，即使零行也保留列名，零列结果也不报告影响行数。无行描述的命令可返回影响 0 行。第 1,001 行开始标记截断，继续消费消息。
- openGauss、金仓 KingbaseES（PG 兼容模式）、GaussDB 共用 PG 方言，建议端口分别为 5432、54321、8000。实际连接仍走 `Driver::Postgres` 并使用显式端口。未新增驱动枚举、版本探测或权限降级。系统目录字段（如 `attgenerated`、`indnkeyatts`）、认证、TLS 和原生类型解码均须逐产品和版本验证。

## 离线验证

在本工作树根目录复用项目 Cargo 缓存，构建产物和测试临时文件放在本工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test postgres_hardening
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 最终结果 |
| --- | --- |
| PG 定向集成 | 6 项通过，0 失败，0 忽略 |
| `db-drivers` 整包 | **46 项通过，0 失败，2 忽略**。单元 16（含 PG 新增 10），PG 集成 6，SQLite 集成 13 + 11，文档 0。定向测试已计入，默认忽略 MySQL 和 PostgreSQL 外部服务测试各 1 项。 |
| 构建 | 离线构建和库编译 `-D warnings` 均通过。工具链未安装 `rustfmt`，手动检查排版。 |

[PG 集成测试](../../crates/db-drivers/tests/postgres_hardening.rs)只给 `run` 传建连前就会被拒绝的输入，另验方言、目录参数、分页与更新 SQL。驱动单元测试仅构造配置、模拟错误、异步任务、目录回调和查询结果。未运行全量浏览器回归。原生桌面、真实主机、真实 PostgreSQL、openGauss、金仓、GaussDB 及其他真实数据库均未验收。
