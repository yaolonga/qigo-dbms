# 第三十七轮 · MCP 工具名称与审计加固（四）

分支 `parallel/mcp-tools-hardening4`，基线 `e75a813`。接续[工具参数与审计错误处理](mcp-tools-hardening.md)和[第三轮名称与授权边界](mcp-tools-hardening3.md)。本轮修改[工具层](../../crates/db-mcp/src/tools.rs)，新增[10 项集成测试](../../crates/db-mcp/tests/tools_hardening4.rs)。四个工具、授权顺序、只读策略、拒绝码和审计字段保持原样。

## 名称与审计

- **名称判空**　第三轮只覆盖 17 个字符，仍允许仅含软连字符、变体选择符或补充平面标签字符的名称。现在与 [db-core 方言层](dialect-hardening3.md)一致，仅由空白和 Unicode 16.0 的 `Default_Ignorable_Code_Point` 组成的名称视为空名。连接 ID、表名和非空模式名共用该规则，`tools/list` 的 5 处参数说明已同步。与可见字符混用时全部保留并计长，超过 128 个 Unicode 标量值仍优先报 `too_long`。
- **拒绝位置**　`Server::grant` 拒绝上述空名 ID。工具参数查授权前返回 `-32602`，审计只记 `invalid_value` 和固定字段名，连接 ID 与权限均为 `null`。PostgreSQL 的空串模式名仍在授权后记 `missing`。RPC 方法名共用判空检查，空名返回 `-32600`，不写工具审计。工具名和参数键仍按 JSON 解码后的原文精确匹配。SQL 文本沿用独立规则。
- **审计原文**　已授权 ID 中的默认可忽略字符写成 JSON 的 `\uXXXX` 转义，补充平面字符写为两个代理项。这样可在原始日志中区分只差变体选择符的 ID，方向控制符也不会改变相邻字段的显示顺序。JSON 解码后的 ID、授权匹配和客户端响应保留原文。宿主仍需提供非敏感 ID 和显示名，审计转义不隐藏已授权 ID。

## 新增交叉验证

| 场景 | 实测结果 |
| --- | --- |
| 工具名与参数键 | 转义的合法名称可分派。给工具名添加补充平面变体选择符后记 `unknown_tool`。给 8 个外层或参数键添加 U+034F，分别替换原键和与原键并存，均在授权前拒绝，未执行。 |
| 连接 ID、表名和模式名 | 核对新增范围的端点与混合空白。前 127 个标量都是变体选择符时，第 128 个可见字符可使名称有效。128 个全为默认可忽略字符时拒绝，再加一个可见字符仍判超长。 |
| 白名单与只读 | 相同字加不同选择符，分别授予只读、读写或不授权。相同 UPDATE 只对读写 ID 执行一次。另在非法请求期间短暂加入 ID 相同、TLS 不同的快照，仅该 ID 撤权。目录恢复后，三个执行型工具仍拒绝访问。重新授予默认权限后可查询，写入被拒绝。 |
| 审计字段 | 核对授权后缺模式名、只读拒绝、执行前和成功记录。含引号、字面反斜杠、方向控制符及变体选择符的 ID 可逐字回读。请求 ID、伪造审计字段的 `_meta`、SQL、表名、用户名及成功结果中的标记均未进入审计。 |
| 审计中断 | 写入端每次只接收 1 字节，在执行前审计的两个代理项之间持续报错。宿主只收到 `BrokenPipe` 和固定的 `MCP audit write failed`，没有响应或执行，缓冲区留下不完整的末行。 |

## 单并发离线验证

Rust 和 Cargo 均为 1.101.0。借用主线依赖缓存，构建产物及临时文件位于本工作树。补齐判空规则后，首批 3 项中名称拒绝测试通过，工具发现说明和审计原文测试失败。更新说明和 JSON 转义后 3 项均通过。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --test tools_hardening4 --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening4 --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
```

| 检查 | 实测结果 |
| --- | --- |
| 定向与构建 | 新增 10 项通过，0 失败，0 忽略。包构建及库、新测试目标的 `-D warnings` 编译通过。 |
| `db-mcp` 整包 | **167 项通过，0 失败，0 忽略，0 过滤**。库单元 36、分帧 10 + 7 + 6、RPC 13、SQL 11 + 14 + 11 + 13、stdio 1、工具 14 + 10 + 11 + 10。二进制单元和文档测试各 0 项。已包含本轮 10 项。 |
| Unicode 属性，另计 | Node.js 22.14.0 逐一对比源码中的 17 段码位与 Unicode 16.0 属性。1,112,064 个 Unicode 标量值中命中 4,174 个，差异 0。 |
| 独立进程，另计 | 空环境启动 `target/debug/db-mcp`，逐个检查上述 4,174 个字符在方法名、连接 ID、表名、模式名及含可见文字的未授权 ID 中的行为。含握手、发现、空连接列表及后续 ping，共输入 20,875 帧，收到 20,874 条响应、16,697 条审计，退出码 0。两个输出流均无假数据标记。 |

仅用内存假执行器和无连接、无授权的独立程序。假连接串和假密码均分段拼接。当前工具链缺少 rustfmt，未执行自动格式检查。未运行浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库及真实驱动均未验收。
