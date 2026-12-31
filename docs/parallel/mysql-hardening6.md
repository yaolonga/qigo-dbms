# MySQL 驱动第六轮加固（第四十四轮）

从 `parallel/mysql-hardening6@8fb11b2` 接续[第五轮](mysql-hardening5.md)。本轮改动限于 [MySQL 驱动](../../crates/db-drivers/src/my.rs)、[离线集成测试](../../crates/db-drivers/tests/mysql_hardening6.rs)和本文。连接池、配置保存、SQL 方言和依赖保持原样。

## 建连与目录

- 用户名和实际选用的库名拦截以 `@` 结尾、带非空口令的用户信息。补查括号内的连接选项、引号成对的密码选项键和对象中的带引号密码键。冒号赋值要求键带引号，保留普通的分组名和租户后缀。键内仍忽略不可见字符，保留真实空格。只识别部分误贴形式，可能误拒相似的合法名称，不能识别任意编码或转义。
- 驱动构造连接选项前，密码沿用单字段 **8 MiB（8,388,608 字节）** 上限。先验长度再查 NUL，限内其余字符原样传递。这个本地限制不涵盖调用方和连接池在此之前创建的副本，也不代表服务器能接受同样长的密码。
- 库、表、列、索引及非 NULL 的索引列名含控制符、双向控制符、行段分隔符或 U+206A 至 U+206F 时，返回固定目录错误。仅含空白和指定不可见字符的名称同样报错。异常名称会使该次目录读取失败。可见名称内正常的组合字符、连接符和变体选择符保留。查询别名和单元格内容不套用目录名规则。

## 解码与错误提示

- 类型化 `YEAR` 接受整数 0 和 1901 至 2155，零年显示为 `0000`。未单独兼容旧版两位年份的类型化整数。文本协议保留原文。
- 类型化 `FLOAT` 接受单精度值，`DOUBLE` 接受单精度及双精度值。无符号列拒绝负数，保留负零。新旧 `DECIMAL` 和 `JSON` 只接受字节或 SQL NULL，避免将类型不符的数值转成显示文本。没有新增 JSON 语法检查或字符集转码。
- 第 1、1,001、1,002 行使用相同的类型检查。末列 JSON 另测恰好 8 MiB 的多字节尾部和第 1,000、1,001 行多 1 字节的值。单值上限不约束接收缓冲、整行及结果集总内存。
- 服务端错误码 1043、1071、1524、1819、1827、1873 分别提示握手失败、索引键过长、插件未加载、密码策略不满足、密码格式无效和认证失败。用拼接的假连接信息、控制字符和连接池断连提示填充 SQLSTATE 及服务端原文，核对截断后收到的错误只保留固定提示及数值错误码。

## 离线验证

集成测试经 `db_drivers::run` 检查用户名、配置库名、请求覆盖库名和密码，保留无效 DNS 标签作为后备校验。单元测试用内存中的列、值和错误。整包测试沿用临时 SQLite 文件。

```sh
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_TARGET_DIR="$PWD/target"
mkdir -p "$CARGO_TARGET_DIR"
export TMPDIR="$CARGO_TARGET_DIR"
cargo test -p db-drivers --offline --locked --test mysql_hardening6 --quiet
cargo test -p db-drivers --offline --locked --lib my:: --quiet
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
```

本轮新增 **12 项测试**，含 6 项单元和 6 项集成。加入用例后、修复前，MySQL 单元测试 49 项通过、5 项失败，新集成测试 1 项通过、5 项失败。修复后定向复跑分别为 **54 项、6 项全部通过**。单并发离线构建通过。下表只计最终整包测试，未重复计入定向复跑。

| 测试目标 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 库单元（含 MySQL 54 项） | 101 | 0 | 0 |
| mysql_hardening 至 mysql_hardening6（5、5、5、6、6、6 项） | 33 | 0 | 0 |
| postgres_hardening 至 postgres_hardening5（6、6、5、6、4 项） | 27 | 0 | 0 |
| sqlite 及 sqlite_hardening 至 sqlite_hardening5（13、11、7、16、17、16 项） | 80 | 0 | 0 |
| server（MySQL、PostgreSQL 外部实例各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **241** | **0** | **2** |

当前工具链未安装 `rustfmt`，未安装额外组件。未运行浏览器回归。原生桌面、Windows 真机、真实主机、TLS 协商及真实数据库（含 MySQL、OceanBase、TiDB）均未验收。

## 本地提交状态

仅对上述三个文件尝试了一次本地提交流程。沙箱内 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128，后续 `git commit` 未执行。三份改动保留在工作区，未重试、未推送，`node_modules` 软链未纳入。
