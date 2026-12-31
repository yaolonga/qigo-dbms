# SQLite 驱动第二轮加固

2026-12-30，第三十二轮，分支 `parallel/sqlite-hardening2`。改动范围只有 `crates/db-drivers/src/sqlite.rs`、`crates/db-drivers/tests/sqlite_hardening2.rs` 和本说明。

## 本轮边界

在既有 SQLite 说明已经覆盖主库限定、临时对象遮蔽、视图只读、复合主键、权限变化和 NULL／空串之后，本轮补齐五组边界。

- 文件路径可以包含空格、中文和表情符号。创建后用另一条连接池键重新打开同一路径，目录仍只返回 `main`，空库不返回表。
- `:memory:`、带空白的同名标识，以及 `file:` 形式的共享内存标识在驱动打开前拒绝。精确 `:memory:` 仍由 `Profile::validate` 返回原有的“请提供 SQLite 文件路径”，其余内存标识由 SQLite 驱动返回固定提示。拒绝路径不会创建文件。
- 预创建的零字节文件按空 SQLite 库处理。目录请求返回 `main`，表清单为空，文件仍为零字节。
- 查询结果按 SQLite 动态存储类型读取。`INTEGER`、`NUMERIC`、`REAL` 和 `TEXT` 的亲和转换保留边界，BLOB 显示固定字节摘要。声明类型按 SQLite 规则判定 BLOB 亲和力，`BLOB(4)`、`VARBLOB` 和无声明类型只读，含 `INT` 或 `TEXT` 的优先规则仍可编辑。
- SQLite 原始错误统一映射为固定本地提示，不回显文件路径、SQL、表名或参数值。无效 UTF-8 的 TEXT 不再用替换字符静默改值，而是返回固定错误。

错误提示只描述类别。数据库、文件、主机和原生桌面均未连接，测试只使用合成 SQL、假标识和临时文件。

## 集成测试

新增 `sqlite_hardening2.rs` 共 **7 项**，全部通过。

| 场景 | 项数 | 覆盖 |
| --- | ---: | --- |
| 空格与 Unicode 路径 | 1 | 建库、空目录、重开和表清单 |
| 零字节空库 | 1 | 预创建文件、`main` 和空表清单 |
| 内存库标识 | 1 | 精确、空白、共享内存和大小写变体 |
| 动态类型亲和 | 1 | 整数、数值、实数、文本、BLOB、无类型及 `typeof` |
| BLOB 亲和边界 | 1 | `BLOB`、长度修饰、`VARBLOB`、无类型和优先级 |
| 错误脱敏 | 1 | SQL、打开失败、约束错误 |
| 非 UTF-8 TEXT | 1 | 固定错误和无替换字符 |

## 离线验证

在工作树中复用现有 Cargo 缓存，限制单并发执行。实际命令与结果如下。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1
export TMPDIR="$PWD/target/tmp"
mkdir -p "$TMPDIR"

cargo test -p db-drivers --offline --locked --lib --test sqlite -- --test-threads=1
cargo test -p db-drivers --offline --locked --test sqlite_hardening2 -- --test-threads=1
cargo test -p db-drivers --offline --locked -- --test-threads=1
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
```

| 检查 | 实际结果 |
| --- | --- |
| SQLite 原有定向目标 | 单元 **27** 项、原有 SQLite 集成 **13** 项通过，0 失败 |
| 本轮集成测试 | **7** 项通过，0 失败 |
| db-drivers 整包 | **69** 项通过、0 失败、**2** 项忽略。忽略项是 MySQL 和 PostgreSQL 外部服务测试 |
| 离线构建 | `cargo build -p db-drivers --offline --locked` 通过 |
| 严格库编译 | `cargo rustc -p db-drivers --lib --offline --locked -- -D warnings` 通过 |
| 差异检查 | `git diff --check` 通过 |

未运行全量工作区测试、浏览器回归、原生桌面、真实主机、真实数据库或其他操作系统验收。
