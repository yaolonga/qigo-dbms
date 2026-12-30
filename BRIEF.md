# qigo-dbms 栖构数据库

类 Navicat 的数据库管理桌面工具，Tauri 2 + Rust + React/TypeScript/Vite，中文界面。
最终集成进用户工作台 qigo（栖构，Rust）。核心逻辑独立 crate，便于融合。
参考同架构项目 Harbor SSH（qigo-ssh）的布局与主题：左侧连接树、顶部标签、底部状态栏，
四套主题（深海蓝/曜石黑/晴空白/竹青绿）风格保持一致，简洁美观高保真，符合中国用户习惯。

v1 范围：连接管理（MySQL/PostgreSQL/SQLite）、库表树浏览、表数据浏览与编辑、
SQL 查询编辑器与结果集、表结构查看。密码不明文落盘。

## 性能与国产数据库（用户 2026-12-30）
- 性能优先，不要卡：大表分页/虚拟滚动、查询异步不阻塞 UI、结果集流式/限行、连接池、元数据缓存。
- 支持国产数据库：达梦 DM、人大金仓 KingbaseES、openGauss/GaussDB、OceanBase、TiDB 等。
  多数兼容 PostgreSQL/MySQL 协议，先走兼容协议接入，方言差异（元数据查询/分页/类型）做适配层。

## 导入导出（用户 2026-12-30）
- 多格式导入导出：CSV、Excel(xlsx)、JSON、SQL 脚本、XML 等；表数据与结构都可导。
- 通用型设计用策略模式：每种格式一个策略实现（Importer/Exporter trait），注册表按格式分发，
  新增格式不改核心；数据库方言适配同样走策略（Dialect trait）。

## MCP 与 AI（用户 2026-12-30）
- 和 qigo-ssh 一样支持 MCP：独立 crate db-mcp，stdio 暴露工具
  （list_connections / list_tables / describe_table / run_query 等）。
- 安全：连接级授权白名单、危险 SQL 拦截（DROP/TRUNCATE/无 WHERE 的 DELETE/UPDATE 默认拦截或需确认）、
  只读模式可选、审计日志、改连接信息撤销授权。
- AI 控制同 SSH 模式：外部 AI 经 MCP 操作，应用内对话式 AI 后续。
