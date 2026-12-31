# 第二十三轮 · 表结构导入导出

基于 `parallel/structure-io` 的 `af16ed1`。本轮只改 [结构模块](../../crates/db-io/src/structure.rs)、[集成测试](../../crates/db-io/tests/structure.rs) 和本页。沿用 `Registry` 调度已有格式，`Importer`、`Exporter`、`ImportSink` 及默认注册项均保持原样。

## 调用方式

`structure::headers()`、`column(...)`、`index(...)` 保留旧签名和八字段输出。它们只负责构造单条记录。需要整表校验时，用 `Structure::from_rows` 接收这些行，或用 `Structure::import` 从注册的格式读取。导出前可以修改类型化的列和索引，`Structure::export` 会重新校验整表，再逐行交给格式策略。

```rust
use db_io::{structure::{self, DefaultValue, Structure}, Registry};

let mut table = Structure::from_rows(&structure::headers(), [
    structure::column("id", "integer", false, 2, true),
    structure::column("租户", "integer", false, 1, false),
    structure::column("说明", "text", true, 0, false),
    structure::column("别名", "text", true, 0, false),
    structure::index("ix", true, "租户, id"),
])?;
table.columns[2].default = Some(DefaultValue::Null);
table.columns[3].default = Some(DefaultValue::Text(String::new()));

let registry = Registry::default();
let mut bytes = Vec::new();
assert_eq!(table.export(&registry, "csv", None, &mut bytes)?, 5);
let decoded = Structure::import(&registry, "csv", &mut bytes.as_slice())?;
assert_eq!(decoded.keys()[0].name, "租户");
assert_eq!(decoded, table);
# Ok::<(), std::io::Error>(())
```

## 字段与往返

表头和行宽严格匹配，前八项依次为 `kind, name, data_type, nullable, pk, read_only, unique, definition`。列记录的 `kind` 为 `column`，最后两项必须为 NULL。索引记录的 `kind` 为 `index`，从 `data_type` 到 `read_only` 四项必须为 NULL。布尔字段只接受 `true` 或 `false`。类型与索引定义允许空串，必填字段缺失或为 NULL 会报错。

`db_core::Column` 目前没有默认值字段。旧记录回读后 `default` 为 `None`。只要有一列显式提供默认值，整张表就追加 `has_default` 和 `default` 两项。扩展表头中所有列均未指定默认值时，再导出会恢复八字段布局。

| 元数据 | has_default | default |
| --- | --- | --- |
| 未提供默认值 | `false` | NULL |
| `Some(DefaultValue::Null)` | `true` | NULL |
| `Some(DefaultValue::Text(String::new()))` | `true` | 空字符串 |
| 文本 `NULL` | `true` | 四个字符 `NULL` |
| 索引 | NULL | NULL |

- 主键序号 `pk` 用规范十进制表示，0 表示非主键。正序号从 1 开始，必须连续且不能重复。检查使用实际收到的键数，不按外部序号分配数组。`keys()` 按主键次序返回引用。导入允许列和索引交错，导出先列后索引，各自保持原顺序。
- 列名和索引名分别按原文查重，区分大小写。允许列与索引同名，保留名称两端的空格。拒绝空名、全空白、含 NUL 的名称。通用查询结果的重名、空名处理保持不变。方言特有的折叠与命名限制留给目标库适配层。
- CSV、JSON、xlsx 使用默认注册表。XML 导入需注册 `Xml`，已验证位置与命名两种导出。SQL 需要传入 `Some(SqlOptions::new("metadata"))`，回读需注册同方言的 `Sql`。SQL 仅生成或解析元数据 INSERT。类型、默认文本和索引定义均不执行，不生成建表 DDL。SQL 默认全为文本，也允许给 `pk` 指定数字类型、给布尔字段指定布尔类型。
- 有效表头可以没有记录。只有索引没有列会报错。指定 SQL 目标时拒绝空结构，因为空 INSERT 脚本无法保留表头。格式自身的字符、大小和编码限制仍然适用。选择会改写值的自定义策略时，调用方需自行核对往返结果。

## 限制和错误

以下上限是结构层的实现选择，均含边界。导入与导出共用校验规则，超限报错，不截断。

| 检查项 | 上限 |
| --- | --- |
| 单个列名或索引名 | 256 个 UTF-8 字节 |
| 每张表的列记录、索引记录 | 各 16,384 条，独立计数 |
| 名称、类型、默认文本、索引定义 | 整表累计 16 MiB，按解码后的 UTF-8 字节计 |

导入使用 `Registry::import(..., None, ...)` 读到结束，避免正常限行提前返回。格式策略先解析表头或单行，结构层在收到行时检查并保存类型化结果。上述累计值不包括格式解析缓冲、容器开销和查重集合。处理外来输入时仍要考虑单个字段进入回调之前的内存占用，特别是 XML 和 SQL。

表头错误给出表头位置或宽度，数据错误返回 `InvalidData`，标明从 1 开始的逻辑记录号和字段，行宽错误给出期望值与实际值。主键缺号在读完后指向原记录。格式解析的 `InvalidData` 保留原有行列等提示并补充已消费的字节数。这个数表示读取进度，xlsx 解析时可能已经读完整个归档。失败时不返回部分结构。结构预检失败不会写出表头，底层格式或写入器中途失败时由调用方丢弃部分输出。

## 离线验证 · 2026-12-30

使用 Rust 1.101.0，主线只读离线缓存，构建和临时目录都在当前工作树。串行运行以下命令。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --test structure --offline --locked
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test structure --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --edition=2021 --test docs/parallel/structure-io.md --extern db_io="$CARGO_TARGET_DIR/debug/libdb_io.rlib"
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前 db-io | 143 通过，0 失败，0 忽略 |
| 结构集成 | 24 通过，0 失败，0 忽略。含八字段兼容、默认值四种状态、复合主键、五种格式往返、异常定位、资源上限和读写错误 |
| 最终 db-io | **168 通过，0 失败，0 忽略**。单元 20、CSV 20、JSON 24、SQL 23、流式 10、结构 24、xlsx 23、XML 18、文档 6。已含结构集成及新增的 1 项结构文档测试 |
| 构建 | 开发构建、库与结构测试的 `-D warnings` 编译、严格文档构建均通过 |
| 本页 CSV 示例 | `rustdoc` 链接实际构建的库，1 项通过，另计 |

实测 16,384 列逆序复合主键可经 CSV 往返，第 16,385 列报错且后缀未读。自定义导入策略验证 16,384 个索引可读、第 16,385 个被拒。另测多字节标识符 256 与 257 字节、整表文本恰达 16 MiB 和再多 1 字节、超大主键序号、全部不完整 JSON 前缀、截断 SQL 和 XML。四种 SQL 方言均只在内存中核对脚本文本与解析结果。

只使用合成数据。未安装系统包。当前工具链缺少 rustfmt，未做格式化检查。未运行全量浏览器回归，未接入 UI 或 IPC。原生桌面、真实主机和真实数据库均未验收。
