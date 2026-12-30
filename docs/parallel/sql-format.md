# SQL 编辑器格式化

`parallel/sql-format` 分支，基于 `8f2c020`。仅涉及查询编辑器、前端格式化函数、独立测试和本说明。复用工具栏已有的「格式化」按钮、图标和样式。

## 使用与编辑器行为

- 在查询标签点击「格式化」。CodeMirror 6 主选区非空时只改该范围，保留选区方向和两侧分隔空白。选中缩进的整行时，新行沿用该层缩进。多选区时只处理主选区。主选区为空时处理全文。
- 选中的内容全是空白或注释时保持原样。主选区的边界切入字符串、引用标识符或注释时也保持原样。建议选择完整的语句或子句。
- `Workspace.tsx` 的 `QueryPanel` 以 `tab.sql` 初始化编辑器。从当前 `EditorState.doc` 和 `selection.main` 读取文本及范围。按需加载格式化模块期间若编辑器被销毁、文档或选区发生变化，则丢弃这次操作。
- 文本有变化时只派发一次独立的 CodeMirror 编辑事务，沿用 `updateListener` 回写标签 SQL 和更新光标位置。格式化可以单独撤销。没有变化时不产生编辑事务。处理完毕后调用 `editor.focus()`。
- 格式化不发查询、不写查询历史。原有「运行」和 Ctrl / ⌘ + Enter 仍从编辑器读取主选区，去除首尾空白后为空则执行全文。格式化后仍可直接运行选中的语句。

## 格式化规则与边界

`src/sqlFormat.ts` 导出纯函数 `formatSql(sql, driver?, range?)`。传入范围时返回用于替换该范围的文本，偏移量采用 CodeMirror 的 UTF-16 索引，右端点不包含在内。`sqlFormatEdit(state, driver)` 生成编辑事务描述，内容未变时返回 `undefined`。

编辑器按当前 MySQL、PostgreSQL 或 SQLite 驱动调用已有的 `sql-formatter`。省略驱动时用 SQLite 排版。关键字大写，列表和主要子句按两空格分层，子查询逐层缩进。例如 `select id from orders where id in (select order_id from items) limit 5;` 排版为

```sql
SELECT
  id
FROM
  orders
WHERE
  id IN (
    SELECT
      order_id
    FROM
      items
  )
LIMIT
  5;
```

排版前从文档开头识别受保护片段，替换成带序号的占位符。恢复前核对占位符顺序和数量。保护范围包括引号内文本、双写引号、MySQL 反斜杠转义与 `#` 注释、PostgreSQL 美元引号和嵌套块注释、SQLite 方括号标识符、行注释末尾空格、多行块注释内部缩进和常见参数。保留已有的 `/* sql-formatter-disable */` 区段。

空输入、纯注释、发现未闭合引号或块注释、方言解析失败、排版结果再次排版不稳定时均保留原文。格式化不校验 SQL 的可执行性。特殊方言语法、会话自定义转义模式和任意截断的 SQL 片段可能无法正确排版。

## 验证记录

2026-12-30 使用 Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Vite 7.3.8。只使用合成数据，单并发运行。使用 `runner` 加载 Vite 配置，避免向共享的 `node_modules` 软链写临时配置。

```bash
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1
node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec scripts/test-sql-format.mjs
npm run build -- --configLoader runner
```

| 检查 | 实测结果 |
| --- | --- |
| Node 测试 | **32 项通过，0 失败，0 跳过**。覆盖三种方言、主要子句、JOIN、CTE、嵌套查询、多语句、引号与注释保护、参数、异常输入和幂等性。真实 CodeMirror 状态覆盖全文、正反选区、多选区、边界、重复点击及独立撤销。Node 22.14 提示类型剥离仍属实验功能。 |
| 生产构建 | `tsc --noEmit` 通过。Vite 转换 **1,793** 个模块，耗时 **5.84 秒**。按需加载的格式化模块为 92.03 kB，gzip 后 26.30 kB。 |
| 生产模块抽查 | 直接加载构建产物，3 种方言 × 5 种值 × 4 种注释 × 3 种分隔空白，共 **180 组**通过原文片段与二次格式化检查。 |
| 编辑器回调抽查 | 在 Node 内存中调用 `QueryPanel` 按钮回调，使用模拟视图、React 钩子和请求替身，**6 项通过**。核对选区回写、光标、焦点调用、重复操作、无自动请求、显式运行选区、全文替换及延迟加载期间的编辑与卸载。 |
| sql.js 内存抽查 | SQLite 3.54.1 的 **12 组**合成查询格式化前后列名和值一致。初查发现 `AS first` 被库改成 `AS FIRST`，已保护此类显式列别名并纳入 Node 测试。 |

后三项为独立抽查，未计入 32 项 Node 测试。未连接真实主机或真实数据库。未运行浏览器回归，未验收真实窗口焦点、原生桌面或 IPC。
