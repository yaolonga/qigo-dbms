# db-core 元数据缓存

2026-12-30 在 `parallel/meta-cache` 分支、基线 `cea1610` 上完成独立实现。仅新增标准库实现和测试，未增加依赖。**尚未接入驱动、Registry 或 UI**，当前应用的元数据请求行为保持原样。

## 缓存内容

`db_core::MetaCache::new(capacity, ttl)` 创建进程内缓存。容量按条目计，所有连接和下列三类数据共用一个上限。调用方传入 `Profile.id` 和实际选中的库名。SQLite 用逻辑库名 `main`，不要传文件路径。键逐字段精确匹配，保留大小写、空模式和视图标志。

| 读写方法 | 键 | 读取结果中的快照 |
| --- | --- | --- |
| `get_databases` / `insert_databases` | 连接 ID | `Arc<[String]>` |
| `get_tables` / `insert_tables` | 连接 ID、库名 | `Arc<[Table]>` |
| `get_structure` / `insert_structure` | 连接 ID、库名、`Table.schema`、`Table.name`、`Table.view` | `Arc<Structure>`，包含 `Vec<Column>` 和 `Vec<Index>` |

读取返回 `Option`，成功加载的空列表也能命中。接口只接收元数据及其标识，不保存连接配置、密码、会话、行数据或查询结果。调用方不要把连接串或凭据用作标识。

## 行为与接入约定

- TTL 从写入或覆盖时起算，经过时间达到 TTL 即过期。命中只更新 LRU。容量或 TTL 为零时关闭存储，读取仍计为未命中。`with_clock` 可注入单调时钟，回调在锁内执行，需快速返回且不可重入。
- 读取只检查目标键。写入前先清理过期项，再按需淘汰全局最久未使用的条目。写入次序与访问次序分开维护，同一时刻的操作按锁内顺序区分。每个条目在两个有序索引中各占一项，命中无需遍历缓存或复制列和索引。
- 多线程可共用 `Arc<MetaCache>`。锁只保护缓存操作，读取后持有的快照在覆盖、淘汰或失效后仍可用，直到最后一个引用释放。容量限制不包含调用方仍持有的旧快照。
- `stats()` 返回累计 `hits`、`misses` 和当前有效条目数 `entries`。仅查询计数，过期读取计为未命中。统计和连接失效都会清理过期项。
- 配置变更、断开或删除连接时，调用 `invalidate_connection(&profile.id)` 清除该 ID 下所有层级的元数据。返回删除的有效条目数，重复调用返回 0，累计统计保留。接入时还需防止变更前发起的旧请求在失效后回填，例如核对连接配置版本。更新数据前应保留驱动重新读取结构和校验可编辑性的流程。

## 离线验证

在本工作树根目录只读借用主线依赖缓存。构建产物和临时文件均放在本工作树的 `target/` 下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --offline --locked --no-deps
```

| 测试组 | 改动前通过 | 改动后通过 |
| --- | ---: | ---: |
| 单元测试 | 6 | 7 |
| 方言集成测试 | 10 | 10 |
| 缓存集成测试 | 0 | 10 |
| 文档测试 | 1 | 2 |
| 合计 | 17 | 29 |

两次均为 0 失败、0 忽略。新增 12 项，覆盖精确 TTL 边界、覆盖续期、同一时刻的 LRU 顺序、过期项优先清理、零容量与零 TTL、最大容量与最大 TTL、键隔离、整连接失效、统计及索引大小。时间测试手动推进时钟，无睡眠。4 个线程同时失效同一连接时合计删除 1 项，旧快照仍可读。另用 4 个线程各写读 64 轮，验证 256 次命中、0 次未命中，列和索引始终来自同一份结构。

`cargo build` 通过。库编译与文档构建均通过 `-D warnings` 检查。当前工具链缺少 rustfmt 和 Clippy，未运行这两项检查。仅使用假数据，未连接真实主机或数据库，未验收原生桌面，未运行浏览器回归。
