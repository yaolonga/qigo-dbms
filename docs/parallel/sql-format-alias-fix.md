# SQL 格式化保留注释前的显式别名

2026-12-30，第二十三轮，分支 `parallel/sql-format-alias-fix`，基于 `af16ed1`。

## 复现与修复

在 sql.js 内存 SQLite 3.54.1 中，下面两条查询原本都返回列名 `first`、值 `1`。修复前格式化会将两条查询的列名都改成 `FIRST`。

```sql
select 1 as first /* 保留 */ from (select 1);
select 1 as first -- 保留
from (select 1);
```

将别名换成 `"first"`，或去掉注释，列名就不会变化。对照两种别名写法与无注释、块注释、行注释三种情况，修复前 **2/6** 组列名变化，修复后 **0/6** 组变化，值始终一致。

`src/sqlFormat.ts` 的 `protect()` 原先只在别名后跳过空白。注释挡住了后面的 `FROM`，导致 `first` 未被保护，格式化器将它当作关键字大写。现在先识别 `AS` 后的候选名称，再由 `isAliasBoundary()` 跳过空白和连续注释，检查后面的分隔符、子句或文本末尾，并将 `WINDOW` 纳入子句边界。边界判断和主扫描共用 `commentEnd()` 识别注释。主扫描仍单独保护并还原注释，保留行尾空格、MySQL `#` 注释和 PostgreSQL 嵌套块注释。

即使后面有注释，`CREATE VIEW v AS SELECT /* 保留 */ 1 AS x` 中的 `SELECT` 也按关键字排版。选区可以恰好在别名后结束，切入别名或注释时保留原文。此次修复针对带 `AS` 的显式别名。

## 离线验证

使用项目已有依赖，Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Vite 7.3.8。以下命令在工作树根目录串行执行，构建产物使用独立临时目录。

```bash
(
  set -e
  export PATH="$HOME/workspace/tools/node/bin:$PATH"
  export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true
  node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec scripts/test-sql-format.mjs
  out=$(mktemp -d "$PWD/.sql-format-build.XXXXXXXX")
  trap 'rm -r -- "$out"' EXIT
  npm run build -- --configLoader runner --outDir "$out"
)
```

| 检查 | 实测结果 |
| --- | --- |
| Node 格式化测试 | 原有 32 项通过。第一批新增 7 项在旧实现上有 5 项失败。修复并补充 `WINDOW` 用例后，**40 项通过，0 失败，0 跳过**。覆盖列名和值、引号、参数、连续注释、CRLF、未闭合注释、三种方言、选区边界、撤销和幂等性。Node 提示类型剥离仍为实验功能。 |
| 前端生产构建 | `tsc --noEmit` 通过。Vite 转换 **1,795 个模块**，耗时 **12.57 秒**。格式化模块 92.31 kB，gzip 后 26.39 kB。 |
| SQLite 边界抽查 | 源码和生产模块各 **42/42** 组通过。块注释、CRLF 行注释、连续块与行注释分别搭配文本末尾、分号、逗号、右括号及 `FROM`、`WHERE`、`GROUP BY`、`HAVING`、`WINDOW`、`ORDER BY`、`LIMIT`、`UNION ALL`、`INTERSECT`、`EXCEPT`。逐组核对实际排版、列名、值与再次排版结果。 |
| 生产模块复核 | 上述 6 组查询 **6/6** 通过。CodeMirror 选区 **24/24** 通过，覆盖 3 种方言 × 2 种注释 × 2 种别名写法 × 正反两个方向，核对参数、缩进、选区外文本和重复操作。 |

独立抽查未计入 40 项 Node 测试。仅使用假数据与内存 SQLite，未连接真实主机或真实数据库。未运行全量浏览器回归，未验收原生桌面或 IPC。
