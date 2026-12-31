# 第二十八轮 · db-io 表结构导入导出加固

分支 `parallel/structure-hardening`，基线 `342fa5b`。本轮仅修改[结构模块](../../crates/db-io/src/structure.rs)，新增[集成测试](../../crates/db-io/tests/structure_hardening.rs)和本文。沿用[原有调用方式](structure-io.md)、格式注册表和公开签名。

## 结构校验

- `headers()`、`column()`、`index()` 仍构造八字段记录。字段顺序为 `kind, name, data_type, nullable, pk, read_only, unique, definition`。扩展布局只在末尾追加 `has_default, default`。表头宽度错误会报告实际宽度和首个不匹配位置，不回显输入的字段名。
- 有合法表头即可表示零列空结构。缺表头、仅有索引均拒绝。SQL INSERT 无法保留空表头，仍要求非空结构和目标表。列与索引可交错导入，导出先列后索引，各组保留原序。
- 列名和索引名按原文分别查重，允许跨组同名。重名错误同时给出重复记录和首次出现的逻辑记录号，从 1 开始。保留大小写、两端空格和 Unicode 组合形式。单名最多 256 个 UTF-8 字节，列与索引各限 16,384 条。
- `data_type` 必填，NULL 非法。空串、全空白、未知类型、精度和引号原样保留。沿用[文本输入层](input-hardening.md)的控制字符规则，在结构层检查**解码后的类型名**，拒绝除 TAB、CR、LF 外的 C0、DEL 和 C1，包括 JSON 转义引入的 NUL。错误包含记录号、字段和码位。类型名与名称、默认文本、索引定义共用整表 16 MiB 限额，不套用单名上限，不解析方言语法。
- `Structure::from_rows`、`import` 和 `export` 共用列与索引检查。结构回调首次拒绝记录后，即使自定义导入器忽略错误并继续送行，也不能返回部分结构。格式策略仍须上报进入回调前的解析和行宽错误。结构预检失败写出 0 字节，格式或写入器中途失败仍可能留下部分输出。

| 十字段记录 | `has_default` | `default` |
| --- | --- | --- |
| 列未指定默认值 | `false` | NULL |
| 显式 NULL | `true` | NULL |
| 空串或文本 `NULL` | `true` | 对应原文 |
| 索引 | NULL | NULL |

八字段列的默认值为未指定。十字段行必须保留末尾的单元格，即使值为 NULL。所有列均未指定默认值时重新导出八字段。xlsx 稀疏单元格由格式策略按坐标补为 NULL 后交给结构层。

## 离线验证 · 2026-12-30

Rust 与 Cargo 1.101.0。使用项目已有的离线缓存，构建和临时产物留在本工作树。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test structure_hardening --test structure --quiet
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --offline --locked --lib -- -D warnings
cargo rustc -p db-io --offline --locked --test structure_hardening -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --offline --locked --no-deps
```

| 检查 | 实测结果 |
| --- | --- |
| 改动前 | 原结构测试 24 项通过。首批新增 5 项在旧实现上均失败，涉及类型控制字符、重名定位及导入器忽略错误 |
| 结构集成 | 原有 24 项、新增 15 项，合计 39 项通过，已计入整包 |
| 最终 db-io | **300 项通过，0 失败，0 忽略**。单元 20、CSV 35、文本输入 20、JSON 42、SQL 44、流式 10、结构 39、xlsx 41、XML 39、文档 10 |
| 构建 | 开发构建通过。库、新增集成测试及 API 文档的 `-D warnings` 检查通过 |

逐位置插入或删除表头字段，逐项替换必填和保留单元格。JSON 代理对解码后，列名和索引名均为 256 字节通过、257 字节拒绝。类型文本使整表恰达 16 MiB 时通过，多 1 字节时拒绝。使用单字节读取缓冲，CSV、JSON、xlsx、两种 XML 布局及四种 SQL 方言共 9 组均通过结构相等与重新导出字节一致检查。

仅用合成数据，SQL 只做内存编解码。未运行浏览器回归。当前工具链未安装 rustfmt，未执行自动格式检查。**原生桌面、真实主机、真实数据库均未验收。**
