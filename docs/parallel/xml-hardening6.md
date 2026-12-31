# 第四十二轮 · db-io XML 导入导出第六轮加固

分支 `parallel/xml-hardening6`，基线 `80a5433`。接续[第五轮](xml-hardening5.md)的标记、行宽和分块写入检查。本轮修改 [XML 策略](../../crates/db-io/src/xml.rs)，新增 [12 项集成测试](../../crates/db-io/tests/xml_hardening6.rs)。注册方式、公开接口、默认限额和合法输入的导出格式不变。默认按位置导出，命名导出和 XML 导入仍须分别注册。

## 导入时的分块读取

空白、注释中的普通 ASCII 和字符引用的前导零可按缓冲区跳过。推断列名先校验首字符，再成段读取合法的 ASCII 后续字符。已知标签按字节分块比对，若有差异，保留首个不匹配的字节。属性、正文和 CDATA 各自只在需要解析的定界符、换行或特殊字符前结束普通文本扫描。所有路径共用原始字节限额和首次 EOF。

使用 4,096 字节内存缓冲，统计策略调用 `BufRead::fill_buf` 的次数。以下结果仅衡量接口调用次数，不能推算耗时或系统调用次数。

| 合成输入 | 修改前 | 修改后 |
| --- | ---: | ---: |
| BOM、两段各 32,768 字节的空白和含中文的注释，无根元素 | 106,514 | 46 |
| 5 个各有 32,768 个前导零的字符引用，分布在 NULL 标记和正文中 | 327,844 | 193 |
| 无表头，两行各含两个同名子元素，每个名称 32,770 字节 | 196,738 | 182 |

## 边界核对

- **空输入**　零字节和单独的完整 BOM 均报告 `unexpected end of XML before root`，只读到 BOM 前 1 或 2 字节仍报告标记截断。全量读取和限行零一致。无根长前言后加上 `<rows/>` 可在零列、零文本额度下得到空表。原始额度只够前言时，整个根元素未读。
- **截断与超限**　两个相同的 20 字节列名含组合字符和 U+EFFFF。首行闭合后，逐一检查第二行及前导注释的 168 个截断位置。真实 EOF 报 `InvalidData`，原始额度耗尽时保留精确后缀，读取器的 `UnexpectedEof` 原样传递，均只交付首行。另把长命名标签末字从“名”换成“同”，起始和结束标签都停在这两个字的第三个 UTF-8 字节。
- **Unicode 与控制字符**　十进制和十六进制补零引用还原 DEL、U+0085、U+10FFFF，合计 7 字节，另一个同名列为 NULL。零、代理码点和 U+FFFE 在分号处拒绝，超过 U+10FFFF 时在首个越界数字处停止。长注释或 CDATA 中的禁用字符及正文中的裸 `]]>` 均在下一次读取故障之前报错。
- **超长字段**　单双引号属性、正文和 CDATA 各重复 8,192 组标点，验证各自允许的引号、尖括号、方括号和 `&`。单值额度减少 1 字节时，属性闭引号、结束标签或 CDATA 结束定界符均未读。
- **导出错误顺序**　按列预检，前两列已有错误时，第三列超宽不会将其掩盖。单值或记录超限时，只检查到首个放不下的完整字符。若该字符本身被 XML 禁用，和导入字面量一样先报字符错误。若更早已超限，则后面的非法字符不改变错误。两种布局均不写错误表头或错误行，保留已写的完整行。
- **重名列与数值**　6 个同名子元素各用字符引用和 CDATA 拼出数字文本。覆盖有符号 128 位上下界及两端外侧相邻值、无符号 128 位最大值和带 65,537 位小数的 `+000.…e-000324`。末值 65,550 字节、整行 65,747 字节。两种布局均能按原文经受限文本入口回读，单值或记录额度减少 1 字节时在写行前失败。

## 本工作树离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0。借用主线离线缓存，编译产物写入当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo" CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening6 -- --nocapture
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening6 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- 首批新增 6 项在旧实现均失败。修改后原有 XML 81 项与本轮 12 项分别定向运行，全部通过。
- `db-io` 整包 **509 项通过，0 失败，0 忽略**，其中单元 20、集成 478、文档 11。
- 集成分项为 CSV 78、文本输入 20、JSON 84、SQL 44、流式 10、结构 39、xlsx 110、XML 93。XML 合计 `18 + 21 + 11 + 10 + 10 + 11 + 12 = 93`，已计入整包。
- 离线开发构建、库和新增测试目标的 `-D warnings` 编译、无依赖文档的警告检查均通过。当前工具链未安装 rustfmt，未执行自动格式检查。

仅使用内存合成数据，未安装系统包，未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、UI 和 IPC 均未验收。
