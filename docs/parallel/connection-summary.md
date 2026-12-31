# 连接列表汇总

第二十四轮，分支 `parallel/connection-summary`，基线 `cd12c84`。本次只改动 [侧栏](../../src/Sidebar.tsx)，新增 [汇总函数](../../src/connectionSummary.ts)、[Node 测试](../../scripts/test-connection-summary.mjs) 和本说明。

## 查看与筛选

侧栏「连接汇总」显示当前可见数和全部连接数。展开可查看完整列表中各非零种类的连接数。点击清单筛选连接树，再点一次取消。收起汇总时保留筛选，标题旁的叉号只取消清单筛选。

- **全部连接**始终取完整的 `profiles`。种类下拉框仍按关键词匹配数计数。各清单的「匹配 / 全部」左侧取关键词、种类和该清单的交集，右侧取该清单的完整数量。切换清单不会改变其他清单的计数。
- **最近使用**按本窗口的连接选择顺序排列，最近的在前。选择连接、库、表和切换标签时根据 `focus` 更新。启动及删除当前连接后自动选中的首项不计入。同一 ID 再次使用移到首位，更名保留顺序，删除移除记录。退出清单恢复原名称排序。没有持久化使用时间，记录随窗口重置，不能据此判断连接成功或 SQL 执行时间。
- **信息不全**在连接名下提示需检查的字段，可点「···」管理。一个连接有多处问题也只计一次。
- **未填密码**只收录明确标记为未填的网络连接。**当前应用没有提供密码状态**，网络连接归入「密码待确认」，未填数显示「未知」。可点「···」重新填写。SQLite 和未知种类不参与密码统计。
- 搜索多个库表时复用原搜索行，保留命中路径，一个连接只计一次。零匹配时「清除筛选」重置关键词、种类和清单。保存连接后仍会清除筛选并打开目标。汇总本身不加载目录。

## 数据边界

[Profile](../../src/model.ts) 只有 `id`、`name`、`driver`、`host`、`user`、`port`、`database` 和 `tls`。汇总与侧栏可选接收独立的 `passwordStatus: ReadonlyMap<string, boolean>`，以连接 ID 为键。`false` 表示明确未填，`true` 表示已填，缺少标志表示未知。只用假标志验证这条路径。汇总不读取密码，也不从加载错误、主机或用户名推测密码状态。

种类复用 [连接搜索](../../src/connectionSearch.ts) 的标识和名称。MySQL、PostgreSQL、SQLite、达梦 DM、人大金仓 KingbaseES、openGauss、GaussDB、OceanBase 和 TiDB 分别计数。其他标识统一计入未知种类并提示检查。连接窗口仍只提供前三种，六种国产数据库只用合成数据验证。

所有连接都检查 ID 和名称。网络连接检查主机、用户名和 1 至 65,535 的整数端口，主机不能含 `@` 或 `/`，默认库可留空。SQLite 只另查文件路径，空白路径和 `:memory:` 会提示检查。未知种类不猜测所需字段。清单按 ID 区分同名连接，不存储主机、用户名和文件路径。

## 验证记录

2026-12-30，Node.js 22.14.0、npm 10.9.2、TypeScript 5.9.3、Vite 7.3.8。串行执行，仅使用假数据。

| 检查 | 本轮实测 |
| --- | --- |
| 新增 Node 测试 | **17 项通过，0 失败，0 跳过**。覆盖空列表、九种计数、国产别名、未知和对象原型同名标识、必填项和端口边界、SQLite、三种密码状态、忽略额外密码字段、最近使用、更名删除、清单交集、排序、库表命中与失效、零匹配恢复、状态修复和 10,000 条假连接。Node 提示类型剥离仍为实验功能。 |
| `npm run build` | **通过**。`tsc --noEmit` 通过，Vite 转换 **1,796 个模块**，耗时 **24.20 秒**。核对 8 个内存产物，确认有入口 HTML、侧栏、汇总、搜索模块及「连接汇总」文案。 |
| React 内存抽查 | **13 组通过**。模拟 DOM、目录和回调，检查空列表添加、启动、密码待确认与管理、选中和标签切换、交集、库表展开、零匹配清除、显式密码标志、保存定位、删除与 ID 重用、排序恢复、国产与未知种类和长名称、最后一项删除。未请求数据库。 |
| 窄侧栏静态核对 | 按现有 CSS 核算 820×520、1,024×700、1,440×900、1,920×1,080 四组尺寸。最窄侧栏 235 px，汇总区宽 216 px，带清除按钮时标题和数字合计可用 146 px。标题与数字可收缩省略，种类文字可换行，展开区高度上限为 32vh，可独立滚动。 |

为限制写入范围，构建时在新增测试脚本路径临时加载项目 Vite 配置，设 `write: false` 和 `emptyOutDir: false`，用 `npm run build -- --configLoader runner --config scripts/test-connection-summary.mjs` 完成内存构建和产物检查。随后逐字节核对测试脚本已恢复并重跑全部 17 项。未写入 `dist` 或共享依赖。恢复后的脚本仅用于测试，以下命令可分别复验测试、类型检查和等价的内存生产构建。

```bash
export PATH="$HOME/workspace/tools/node/bin:$PATH"
export GOMAXPROCS=1 RAYON_NUM_THREADS=1 UV_THREADPOOL_SIZE=1 npm_config_offline=true
node --experimental-strip-types --test --test-concurrency=1 --test-reporter=spec scripts/test-connection-summary.mjs
node_modules/.bin/tsc --noEmit
node --input-type=module -e "import { build } from 'vite'; await build({ configLoader: 'runner', build: { write: false, emptyOutDir: false } })"
```

未运行全量浏览器回归。真实窗口的窄侧栏布局、原生桌面、IPC、真实主机和真实数据库均未验收。
