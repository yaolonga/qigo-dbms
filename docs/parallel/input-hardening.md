# 第二十七轮 · db-io 文本输入加固

分支 `parallel/input-hardening`，基线 `9316226`。本轮修改 [input.rs](../../crates/db-io/src/input.rs)，新增 [20 项集成测试](../../crates/db-io/tests/input_hardening.rs) 和本文。未改依赖、默认注册、`Importer`、`Exporter` 或现有 `Registry::import` 签名。

## 接入方式

基线的私有 `Input` 只提供单字节前瞻，遇到起始 `EF` 就用 `read_exact` 读取 3 字节来识别 BOM。它没有总字节、物理行或数据行限制，也没有校验完整 UTF-8。第二十六轮合并后，CSV、JSON、SQL 和 XML 各自直接读取 `BufRead`，均未调用这个辅助类型。

本轮把它改成流式 `BufRead` 适配器，通过 **`Registry::import_text_with_limits` 显式启用**。该方法沿用当前注册表、格式解析器和行回调。原有 `import` 的行为不变，二进制 xlsx 继续使用原入口。SQL 和 XML 导入仍需先注册。

```rust
use db_io::Registry;

fn main() -> std::io::Result<()> {
    let mut input = "\u{feff}列\r\n\"甲\n乙\"\n\0".as_bytes();
    let report = Registry::default().import_text_with_limits(
        "csv", &mut input, Some(1), 18, 6, |columns, row| {
            assert_eq!(columns, ["列"]);
            assert_eq!(row[0].as_deref(), Some("甲\n乙"));
            Ok(())
        },
    )?;
    assert_eq!(report.rows, 1);
    assert_eq!(input, b"\0");
    Ok(())
}
```

示例的表头含 BOM 共 6 字节，CRLF 占 2 字节，带引号的数据记录连同末尾 LF 占 10 字节。达到 1 行后停止，末尾的 NUL 仍在输入中。

## 限额和错误

| 参数 | 计量方式 |
| --- | --- |
| `limit: Option<usize>` | 沿用 `ImportSink`，只计逻辑数据行。引号内换行不增加行数。达到 `Some(n)` 后正常停止，`Some(0)` 仍可解析表头。内置文本格式需要完整校验时传 `None`。 |
| `max_input_bytes: u64` | 从本次输入的起点按原始字节计，包含 BOM、换行、空白、引号、转义、注释和标记。 |
| `max_line_bytes: usize` | 每个物理行按原始字节计，首行计入 BOM。CR、LF、CRLF 均分行，结束符不占行内额度，跨行字段也逐行计量。 |

- 两个字节上限均包含边界，0 也生效。到限时区分真正 EOF 和仍有输入。超限返回 `InvalidData`，指出限额和从 1 开始的输入字节位置，首个超限字节留在读取器中。解析器前瞻也受限，例如 CSV 在 CR 后检查 LF，SQL 在 `VALUES` 后检查词边界。重复查看同一字节只计一次。
- 适配器直接借用读取器的缓冲区，每次最多检查 8 KiB，跨缓冲区只保存未完成的 UTF-8 字符及计数状态。遇到后续错误先交付有效前缀。解析器或回调提前停止时，未请求的后缀不触发报错。底层读取错误和回调错误原样传递，已经回调的行不撤回。
- 严格校验原始 UTF-8。允许一个起始 BOM，由内置解析器移除。拒绝连续两个起始 BOM、残缺或非法序列、UTF-16/32 BOM。保留合法的相似前缀和字段中的 U+FEFF。非法序列指向检测出错误的字节，截断指向缺失字节。读取器自身返回的 `UnexpectedEof` 保留原错误。
- 原始 NUL、其余 C0 控制字符（TAB、CR、LF 除外）、DEL 和 C1 控制字符报错，输入层错误不回显字段内容。JSON 的 `\u0000` 等转义仍由解析器解码。若目标库对解码后的值另有限制，写入前还须校验。
- 空输入或只有一个完整 BOM 时，CSV 和 SQL 返回零列零行，JSON 和 XML 仍要求文档主体。自定义导入器也能使用该入口，需自行处理 BOM 和格式语义，校验范围由其实际请求的输入决定。

### 与格式自身限额的关系

原有策略限额与新入口同时生效。下表为基线源码中的默认值，单独使用 `Registry::import` 时不会启用本轮新增的总字节和物理行限制。

| 文本格式 | 默认限制 |
| --- | --- |
| [CSV](csv-hardening.md) | 16,384 列，每条编码后的记录 8 MiB，排除初始 BOM 和记录结束符。 |
| [JSON](json-hardening.md) | 16,384 列，解码后单值 8 MiB，表头或每条记录 16 MiB。 |
| [SQL](sql-io-hardening.md) | 直接注册方言时列数和单条 INSERT 字节数上限均为 `usize::MAX`。可用 `with_import_limits` 调低。 |
| [XML](xml-hardening.md) | 16,384 列，解码后单值 8 MiB，表头或每条记录 16 MiB，原始输入 256 MiB。 |

## 离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0。工作树没有独立缓存，默认离线索引缺少工作区解析所需的 `serde`，改用项目已有缓存。构建产物保留在本工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test input_hardening
cargo build -p db-io --offline --locked
cargo test -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test input_hardening --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
rustdoc --edition=2021 -D warnings --test docs/parallel/input-hardening.md \
  --extern db_io="$CARGO_TARGET_DIR/debug/libdb_io.rlib" --test-args=--test-threads=1
```

| 检查 | 实测结果 |
| --- | --- |
| 修改前 db-io 整包 | 264 项通过，0 失败，0 忽略。编译器提示旧 `Input` 及方法未使用。 |
| 新增集成测试 | 20 项通过，计入下行整包结果。另新增 1 项 API 文档测试。 |
| 修改后 db-io 整包 | **285 项通过，0 失败，0 忽略**。单元 20、CSV 35、输入 20、JSON 42、SQL 44、流式接口 10、结构 24、xlsx 41、XML 39、文档 10。 |
| 本页示例 | 独立执行 1 项通过，未计入 Cargo 整包结果。 |
| 构建 | 库构建通过，库、新增集成测试和 API 文档均通过 `-D warnings` 检查。 |

集成测试覆盖逐字节分块、每个 BOM 及相似前缀切分点、2 至 4 字节字符截断、异常控制字符、零额度、恰好到限和超限后的未读字节。无末尾换行的 1 MiB 单行完整交付，持续生成的单行在第 1,048,577 个行内字节报错。另测前瞻、回调和读取器错误以及自定义策略混用 `Read` 和 `BufRead`。

仅用合成数据。工具链缺少 rustfmt，未做自动格式检查。未运行浏览器回归，原生桌面、真实主机和真实数据库均未验收。
