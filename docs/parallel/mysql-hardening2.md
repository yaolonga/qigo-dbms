# MySQL 驱动第二轮加固（第三十二轮）

在[第一轮](mysql-hardening.md)的主机、超时、错误脱敏、标识符引用和参数绑定检查之上，本轮修改 [MySQL 驱动](../../crates/db-drivers/src/my.rs)，新增[离线集成测试](../../crates/db-drivers/tests/mysql_hardening2.rs)。未改公共连接模型、方言、连接池或依赖。

## 建连和错误

- 用户名拒绝控制字符及含 `://` 的输入。保留用户名内的空格和租户后缀。密码拒绝任意位置的 NUL，其他字符原样传给驱动。请求指定的库优先，检查实际选用的库名，另拒绝正斜杠和反斜杠。
- 为标识符过长、未知字符集或排序规则、排序规则冲突、数值越界、字段转换失败和内容过长补充本地提示。仅保留服务端数值错误码。用含假数据的 SQLSTATE、服务端消息和 URL 参数错误核对输出，外部原文不会成为连接池的断连信号。

## 目录和结果集

- 目录返回的库、表、列、索引名和非空索引列名按原名检查。空串、NUL 或超过 64 个字符时返回固定目录错误，不截断。索引列为 SQL NULL 时仍显示为表达式。查询别名可为空、重复或超过 64 字符。零行也保留原始列头，列名含非法 UTF-8 时报固定错误。
- 保留原生类型声明。声明为空白时回退到基础类型，两者都为空白时显示只读 `TEXT`。按基础类型识别带宽度的 BIT、二进制、空间和向量列，设为只读。文本的二进制排序修饰和枚举成员不改变只读判断。二进制主键的显示占位符不能用于定位更新。
- 查询按列序号和协议类型解码。BIT、空间和向量值，以及排序规则编号为 63 的字符串和 BLOB 类值，均显示二进制字节数。空二进制、空文本和 NULL 可区分。数字、时间及 JSON 的文本协议值即使使用编号 63 也保留原文。行宽不符时返回固定错误，超过 1,000 行后仍检查。
- 覆盖 utf8mb3 和 utf8mb4 的普通、Unicode、0900 和 `_bin` 排序规则。对其他文本仍按 UTF-8 解码，非法字节显示长度。用 latin1、GBK 和未知编号抽查，没有新增转码或修改连接字符集。非 UTF-8 编码恰好组成合法 UTF-8 时仍可能显示错误。

## 离线验证

使用主线 Cargo 缓存，构建与测试均为单并发。新增集成测试只向 `run` 传入带备用无效字段的配置，目标校验失效时也会在本地停止。合法参数只构建选项。其余测试用假目录、列元数据、结果行和错误值，整包沿用临时 SQLite 测试。

```sh
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_TARGET_DIR="$PWD/target"
cargo test -p db-drivers --offline --locked --test mysql_hardening2
cargo test -p db-drivers --offline --locked --lib my::
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
cargo rustc -p db-drivers --lib --offline --locked -- -D warnings
cargo rustc -p db-drivers --test mysql_hardening2 --offline --locked -- -D warnings
```

连接校验修复前，新增集成测试 2 项通过、3 项失败，分别复现用户名含控制字符、密码含 NUL、库名含路径分隔符未被对应校验拦下。修复后 5 项全过。本轮共新增 **17 项**，含 12 项单元和 5 项集成。

| 最终整包结果 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 库单元（含 MySQL 23 项） | 39 | 0 | 0 |
| mysql_hardening | 5 | 0 | 0 |
| mysql_hardening2 | 5 | 0 | 0 |
| postgres_hardening | 6 | 0 | 0 |
| sqlite | 13 | 0 | 0 |
| sqlite_hardening | 11 | 0 | 0 |
| server（MySQL、PostgreSQL 各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **79** | **0** | **2** |

离线构建、库及新增集成测试目标的 `-D warnings` 编译均通过。当前工具链缺少 `rustfmt`，未安装组件，手工检查排版。未运行浏览器回归。原生桌面、真实主机、TLS 协商、真实 MySQL、OceanBase、TiDB 及其他真实数据库均未验收。
