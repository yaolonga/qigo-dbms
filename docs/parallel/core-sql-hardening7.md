# db-core SQL 文本处理加固第七轮

第四十六轮，分支 `parallel/core-sql-hardening7`，基线 `bdd7700`。本轮只改[共享扫描器](../../crates/db-core/src/sql.rs)，新增[集成测试](../../crates/db-core/tests/sql_hardening7.rs)和本文。公开接口及依赖保持不变。

## SQLite 十六进制整数后的美元参数

[第六轮](core-sql-hardening6.md) 处理了 PostgreSQL 数字后的美元符号。SQLite 扫描 `0xFF$名(x;?9)` 时，旧实现跳过 `0` 后把 `xFF$名` 读作标识符，漏掉了参数开头。后缀中的分号会误切句，`?9` 也会被当作独立参数。

`Driver::split_statements` 和 `Driver::count_placeholders` 现在先识别 `0x` 或 `0X` 后紧接 ASCII 十六进制数字的整数。两种驱动共用按进制读取数字和下划线的逻辑。SQLite 要求前缀后第一位是数字，PostgreSQL 仍允许前缀后先写一个下划线。其他连续十进制数字一起跳过，避免从 `10xA` 中间重新识别前缀。扫描只移动借用切片，不转换数值。

## 新增边界

- `0xCA_FE$域::键(x;?9), 0xCA_FE$1` 属于同一段，计两个参数。另查不完整前缀、数字中间的零、标识符中的相似文本及参数后缀缺右括号。
- SQLite 参数名含组合字符时，后缀内的引号、方括号和分号不单独解析。反斜杠后的右括号结束后缀，紧随的 `@甲` 另计。后缀内的空格、DEL、U+0085 均触发后缀错误。后缀外的 U+001B 触发控制字符错误，整份输入的 NUL 仍优先报错。
- 对同一片段 `SELECT 0xA$段$'甲\';?;$9'$段$$1`，PostgreSQL 只计美元引号后的 `$1`，MySQL 反斜杠转义使问号留在字符串内，SQLite 报引号未闭合。
- 将 `CA_FE` 重复 262,144 次，十六进制正文共 1,310,720 字节。检查完整输入的借用地址、分段与整份计数，再去掉参数后缀末尾的右括号，检查两个接口的固定错误。

## 单并发离线验证

```bash
export CARGO_HOME="$HOME/workspace/qigo-dbms/.local/cargo"
export CARGO_TARGET_DIR="$PWD/target" TMPDIR="$PWD/target/tmp"
export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CARGO_NET_OFFLINE=true
mkdir -p "$TMPDIR"
cargo test -p db-core --offline --locked --test sql_hardening7
cargo test -p db-core --offline --locked
cargo build -p db-core --offline --locked
```

在基线代码上运行新增专项，1 项通过、5 项失败。普通样本和超长样本都把预期的 2 段切成 3 段，另有参数漏计、非法后缀未报错和后缀内引号被误判为未闭合。修复后专项 6 项全部通过，已经计入下表。

| db-core | 通过 | 失败 | 忽略 |
| --- | ---: | ---: | ---: |
| 单元测试 | 12 | 0 | 0 |
| 原有集成测试 | 314 | 0 | 0 |
| 新增集成测试 | 6 | 0 | 0 |
| 文档测试 | 11 | 0 | 0 |
| **合计** | **343** | **0** | **0** |

离线构建通过。上述数字来自恢复工作树写权限后的实际运行。此前只读环境下两条 Cargo 命令均无法创建 `target/debug`，未计入测试结果。

本轮新增样本仅检查合成 SQL 的词法行为，未执行 SQL。相邻词元不保证可执行，未验证数值范围、绑定槽位或服务端版本。未跑浏览器回归，原生桌面、真实主机和真实数据库均未验收。

恢复写权限后，本地提交只指定上述三个文件，排除 `node_modules` 软链。Git 工作树元数据仍只读，`git add` 无法创建 `index.lock`，退出码 128，未进入 `git commit`。三处改动保留在工作树，未重试、未推送。
