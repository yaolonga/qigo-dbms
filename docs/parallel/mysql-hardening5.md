# MySQL 驱动第五轮加固（第四十一轮）

以 `parallel/mysql-hardening5@e4dcfbb` 为起点，接续[第四轮](mysql-hardening4.md)。本轮只改 [MySQL 驱动](../../crates/db-drivers/src/my.rs)，新增[离线集成测试](../../crates/db-drivers/tests/mysql_hardening5.rs)和本文。连接池、配置保存、方言和依赖保持原样。

## 连接参数与错误

- 主机原文及 IPv6 区域标识在 IDNA 转换前检查 Unicode 16.0 默认可忽略字符与格式字符的并集。用户名判空也采用这个集合。用户名和实际选用的库名另拒绝 U+206A 至 U+206F。普通可见名称中的组合字符、连接符、变体选择符和租户后缀保持原样。密码仍只检查 NUL。
- 从等号前向左匹配独立选项键。不可见字符同时出现在选项分隔处和键内时也能识别，真实空格不会把两个单词拼成一个键。增加对 `MYSQL_PWD`、`MYSQL_PASSWORD`、`MYSQL_ROOT_PASSWORD` 赋值的检查。驱动只检查输入的字段，不读取这些环境变量。形似这些选项的合法名称可能被拒绝，检查也不能识别所有编码或转义。
- 服务器错误码 1129、1251、1364、1690、1698 分别对应主机被阻止、认证方式不支持、字段缺少默认值、数值越界和认证失败。驱动报告未知认证插件时使用固定提示。用拼接的假数据验证插件名、SQLSTATE、服务端原文和夹带的连接池重试提示不会进入报错。

## 目录和查询结果

- 表类别及可空标志仅去除两端的非控制类水平空白。异常表类别仍按只读对象处理，可空标志只接受忽略 ASCII 大小写的 `YES` 和 `NO`。生成列属性按 Unicode 空白分词，`DEFAULT_GENERATED` 单独出现仍可编辑。含控制符或不可见字符的属性和异常类型关键字不会开放编辑。
- 索引的 `NON_UNIQUE` 只接受 0、1，同一索引内必须一致。`SEQ_IN_INDEX` 从 1 起连续递增。已经结束的索引组不能再次出现。异常时整个目录读取失败，避免返回不完整的索引定义。
- 类型化整数按协议类型和无符号标志检查 8、16、24、32、64 位范围，显示宽度不参与计算。日期列不能携带非零时间，日期时间与时长不能混用。NULL 类型列仅接受 SQL NULL，二进制列仅接受字节或 SQL NULL。文本协议中的数字和日期仍保留原文。
- 保留行和超出 1,000 行的部分共用类型检查。分别把错误放在第 1、1,001、1,002 行。沿用单字段 8 MiB 上限，检查上限末尾的多字节生成列属性与格式字符，以及多 1 字节的非法 UTF-8。该上限不约束整行、结果集总内存或驱动接收缓冲。未增加非 UTF-8 字符集转码。

## 离线验证

集成测试经 `db_drivers::run` 检查用户名、配置库名及请求覆盖库名，保留无效主机标签作为后备校验。检查主机时另设超长库名。合法选项只在内存中构造，结果、目录和错误均用合成样本。整包沿用临时 SQLite 测试。

```sh
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 CARGO_TARGET_DIR="$PWD/target"
mkdir -p "$CARGO_TARGET_DIR"
export TMPDIR="$CARGO_TARGET_DIR"
cargo test -p db-drivers --offline --locked --lib my:: --quiet
cargo test -p db-drivers --offline --locked --test mysql_hardening5
cargo test -p db-drivers --offline --locked
cargo build -p db-drivers --offline --locked
```

本轮新增 **15 项测试**，含 9 项单元和 6 项集成。加入用例后、修复前，MySQL 单元 40 项通过、8 项失败，新集成目标 1 项通过、5 项失败。修复后定向复跑分别为 **48 项、6 项全部通过**。单并发离线构建通过。下表仅计最终整包运行。

| 测试目标 | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 库单元（含 MySQL 48 项） | 88 | 0 | 0 |
| mysql_hardening 至 mysql_hardening5（5、5、5、6、6 项） | 27 | 0 | 0 |
| postgres_hardening 至 postgres_hardening4（6、6、5、6 项） | 23 | 0 | 0 |
| sqlite 及 sqlite_hardening 至 sqlite_hardening4（13、11、7、16、17 项） | 64 | 0 | 0 |
| server（MySQL、PostgreSQL 外部实例各 1 项） | 0 | 0 | 2 |
| 文档测试 | 0 | 0 | 0 |
| **合计** | **202** | **0** | **2** |

另用 Node 的 Unicode 16.0 属性遍历 1,112,064 个标量值，核对驱动 `invisible` 的字符范围。默认可忽略字符 4,174 个，集合外的格式字符 32 个，合计 4,206 个，差异 0。该核对未计入 Cargo 测试数。

当前工具链缺少 `rustfmt`，未安装新组件。未运行浏览器回归。原生桌面、Windows 真机、真实主机、TLS 协商、真实 MySQL、OceanBase、TiDB 及其他真实数据库均未验收。

## 本地提交状态

仅为上述三个文件尝试了一次本地提交流程。沙箱中的 Git 元数据只读，`git add` 无法创建 `index.lock`，退出码 128，后续 `git commit` 未执行。三份改动保留在工作区，未重试、未推送，`node_modules` 软链未纳入。
