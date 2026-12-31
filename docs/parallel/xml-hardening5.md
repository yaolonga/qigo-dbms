# 第三十九轮 · db-io XML 导入导出第五轮加固

分支 `parallel/xml-hardening5`，基线 `e6f5788`。接续[第四轮](xml-hardening4.md)的首次 EOF、重复属性、CR 归一化和限额顺序检查。本轮只调整 [XML 策略](../../crates/db-io/src/xml.rs)，新增 [11 项集成测试](../../crates/db-io/tests/xml_hardening5.rs)。默认按位置导出，命名导出与 XML 导入仍需分别注册。公开接口、默认限额和输出字节格式保持不变。

## 导入时的停止位置

- **声明**　校验 `version`、`encoding`、`standalone` 的顺序。错位的名称在读取赋值前报错，非法属性值在闭引号后立即报错。后续读取故障不会掩盖已经确定的错误。
- **格式和 NULL 标记**　逐字符解码并匹配 `named`、`true`、`false`。遇到不可能匹配的字符即停止，完整关键词后只接受配对的引号。用错误大小写、CR、DEL 和 C1 引用、四字节字符验证后续含 65,536 个前导零的引用仍未读。行属性中的同名数据列仍按普通文本读取。
- **列数和行宽**　显式表头、推断子元素和位置单元格在名称后检查宽度。紧邻的 `>` 仍会读完。超限时保留名称后的空白，避免继续扫描 8,192 个空格或带长引用的 `null` 属性。位置布局还检查表头宽度。
- **截断和超限**　三个含十进制及十六进制字符引用的合法关键词共检查 66 个字节截断位置。真实 EOF 返回 `InvalidData`，原始输入限额保留首个超限字节，底层 `UnexpectedEof` 原样传递。只交付此前已闭合的行。完整输入在单值和记录额度均为零时可还原两个空名列、NULL 和空串。
- **空输入**　经 `import_text_with_limits`，零字节、仅声明、BOM 加声明和注释在全量读取或限行零时都缺少根元素。补上带引用的命名空表后得到零列零行。限行零时保留 `</table>`。

## Unicode、数值与导出

- **名称与数据**　无表头的重名子元素可用 U+EFFFF 作为名称。U+F0000、U+10FFFF 和 U+0085 不能作为元素名或属性名的首字符。前两个字符可由原文和字符引用读入值中。
- **数字原文**　两种布局各验证 12 个同名列，含 2⁵³ 及相邻整数、有符号和无符号 64 位边界附近的值、2¹²⁸、负零、`5e-324` 和指数中含 32,768 个前导零的文本。末值 32,780 字节，整行 32,977 字节。恰好到限时原文和列序一致，任一额度减少 1 字节均在末值结束标签前失败。
- **长字段和密集转义**　未转义文本和生成的命名标签沿 UTF-8 字符边界分块，单次请求最多 8,192 字节。每个表头或数据行复用转义缓冲区。用两个各 65,538 字节的同名列和一个 65,536 字节的值核对回读。另将 CR、DEL、C1、五种实体和表情字符组成的片段重复 4,096 次，同时作为表头和值，两种布局各少于 128 次写入，转义结果均可经受限文本入口还原。
- **部分写入**　写入器每次最多接受 31 字节，在第二行的 4 个位置分别返回 `BrokenPipe`。两种布局共 8 组，均保留完整输出的同长前缀，不取下一行。回读残片只交付第一行。调用方仍负责刷新和清理部分输出。

## 本工作树离线验证 · 2026-12-30

修改前 XML 集成测试 70 项通过，首批新增 6 项在旧实现上均失败。修正后单独运行 `xml_hardening5`，11 项通过，0 失败，0 忽略。

Rust 和 Cargo 1.101.0，借用主线离线缓存，产物写入当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening5
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening5 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- `db-io` 整包 **462 项通过，0 失败，0 忽略**。单元 20、集成 431、文档 11。
- 集成分项为 CSV 69、文本输入 20、JSON 73、SQL 44、流式 10、结构 39、xlsx 95、XML 81。XML 共 `18 + 21 + 11 + 10 + 10 + 11 = 81` 项，已包含本轮单独运行的 11 项。
- 离线开发构建通过。库和新增测试目标的 `-D warnings` 编译、无依赖文档的警告检查均通过。当前工具链未安装 rustfmt，未执行自动格式检查。

仅使用内存合成数据。未安装系统包，未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、UI 和 IPC 均未验收。
