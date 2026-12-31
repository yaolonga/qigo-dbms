# 第三十轮 · db-io XML 导入导出第二轮加固

分支 `parallel/xml-hardening2`，基线 `7bd37e9`。核对了[原格式说明](xml-io.md)、[第一轮加固说明](xml-hardening.md)及原有 39 项 XML 集成测试。[解析器](../../crates/db-io/src/xml.rs)沿用 UTF-8 XML 1.0、显式注册导入、两种导出布局和原有限额。本轮补强拒绝非法引用和识别截断的时机，新增 [11 项集成测试](../../crates/db-io/tests/xml_hardening2.rs)。导出格式和公开接口不变。

## 新增覆盖

| 边界 | 处理与实测 |
| --- | --- |
| 外部实体与多层实体 | 原有解析器已拒绝 DTD。用虚构 URN 的外部实体和三层小型嵌套引用模拟 XXE、十亿笑声类输入。确认识别到 `<!D` 时仅消费 `<!`，声明名称和内容均未消费。无需生成大规模展开结果。行上限到达后保留未读声明，完整检查须传 `None`。 |
| 引用停读 | 按前缀匹配五种预定义实体。十进制、十六进制引用一旦超过 U+10FFFF 即拒绝。对仍可能补成合法字符的前缀，读到分号再检查 XML 字符范围。注入下一次读取故障，确认已可判错时返回 `InvalidData`。 |
| CDATA 与转义 | 命名表头中的冒号按数据保留。相邻 CDATA 可拼出字面 `]]>`。看似非法引用的普通字符串经两种布局导出、回读仍为原文。CDATA 后或 `format`、`null` 中真正的非法字符引用均被拒绝。 |
| 属性与子元素同名 | 首行和后续行均禁止混用，包括中文列名和 `null`。在子元素的 `<` 处停止，不读取子元素名、不交付冲突行。注释及转义文本中的同名字样保留原有语义。 |
| 命名空间 | 动态名称遇到冒号直接报错。检查默认及带前缀的声明、限定名、结束标签和 `xml:space` 等，拒绝命名空间属性时不读取其值。`xmlns_note` 等普通列名仍可用。 |
| 空元素 | 两种布局中，自闭合、成对空标签和仅含注释的空列名均按位置保留。空单元格和显式 `null='false'` 为空串，`null='true'` 可带空 CDATA，回读为 NULL。 |
| 截断与读取失败 | 必需字节缺失时报 `InvalidData`，消息含 `unexpected end of XML`。尚可继续解析时，底层读取器抛出的 `UnexpectedEof` 和原始消息照常传回。只交付已闭合的行，不回滚先前回调。 |

## 离线验证 · 2026-12-30

Rust 和 Cargo 1.101.0，使用项目共享离线缓存，产物位于当前工作树的 `target`。

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_NET_OFFLINE=true RAYON_NUM_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xml_hardening2
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xml_hardening2 --offline --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p db-io --no-deps --offline --locked
```

- 改动前原 XML 集成 **39 项通过**。首批新增 5 项在旧实现上 2 项通过、3 项失败，复现了未知实体和越界编号继续读取、截断错误提示不一致。
- 改动后 `db-io` 整包 **311 项通过，0 失败，0 忽略**。单元 20、CSV 35、文本输入 20、JSON 42、SQL 44、流式 10、结构 39、xlsx 41、XML 50、文档 10。XML 含原有 18 + 21 项和本轮 11 项。
- 开发构建、库与新增测试的 `-D warnings` 编译、无依赖文档构建均通过。

逐字节截断测试用单字节缓冲读取以下 3 份合成文档。另从标准输入编译独立校验程序，使用本机 Expat 2.6.1 核对相同样本。两边都接受 3 份完整文档、拒绝全部 **423 个不完整前缀**，每个截断点的完整行数一致。独立核对不计入 Cargo 项数。

| 样本 | 总字节 | 第一行闭合时已读字节 | 第二行闭合时已读字节 |
| --- | ---: | ---: | ---: |
| 无表头属性，含 BOM、声明和字符引用 | 131 | 71 | 124 |
| 无表头子元素，含多字节字符和分段 CDATA | 124 | 41 | 117 |
| 命名布局，含 CDATA 表头和预定义实体 | 168 | 112 | 153 |

仅用假数据。工具链未安装 rustfmt，未运行自动格式检查。未安装系统包，未跑全量浏览器回归。原生桌面、真实主机、真实数据库、UI 和 IPC 均未验收。
