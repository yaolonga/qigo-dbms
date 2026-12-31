# SQLite 驱动第六轮加固

第四十四轮，分支 `parallel/sqlite-hardening6`，基线 `8fb11b2`。接续[第五轮记录](sqlite-hardening5.md)。改动限于 [SQLite 驱动](../../crates/db-drivers/src/sqlite.rs)、[集成测试](../../crates/db-drivers/tests/sqlite_hardening6.rs) 和本说明。集成测试通过 `db_drivers::run` 访问各自的临时文件库，数据均为合成数据。

## 新增边界

- **文件路径**　新增拒绝 U+206A 至 U+206F 六个已弃用的格式控制字符。识别 `:memory:` 和 `file:` 时，忽略首尾空白及混入的 U+FEFF、U+200B、U+2060。普通路径仍按原名打开，文件名内部的这三种字符会保留。单元测试直接调用路径校验，避免把内存标识误建为相对路径文件。Unix 另验各级目录名合法但累计路径过长时不创建截短文件。
- **事务提交**　SQLite 将 `COMMIT`、`END` 和 `RELEASE` 标为只读，但这些语句可以提交先前的写入。主库处于写事务时，执行三种语句前复查文件权限和路径，Unix 同时核对文件身份。覆盖写入后转只读、父目录链接改指、拒绝后回滚、恢复写权限后重新释放保存点。纯读事务可正常提交。首次以只读方式打开的连接在权限恢复后仍不能向主库执行带 `RETURNING` 的 UPSERT，临时表事务可以提交。
- **亲和力与主键**　声明中被不可见字符隔开的字母不会拼成 BLOB、INT 或 TEXT。核对 `FLOATING POINT` 末尾的 INT、CLOB 的优先级，以及 NUMERIC 绑定的十六进制样式、数字分隔符、嵌入 NUL、不同空白和 64 位整数上界。大小写不同的主表名与同名临时表并存时，STRICT、WITHOUT ROWID 表复合主键第二项的 ANY 仍能区分实数和同形文本，驱动拒绝按显示值编辑。
- **结果解码**　多行 UPSERT 的后一个返回值在 NUL 后含无效 UTF-8。驱动回滚该语句及触发器写入，保留外层事务此前的行和 BLOB 摘要，后续编辑仍可触发审计写入。
- **单值限额**　按 UTF-8 字节检查 UTF-16LE 库中的 TEXT。覆盖磁盘值较小但返回值超限，以及磁盘值大于 8 MiB 但返回值合规两种情况。复合主键第二项含 NUL 与四字节字符时，8,388,608 字节可定位，8,388,609 字节拒绝更新。
- **自动索引**　没有建索引语句时，按 `seqno` 读取主库索引成员，在追加每项前检查名称和分隔符的累计字节数。空列名也占一个位置。验证合计恰好 8 MiB 和多 1 字节，在开启 `reverse_unordered_selects` 后反复读取两个复合索引，核对成员顺序。

主库处于写事务时，所有 `RELEASE` 都执行复查，包括释放内层保存点。复查失败后事务仍在，调用方可以回滚或在恢复文件后重试。权限位不能反映所有 ACL，文件身份检查仅限 Unix，无法排除检查后的竞态。单值限额不限制 SQLite 的排序及其他内部缓冲，也不限制整个结果集。

## 单并发离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$CARGO_TARGET_DIR/tmp"
mkdir -p "$TMPDIR"
cargo test -p db-drivers --offline --locked --test sqlite_hardening6
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

初版 14 项集成测试在基线实跑 9 项通过、5 项失败，复现两处路径识别问题和三处事务提交检查缺口。修复后 14 项全部通过。再补自动索引顺序检查和路径单元测试。

| 检查 | 本工作树结果 |
| --- | --- |
| 第六轮 SQLite 集成 | **15 通过，0 失败**。路径 3 项，权限与事务 4 项，亲和力及解码 4 项，长字段与自动索引 4 项。其中 2 项仅 Unix。 |
| `db-drivers` 整包 | **245 通过，0 失败，2 忽略**。单元 96 项，MySQL 集成 27 项，PostgreSQL 集成 27 项，SQLite 集成 95 项（13 + 11 + 7 + 16 + 17 + 16 + 15），文档测试 0 项。已包含本轮新增 1 项单元、15 项集成。忽略的两项需要独立 MySQL 和 PostgreSQL 实例。 |
| 离线构建与严格编译 | `cargo build` 和库的 `-D warnings` 编译均通过。 |
| 差异检查 | `git diff --check` 通过。两个新文件另用 `git diff --no-index --check` 检查，无空白错误。当前工具链缺少 rustfmt，未自动格式化。 |

未运行整个工作区测试或浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库均未验收。

## 本地提交状态

只对上述三个文件尝试了一次本地提交流程，已排除 `node_modules` 软链。沙箱中的 Git 工作树元数据只读，`git add` 无法创建 `index.lock`，退出码 128。暂存失败，后续 `git commit` 未执行。三份改动留在工作树，未重试、未推送。
