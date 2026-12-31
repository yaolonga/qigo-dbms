# 第三十三轮 · db-io XML 导入导出第三轮加固

分支 `parallel/xml-hardening3`，基线 `c269439`。在[第一轮限额与往返](xml-hardening.md)和[第二轮引用与截断](xml-hardening2.md)基础上，修改 [XML 策略](../../crates/db-io/src/xml.rs)，新增 [10 项集成测试](../../crates/db-io/tests/xml_hardening3.rs)。`Registry` 默认仍按位置导出，命名导出用 `Xml::named()`，XML 导入需显式注册。公开接口、默认限额和按行回调规则不变。

## 三处修正

在旧实现上运行首批 3 项新测试，3 项均失败。修改后 10 项新测试全部通过。

| 边界 | 旧实现实测 | 修改后 |
| --- | --- | --- |
| 损坏的 UTF-8 | 单字节缓冲读到 `C0` 后继续取字节，后续读取故障掩盖了编码错误。 | 按前缀检查。已无法组成合法码点时立即返回 `InvalidData`。仍可补全时，文档截断与底层读取故障分别处理。 |
| 控制字符导出 | 样本中的原始 DEL 在第 67 个输入字节被 `import_text_with_limits` 拒绝。 | 两种布局都把列名和单元格中的 U+007F 至 U+009F 写成十进制字符引用。XML 1.0 禁用字符仍拒绝。原始字节数和物理行长度计入转义开销。 |
| 已无文本额度的引用 | 列名已满，读到 `&` 后仍消费其余 65,540 字节。 | 每个合法引用至少产生 1 字节。单值或记录额度用尽时，读到 `&` 就报错，保留后续字节。NULL 单元格同样拒绝正文。尚有空间时按解码后的实际 UTF-8 字节数计费一次。 |

## 边界复核

- **损坏与截断**　13 种非法前缀分别放入正文、属性值、CDATA、尾注释、元素名、属性名和表头，核对未读后缀和故障注入结果。对 8 个合法边界码点的 16 个内部切点，分别校验真实 EOF、读取器的 `UnexpectedEof` 和原始字节上限。位置布局根后注释的 13 个非空残缺前缀均被拒绝，已闭合行仍只回调一次。
- **空输入**　空流、仅 BOM、仅空白、仅注释和带声明的组合前缀在 `None`、`Some(0)` 下都必须有根元素。加上空的 `rows` 或带空表头的命名表后，列数、单值和记录限额均为零也能导入。到达行上限仍保留未读后缀。
- **Unicode 与重名**　全部 33 个 DEL/C1 字符组成的样本加上“名”共 68 字节。两列同名，单字节缓冲下通过受限文本入口往返，原始总量或最长物理行限额少 1 字节均失败。显式表头中原文和字符引用解码出的同名列按序号保留。属性名按码点精确比较，预组的 `é` 与 `e` 加 U+0301 可换序，完全重复的属性在读取值之前被拒绝。
- **长字段与限额**　两个同名列各 65,536 字节，表头及数据行各 131,072 字节，两种布局均恰好到限往返。单值或表头限额少 1 字节时导入零回调，导出零写入且不取数据行。另用 65,536 个前导零构造字符引用，整份输入 65,574 字节，解码后单元格为 5 字节的 `&🙂`。原始额度截止在分号前时保留分号，单值或记录仅允许 4 字节时读完分号再拒绝。

## 离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0，使用主线离线缓存，产物放在本工作树。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening3
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening3 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- `db-io` 整包 **363 项通过，0 失败，0 忽略**。单元 20、CSV 47、文本输入 20、JSON 53、SQL 44、流式 10、结构 39、xlsx 59、XML 60、文档 11。
- XML 集成共 **60 项**，原有 18 + 21 + 11 项和本轮新增 10 项。单独运行的 10 项已包含在整包结果中。
- 离线开发构建通过。库和新增测试目标均通过 `-D warnings` 编译，无依赖文档构建也通过警告检查。

仅使用合成数据。工具链缺少 rustfmt，未做自动格式检查。未安装系统包，未跑全量浏览器回归。原生桌面、真实主机、真实数据库、UI 和 IPC 均未验收。
