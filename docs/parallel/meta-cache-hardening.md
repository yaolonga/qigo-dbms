# 第二十五轮 · db-core 元数据缓存加固

2026-12-30，分支 `parallel/meta-cache-hardening`，基线 `fe8f546`。核对了[原缓存说明](meta-cache.md)、`MetaCache` 实现、导出和调用点。原有公开签名与 `MetaCacheStats` 字段保持不变。新增三个可选的回填接口，共用原有的 `invalidate_connection`。当前只在 db-core 提供库接口，Registry、驱动、IPC 和 UI 均未自动接入。

## 键与快照

| 原读写接口 | 精确匹配的键 | 读取命中及回填参数 | 请求开始前调用 |
| --- | --- | --- | --- |
| `get_databases` / `insert_databases` | `Profile.id` | `Arc<[String]>` | `prepare_insert_databases(id)` |
| `get_tables` / `insert_tables` | 连接 ID、实际库名 | `Arc<[Table]>` | `prepare_insert_tables(id, db)` |
| `get_structure` / `insert_structure` | 连接 ID、实际库名、`Table.schema`、`Table.name`、`Table.view` | `Arc<Structure>`，列和索引一起发布 | `prepare_insert_structure(id, db, &table)` |

键按字段比较，保留原大小写、空值、空格和分隔符。无库名维度的库清单与库名为空串的表清单相互独立。表清单以整个库为单位，不能把单一模式的筛选结果当作整库清单回填。SQLite 使用逻辑库名 `main`。标识中不要放连接串、文件路径或凭据。缓存不保存配置、会话、行数据和查询结果。

## TTL、容量和计数

- `new(capacity, ttl)` 使用 `Instant::now`。TTL 从写入或覆盖成功时起算，经过时间达到 TTL 即过期。命中只更新访问顺序。容量或 TTL 为 0 时关闭存储，跳过快照转换，查询仍计未命中。成功加载的空清单和空结构可以命中。
- `with_clock` 在缓存锁内取时，回调应快速返回且不可重入。旧实现按原始时刻计算年龄，时钟倒退后可能重新命中未被清理的过期项，也可能让较早写入的条目挡住后面的过期项。现在相邻采样只累计向前的时间差。倒退当步计 0，随后从新读数继续计时。例如 TTL 为 10 ns，100 写入，109 读取，时钟退至 2 时仍已用 9 ns，到 3 过期。时钟来回跳动时，每段向前的时间均计入。累计值超出 `Duration` 表示范围时清空条目索引并重新计时，累计命中和未命中次数保留。
- 三类快照和所有连接共用一个按条目计的 LRU。写入先清过期项，覆盖有效键复用原键，新键满容量才淘汰最久未访问的一项。相同时刻按锁内操作顺序区分。读路径借用键，只检查目标条目，命中共享 `Arc`。缓存非空时查找缺失键也会取时。持有的旧快照独立于缓存容量，覆盖、失效或淘汰不会使其不可读。
- `stats()` 和连接失效都会清理过期项。`entries` 只计有效条目，`hits` 和 `misses` 只累计公开读取，过期读取计未命中。整连接失效在原索引上删除匹配项，无需收集待删除 ID 列表。

## 连接变更与并发回填

1. 后续宿主可在持有注册表锁时解析最新连接、查缓存并在未命中时调用对应的 `prepare_insert_*`。保存变更成功（含仅改密码）、断开或删除时，在释放同一把锁前调用 `invalidate_connection(id)`，避免同 ID 重建后混入旧请求。返回值只统计移除的有效条目，返回 0 仍会撤销该连接待回填的请求。
2. 准备成功会返回一次性回调。释放宿主锁后再执行 I/O，回调不持有缓存锁。每个缓存最多另存 `capacity` 个待回填的不同键，三类共用该上限。存储关闭或名额已被其他键用尽时返回 `None`，本次跳过缓存。请求失败或取消时丢弃回调即可释放对应名额。
3. 成功取得快照后调用回调，检查与写入在同一把缓存锁下完成。同键后一次准备、直接写入或连接失效都会使旧回调返回 `false`，即使新请求随后取消也不会恢复旧回调。准备及被拒绝的回填不改变 TTL、访问顺序和命中统计。
4. 原 `insert_*` 仍为直接写入，调用方需自行保证数据仍属于当前连接。不能用直接写入重试被拒绝的回填。失效不取消驱动 I/O，宿主在展示结果前仍需核对请求所属连接。编辑数据时仍应由驱动重新检查结构及可编辑性。

```rust
use db_core::{MetaCache, Table};
use std::sync::Arc;
use std::time::{Duration, Instant};

let now = Instant::now();
let cache = MetaCache::with_clock(2, Duration::from_secs(30), move || now);
let late = cache.prepare_insert_tables("demo", "shop").unwrap();
assert_eq!(cache.invalidate_connection("demo"), 0);
let publish = cache.prepare_insert_tables("demo", "shop").unwrap();
let fresh: Arc<[Table]> = vec![Table {
    schema: "public".into(), name: "orders".into(), view: false,
}].into();
assert!(publish(Arc::clone(&fresh)));
assert!(!late(Arc::from([])));
assert!(Arc::ptr_eq(&cache.get_tables("demo", "shop").unwrap(), &fresh));
```

## 离线验证

Rust 和 Cargo 均为 1.101.0。借用主线 Cargo 缓存，构建和临时产物都在本工作树的 `target/` 下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test meta_cache_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked
```

| 测试组 | 基线通过 | 加固后通过 |
| --- | ---: | ---: |
| 单元测试 | 8 | 10 |
| `ddl` | 18 | 18 |
| `ddl_hardening` | 16 | 16 |
| `dialects` | 19 | 19 |
| `meta_cache` | 10 | 10 |
| `meta_cache_hardening` | 0 | 16 |
| `registry` | 16 | 16 |
| 文档测试 | 5 | 6 |
| **合计** | **92** | **111** |

基线和加固后的全包测试均为 **0 失败、0 忽略**。新增 2 项单元、16 项集成和 1 项文档测试。先在旧实现运行首批 6 项新增集成测试，2 项通过，4 项失败，复现了回拨后的过期项重新命中、年龄回退、缺失键读取未记录时间及误淘汰有效条目。修复后这 6 项均通过。

- 测试使用可控时钟，无睡眠。覆盖临界过期、回拨、空缓存和空快照、64 次重复覆盖、32 条交错记录部分失效后的 LRU、同名表和视图、禁用存储、回填上限与取消。用临时 Registry 和假配置验证编辑、删除及同 ID 重建时显式失效。
- 用通道控制旧结果在重连后返回，另让发布与失效跨线程竞争 64 轮。每轮删除计数与是否发布成功一致，最终目标键均未命中，另一连接的快照保留。
- 离线构建通过，库、新增集成测试和 API 文档均通过 `-D warnings` 检查。核对了生成文档中三个准备接口和失效入口的锚点。使用 `rustdoc --test --edition=2021 -D warnings` 链接本次构建的 db-core，本文回填示例 1 项通过，未计入上表。
- 另用独立的顺序列表模型逐操作对照表清单缓存。5 种容量和 4 种 TTL 各组合 1,000 次，共 20,000 次操作，含 2,585 次时钟倒退、2,362 条过期和 2,163 次容量淘汰。读取结果、失效计数与统计均一致，未计入上表。

工具链缺少 rustfmt 和 Clippy，未运行这两项检查。仅用假数据，未运行浏览器回归，原生桌面、真实主机和真实数据库均未验收。未测量实际驱动延迟或吞吐量。
