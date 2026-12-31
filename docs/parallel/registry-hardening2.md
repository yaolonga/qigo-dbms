# db-core 连接注册表第二轮加固

2026-12-30，第二十八轮，分支 `parallel/registry-hardening2`，基线 `342fa5b`。沿用[上一轮](registry-hardening.md)的八字段配置、公开接口和依赖。本轮只改 `crates/db-core/src/registry.rs`，新增 `crates/db-core/tests/registry_hardening.rs` 和本说明。

## 文件与连接

- `Registry::open` 在文件缺失时返回空列表。已存在的文件必须是完整的 JSON 数组。逐项校验后按解码后的 ID 精确查重，区分大小写。任一错误都会拒绝整份文件，保留原件。新增测试覆盖转义后重复的 ID、重复已知键、第二条记录出错、截断到中文字符中间、孤立代理码、尾随内容，以及修复文件后重开。
- `save` 追加新 ID、原位替换已有 ID，`update` 仅接受已有 ID。允许同名，ID 和名称不能是空串或全空白。读文件、保存和更新共用注册表校验。无效编辑不改列表、原文件和原密码。
- `Profile.driver` 仍只接受 `mysql`、`postgres`、`sqlite`。方言层认识 `dm`、`kingbasees`、`opengauss`、`gaussdb`、`oceanbase`、`tidb`。将这六项或未知值写入 `driver` 均会报错，不推断兼容驱动。未新增连接种类字段。
- 网络端口只接受 1 至 65535 的 JSON 整数，不转换字符串、布尔、浮点及指数写法。SQLite 保留原文件路径规则、空主机和 0 至 65535 的整数端口。

**主机兼容性变化**　MySQL 和 PostgreSQL 只接受单个地址。除原有空白主机、`@` 和 `/` 限制外，注册表拒绝空白或控制字符、连接串分隔符、夹带端口、空域名段和畸形 IP 字面量。四段纯十进制名称按标准 IPv4 解析，拒绝越界和多位前导零。允许本地别名、末尾单点、裸 IPv6、括号包围的 IPv6 和非空作用域标识。地址按原文保存，不做 DNS 查询或完整域名校验。旧文件中若有新规拒绝的地址，须先修正对应项再打开。

## 密码与失败恢复

连接对象直接包含 `password` 键时拒绝整份文件。判定在 JSON 解码后进行，忽略键名首尾空白和 ASCII 大小写，即使值为 `null` 也拒绝。其他未知扩展字段仍忽略。默认 `SessionSecrets` 只保留本次会话的密码。省略密码时，只有驱动、主机、端口、用户、TLS 全部不变才能沿用原密码，显式空串清除。普通字段明文存储，不能把密码填入这些字段。

保存先写入并同步同目录临时文件，再按需更新密码，最后替换文件并更新内存。测试在假存储的 `set` 回调中读取替换前的临时文件，新增、拒绝写入、仅改密码和删除四次快照均与预期公开字段一致。仅改密码时正式文件字节不变，新会话取不到密码。

| 故障 | 行为 |
| --- | --- |
| 父目录被普通文件占用 | 临时文件创建前失败，不写密码。恢复目录后可重试。 |
| 自定义存储已改值却返回错误 | 旧实现会让旧主机取到新密码。现在先回读，确认为原值时不再写。值已变或回读失败时尝试恢复，新增、更新、清空及删除均覆盖。错误不回显存储原文。 |
| 最终替换失败 | 尝试恢复原密码，首次新增失败时清除刚写入的密码。内存不发布新配置，临时文件清理后可重试。 |
| 恢复也失败 | 当前实例阻止解析受影响的 ID，其他连接仍可解析。仅改名称或省略密码且端点不变时保护仍生效，成功重设或清空密码后解除。 |

自定义 `SecretStore::set` 仍应遵守失败时保留原值的约定。上述恢复只覆盖单实例内返回的错误。未实现多实例写冲突检测、系统钥匙串或跨进程崩溃恢复。

## 本地离线验证

Rust 和 Cargo 1.101.0。工作树没有独立的 `.local/cargo`，在本树 `target/cargo-home` 下只链接项目依赖缓存的 `registry` 子目录。构建产物和测试临时文件留在本工作树的 `target` 下。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target"
export TMPDIR="$CARGO_TARGET_DIR/tmp" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR" "$CARGO_HOME"
test -d "$CARGO_HOME/registry" || ln -s "$HOME/workspace/qigo-dbms/.local/cargo/registry" "$CARGO_HOME/registry"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test registry_hardening --offline --locked -- -D warnings
```

| 测试组 | 通过 |
| --- | ---: |
| 单元 | 10 |
| ddl / ddl_hardening | 18 + 28 |
| dialects / dialect_hardening | 19 + 14 |
| meta_cache / meta_cache_hardening | 10 + 16 |
| metadata_hardening | 12 |
| registry / registry_hardening | 16 + 13 |
| 文档 | 8 |
| **合计** | **164** |

全包 **164 项通过，0 失败，0 忽略**。原有注册表 16 项在改动前也已单独通过。首批新增 6 项在旧实现上有 4 项失败，修复后全部通过，最终新增 13 项已计入总数。构建和两次 `-D warnings` 编译均通过。当前工具链缺少 rustfmt，未做自动格式检查。

全程使用临时假文件和内存假存储。未运行全量浏览器回归。原生桌面、真实主机、真实数据库及国产库实机均未验收。
