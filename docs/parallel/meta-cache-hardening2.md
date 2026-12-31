# 第二十九轮 · db-core 元数据缓存加固（二）

分支 `parallel/meta-cache-hardening2`，基线 `3df5308`。保留[上一轮](meta-cache-hardening.md)的公开接口、统计字段和已有测试。仅调整 `db-core` 的进程内缓存，未接入 Registry、驱动、IPC 或 UI。

## 计时与失效

- TTL 从直接写入或一次性回填成功时起算，覆盖重置该键的年龄。命中只更新访问顺序。年龄等于 TTL 时即过期，`Duration::MAX` 也适用。相邻时钟读数只累计正向差，回拨后从新读数继续计时。
- 上一轮在累计时间溢出时清空全部条目。现在先按跳时前的年龄清除已到期的条目。若本次正向差为 `delta`，清理阈值为 `ttl.saturating_sub(delta)`。剩余最早写入的条目作为新时间原点，平移所有存活项的写入时间，保留剩余寿命、LRU 顺序、待回填和累计统计。仅溢出时需要平移，普通读取仍只检查目标键。
- TTL 或容量为零时禁用存储，读取仍计未命中，所有操作跳过时钟。缓存中没有快照时，统计和连接失效也跳过时钟。`invalidate_connection(id)` 只返回该 ID 被删除的有效条目数，返回 0 仍撤销同 ID 的待回填。

## 边界验证

| 场景 | 核对结果 |
| --- | --- |
| 最大 TTL 与回拨 | 64 位 Linux 的集成用例通过回拨和四段正向计时抵达 `Duration::MAX`，相差 1 ns 写入的三个键依次到期，近期写入和待回填保留。其他平台可能无法表示单次大跳，另用不依赖超大 `Instant` 的单元测试从上限附近起跑。 |
| 容量与重复键 | 三类快照共用按条目数限制的 LRU。满容量回填同键后，旧回调被拒绝，旧快照仍可读。新键淘汰最久未访问的库清单，未被覆盖的表清单按原 TTL 到期。 |
| 空键与 Unicode | 空连接 ID、空库名、空模式和空表名可共存，同名表与视图独立。空串和空格不同。连接 ID、库名、模式和表名逐字段比较，保留中文、表情及 `é` 与 `e` 加组合重音的编码差异。 |
| 并发 | 容量为 1，两个线程每轮先准备同一个结构键，再竞争发布。64 轮合计 64 次成功发布、128 次读取命中、0 次未命中。每轮仅一个回调成功，两方读取同一完整快照。用通道同步，不依赖睡眠。 |

## 离线复验

Rust 和 Cargo 均为 1.101.0。工作树没有独立的 `.local/cargo`，仅复制项目离线索引和包缓存到本工作树的 `target/` 下。在本工作树根目录运行以下命令。

```bash
export CARGO_HOME="$PWD/target/cargo-home" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR" "$CARGO_HOME/registry"
cp -R "$HOME/workspace/qigo-dbms/.local/cargo/registry/"{index,cache} "$CARGO_HOME/registry/"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test meta_cache_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked
```

| db-core 测试组 | 基线通过 | 本轮通过 |
| --- | ---: | ---: |
| 单元测试 | 10 | 12 |
| `meta_cache` | 10 | 10 |
| `meta_cache_hardening` | 16 | 23 |
| 其余 8 个集成测试目标 | 135 | 135 |
| 文档测试 | 8 | 8 |
| **整包合计** | **179** | **188** |

两次整包运行均为 **0 失败、0 忽略**。新增 2 项单元测试和 7 项集成测试。先将其中 2 项集成测试用于旧实现，均失败。跨过计时上限后应保留 2 项，实际为 0 项。禁用存储后调用连接失效仍触发假时钟。修复后这 2 项单独复验通过，未重复计入表内。

本轮整包中，元数据缓存共 **40 项**，含 5 项单元、33 项集成、2 项文档测试。`cargo build` 通过，库、`meta_cache_hardening` 集成目标及 API 文档均通过 `-D warnings` 检查。工具链缺少 rustfmt 和 Clippy，未运行这两项检查。

仅使用假数据和本地测试，未运行浏览器回归。原生桌面、真实主机和真实数据库均未验收。
