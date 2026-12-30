# 连接树搜索与种类筛选

分支 `parallel/conn-search`，基线 `1d338e0`。仅涉及侧栏、搜索纯函数、独立 Node 测试和本说明。

## 使用与边界

- 用空白分隔关键词，忽略大小写，每个词都要在同一条路径上按字面命中。例如「华东 db-a mysql 订单」可以分别命中连接名、主机、种类和已加载的表名。支持库名、模式限定的表名和视图名。不同库或不同表的词不会拼成命中。搜索不会发起目录加载。
- 种类下拉框按当前关键词统计，先计算全部和各类连接数，再应用选中的种类。同一连接无论命中多少张表都只计一次。输入框的叉号只清文字，零匹配时「清除筛选」同时重置文字和种类，保留排序。空清单可添加连接。
- 默认按名称升序，右侧按钮切换升降序。使用中文自然排序，数字按数值比较，同名保持输入顺序。只排序侧栏索引，保留原连接对象和列表顺序。
- 只临时展开通往下级命中项的路径，允许手动收起。切换种类或清除搜索不会改写原有选中项。保存连接后清除筛选并打开目标。原有刷新、管理和选中回调继续使用连接 ID，侧栏原先没有自定义右键菜单，本次也没有拦截右键。

## 字段与性能

`src/model.ts` 的 `Profile` 提供 `id`、`name`、`driver`、`host`、`user`、`port`、`database`、`tls`。连接索引只搜索名称、主机和种类文字，排除用户、端口、内部 ID 和 SQLite 文件路径。没有独立方言、分组或最近使用字段，因此按种类分组，仅提供名称排序。

当前可保存的驱动为 MySQL、PostgreSQL、SQLite。筛选还识别与 `db-core` 一致的 `dm`（达梦）、`kingbasees`（人大金仓）、`opengauss`、`gaussdb`、`oceanbase`、`tidb`，支持「开源高斯」「华为高斯」等别名。国产库仅用合成数据验证检索和计数，当前连接模型下对应计数为零。归类取自驱动标识，不根据连接名称或兼容协议推断，没有新增驱动或连接配置。

连接清单或排序变化时重建索引。输入框先回显，React 延后更新结果树。连接自身已命中时跳过下级搜索，折叠连接不创建子节点。仅当关键词尚未全部满足时才查已加载目录，忽略加载失败的过期子节点。

## 验证记录

2026-12-30，Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Vite 7.3.8。只使用假数据。

| 检查 | 本轮实测 |
| --- | --- |
| 新增 Node 测试 | **16 项通过，0 失败，0 跳过**。覆盖多词交集、中文、特殊字符、九种计数、空清单、零匹配、双向稳定排序、连接变更、同路径匹配、失效目录和 10,000 条连接。Node 提示类型剥离仍为实验功能。 |
| `npm run build` | `tsc --noEmit` 通过，Vite 转换 **1,795 个模块**，耗时 **7.39 秒**。8 项内存产物中确认有入口 HTML、`Sidebar.tsx` 和 `connectionSearch.ts`。 |
| React 内存抽查 | **11 组通过**。用模拟 DOM 和假回调检查计数、排序、零匹配清除、展开与选中、管理、刷新、连续输入、目录报错、保存打开、更名和空清单添加。未触发真实请求。 |
| 窄侧栏静态核对 | 按现有 CSS 在 820、1,024、1,440 px 三种宽度计算。最窄侧栏为 235 px，两行分开放置，带清除按钮的输入框可分配 131 px，种类框可分配 155 px。两者均可收缩。尚未实测浏览器或桌面布局。 |

为限定写入范围，构建时用 `--configLoader runner`，临时在本次新增的测试脚本路径导入项目 Vite 配置，设置 `write: false` 和 `emptyOutDir: false` 并检查产物。随后逐字节核对测试脚本已恢复并重跑测试。未写入 `dist` 或共享依赖目录。可用以下命令分别复验测试、类型检查和等价的内存生产构建。

```bash
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1
node --experimental-strip-types --test --test-concurrency=1 scripts/test-connection-search.mjs
node_modules/.bin/tsc --noEmit
node --input-type=module -e "import { build } from 'vite'; await build({ configLoader: 'runner', build: { write: false, emptyOutDir: false } })"
```

未运行全量浏览器回归。未验收原生桌面、IPC、真实主机或真实数据库。
