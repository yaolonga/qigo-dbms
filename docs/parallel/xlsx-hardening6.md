# 第四十二轮 · db-io XLSX 导入导出第六轮加固

分支 `parallel/xlsx-hardening6`，基线 `80a5433`。对照[第五轮记录](xlsx-hardening5.md)和既有 110 项 XLSX 集成测试，本轮修改 [Xlsx 策略](../../crates/db-io/src/xlsx.rs)，新增[集成测试](../../crates/db-io/tests/xlsx_hardening6.rs)和本页。沿用标准库、现有接口和注册表的默认双向策略。仍限所有条目均为 stored 的单卷 ZIP32，固定读取 `xl/worksheets/sheet1.xml`。

## 新增边界

| 场景 | 行为与实测 |
| --- | --- |
| 空输入与分块探测 | 首次探测、跨缓冲区读取 `PK` 和 64 MiB 边界探测均重试 `Interrupted`。空输入和只有 `P` 或 `PK` 的截断输入仍报 `InvalidData`，底层的 `UnexpectedEof` 原样返回。 |
| 非 ZIP 与超限 | 首次就能排除 ZIP 时不消费输入。首块只有 `P` 时只消费该字节，再遇到非 `K` 字节即报 `Unsupported`，不读走不匹配的字节。首字节计入归档上限。分块输入达 64 MiB 后再多 1 字节，探测中断后重试，报超限且该字节仍可读。 |
| 数值和布尔缓存 | 逐个 XML 解码片段检查 `n`、省略类型和 `b` 的缓存。已确定非法的前缀先于后续未知实体或截断的 CDATA 报错。遇到 `</v>` 即检查完整性，残缺指数和布尔值不会被损坏的扩展遮盖。保留原文和原有导出精度规则。 |
| 空值、Unicode 与控制字符 | 8 个合法值共 44 个切分位置保留原文、TAB、字符引用的 CR 和规范化后的 LF。另验 4 个值共 28 个前缀，空 CDATA、注释和处理指令不能补全残缺值。零长度缓存为 NULL，只有 XML 空白的缓存无效。全角数字、Unicode 负号、U+0085 和 U+00A0 不能替代数字语法或 XML 空白。 |
| 行号和重复列 | 显式行号、从单元格推得的行号及末行之后的隐式行在确定越界或倒退时立即拒绝。乱序的 XFC、XFD 两列解码为同名表头 `🙂`，按位置分别保留 `false` 和 `-.5`。后续行用字符引用或隐式列重复占用 XFD 时，在解析重复格的类型之前报错。全读只交付先前完整行，`Some(1)` 可提前停止。 |
| 超长字段与分块写入 | 分段的指数和布尔值连同填充、换行恰好 32,767 个 UTF-16 代码单元可读，再加 TAB 或表情即拒绝。两个等长重名中文表头、补充平面字符和带 32,760 个指数前导零的负数均回读一致。写入在第二条数据行起点之后 8,191、8,192、8,193 和 100,000 字节处中断时，只留下对应前缀，不取下一行，也不能用 `finish` 补成文件。 |

工作表 XML 用 8,192 字节缓冲区合并小片段、分块写长字段，每个表头和数据行结束前清空缓冲区。按实际写出的字节更新 CRC32 和偏移量。调用方仍负责刷新外层写入器和清理失败文件。

首批 8 项新测试在旧实现上全部失败。密集转义样本含两个重名表头和 4,681 个字面量 `_x0001_`，内存写入器的 `Write::write` 调用从 **74,928 次降至 69 次**。长中文样本原先单次写入请求为 **98,301 字节**，本轮两个样本单次请求均不超过 **8,192 字节**。这些数字只反映测试写入器收到的请求，无法据此推断系统调用次数或用时。

## 本地验证 · 2026-12-30

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true RUST_TEST_THREADS=1
mkdir -p "$TMPDIR"
cargo test -p db-io --offline --locked --test xlsx_hardening6 -- --nocapture
cargo test -p db-io --offline --locked
cargo build -p db-io --offline --locked
cargo rustc -p db-io --lib --offline --locked -- -D warnings
cargo rustc -p db-io --test xlsx_hardening6 --offline --locked -- -D warnings
```

| db-io 整包离线测试 | 通过数 |
| --- | ---: |
| 单元 / 文档 | 20 / 11 |
| CSV / 文本输入 / JSON / SQL | 78 / 20 / 84 / 44 |
| 流式 / 结构 / XML | 10 / 39 / 81 |
| XLSX 原始 / 第一轮 / 第二轮 / 第三轮 / 第四轮 / 第五轮 / 本轮 | 23 / 18 / 18 / 20 / 16 / 15 / 15 |
| **合计** | **512** |

整包实跑 **33 组，512 项通过，0 失败，0 忽略**，含 20 项单元、481 项集成和 11 项文档测试。XLSX 七组共 **125 项**，已包含本轮单独运行通过的 **15 项**。离线开发构建通过，库和新增集成测试目标均通过 `-D warnings` 编译。当前工具链缺少 rustfmt，未做自动格式检查。

全程使用内存合成数据和项目离线缓存。未跑全量浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库、Excel 和 LibreOffice 均未验收。
