# db-core 元数据模型往返与边界

第二十七轮，分支 `parallel/metadata-hardening`，基线 `9316226`。仅用假数据做离线验证，未执行 SQL，未连接真实主机或数据库。**原生桌面、真实主机和真实数据库均未验收**，未运行浏览器回归。

## 模型与兼容性

公开模型定义在 `crates/db-core/src/lib.rs`。`Table` 已支持双向 Serde，`Column`、`Index` 和 `Structure` 原来仅支持序列化。本轮在 `metadata.rs` 借助 Serde 的 `remote` 派生为后三者实现 `Deserialize`，直接构造原类型。现有字段、序列化输出、公开方法签名和目录 SQL 均保持不变。`MetadataSql` 仍保存静态查询模板，`table_params` 提供绑定值。

| 类型 | JSON 必填字段 | 约定 |
| --- | --- | --- |
| `Table` | `schema`、`name`、`view` | 无模式时显式传空字符串，保留视图标志 |
| `Column` | `name`、`dataType`、`nullable`、`pk`、`readOnly` | 沿用驼峰字段名，`pk` 为 `usize`，0 表示无已知主键位置，正数从 1 起算 |
| `Index` | `name`、`unique`、`definition` | 定义按原文保存，允许显式空串 |
| `Structure` | `columns`、`indexes` | 两个有序数组，零列空结构为 `{"columns":[],"indexes":[]}` |

- 13 个字段逐个测试缺失和 `null`，均返回错误。嵌套列或索引损坏时整份结构读取失败，避免补出可写列或误报空表。直接读取 JSON 文本时拒绝重复的已知字段。额外字段按 Serde 默认行为忽略，回写时只保留模型字段。
- 可将 `Response::Structure` 序列化后的 JSON 直接读为 `Structure`。用字节比较核对往返，保留重名列各自的位置、类型和只读标志，以及索引顺序、引号、反斜杠和换行。`keys()` 按主键位置排序，列数组保持原序。反序列化只恢复快照，编辑前仍须由驱动重读结构。
- 原生类型名保留大小写、精度、空白和未知类型原文。`column_type_or_text` 仅在传入 `None`、空串或全空白时显示 `TEXT`。显示回退不补缺失的 JSON 字段，也不推断可空性或编辑权限。
- 中文、补充平面字符和组合字符按原文往返。测试用 4,096 个“界”（12,288 字节）验证表、列和索引名未截断。直接调用 `table_params` 只检查通用语法和作用域。四组方言的列与索引查询、主键分页及受检引用均拒绝超限原名，长度规则见[方言边界](dialect-hardening.md)。

## 离线验证

Rust 和 Cargo 均为 1.101.0。借用项目主线的 Cargo 依赖缓存，构建和测试临时产物留在本工作树的 `target/`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
cargo rustc -p db-core --lib --offline --locked -- -D warnings
cargo rustc -p db-core --test metadata_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-core --no-deps --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前整包测试 | 125 项通过，0 失败，0 忽略 |
| 首批 3 项新测试在旧实现上编译 | 编译失败，E0277 指出三个类型缺少反序列化实现。补齐后 3 项通过 |
| 改动后整包测试 | **137 项通过，0 失败，0 忽略**。单元 10、DDL 34、方言 33、元数据缓存 26、元数据模型 12、注册表 16、文档 6 |
| 构建与警告检查 | 离线构建通过，库、新增集成测试和 API 文档均通过 `-D warnings` 检查 |

新增 `metadata_hardening` 集成测试 12 项，已计入整包总数。中断恢复时只读沙箱一度阻止 Cargo 打开构建锁，上表采用恢复写入后的完整验证结果。工具链未安装 rustfmt，未执行自动格式检查。
