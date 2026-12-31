# 第四十五轮 · db-io XML 导入导出第七轮加固

分支 `parallel/xml-hardening7`，基线 `0310321`。接续[第六轮](xml-hardening6.md)的 ASCII 分块、字符引用和 128 位整数检查。本轮修改 [XML 策略](../../crates/db-io/src/xml.rs)，新增 [12 项集成测试](../../crates/db-io/tests/xml_hardening7.rs)。公开接口、默认限额和合法文档的导出格式不变。默认仍按位置导出，命名导出与 XML 导入分别显式注册。

## 分块读写

导入时，注释、推断名称的后续字符、属性值、正文和 CDATA 可成段处理多字节 UTF-8。每次扫描最多 8,192 字节，先找当前语境中的 ASCII 定界符，只消费合法且完整的字符。遇到跨块、非法或放不下的字符，由原有逐字符路径判定错误与停读位置。后续行已经填满首行推断出的全部属性列时，在多余键名开始前报 `extra XML attribute`。同时达到显式列数上限时，仍优先报 `XML column limit exceeded`。

两种导出布局在同一表头或同一行内合并写出标签、短字段和转义文本。每次请求最多 8,192 字节，长文本与长标签仍沿 UTF-8 边界分块。每个表头和行结束前写完暂存字节，失败时保留已写前缀，不在析构时重试，也不主动刷新调用方的写入器。

以下均为内存合成样本。读取使用 4,096 字节缓冲，写入器每次接受完整请求。仅统计策略与读写器之间的调用次数，未测耗时或系统调用次数。

| 样本 | 接口 | 修改前 | 修改后 |
| --- | --- | ---: | ---: |
| BOM 和含中文、表情、组合字符及 U+0085 的长注释，无根元素 | `fill_buf` | 61,453 | 74 |
| 两行换序属性，长键含 U+EFFFF，值含 DEL、C1、U+FEFF 与 U+10FFFF | `fill_buf` | 278,608 | 294 |
| 重名子元素，长正文和 CDATA 混合，另一列为 NULL | `fill_buf` | 237,671 | 275 |
| 1,024 个重名短列，位置布局 44,132 字节 | `write` | 8,966 | 9 |
| 同一表格，命名布局 52,963 字节 | `write` | 8,966 | 10 |

## 边界核对

- **空输入**　多语言注释后没有根元素时，即使限零行也报缺少根元素。追加 `<rows/>` 后可按零列、零文本额度读入空表。若原始额度仅够前言，根元素全部未读。
- **截断与超限**　逐一核对换序属性行的 80 个切点。正常分块可还原两行，截断、原始额度耗尽和底层 `UnexpectedEof` 均仅交付首行，分别检查错误来源及超限后的未读后缀。
- **Unicode 与控制字符**　长注释、表头、属性、正文和 CDATA 遇到 U+001F、U+FFFE、U+FFFF 或非法 UTF-8 前缀时，错误不会被后续读取故障掩盖。名称后续字符另验 U+0085、U+037E、U+2041、U+F0000 和 U+10FFFF，冒号处保留未读后缀。
- **超长字段**　属性、正文和 CDATA 各在 36,864 字节混合文本后追加 U+10FFFF。单值、记录或二者同时少 1 至 4 字节时，读完该字符即报错，结束定界符保留。原始额度截断该字符时先报原始超限。
- **重复列**　属性行已满时，原始额度仅容许查看多余键的首字节，长重名、短重名和未知键均整段未读。两种导出布局均经受限文本入口回读 1,024 个重名列，区分 NULL 与空串，核对第 1,000 列的命名标签。
- **数值边界**　8 个重名列保存 binary64 最小次正规数一半两侧、次正规数与正规数交界、最大有限值与溢出附近的十进制文本及带符号零。最长 27 字节，整行 190 字节。回读保留原文，记录额度减少 1 字节时均只交付或写出前一行。
- **输出中断**　两种布局在写入块剩余 0 至 7 字节时分别写入 U+009F、表情、CR 和单引号，检查字符引用完整及回读。交替模拟 `Interrupted` 与最多 17 字节短写，合计 12 个位置返回零字节。均得到 `WriteZero`，未额外取行，回读仅交付已闭合的行。

## 本工作树离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0。借用主线 Cargo 缓存，在本工作树的 `target` 内构建。恢复期间一次只读挂载导致 Cargo 无法打开构建锁，以下统计仅使用恢复写入权限后完整返回的结果。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening7 -- --nocapture
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening7 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- 首批新增 5 项在旧实现上均失败，涉及 3 项读取调用次数、1 项写入调用次数和 1 项多余属性的停读位置。修改后原 XML 93 项与新增 12 项分别定向运行，均通过。
- `db-io` 整包 **555 项通过，0 失败，0 忽略，0 过滤**。单元 20 项、集成 524 项、文档 11 项。
- 集成分项为 CSV 87、文本输入 20、JSON 94、SQL 44、流式 10、结构 39、xlsx 125、XML 105。XML 合计 `18 + 21 + 11 + 10 + 10 + 11 + 12 + 12 = 105`，已计入整包。
- 离线开发构建、库及新增集成测试目标的 `-D warnings` 编译、无依赖文档的警告检查均通过。当前工具链未安装 rustfmt，未执行自动格式检查。

仅使用内存合成数据，未安装系统包，未运行全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、UI 和 IPC 均未验收。

本地提交流程在 `git add` 阶段因 Git 工作树元数据只读而无法创建 `index.lock`。未重试，未生成提交，未推送。待提交文件为 `crates/db-io/src/xml.rs`、`crates/db-io/tests/xml_hardening7.rs` 和本说明。原有的 `node_modules` 软链不在提交范围。
