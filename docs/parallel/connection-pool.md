# db-drivers 连接池

## 实现范围

基线核对显示，原来的 `run` 每次按 `Driver` 匹配并调用 `Sqlite::open`、`Mysql::open` 或 `Pg::open`，随后把新会话交给 `dispatch`，请求结束即丢弃会话。三种驱动都没有跨请求复用层。本轮只改变入口的会话生命周期，元数据查询、结果解码、分页和更新 SQL 保持原有驱动实现。

`db_drivers::run` 保持原有公开签名。入口先校验 `Profile`，再从进程内连接池借出 `Session`，执行 `dispatch`，最后归还会话。池状态由 `Mutex<PoolState>` 保护，达到容量时用 `Condvar` 等待归还，不在锁内建立网络连接。

连接配置键包含驱动、主机、端口、用户名、目标数据库、TLS 开关和密码。密码只保存在进程内的键和会话对象中，不实现 `Debug`，也不写入日志或文档。连接名称和 ID 不影响复用。密码、地址、端口、用户名、TLS 或目标数据库变化都会得到不同的键。

默认容量如下。

- 每个配置键最多 4 个会话，活动和空闲合计计算。
- 所有键最多 16 个会话，活动和空闲合计计算。
- 空闲 5 分钟后，在下一次借出时回收。全局达到上限时优先淘汰最早空闲的会话，为新键腾出空间。

借出时优先取同键空闲会话，归还时记录最近使用时间。创建失败会释放预留的容量并唤醒等待者。MySQL 和 PostgreSQL 对常见的连接重置、关闭、超时、断管道、服务端断开等错误标记会话失效，SQLite 不把 SQL 或文件错误误判为网络连接失效。

失效会话不会回收到空闲列表。当前请求会强制新建一次会话并重试一次，重试结果直接返回。重试后的失效会话同样丢弃，不再循环重连。普通 SQL 错误仍归还健康会话，避免把语句错误当作连接故障。

SQLite 使用 `Profile.database` 的文件路径作为键，`run` 的数据库显示选择不会拆分同一文件的池。`Profile::validate` 目前拒绝 `:memory:`，所以本轮没有把内存 SQLite 暴露给连接池。若后续允许内存库，应明确让同一键持有同一连接，不能按请求新建，否则每次请求都会得到不同数据库。

## 假数据测试覆盖

`crates/db-drivers/src/lib.rs` 的单元测试使用假 `Session`，没有主机、数据库或真实凭据。

- 同键第二次借出复用第一次会话。
- 密码变化和地址变化分别隔离，均新建会话。
- 每键上限 2 和全局上限 3 的阻塞与唤醒，确认活动会话不会超限。
- 零 TTL 立即回收空闲会话。
- 连接重置错误剔除首个会话并只重连一次，成功会话随后可复用。
- 既有 SQLite 回滚、查询错误、分页浏览、更新和 1,000 行限制测试继续运行。

## 真实验证记录

验证命令使用主线只读缓存和本 worktree 目标目录，未连接真实主机或数据库。

```text
CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
CARGO_TARGET_DIR=$PWD/target-connection-pool
CARGO_BUILD_JOBS=2
cargo test -p db-drivers --offline --locked
```

最终结果是 5 个库单元测试通过，2 个服务器测试因需要隔离 MySQL/PostgreSQL 实例而忽略，2 个 SQLite 集成测试通过，0 个文档测试，0 个失败。

随后运行 `cargo build -p db-drivers --offline --locked`，构建通过。再运行 `cargo rustc -p db-drivers --lib --offline --locked -- -D warnings`，库目标在禁止警告条件下通过。`git diff --check` 通过。

首次使用 worktree 自带空 `.local/cargo` 运行时，Cargo 在解析阶段报告缺少 `serde`，没有进入编译。改用任务指定的主线缓存后完成编译和上述测试。未运行真实 MySQL、PostgreSQL、原生桌面窗口、TLS 或安装包验收。
