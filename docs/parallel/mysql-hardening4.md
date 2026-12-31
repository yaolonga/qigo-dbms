# MySQL 驱动第四轮加固（第三十八轮）

本轮在[第一轮](mysql-hardening.md)、[第二轮](mysql-hardening2.md)和[第三轮](mysql-hardening3.md)基础上修改 [MySQL 驱动](../../crates/db-drivers/src/my.rs)，新增[离线集成测试](../../crates/db-drivers/tests/mysql_hardening4.rs)。连接模型、配置保存、连接池、方言和依赖未改。

## 连接参数

- 主机原文和 IPv6 区域标识在 IDNA 转换前拒绝 Unicode 16.0 默认可忽略字符，覆盖变体选择符、标签字符和填充字符。ASCII 主机及含冒号的地址原文最多 254 字节。多字节域名在转换前最多 1,016 字节，转换后每段最多 63 字节，去掉末尾单个根点后最多 253 字节。全由十进制或十六进制段组成的地址只接受标准点分十进制 IPv4，防止溢出时退回域名处理。
- 用户名和最终选中的库名拦截无协议前缀的账号、口令及主机组合。误贴检查增加逗号分隔和 MySQL 多因素选项 `password1` 至 `password3`。独立选项忽略 ASCII 大小写，并额外检查去掉默认可忽略字符的副本。可见名称内的连接符、变体选择符和租户后缀仍原样传入驱动。形似凭据的合法名称可能被误拒，检查无法识别所有编码或任意格式的凭据。
- 连接数超限、主机未获准、密码过期、账号锁定、安全连接要求、非空字段、日期和 JSON 转换错误只返回固定提示和数值错误码。以拼接的假数据构造 SQLSTATE 和服务端消息，核对其内容不能进入错误提示或伪造连接池断连信号。

## 解码与长度

- 参照同仓 PostgreSQL 驱动，本轮为每个返回值、列别名、目录字段、拼接后的索引定义和更新绑定参数设置 **8 MiB（8,388,608 字节）** 本地上限。按实际字节计数，含 UTF-8 多字节字符和索引分隔符。恰好到限允许，多 1 字节报错，不截断。二进制和非法 UTF-8 值在生成摘要前检查，更新值和所有主键值在开启事务前检查。限内的 NUL、控制字符、空串和 NULL 仍分别保留。
- 前 1,000 行之后继续检查行宽、字段长度和类型化值，丢弃的行无需生成显示文本。类型化浮点数拒绝 NaN 和正负无穷，保留负零及有限极值。类型化时长的整天数和小时分量分开检查，小时分量为 0 至 23，总小时数最多 838。文本协议的数字和日期时间仍按原文显示。
- 类型关键字夹带默认可忽略字符，或类型标签含控制符、方向控制符或行段分隔符时，优先显示可用声明，其次显示基础类型，均不可用时显示只读 `TEXT`。异常类型信息不会开放编辑。枚举成员中正常的组合字符和变体选择符保持原样。
- 该上限未限制整行、整个结果集、SQL 文本、网络接收缓冲或构造参数前的内存分配。原生驱动接收字段后才能检查长度。未新增非 UTF-8 字符集转码，服务端自身限制可能更严格。

## 离线验证

仅用假数据。集成测试为每次 `run` 保留无效主机标签或超长库名作为第二道检查。合法地址只构造连接选项。类型、字段、目录和错误测试使用内存样本。整包沿用临时 SQLite 测试。

```sh
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_TARGET_DIR="$PWD/target"
export TMPDIR="$CARGO_TARGET_DIR"
cargo test -p db-drivers --offline --locked --test mysql_hardening4
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
```

本轮新增 **16 项测试**，含 10 项单元和 6 项集成。新增集成目标单独运行 6 项全过。下表只统计最终整包运行，各项不重复计数。单并发离线构建通过。

| 测试目标 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 库单元（含 MySQL 39 项） | 73 | 0 | 0 |
| mysql_hardening 至 mysql_hardening4（5、5、5、6 项） | 21 | 0 | 0 |
| postgres_hardening 至 postgres_hardening3（6、6、5 项） | 17 | 0 | 0 |
| sqlite 及 sqlite_hardening 至 sqlite_hardening3（13、11、7、16 项） | 47 | 0 | 0 |
| server（隔离的 MySQL、PostgreSQL 实例各需 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **158** | **0** | **2** |

单独用 Node 的 Unicode 16.0 属性 `Default_Ignorable_Code_Point` 核对驱动 `invisible` 中的 17 段范围。遍历 1,112,064 个 Unicode 标量值，集合包含 4,174 个字符，差异 0。该核对未计入 Cargo 测试数。

当前 Rust 工具链缺少 `rustfmt`，未安装组件。未运行浏览器回归。原生桌面、Windows 真机、真实主机、TLS 协商、真实 MySQL、OceanBase、TiDB 和其他真实数据库均未验收。
