# 结果集虚拟滚动 · 2026-12-30

基线为 `parallel/virtual-grid@cea1610`。只改变当前页挂载的数据行数，保留页大小选项、服务端请求和查询限行。

## 数据范围

| 场景 | 筛选、排序和 CSV 导出 | 页内数据 |
| --- | --- | --- |
| 查询结果 | 全部已加载的查询行，导出遵循筛选与排序 | 筛选排序后按页切片 |
| 表数据 | 服务端返回的当前页，导出遵循筛选与排序 | 直接使用当前页，仍按 `grid.total` 计算总页数 |

每页选项最高为 200 行。筛选后已加载的行数超过 200 时启用虚拟滚动，窗口限制在当前页内。否则保留原有整页渲染。表数据不会因数据库总行数大而启用虚拟滚动。当前界面可选的表页最多 200 行，超过此大小的表页只用模拟输入验证。

## 滚动与交互

- 窗口采用页内半开区间 `[start, end)`，上下占位高度以 CSS 像素计。视口扣除吸顶表头，监听容器和表格尺寸，按实际行高计算，兼容 36px 和紧凑布局的 33px。初始或隐藏时保留测量行。默认上下各预渲染 6 行，为保持隔行配色，顶部有占位时可能多渲染 1 行。
- 虚拟表格使用固定布局以稳定列宽。筛选、排序、列类型和分页数据会缓存，滚动只更新渲染范围。
- 选中、复制与导航使用完整页内索引。方向键移动，PageUp / PageDown 移动一个视口，Home / End 到行首尾，Ctrl 或 ⌘ 配合 Home / End 到页首尾。Enter、F2 或双击沿用编辑权限检查。编辑弹窗独立持有原主键、值和草稿，滚动卸载原行不会关闭弹窗。

## 验证结果

仅使用假数据。Node.js 22.14.0，限制构建并发。以下三项从落盘源码运行。

| 检查 | 实际结果 |
| --- | --- |
| `node --experimental-strip-types --test --test-concurrency=1 scripts/test-virtual-grid.mjs` | 9 项通过，0 失败，0 跳过。含 2,940 组窗口参数，检查可见行覆盖、区间边界和占位总高。另测空行、超界滚动、异常尺寸、非整数、超大视口、预渲染数量和键盘导航。Node 输出类型剥离实验性提示。 |
| React 静态渲染临时检查 | 7 项通过。覆盖空集、200 与 201 行阈值、查询末页、1,000 行查询第 10 页、总数 10,000 的 50 行表页、模拟 500 行表页。 |
| 前端构建 | TypeScript 5.9.3 `tsc --noEmit` 通过。Vite 7.3.8 生产构建转换 1,791 个模块，生成 8 项内存输出。检查产物包含两个 Grid 模块和入口 HTML。为遵守文件范围，未写入 dist。 |

前一轮对同一补丁执行的 React 模拟 DOM 临时交互检查通过 20 项。1,000 行查询、每页 50 行、内容视口 360px、行高 36px 时首屏挂载 16 条数据行，CSV 导出 1,000 条记录。每页 200 行时遍历 191 个滚动位置，200 行全部可达，同时最多挂载 24 条数据行。另验 33px 行高、消息切换、筛选排序、翻页、跨窗口复制、CSV 转义、复合主键编辑、滚动后保留草稿和 NULL 更新。

未做浏览器实测、全量浏览器回归、原生桌面、真实主机或数据库验收。模拟 DOM 的行数不代表浏览器帧率。

## 复验

```bash
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export GOMAXPROCS=2 RAYON_NUM_THREADS=2 UV_THREADPOOL_SIZE=2
node --experimental-strip-types --test --test-concurrency=1 scripts/test-virtual-grid.mjs
node node_modules/typescript/bin/tsc --noEmit
node --input-type=module -e "import { build } from 'vite'; await build({ configLoader: 'runner', build: { write: false, emptyOutDir: false } })"
```
