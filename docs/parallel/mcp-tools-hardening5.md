# 第四十轮 · MCP 工具层加固（五）

分支 `parallel/mcp-tools-hardening5`，基线 `b1ee31c`。接续[第四轮](mcp-tools-hardening4.md)，仅修改[工具层](../../crates/db-mcp/src/tools.rs)，新增 [10 项集成测试](../../crates/db-mcp/tests/tools_hardening5.rs)和本文。四个工具、参数键、授权顺序和 SQL 策略不变。

## 新增边界

- **名称判空**　第四轮覆盖 Unicode 16.0 的默认可忽略字符。本轮与[方言层第四轮](dialect-hardening4.md)对齐，补入该集合以外的 32 个格式字符（General_Category=Format）。仅由这两类字符和空白构成的连接 ID、表名或非空模式名无效。授权入口共用此规则。含可见文字时保留原文，格式字符仍计入 128 个 Unicode 标量值的上限。工具发现中 5 处说明已同步。
- **审计原文**　保留的授权 ID 中，这 32 个字符也写成 JSON 的 `\uXXXX` 转义，补充平面字符使用一对代理项。解码后可区分真实字符和字面反斜杠序列。

## 误贴凭据时的审计

第四轮仍会将宿主误批为 ID 的带口令连接串写进审计。现在精确匹配白名单后、首次审计前检查 ID。符合以下任一条件时，审计中的 `connection_id` 置为 `null`，保留已批准的 `access`、工具名和结果分类。授权前拒绝仍将 ID 和权限同时置空。

1. 最后一个 `@` 之前有 `:`，覆盖带协议和省略协议的账号口令形式。
2. 含独立赋值键 `password`、`passwd`、`pwd`、`pgpassword`、`mysql_pwd` 或 `password1` 至 `password3`。检查副本忽略上述格式字符和默认可忽略字符，不区分 ASCII 大小写。取等号前跳过空白后的完整键，字母、数字和下划线属于键名。

**限制**　规则只影响审计，可能隐藏形似凭据的合法 ID，也无法识别任意编码或自定义密钥。白名单、执行器和 `list_connections` 仍使用原 ID。宿主必须继续提供非敏感 ID 和显示名。

## 假数据交叉验证

| 项目 | 观察结果 |
| --- | --- |
| 方法、工具与键名 | 纯格式字符方法名返回 `-32600`，混入格式字符的未知方法返回 `-32601`，均无工具审计。四个工具名中插入格式字符后记 `unknown_tool`。8 个外层或参数键分别插入格式字符、追加 NUL 和标记，与合法键并存时均记 `unexpected`，无执行、无多余键值回显。 |
| 名称边界 | 逐一核对 32 个字符在授权、连接 ID、表名和模式名中的判空。128 个格式字符记 `invalid_value`，129 个优先记 `too_long`。127 个格式字符与一个可见字符组成的 ID、表名和模式名按原文交付。 |
| 白名单和只读 | U+13430、其字面转义文本和去掉该字符的三个 ID 分别只读、读写、未授权。同一条 INSERT 仅执行一次。撤销读写授权后只读授权仍在。目录在未知工具调用时暂时不可用，两项授权均撤销，目录恢复后列表仍空。重新授予默认权限后可读，写入仍拒绝。 |
| 审计脱敏 | 10 组拼接的假 ID 覆盖模式名缺失、只读拒绝、执行前和成功审计，均未写入假口令。另核对 6 组普通 ID 原样保留。逐条解析审计行，核对完整字段及时间戳类型。 |

## 单并发离线验证

Rust 与 Cargo 均为 1.101.0。修改前第四轮 10 项通过。新增的判空、发现说明和审计转义 3 项在旧实现上均失败，修改后通过。误批连接串的测试也先复现了审计含假标记，加入脱敏处理后通过。

```bash
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening5 --offline --locked -- -D warnings
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --test tools_hardening5 --offline --locked
cargo test -p db-mcp --offline --locked
```

| 检查 | 结果 |
| --- | --- |
| 构建与定向测试 | 库和新增测试目标均通过 `-D warnings` 编译，包构建通过。新增 10 项通过，已计入整包。 |
| `db-mcp` 整包 | **199 项通过，0 失败，0 忽略，0 过滤**。库单元 37、分帧 29、RPC 13、SQL 64、stdio 1、工具 55。二进制单元与文档测试各 0 项。 |
| Unicode 比对，另计 | Node.js 22.14.0 按 Unicode 16.0 两项属性的并集核对源码中 25 段码位。1,112,064 个标量值中命中 4,206 个，差异 0。 |
| 独立进程，另计 | 空环境启动无授权的 `target/debug/db-mcp`。用 JSON 转义逐个检查 32 个新增字符在方法、工具、参数键、三个名称字段和含可见字符的未授权 ID 中的表现。含握手、发现和末尾 ping，共 228 帧、227 条响应、192 条审计，两个输出流均无假标记，退出码 0。 |

仅使用内存假执行器和无连接的独立程序。假连接串与假密码均分段拼接。工具链未安装 rustfmt，未做自动格式检查。未跑浏览器回归。原生桌面、Windows 真机、真实主机、真实数据库与真实驱动均未验收。

**本地提交**　仅指定上述三个文件，排除 `node_modules` 软链。中断前沙箱内 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128。恢复后核对工作树，按指定身份执行一次 `git commit --only`，因新增测试和本文未能加入索引，路径匹配失败，退出码 1。三个文件均保留在工作树，未重试提交、未推送。
