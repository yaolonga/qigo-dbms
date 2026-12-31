# db-core 连接注册表加固

2026-12-30，第二十三轮，分支 `parallel/registry-hardening`，基线 `af16ed1`。本轮只修改注册表实现，增加独立集成测试和本说明。沿用原有依赖、配置格式和公开方法，新增 `Registry::update`。

## 连接的身份与顺序

| 操作 | 行为 |
| --- | --- |
| `open` | 文件不存在时返回空列表。读取整个 JSON 数组并校验，任一项出错即拒绝整份文件，保留原文件。两个对象的 ID 相同即报错，即使内容完全相同。 |
| `list` | ID 按原字符串精确匹配，区分大小写。显示名允许重复。按文件或插入顺序返回，保持前端同名稳定排序所需的原顺序。 |
| `save` | 沿用桌面端的新增和编辑入口。新 ID 追加到末尾，同 ID 原位替换。 |
| `update` | 参数和返回类型同 `save`，仅允许修改已有 ID。用它提交过期编辑时，已删除的连接不会被重新创建。 |
| `resolve`、`update`、`delete` | ID 不存在均返回 `连接不存在`，不读写密码，不写文件。删除保持其余项的相对次序，重新添加排在末尾。 |

桌面端现有的 `src-tauri/src/main.rs` 用 `Mutex<Registry>` 保护单实例，保存仍调用 `save`，尚未区分新增和仅更新。并发测试让两个线程同时开始，分别在锁内写入不同 ID，并交错更新和删除同一旧 ID。两条新连接和各自的密码均保留，旧 ID 最终不存在，重开文件的顺序与内存一致。不同实例或进程同时写同一文件没有冲突检测。

## 字段与损坏输入

- 写入和打开均复用 `Profile::validate`。ID 和名称不能是空串或全空白。网络连接需要主机和用户名，主机不能含 `@` 或 `/`。MySQL 和 PostgreSQL 接受整数端口 1 至 65535。SQLite 保留 0 和已有的非零 `u16` 端口，要求非空文件路径，拒绝 `:memory:`。
- 文件中的 `driver` 只接受 `mysql`、`postgres`、`sqlite` 三个字符串。未知驱动和超出 `u16` 的端口无法用合法 `Profile` 构造，测试直接写入临时 JSON。缺失、错误类型、负数、小数、65536 和极大整数均覆盖。报错给出连接序号及相关字段，避免回显输入值。
- 空文件、无效 UTF-8、截断、尾随内容、错误的顶层结构、位置数组代替对象、重复的已知键和混入无效记录都报错。解析错误只报告行列位置。拒绝连接对象内的 `password` 字段，按 ASCII 忽略大小写。其他未知扩展字段沿用忽略行为，重新保存时不写回。

## 密码与授权

配置和同目录临时文件只序列化 `Profile`。测试逐字段核对八个公开字段，并验证只修改密码时配置文件字节不变。普通连接信息仍是明文。默认的 `SessionSecrets` 随进程结束而丢失，新会话需要重新输入密码。

- 省略密码且驱动、主机、端口、用户名和 TLS 全部相同时保留旧密码，允许修改显示名和默认库。上述五项中任一改变时清除旧密码。显式非空密码替换旧值，显式空串清除。删除会清除存储中的值，新建连接也不会继承同 ID 的残留密码。
- 原实现先发布配置，再更新密码。故障注入复现了自定义 `SecretStore::set` 失败后新主机仍取得旧密码的问题。现在先写入和同步临时文件，按需更新密码，再原子替换配置文件并更新内存。密码存储读写错误对外隐藏原文。自定义存储的 `set` 返回错误时应保留原值。
- 文件替换失败会尝试恢复旧密码。若恢复也失败，当前实例会阻止解析受影响的 ID，直至成功重设或清空密码。该保护仅在当前实例内有效。持久化钥匙串与文件之间的跨进程崩溃恢复尚未实现。
- `Registry` 不持有 MCP 授权。按 `crates/db-mcp/src/lib.rs`，服务按完整连接快照检查授权，宿主还需在每次编辑或删除时调用 `Server::revoke(id)`，包括只改密码和在两次检查间改回原值。本轮未接入 MCP、桌面 IPC 或系统钥匙串。

## 离线验证

Rust 1.101.0，只读借用主线依赖缓存，构建和临时文件位于本工作树。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --test registry --offline --locked
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test registry --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 测试组 | 基线通过 | 本轮通过 |
| --- | ---: | ---: |
| 单元测试 | 8 | 8 |
| DDL | 18 | 18 |
| 方言 | 19 | 19 |
| 元数据缓存 | 10 | 10 |
| 注册表集成测试 | 0 | 16 |
| 文档测试 | 4 | 4 |
| **合计** | **59** | **75** |

基线和最终全包测试均为 **0 失败，0 忽略**。独立运行的注册表 16 项全部通过，已计入 75 项。构建通过，库、注册表测试编译及文档构建均通过 `-D warnings`。当前工具链未安装 rustfmt，未做自动格式检查。

全部使用临时文件和假数据。未运行全量浏览器回归，原生桌面、真实主机和真实数据库均未验收。
