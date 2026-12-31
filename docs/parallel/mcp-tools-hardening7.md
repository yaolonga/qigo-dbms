# 第四十六轮 · MCP 工具层加固（七）

分支 `parallel/mcp-tools-hardening7`，基线 `bdd7700`。接续[第六轮](mcp-tools-hardening6.md)。仅修改[工具层](../../crates/db-mcp/src/tools.rs)，新增[六项集成测试](../../crates/db-mcp/tests/tools_hardening7.rs)和本文。四个工具的参数、名称上限、授权顺序和 SQL 策略保持不变。

## 审计中的连接 ID

白名单精确匹配后、首次审计前，检查 ID 原文和还原一层 `%HH` 的副本。十六进制大小写均可，无效转义不妨碍后续检查。只在原文含百分号且尚未命中时生成副本。检查范围受原 ID 的 128 个 Unicode 标量上限约束。

- 在第六轮 11 个口令键基础上补入 `oauth_client_secret`，不区分 ASCII 大小写。等号前接受原有独立键和成对单引号、双引号包裹的键。冒号前要求键带成对引号，保留普通分组名。继续识别最后一个 `@` 前含冒号的用户信息。
- 命中时只将审计的 `connection_id` 置为 `null`，保留已批准的 `access` 和结果。授权前拒绝仍将两项置空。工具分派、参数键、名称计长、白名单、执行器和 `list_connections` 均使用原文。
- 可能隐藏形似凭据的合法 ID。检查不递归解码，不能识别任意编码或自定义键。宿主仍须提供非敏感 ID 和显示名。

## 假数据边界

| 检查 | 结果 |
| --- | --- |
| 工具名和参数键 | 四个工具名中的下划线改为百分号拼写，均记 `unknown_tool`。八个键各测替换原键、与原键并存两种情况，均返回 `-32602`，审计只记固定分类和已知字段，执行器零调用。 |
| 连接 ID、表名和模式名 | 125 个可见标量加三个字面字符 `%00`、`%0a` 或 `%0D` 恰好到限，原文交付。再追加一个字符时均记 `too_long`，超长 ID 也不能获批。 |
| 白名单和只读 | 仅分隔符为 `=`、`%3d`、`%3D` 的三个 ID 分别只读、读写、未授权。元数据不能借用权限。写入只执行一次，降回默认权限后拒写，读取成功。三者均不在审计中显示原 ID。 |
| 审计隐藏和保留 | 12 个键各测两种引号和两种分隔符，共 48 组。另测独立 OAuth 键和 6 组编码组合，覆盖无效转义、异常字节和不可见字符。每组核对只读拒绝、执行前、执行失败的完整审计字段和时间戳类型。9 个普通 ID 仍保留原文。 |

## 单并发离线验证

```sh
export CARGO_HOME=/home/hatch/workspace/qigo-dbms/.local/cargo
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-mcp --test tools_hardening6 --offline --locked
cargo test -p db-mcp --test tools_hardening7 --offline --locked
cargo build -p db-mcp --offline --locked
cargo test -p db-mcp --offline --locked
cargo rustc -p db-mcp --lib --offline --locked -- -D warnings
cargo rustc -p db-mcp --test tools_hardening7 --offline --locked -- -D warnings
```

旧实现上第六轮 8 项通过。新增 6 项中 3 项通过、3 项失败，失败均因假标记进入审计。修复后新增 6 项全部通过。

| 检查 | 实际结果 |
| --- | --- |
| 构建 | 包构建通过。库和新增测试目标均通过 `-D warnings` 编译。 |
| `db-mcp` 整包 | **255 项通过，0 失败，0 忽略，0 过滤**。库单元 39、分帧 40、RPC 13、SQL 93、stdio 1、工具 69（含新增 6 项）。二进制单元和文档测试各 0 项。首次汇总取列有误，已重跑整包并按 Cargo 的 25 行原始结果核对。 |
| 独立进程，另计 | Node.js 22.14.0 以空环境启动无授权的 `target/debug/db-mcp`。JSON 用 Unicode 转义传递百分号，检查工具名、参数键、三个名称字段及未授权写入。含握手及末尾 ping，共 48 帧、47 条响应、45 条审计。两条输出流均未出现假标记，退出码 0。 |

仅使用内存假执行器和无连接的独立进程，假口令与赋值串均分段拼接。工具链缺少 rustfmt，未做自动格式检查。未安装系统包，未运行浏览器回归。原生桌面、真实主机、真实数据库和真实驱动均未验收。

**本地提交**　恢复工作树写权限后，三个文件均已落盘。仅指定这三条路径，排除 `node_modules` 软链。Git 元数据仍为只读，`git add` 无法创建 `index.lock`，退出码 128。按指定身份执行一次 `git commit --only`，因两个新文件未入索引而匹配失败，退出码 1。改动保留在工作树，未重试、未推送。
