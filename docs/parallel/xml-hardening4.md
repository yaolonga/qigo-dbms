# 第三十六轮 · db-io XML 导入导出第四轮加固

分支 `parallel/xml-hardening4`，基线 `2a013ef`。接续[第一轮限额](xml-hardening.md)、[第二轮引用与截断](xml-hardening2.md)和[第三轮编码与转义](xml-hardening3.md)，修改 [XML 策略](../../crates/db-io/src/xml.rs)，新增 [10 项集成测试](../../crates/db-io/tests/xml_hardening4.rs)。默认按位置导出，命名导出和 XML 导入仍需单独注册。公开接口、默认限额和导出字节格式不变。

## 四处修正

改动前原有 XML 集成测试 **60 项通过**。首批 5 项新增测试在旧实现上全部失败，其中 2 项复现了首次 EOF 后再次读取的问题。

| 边界 | 修正与验证 |
| --- | --- |
| 完整文档与截断文档 | 空白和 ASCII 扫描与逐字节解析共用首次 EOF 状态。模拟读到 EOF 后再读就报错的输入，完整根元素可正常结束，声明、属性、表头、CDATA 或标签截断仍报 `InvalidData`，消息含 `unexpected end of XML`。首次 EOF 前发生的底层读取错误继续透传。 |
| 重复属性 | 声明中的 `version`、`encoding`、`standalone` 重复时，读完重复名称即报 `duplicate XML attribute`，赋值部分留在输入中。已有三个声明属性时仍在第四个名称前停止。重复的 `format` 和 `null` 也在第二个名称前停止，后面含 65,536 个前导零的引用未读。 |
| 原始 CR 超限 | 原始 CR 在文本和 CDATA 中变为 LF，在属性中变为空格，都占 1 个解码字节。先检查额度，放得下才查看是否跟随 LF。单值、记录或 NULL 已不允许正文时，CR 后的 LF 未消费，下一次读取故障也不会覆盖当前错误。字符引用保留其原值。 |
| 单值与记录同时超限 | 两个方向都报告剩余额度较少的一项，持平时报告单值。以单值 3 字节、整行 4 字节为例，首列已用 2 字节，第二列的 4 字节文本会先耗尽记录额度。无论第二列为 ASCII 还是单个四字节字符，错误一致。导入不交付坏行，导出保留至上一行末。 |

## 交叉边界

- **实体、字符引用与长 CDATA**　第二个列名由 `&amp;`、CDATA 中的 65,536 个右方括号和 CRLF、末尾的 `🙂` 组成。末字使用原文、十进制或十六进制引用，解码后均占 4 字节。单名 **65,542 字节**、表头 **65,544 字节** 恰好通过。缩小限额后，读取止于末字或引用分号，结束标签未读。两种布局导出超限表头均写出 0 字节且不取行。
- **换行和非法 UTF-8**　对属性、正文和 CDATA 的三份混合换行样本检查全部 **167 个分块位置**。另在 CR、CRLF 或 CDATA 中待定的两个右方括号之后，插入被 CR、右方括号或 `&` 打断的多字节序列。普通导入消费确认非法的字节，受限文本入口保留该字节。两者均只交付前一条完整记录。
- **控制字符与截断输出**　把 CR、DEL、U+0085、U+009F、`&` 与多字节字符放在表头和第二行。两种布局各有两处 35 字节的转义结果，共测试 **140 个写入截断位置**。每次均报 `WriteZero`，已写内容与完整输出的同长前缀一致。回读残片只交付已闭合的行，完整输出可经 `import_text_with_limits` 往返。

## 离线验证 · 2026-12-30

Rust 与 Cargo 1.101.0，使用项目已有离线缓存，构建产物位于当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening4
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening4 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- `db-io` 整包 **412 项通过，0 失败，0 忽略**。单元 20、CSV 58、文本输入 20、JSON 61、SQL 44、流式 10、结构 39、xlsx 79、XML 70、文档 11。
- XML 集成 **70 项通过**，包括原有 18 + 21 + 11 + 10 项和本轮新增 10 项。单独运行的新增测试已包含在整包数字内。
- 离线开发构建、库和新增测试的 `-D warnings` 编译、无依赖文档构建均通过。工具链缺少 rustfmt，未执行自动格式检查。

仅使用内存合成数据。未安装系统包，未运行全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、UI 和 IPC 均未验收。
