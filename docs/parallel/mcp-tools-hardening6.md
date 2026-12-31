# 第四十三轮 · MCP 工具层加固（六）

分支 `parallel/mcp-tools-hardening6`，基线 `3b3f93f`。接续[第五轮](mcp-tools-hardening5.md)，改动限于[工具层](../../crates/db-mcp/src/tools.rs)、[8 项集成测试](../../crates/db-mcp/tests/tools_hardening6.rs)和本文。四个工具、参数定义、名称上限、授权顺序和 SQL 策略保持不变。

## 审计中的连接 ID

- **补齐口令键**　对齐 [PostgreSQL](postgres-hardening5.md) 和 [MySQL](mysql-hardening5.md) 驱动的误贴检查。沿用第五轮的 8 个键，新增 `sslpassword`、`MYSQL_PASSWORD` 和 `MYSQL_ROOT_PASSWORD`，不区分 ASCII 大小写。只检查已经授权的 ID，不读取环境变量。
- **保留键的边界**　第五轮先删除默认可忽略字符和格式字符，可能把前一段文字和口令键拼成普通单词。现在从每个等号往前检查，跳过键尾空白和不可见字符。默认可忽略字符和格式字符既能分隔前一个单词，也能出现在同一个键内。普通空格不会把两个词拼成键。紧邻键首的普通字母、数字或下划线仍算键的一部分。匹配时无需复制 ID。
- **区分空格**　对保留的 ID，原始审计把 16 个非 ASCII 的 Unicode 空格分隔符（`Zs`）也写成 JSON 的 `\uXXXX`。普通空格保持原样。解析后能还原已授权的 ID，区分真实空格和字面反斜杠序列。

命中隐藏规则时，审计中的 `connection_id` 为 `null`，已批准的 `access` 和结果分类保留。授权前拒绝时两项均为 `null`。隐藏规则可能误判合法名称，也不能识别所有自定义键和编码。**白名单、执行器和 `list_connections` 仍使用原 ID**，宿主必须提供非敏感 ID 和显示名。

## 新增边界与结果

| 检查 | 假数据验证结果 |
| --- | --- |
| 工具名与参数名 | 将四个工具名的字母换成 NFKC 归一化后相同的数学粗体字母，均返回 `-32602`，审计记 `unknown_tool`。8 个外层或参数键的同类变体不能补齐缺项，也不能覆盖原键的 `null`。共 15 组键名用例，按校验顺序记 `missing`、`unexpected` 或 `wrong_type`，无执行。 |
| 连接 ID、表名与模式名 | 16 种空格重复 8 次，128 个纯空格记 `invalid_value`，第 129 个空格使长度检查优先报 `too_long`。替换其中一个字符为可见文字时，执行器收到全部 128 个标量。去掉 ID 首尾空格后无授权。 |
| 白名单和只读 | 三个会被审计隐藏的 ID 共享前 127 个标量，末位分别为普通空格、不换行空格和窄不换行空格。清单只列出已批准的两个原 ID。相同 UPDATE 分别得到 `read_only`、执行成功、`unauthorized`。撤销写权限不影响另一 ID 的读取。重新按默认权限授权后仍拒写。总计只执行一次写入和一次读取。 |
| 脱敏和保留 | 11 个键各搭配 3 种不可见分隔符，键内另插格式字符，33 组只读拒绝均未写入假口令。另核对 3 个新增键在缺模式名、执行前和执行失败时的完整审计字段。8 组相近的普通名称保留原 ID。逐行核对时间戳类型和其余字段。 |

## 单并发离线验证

Rust 和 Cargo 均为 1.101.0。修改前第五轮 10 项通过。首批新增 4 项在旧实现上 1 项通过、3 项失败，复现了新增键漏判、不可见分隔符丢失和原始审计未转义非 ASCII 空格。修改后新增 8 项全部通过。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --test tools_hardening6 --offline --locked
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening6 --offline --locked -- -D warnings
```

| 检查 | 结果 |
| --- | --- |
| 构建 | 包构建通过，库和新增测试目标均通过 `-D warnings` 编译。 |
| `db-mcp` 整包 | **228 项通过，0 失败，0 忽略，0 过滤**。库单元 38、分帧 35、RPC 13、SQL 78、stdio 1、工具 63（含新增 8 项）。二进制单元和文档测试各 0 项。 |
| 独立进程，另计 | Node.js 22.14.0 按 Unicode 16.0 核对了 16 个非 ASCII 空格分隔符。空环境启动无授权的 `target/debug/db-mcp`，用 JSON 转义测试工具名、参数键和三个名称字段。含握手、清单及末尾 ping，共 136 帧、135 条响应、133 条审计，两个输出流均未出现假标记，退出码 0。 |

只用内存假执行器和无连接的独立程序，假口令及赋值串均分段拼接。工具链缺少 rustfmt，未做自动格式检查。未运行浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库及真实驱动均未验收。

**本地提交**　只指定上述三个文件，排除 `node_modules` 软链。沙箱中的 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128。按指定身份执行了一次 `git commit --only`，因新增测试和本文未能加入索引，路径匹配失败，退出码 1。三份改动均保留在工作树，未重试、未推送。
