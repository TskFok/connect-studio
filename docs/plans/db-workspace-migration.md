# 数据库工作台（Database Workspace）完整功能搬运计划

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/db-connect`（v1.16.1）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标：将 DB Connect 的全部生产级功能（MySQL / MariaDB、PostgreSQL、SQLite、SQL Server、ClickHouse 五大数据库引擎；连接分组拖拽排序与加密导入/导出；SSH 隧道与 TLS/SSL 加密；统一主密钥 AES-256-GCM 凭据加密与空闲自动断开/休眠恢复；对象树与表收藏；数据库概览/新建表/编辑与重命名库/例程/事件/SQL 文件进度导入导出；多标签表工作区含大字段按需加载、表格内编辑与批量提交、Where 筛选、排序、列偏好持久化、复制 SQL/JSON 与 Web Worker 无 Base64 Excel 导出；表结构可视化编辑与 SQL 预览；索引/触发器/外键与 Mermaid 关系图；Monaco SQL 编辑器与上下文感知自动补全、格式化、EXPLAIN、取消查询、常用 SQL 片段；跨连接数据库结构对比与安全漂移校验同步；跨连接/跨类型事务安全数据同步与数据传输任务引擎）完整搬运到 Connect Studio 的「数据库」工作台，彻底替换旧模拟原型，使 Connect Studio 五大工作台全部完成真实生产级落地。

---

## 1. 现状对比与核心架构决策

### 1.1 两边现状差异

| 维度 | Connect Studio（当前） | DB Connect（参考项目 v1.16.1） |
| --- | --- | --- |
| 工作台格局与前端栈 | 五大平级工作台（`term` / `db` / `redis` / `es` / `api`）；Vite 8 + React 19 + TypeScript 5.8 + Zustand 5 + Tailwind CSS 3（`preflight: false`）+ Monaco 0.52.2；`term` / `redis` / `es` / `api` 均已独立 React 挂载，**仅 `db` 仍停留在原生 DOM 模拟原型** | Vite 8 + React 18 + TypeScript 5.6 + Zustand 5 + Ant Design 5.22 + `@ant-design/icons` + `@dnd-kit/*` + `@tanstack/react-virtual` + Monaco 0.55.1（含 `dompurify 3.5.1` 内嵌补丁）+ `mermaid` + `sql-formatter` + `write-excel-file`（含导出 Web Worker）+ `dayjs` |
| 数据库模块现状 | 静态模拟原型：[template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L1-L172) 的 `DB_SECTION` 与 `#dlgMask`、[mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts) 的模拟 MySQL/PG 连接、[data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 的占位视图与 [split.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/utils/split.ts)，无任何真实数据库连接与 SQL 执行能力 | 167 个前端源码文件（约 47,500 行，68 组件 / 11 Store / 11 Hook / 66 工具模块 / 1 Excel Worker）+ 187 套 Vitest 测试（约 47,000 行）；106 个 Rust 源码文件（约 84,000 行，**103 个 Tauri 命令**、**1,011 个 Rust 单元/集成测试**、4 个本地安全/功能补丁 crate） |
| Rust 后端 | **192 个 Tauri 命令**（`get_app_info` + 接口 `http_request` + 40 终端 + 22 ES + 128 Redis）；统一进程级主密钥 [master_key.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/master_key.rs)（单钥匙串项 + HKDF-SHA256 域隔离派生）；`rusqlite 0.43` + `rustls 0.23.46` + `tokio-rustls 0.26.4` + `ring 0.17.14` + `tokio 1.53.3` + 9 个 Tauri 插件 | **103 个 Tauri 命令**；5 类数据库驱动（`mysql_async 0.37`、`deadpool-postgres`/`tokio-postgres`、`deadpool-sqlite`/`rusqlite 0.41`、`bb8-tiberius`/`tiberius 0.12`、`clickhouse 0.15`）；跨平台 SSH 隧道（macOS/Linux 系统 OpenSSH + Windows `russh 0.65`）；`tauri-plugin-clipboard-manager` + `tauri-plugin-dialog`；macOS `WebSmartInsertDeleteEnabled` 禁用与关闭前数据任务安全退出确认 |
| 本地持久化与安全 | 接口：`connect-studio.db`；终端：`terminal.db` + `app_data_dir/known_hosts`；ES：`cs-es-store.json` / `cs-es-hot.json`；Redis：`app_data_dir/redis/*`；统一单钥匙串项 `com.connectstudio.desktop` / `master-key-v1` | `app_data_dir/connections.json`（AES-256-GCM 密文）、`table-column-settings.json`、`data_tasks/`（历史与随机内存密钥加密临时快照）、`~/.db-connect/ssh_*known_hosts*`；原独立钥匙串项 `db-connect` / `config-encryption-key` |
| 权限与 CSP | 已配置严格 CSP（含 `worker-src: 'self' blob:`、`child-src: 'self' blob:`、`script-src: 'self'`），已开启 `core:event:default`、`dialog:default`、`core:window:allow-destroy` 等 | 额外需要 `clipboard-manager:allow-write-text`（复制崩溃报告/内容）；窗口启动尺寸交由 Connect Studio 既有的 `tauri-plugin-window-state` 接管，不额外放开窗口位置/尺寸权限 |

### 1.2 核心架构方案：嵌入式独立数据库 React 工作台（五工作台全面对称收口）

沿用 [api-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/api-workspace-migration.md)、[terminal-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/terminal-workspace-migration.md)、[es-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/es-workspace-migration.md) 与 [redis-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/redis-workspace-migration.md) 验证成熟的架构模式，采用 **「主侧边栏五工作台格局不变 + 数据库工作台挂载独立 React 19 常驻根实例 + 彻底清理旧模拟原型」** 方案：

1. **彻底替换旧 `db` 原型与模拟数据**：
   - 将 [template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L1-L172) 中的 `DB_SECTION` 替换为与其他四个工作台完全对称的挂载容器：
     `<section class="view db-ws is-on" data-ws="db"><div id="dbWorkspaceRoot" class="db-workspace-mount"></div></section>`；
   - 移除已无任何使用方的 `#dlgMask` 静态新建连接对话框、[mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts) 与 [split.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/utils/split.ts)，将 [data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 收敛为纯净的全局跨工作台命令面板（`initCommandPalette`，统一同步真实 DB / Redis / ES 三类已保存连接）；
   - 左侧 `app-rail` 的 `#dbBadge` 动态显示真实已保存数据库连接数。
2. **模块化迁入 `src/workspaces/db/` 与 `src-tauri/src/db_ws/`**：
   - 前端将 DB Connect 的全部 167 个源码文件（组件、Store、Hook、Service、类型、SQL 补全与对比同步工具、Excel 导出 Worker、样式）及 187 套 Vitest 测试完整迁入 `src/workspaces/db/`，并配置独立路径别名 `@db/*`；
   - Rust 后端将 DB Connect 全部 `commands`、`crypto`、`db`、`lifecycle`、`models`、`util` 模块收拢至 `src-tauri/src/db_ws/`，并将 4 个本地补丁 crate 迁入 `src-tauri/vendor/`（其中 `deadpool-sqlite` 适配 Connect Studio 现有的 `rusqlite 0.43`），最大程度保留原模块结构与全部 1,011 个 Rust 测试完整可运行。
3. **桥接挂载与常驻保活**：
   - 新增 `src/views/db.ts`，使用 `createRoot()` 挂载 `<DbWorkspace />`（内含 `@ant-design/v5-patch-for-react-19` 兼容补丁 + Ant Design `<ConfigProvider>`），向 [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 暴露标准控制器接口 `DbController`（`setActive`、`setTheme`、`openConnections`、`openNewConnection`、`openConnection`、`toggleSidebar`、`refreshTerminalSshHosts`、`destroy`）；
   - **常驻保活**：在「终端 / 数据库 / Redis / Elasticsearch / 接口」五个工作台间切换时，`<DbWorkspace />` 仅通过 `.stage > .view` 显隐，不卸载组件树，完整保留已建立的多数据库连接池、打开的表/SQL 多标签页、未提交单元格草稿、Monaco 编辑器状态及后台运行中的数据同步/传输/SQL 导入导出任务。

---

## 2. 完整功能搬运清单（对标 DB Connect v1.16.1）

| 模块 | 必须搬运的完整功能点 |
| --- | --- |
| **多引擎连接与分组管理 (`connection`)** | **5 大数据库引擎**：MySQL / MariaDB、PostgreSQL、SQLite（本地 `.db`/`.sqlite` 文件选择器）、SQL Server、ClickHouse；连接分组 CRUD、折叠态持久化、基于 `@dnd-kit` 的分组与连接拖拽排序及跨组移动；连接测试、连接 CRUD、多连接同时保持与快速切换、连接空闲超时自动断开（5/10/15/30/60 分钟或禁用）、休眠/网络恢复自动探测与断线自清理（`useConnectionRecovery`）；PBKDF2-SHA256 + AES-256-GCM 密码加密连接与分组导入/导出；**SSL/TLS 完整配置**（系统信任库、`verify_ca` / `verify_identity` 自定义 CA PEM、不校验证书调试模式、MySQL/PG PKCS#12 客户端证书与 TLS 主机名覆盖、SQL Server `tiberius` rustls/native-tls、ClickHouse HTTP/HTTPS）；**SSH 隧道**（macOS/Linux OpenSSH 端口转发、Windows `russh`，私钥文件/密码认证、独立主机密钥缓存清除 `clear_ssh_known_host`，并扩展支持复用终端工作台 SSH 主机）；MySQL 客户端字符集与初始化 SQL；只读连接选项与各引擎会话/实例只读自动探测（自动禁用写入口与阻止 `TRUNCATE`/`.sql` 导入） |
| **数据库对象树、概览与表收藏 (`database`)** | 左侧可拖拽宽度（200–480px）对象树（支持 `@tanstack/react-virtual` 虚拟滚动、按名称 A→Z / Z→A 排序、基表与视图区分展示、库/schema 列表、右键/快捷操作）；数据库概览页（支持表名/注释 `Cmd/Ctrl+F` 实时搜索、表星标收藏及侧边栏收藏快捷栏与批量打开收藏）；新建/编辑/重命名/删除数据库或 schema（含 MySQL 字符集/排序规则修改与跨库迁移重命名）；可视化新建表（列、主键、MySQL 引擎、ClickHouse MergeTree 与 `ORDER BY`、注释 + SQL 预览）；删除表、清空表（`TRUNCATE` 约束错误可读提示 / SQLite `DELETE FROM`）；**例程（PROCEDURE / FUNCTION）** 列表/类型筛选/完整 DDL/删除（MySQL/PG/SQL Server）；**事件调度（EVENT）** 列表/DDL/启用停用/删除（MySQL/MariaDB）；**数据库级 `.sql` 文件导入/导出**（MySQL/PG 语句拆分含 dollar-quoted、SQL Server `GO` 批处理、ClickHouse 多行 DDL/`FORMAT Values`、进度事件 `sql-import-progress` / `sql-export-progress`、导出取消与每表行数上限保护） |
| **多标签表内容整合与数据浏览编辑 (`table`)** | 顶部可切换/关闭（含 `Shift+单击` 关闭）的表与 SQL 多标签栏，批量打开收藏延迟按需加载元数据；表内容按引擎能力动态呈现 **数据 / 结构 / 索引 / 触发器 / 外键 / 创建表 / SQL** 7 个页签；**表数据浏览**：虚拟滚动大表格（`VirtualDataTable`）、独立分页（1–10,000 行）与总行数异步统计（`Cmd/Ctrl+Shift+R` 刷新分页）、单列/多列排序与优先级调整、多条件 AND/OR Where 筛选器、列宽拖拽/列隐藏按「连接+库+表」持久化、表格高度拖拽持久化；**大字段按需加载**（MySQL/MariaDB 主键表 >4 KiB 文本/JSON/二进制先预览，详情/编辑/复制/导出按需拉取完整值 `query_full_rows`）；**数据读写**：表单新增行、单元格行内编辑（支持 `Tab` 连续导航编辑）、批量提交修改（`batch_update_rows`）、多选删除行；**复制与导出**：复制选中行为 INSERT SQL（可勾选字段）或可见列 JSON（含未提交编辑）；专用 Web Worker（`excelExport.worker.ts`）+ Tauri 原始二进制流式写盘导出 `.xlsx`（10 万行 / 32 MiB 上限、快照防竞态、单任务并发锁） |
| **表结构、索引、触发器与外键管理 (`table` / `index` / `trigger` / `foreignKey`)** | **表结构**：查看与编辑列定义（新增列含 MySQL `AFTER` 定位、修改列、删除列、MySQL 拖拽调整列物理顺序、重命名表、修改 MySQL 存储引擎）、所有结构变更先生成后端 SQL 预览再确认执行；**索引管理**：查看/创建/预览/删除（MySQL `INDEX`/`UNIQUE`/`FULLTEXT`/`SPATIAL` + `BTREE`/`HASH`、PG/SQLite/SQL Server 对应方法）；**触发器管理**：列表/查看完整定义/创建（`BEFORE`/`AFTER` + `INSERT`/`UPDATE`/`DELETE` + 预览）/删除；**外键管理**：列表、基于 **Mermaid** 的外键 ER 关系图可视化、向导式新建外键（`ON UPDATE` / `ON DELETE`）与删除（SQLite 自动降级只读查看） |
| **SQL 编辑器与上下文补全引擎 (`sql` + 18 个补全模块)** | 本地打包 **Monaco Editor**（多 SQL 标签独立保留文本与结果）；**18 个模块 SQL 上下文自动补全引擎**（词法/作用域/子句/表别名/`JOIN ON`/`UPDATE SET`/`INSERT`/系统 Schema/外键关联提示/按库命名空间缓存与变更自动失效，覆盖 5 大引擎）；`sql-formatter` 格式化全文或选中 SQL；多语句拆分执行（遇错即停、语句执行清单、10 万行 & 32 MiB 预算上限与分页结果表）；MySQL/PG 运行中查询主动取消（`cancel_query`）；**EXPLAIN / EXPLAIN ANALYZE**（覆盖 5 引擎方言）；高危语句（`TRUNCATE` / `DROP DATABASE` / `DROP SCHEMA`）二次确认；会话信息诊断面板；默认数据库/schema 快速切换；按连接持久化的**常用 SQL 片段**（`savedSqlStore`：保存/载入/载入并运行/删除） |
| **跨连接数据库对比与结构同步 (`databaseCompare`)** | 跨同类型已保存连接选择库/schema 批量对比物理表及字段（顺序、类型、可空、默认值、主键、extra、注释），展开查看字段级差异，3 工作表（摘要/表差异/字段差异）导出 Excel；**数据库结构同步**：单选/多选/全选可同步表、删除默认关闭、始终先由后端生成只读 SQL 预览与 SHA-256 计划指纹（含阻塞项/跳过项/风险标记）、执行前漂移校验、实时进度事件（`database-sync-progress`）、首错停止与自动重对比刷新 |
| **跨连接/跨类型数据同步与数据传输 (`dataTasks`)** | 事务安全的数据任务引擎（支持同类型合并/镜像同步与同类型/跨 4 类事务库 12 个有向组合 + ClickHouse 源的追加/替换传输，版本/权限/触发器/生成列/精度无损映射预检）；预览冻结加密快照（内存随机密钥，15 分钟有效、执行前目标锁定与漂移检测、64 MiB 缓冲预算、5 GiB 临时硬限、100 表上限）；关闭面板后台继续运行、任务历史回看、进度事件（`data-task-progress`）、安全取消与提交裁决、**窗口退出前未结束任务确认保护** |
| **命令面板、快捷键、崩溃诊断与基础体验 (`common`)** | 内置对象与动作命令面板（`CommandPalette`，快速搜索表/视图/库/连接/对比/同步/SQL）；快捷键帮助弹窗（`ShortcutsHelpModal`）；全局加载条；功能介绍弹窗（适配 Connect Studio 文案）；ErrorBoundary + 崩溃面包屑脱敏报告复制与可选 GitHub Issue 上报（`create_github_issue`） |
| **Rust 原生后端引擎（103 个命令 + 1,011 测试）** | 完整搬运 23 个命令模块、73 个数据库/连接池/SSH/对比/同步/数据任务引擎模块、加密与安全文件模块及 4 个本地补丁 crate（`mysql_async`、`tiberius`、`deadpool-sqlite`、`glib`），保留全部 **1,011 个 Rust 单元/集成测试** |

---

## 3. 目标目录结构规划

```text
connect-studio/
├── docs/plans/
│   ├── api-workspace-migration.md               # 已有：接口工作台迁移计划
│   ├── terminal-workspace-migration.md          # 已有：终端工作台迁移计划
│   ├── es-workspace-migration.md                # 已有：ES 工作台迁移计划
│   ├── redis-workspace-migration.md             # 已有：Redis 工作台迁移计划
│   └── db-workspace-migration.md                # 本计划文件
├── scripts/security/
│   └── patch-monaco-dompurify.mjs               # 新增：Monaco 0.55.1 内嵌 DOMPurify 3.5.1 安全补丁脚本
├── package.json                                 # 新增 antd、@ant-design/icons、@ant-design/v5-patch-for-react-19、@dnd-kit/*、dayjs、dompurify 3.5.1、mermaid、sql-formatter、write-excel-file、@tauri-apps/plugin-clipboard-manager；monaco-editor 统一升级至 0.55.1
├── tsconfig.json                                # 新增路径别名 @db/* -> ./src/workspaces/db/*
├── vite.config.ts                               # 新增 @db 路径别名、__APP_VERSION__ 定义、Vitest DB/Monaco 兼容 Mock 别名及 antd/dnd manualChunks
├── src-tauri/
│   ├── Cargo.toml                               # 新增 5 类数据库驱动、native-tls、bytes、libc、time、rand_core、pbkdf2、same-file、tauri-plugin-clipboard-manager、macOS objc2-foundation；rusqlite 0.43 追加 hooks 特性；声明 [patch.crates-io] 指向 vendor/*
│   ├── capabilities/default.json                # 补充 clipboard-manager:allow-write-text
│   ├── vendor/                                  # 新增：4 个本地补丁 crate（mysql_async、tiberius、deadpool-sqlite[升级依赖至 rusqlite 0.43]、glib）
│   └── src/
│       ├── lib.rs                               # 注册 db_ws 模块、tauri_plugin_clipboard_manager、macOS WebSmartInsertDeleteEnabled、DbAppState 初始化、on_window_event/RunEvent 退出数据任务保护与 103 个 DB 命令（总计 295 个命令）
│       ├── master_key.rs                        # KeyDomain 新增 DbVault 域（b"db-vault-v1"），全应用继续共用单个系统钥匙串主密钥
│       ├── http_client.rs                       # 已有：接口工作台 HTTP 引擎
│       ├── terminal/                            # 已有：终端工作台 Rust 后端
│       ├── es/                                  # 已有：ES 工作台 Rust 后端
│       ├── redis_ws/                            # 已有：Redis 工作台 Rust 后端
│       └── db_ws/                               # 新增：DB Connect Rust 后端完整收拢
│           ├── mod.rs                           # 导出 DbAppState、init_db_state、confirm_data_task_exit 与子模块
│           ├── lifecycle.rs                     # 退出确认决策状态机
│           ├── crypto/                          # AES-256-GCM 凭据加密（对接 crate::master_key::MasterKeyProvider -> KeyDomain::DbVault）
│           ├── terminal_ssh.rs                  # 新增：复用终端工作台 terminal.db SSH 主机的凭据动态解析桥接
│           ├── commands/                        # 23 个命令模块（103 命令；5 个重名命令改为 db_* 前缀）
│           ├── db/                              # 73 个核心模块（MySQL/PG/SQLite/SQLServer/ClickHouse/SSH 隧道/对比/结构同步/数据任务引擎）
│           ├── models/                          # 3 个领域模型模块（SshConfig 扩展可选 terminal_ssh_connection_id）
│           └── util/                            # 2 个安全文件系统与工具模块（统一落盘至 app_data_dir/db/）
└── src/
    ├── main.ts                                  # 移除旧 dbCtrl/newConnDlg/mock.ts，接入 initDbWorkspace，同步主题/徽标/快捷键/命令面板/终端 SSH 刷新
    ├── types/index.ts                           # 精简清理旧 db 原型类型，PaletteItem 新增可选 dbConnectionId
    ├── styles/main.css                          # 补充 .db-workspace-mount，清理已废弃的旧 db 原型与 #dlgMask 样式
    ├── views/
    │   ├── template.ts                          # 将 DB_SECTION 替换为 <section class="view db-ws is-on" data-ws="db"><div id="dbWorkspaceRoot" class="db-workspace-mount"></div></section>，移除 #dlgMask
    │   ├── data.ts                              # 收敛为跨工作台全局命令面板（syncDbConnections / syncRedisConnections / syncEsConnections），移除旧原型控制器
    │   ├── data.test.ts                         # 更新测试：验证五工作台均使用独立 React 挂载点及全局 ⌘K 同步真实 DB/Redis/ES 连接
    │   └── db.ts                                # 新增：DB React Root 挂载与宿主桥接控制器（DbController）
    └── workspaces/db/
        ├── DbWorkspace.tsx                      # 数据库工作台根组件（改造自 DB Connect App.tsx + main.tsx ConfigProvider，接入 @ant-design/v5-patch-for-react-19、主题/激活态/连接同步回调）
        ├── DbWorkspace.integration.test.tsx     # 新增：Connect Studio 宿主集成、主题同步、AntD React 19 兼容性与快捷键隔离测试
        ├── workspaceContext.tsx                 # 新增：DbWorkspaceActiveContext（工作台激活态与终端 SSH 回调上下文）
        ├── styles/
        │   ├── db-workspace.css                 # 作用域隔离后的主样式（.db-workspace-root + AntD Portal 变量作用域，消除 .app-rail/.app-shell/.app-brand 冲突）
        │   └── database-compare.css             # 作用域隔离后的数据库对比/同步弹窗样式
        ├── components/                          # 完整迁入全部 68 个组件（common/connection/database/databaseCompare/dataTasks/foreignKey/index/layout/sql/table/trigger）
        ├── hooks/                               # 完整迁入 11 个 Hook（键盘/错误处理接入 workspaceActive 守卫）
        ├── services/                            # tauriCommands.ts（更新 5 个重名命令 + 非 Tauri 浏览器预览降级） / dataTasks.ts / runtimeInfo.ts
        ├── stores/                              # 完整迁入 11 个 Zustand Store（themeStore 改为由宿主双向同步，不直接覆写 html data-theme 冲突项）
        ├── types/                               # 完整迁入 2 个类型定义文件
        ├── utils/                               # 完整迁入 66 个领域工具模块（含 18 个 SQL 补全模块、Monaco 配置、对比/同步/Excel 导出等）
        ├── workers/                             # excelExport.worker.ts
        └── __tests__/                           # 完整迁入 187 套 Vitest 测试与测试 Mocks
```

*(已退役待清理的旧原型文件：`src/data/mock.ts`、`src/utils/split.ts`)*

---

## 4. 关键融合与防冲突设计

### 4.1 宿主壳、布局收敛与全局命令面板融合

1. **彻底消除双层应用壳与高度溢出**：
   - DB Connect 原版 `.app-shell` 使用了 `height: 100vh`，在 Connect Studio 容器内改为 `height: 100%; min-height: 0;` 避免溢出；
   - **顶部标题栏（`AppTitlebar`）收敛**：移除重复的独立 `DB Connect` 应用大 Logo 按钮和重复的 `ThemeToggle`（由 Connect Studio 主侧栏统一主题按钮 + `⌘L` 双向驱动），保留核心高价值控件——「当前连接切换下拉胶囊（含多活连接切换/快速连接/管理/新建/断开）」「`⌘K` 搜索触发条」「快捷键帮助按钮」；
   - **子功能图标栏（`AppIconRail`）作用域化**：保留 DB Connect 48px 内部子导航栏（对象浏览器 / SQL 编辑器 / 结构对比 / 数据同步 / 表数据迁移 / 连接管理 / 快捷键），但将样式严格限定在 `.db-workspace-root .db-icon-rail`（避免与宿主 `.window > .app-rail` 冲突）；
   - **状态栏（`app-statusbar`）收敛**：完整保留连接状态、当前 `db.table`、SSH 标识、底部「数据库对比」「数据同步」「数据传输」「空闲超时设置」「功能介绍」入口；移除与 Connect Studio 全局 `tauri-plugin-window-state` 冲突的 `WindowLaunchSetting` 渲染及 `useWindowLaunchState()` 启动调用（保留源码与测试零回归）；
   - 将面向用户的默认空态标题与弹窗标题从 `DB Connect` 适配为 `Connect Studio · 数据库工作台`（保留全部测试依赖的 `aria-label` 与按钮文案）。
2. **侧边栏徽标与跨工作台 `⌘K` 实时联动**：
   - `DbWorkspace` 在初始加载及每次新增/编辑/删除/导入连接后，通过 `onConnectionsChange(savedConnections)` 回调通知 [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts)：
     - 实时更新 `#dbBadge` 显示真实已保存数据库连接数；
     - 同步推送给 `palCtrl.syncDbConnections(savedConnections)`，在终端/接口/ES 等其他工作台按 `⌘K` 时也能直接检索真实数据库连接并一键跳转连接。
3. **非 Tauri 浏览器预览降级**：
   - 在 `src/workspaces/db/services/tauriCommands.ts`、`dataTasks.ts` 等 IPC 入口增加 `isTauriRuntime()` 保护，在纯浏览器 `npm run dev` 模式下对 `list_saved_connections` / `list_connection_groups` / `get_runtime_info` / `get_table_column_settings` 返回安全空值，防止未捕获异常导致白屏（单测环境仍直走 `@tauri-apps/api/core` mock）。

### 4.2 Rust 后端命名冲突消解、依赖/补丁统一与存储隔离

经静态比对 Connect Studio（192 命令）与 DB Connect（103 命令），已识别并设计了 **6 处关键后端集成点**：

1. **精确消解 5 个 Tauri 命令名冲突（零测试破坏）**：
   - 经全量静态扫描，103 个 DB Connect 命令中仅有 **5 个** 与现有命令重名：
     - `test_connection`（与 `terminal::commands::ssh::test_connection` 冲突）→ **`db_test_connection`**
     - `save_connection`（与 `redis_ws::commands::connections::save_connection` 冲突）→ **`db_save_connection`**
     - `reorder_connections`（与 `terminal::commands::connection::reorder_connections` 冲突）→ **`db_reorder_connections`**
     - `export_connections`（与 `redis_ws::commands::connections::export_connections` 冲突）→ **`db_export_connections`**
     - `import_connections`（与 `redis_ws::commands::connections::import_connections` 冲突）→ **`db_import_connections`**
   - 其余 **98 个命令零冲突**，完整保留原名称与契约；且经全仓检索，这 5 个命令在 DB Connect 前端**仅集中于 `services/tauriCommands.ts` 单个文件调用**（187 套前端单测全部 mock 该服务层，无需批量修改测试）。
2. **数据目录与 `known_hosts` 物理隔离至 `app_data_dir/db/`**：
   - 将原 `app_data_dir/connections.json`、`app_data_dir/table-column-settings.json`、`app_data_dir/data_tasks/` 与原 `~/.db-connect/ssh_openssh_known_hosts` / `ssh_known_hosts.json` 统一收拢到专属安全子目录 **`app_data_dir/db/`**（`0o700` 目录权限），与终端（`terminal.db` + `app_data_dir/known_hosts`）、Redis（`app_data_dir/redis/`）、ES（`cs-es-*.json`）、接口（`connect-studio.db`）以及用户本机独立安装版 DB Connect 彻底物理隔离。
3. **接入 Connect Studio 统一主密钥（单钥匙串授权）**：
   - 在 [master_key.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/master_key.rs) 的 `KeyDomain` 中新增 `KeyDomain::DbVault`（HKDF info: `b"db-vault-v1"`）；
   - `db_ws::crypto` 在 `init_db_state(&app_handle, &master_key)` 初始化时缓存进程级派生密钥，通过 `MasterKeyProvider` 获取 32 字节 AES-256-GCM 密钥（仅触发一次全局系统钥匙串访问，绝不触碰独立版 `db-connect` 钥匙串项）；保留 `encrypt_with_key` / `decrypt_with_key` 供单元测试脱离钥匙串运行。
4. **Rust 依赖版本统一与 4 个本地补丁 Crate 整合**：
   - **`rusqlite` 与 `deadpool-sqlite` 统一（关键！）**：Connect Studio 使用 `rusqlite 0.43`（`libsqlite3-sys 0.40.0`），DB Connect 使用 `rusqlite 0.41.1`（`libsqlite3-sys 0.39.1`）。Cargo 禁止同一链接图中并存两个 `libsqlite3-sys`；因此：
     - 将根 `Cargo.toml` 中 `rusqlite` 特性合并为 `features = ["bundled", "functions", "hooks"]`（保留 `0.43`）；
     - 迁入 `src-tauri/vendor/deadpool-sqlite`，将其 `Cargo.toml` 内的 `rusqlite` 依赖升级为 `0.43`（并验证 `db_ws` 内 SQLite 调用在 `rusqlite 0.43` 下零警告编译通过）；
   - **`mysql_async`、`tiberius`、`glib` 补丁迁入**：将 `vendor/mysql_async`（新增 `Conn::disconnect_immediately` 防停顿结果集占满连接池）、`vendor/tiberius`（已对齐 `tokio-rustls 0.26.4` + `rustls 0.23.46` + `ring`，与 Connect Studio 现有版本 100% 匹配！）、`vendor/glib`（Linux GTK3 `RUSTSEC-2024-0429` 安全修复）迁入 `src-tauri/vendor/` 并在根 `Cargo.toml` 声明 `[patch.crates-io]`；
   - **其他依赖复用与对齐**：复用 `base64 0.22`、`tokio 1.53.3`、`reqwest 0.12`、`aes-gcm 0.10`、`sha2 0.10`、`uuid 1`、`tempfile 3`、`futures-util 0.3`、`tauri-plugin-dialog` 及非 macOS `russh 0.65`（Windows 确认包含 `flate2`/`ring`/`rsa` 特性）；新增 `mysql_async`、`deadpool-postgres`、`tokio-postgres`、`postgres-native-tls`、`deadpool-sqlite`、`bb8`、`bb8-tiberius`、`tiberius`、`clickhouse_rs`、`native-tls`、`bytes`、`libc`、`time`、`rand_core`、`pbkdf2`、`same-file`、`tauri-plugin-clipboard-manager` 与 macOS `objc2-foundation`。
5. **Tauri 实时事件流、插件与退出生命周期协同**：
   - DB Connect 使用的 4 个事件名（`data-task-progress`、`database-sync-progress`、`sql-import-progress`、`sql-export-progress`）与现有终端/Redis/ES 事件零冲突；
   - 在 `src-tauri/src/lib.rs` 中补充注册 `tauri_plugin_clipboard_manager::init()`、macOS 创建窗口前关闭 `WebSmartInsertDeleteEnabled`（修复 WebKit 智能粘贴自动补空格问题，同时惠及 ES/Redis/SQL 输入）、`DbAppState` 及 30 秒后台 `data_tasks.maintenance()` 协程；
   - **退出生命周期协同**：将 `lib.rs` 改为 `.build(context)?.run(|app, event| ...)`，在 `WindowEvent::CloseRequested` 与 `RunEvent::ExitRequested` 中调用 `db_ws::confirm_data_task_exit`——仅当存在活跃数据库同步/传输任务时拦截并弹出原生确认框，无活跃任务时立即放行，确保 ES 工作台前端 `onCloseRequested` 落盘钩子正常运行。
6. **SSH 隧道复用终端工作台 SSH 主机**：
   - 沿用 ES（[src-tauri/src/es/terminal_ssh.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/es/terminal_ssh.rs)）与 Redis（[src-tauri/src/redis_ws/terminal_ssh.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/redis_ws/terminal_ssh.rs)）的统一设计：`db_ws::models::types::SshConfig` 扩展可选字段 `terminal_ssh_connection_id: Option<String>`；
   - 新增 `src-tauri/src/db_ws/terminal_ssh.rs`，当连接绑定终端 SSH 主机时，在 `test_connection` / `connect` / `compare_databases` / `data_tasks` 建立隧道前动态从 `State<'_, Database>` 解密目标 SSH 主机凭据并复用 `app_data_dir/known_hosts`（前端仍只读 `list_connection_summaries`，不接触明文口令）；同时完整保留原 DB Connect 手动 SSH 填写模式以兼容历史加密导入文件和全部既有测试。

### 4.3 React 19 + Ant Design 5 兼容、CSS 严格作用域隔离与主题同步

经静态扫描，存在 **4 类高风险前端兼容与样式冲突点**，已全部设计根治方案：

1. **Ant Design 5 在 React 19 下的静态 API 兼容（关键！）**：
   - Connect Studio 使用 `react 19.1.0`，而 DB Connect 使用 `antd 5.22.0` 且在 12 个组件中共调用了 **58 处静态方法**（`Modal.confirm` / `Modal.error` / `Modal.warning` / `Modal.success` / `message.*`）。在 React 19 中，Ant Design 5 静态 API 默认依赖已移除的 `ReactDOM.render`；
   - **解法**：安装官方兼容包 `@ant-design/v5-patch-for-react-19`，并在 `src/workspaces/db/DbWorkspace.tsx` 顶部引入 `import "@ant-design/v5-patch-for-react-19";`，同时在集成测试与端到端验收中覆盖 `Modal.confirm` 与 `message.error` 真实渲染无警告、无报错。
2. **CSS 选择器与全局变量碰撞隔离**：
   - 静态扫描发现 `db-connect/src/App.css`（2,012 行）存在：
     - 全局 `:root, [data-theme="dark"]` / `[data-theme="light"]` 变量声明、全局 `*` / `html, body, #root` / `input, textarea` / `::-webkit-scrollbar` 重置规则；
     - 与宿主 `main.css` 冲突的类名：`.app-rail`、`.on`、`.view`；
     - 与 `es-workspace.css` 冲突的类名：`.app-shell`；
     - 与 `redis-workspace.css` 冲突的类名：`.app-brand`、`.app-shell`、`.app-status-dot`。
   - **隔离解法**：
     - 移除 `App.css` 中所有全局 `html` / `body` / `#root` / `*` / 全局 `::-webkit-scrollbar` 规则；
     - 将所有布局与业务规则重构至 `.db-workspace-root` 作用域下（如 `.db-workspace-root .app-shell`、`.db-workspace-root .db-icon-rail`、`.db-workspace-root ::-webkit-scrollbar*`）；
     - 将 DB Connect 的主题语义变量同时挂载在 `.db-workspace-root` 及 Ant Design Portal 浮层根容器（`.ant-modal-root, .ant-drawer, .ant-dropdown, .ant-select-dropdown, .ant-popover, .ant-tooltip, .ant-message`）上（随宿主 `html[data-theme="dark"]` / `[data-theme="light"]` 自动切换），确保所有弹窗/抽屉/下拉菜单/气泡 100% 保留完整深浅色样式且零外泄至其他四个工作台；
     - 将 `DatabaseCompareModal.css`（474 行）中所有规则限定在 `.db-compare-modal` / `.db-workspace-root` 下；
     - `main.tsx` 原先挂在 `document.body` 的 `MutationObserver`（禁用 macOS 自动大写/纠错）改为仅监听 `.db-workspace-root` 节点。
3. **深浅主题双向同步**：
   - DB Connect 原生配色本就采用与 Connect Studio 一致的靛蓝主题色板（`#4B5BF5` / `#7C89FF` 与中性灰表面），视觉无缝契合；
   - **移除** `db/stores/themeStore.ts` 中直接覆盖 `document.documentElement.setAttribute("data-theme", mode)` 的单向副作用（改为回调宿主的 `onThemeChange`），在 `DbWorkspace` 中将宿主传入的 `theme` prop 同步写入 `useThemeStore` 并驱动 Ant Design `<ConfigProvider theme={...}>` 与 Monaco 主题（`vs-dark` / `light`），实现宿主侧栏主题按钮与 DB 内 `Cmd/Ctrl+L` 完美双向同步。
4. **Monaco Editor 版本统一与 ES / DB 共存**：
   - 将 Connect Studio 的 `monaco-editor` 从 `0.52.2` 统一升级至 `0.55.1`（经校验 ES 工作台引用的全部 14 个 `contrib/*` 模块路径与 `editor.api`/`editor.worker.js` 在 `0.55.1` 中 100% 存在），同时迁入 `dompurify 3.5.1` 与 `scripts/security/patch-monaco-dompurify.mjs`（在 `postinstall` / `predev` / `prebuild` 自动校验并修补内嵌 DOMPurify 安全漏洞，ES 与 DB 两个工作台共同受益）；
   - `monacoSetup.ts`（DB）与 `monaco-runtime.ts`（ES）兼容共存：`setupMonacoEditor()` 保留已有 `self.MonacoEnvironment`（与 ES 共享同一个本地 `editor.worker.js?worker`），仅追加 `sql.contribution.js` 语言支持，不互相覆盖；
   - **切回 DB 工作台后 Monaco 尺寸重排**：当 `workspaceActive` 从 `false` 变为 `true` 且当前激活 SQL 标签页时，在 `requestAnimationFrame` 中触发 Monaco 布局重算，防止隐藏期间缩放窗口导致编辑器宽度异常；
   - **Web Worker 与 CSP 零冲突**：`excelExport.worker.ts` 与 Monaco Worker 均使用 `new Worker(new URL(..., import.meta.url), { type: "module" })`，Connect Studio 现有 CSP（`worker-src: 'self' blob:`、`child-src: 'self' blob:`、`script-src: 'self'`）已完全覆盖，无需放宽任何安全策略。

### 4.4 全局事件、快捷键与错误处理隔离

经全量扫描，DB Connect 内部共有 **6 处全局事件监听**，必须全部接入 `DbWorkspaceActiveContext`（仅当 `currentWs === "db"` 时响应）：

1. **DB 内部监听守卫（`workspaceActive`）**：
   - `DbWorkspace.tsx`：`Cmd/Ctrl + K`（打开内置 `CommandPalette`）；
   - `useKeyboardShortcuts.ts`：`Cmd/Ctrl + N`、`Cmd/Ctrl + R`、`Cmd/Ctrl + Shift + R`、`Cmd/Ctrl + D`、`Cmd/Ctrl + L`、`Cmd/Ctrl + /`；
   - `DatabaseOverview.tsx`：`Cmd/Ctrl + F` 与 `Escape`；
   - `TableContent.tsx`：捕获阶段 `Cmd/Ctrl + F`（切回表列表并聚焦搜索）；
   - `TableInspectorDrawer.tsx`：`Escape`；
   - `useGlobalErrorHandler.ts`：仅当 `workspaceActive` 为真时弹出 Ant Design `messageApi.error`，避免截取或重复播报终端/Redis/ES/接口工作台的异步错误。
2. **宿主 [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 快捷键精准协同**：
   - `Escape`：当 `currentWs === "db"` 且宿主弹窗（`#palMask.is-on`）未打开时，直接放行给 DB 内部的 Ant Design Modal / Drawer / CommandPalette / Overview 搜索框消费；
   - `Cmd/Ctrl + K`：当 `currentWs === "db"` 时放行给 DB 内置 `CommandPalette`（支持搜索表/视图/库/连接/动作）；在其他工作台（非终端/Monaco/Redis）按 `Cmd/Ctrl + K` 打开 Connect Studio 全局面板时，同步展示真实已保存数据库连接；
   - `Cmd/Ctrl + B`：当 `currentWs === "db"` 时转发给 `dbCtrl.toggleSidebar()` 折叠/展开 DB 左侧对象树/连接栏；
   - `Cmd/Ctrl + Enter`：当 `currentWs === "db"` 时放行给 Monaco SQL 编辑器执行 SQL；
   - `1`~`5` 切换工作台：现有 `hasModalOpen` 检测补充 `.ant-modal-wrap:not([style*="display: none"]), .ant-drawer-open`，确保在 DB 弹窗或抽屉内绝不误切工作台；补充 `inMonaco` 同时覆盖 `currentWs === "db"` 内的 `.monaco-editor`。

---

## 5. 分阶段实施步骤

### 阶段 1：工程依赖、安全补丁、构建/测试配置与 Cargo 整合
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`antd`、`@ant-design/icons`、`@ant-design/v5-patch-for-react-19`、`@dnd-kit/core`、`@dnd-kit/sortable`、`@dnd-kit/utilities`、`dayjs`、`dompurify@3.5.1`、`mermaid`、`sql-formatter`、`write-excel-file`、`@tauri-apps/plugin-clipboard-manager`；
   - 将 `monaco-editor` 升级锁定为 `0.55.1`；
   - 迁入 `scripts/security/patch-monaco-dompurify.mjs`，在 `postinstall` / `predev` / `prebuild` 中接入，并确保 `overrides` 锁定 `dompurify` 安全版本。
2. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json) 与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)：
   - 新增 `@db/*` 路径别名指向 `./src/workspaces/db/*`；
   - 定义 `__APP_VERSION__` 供 DB 运行时/崩溃报告使用；
   - 扩展 Vitest 条件别名（`isVitest`）：兼容 ES 既有 Monaco Mock（增加 `sql.contribution.js` 与 `editor.worker?worker` 匹配），并仅对 DB 内部 `monacoSetup.ts` / `SqlEditorLazy.tsx` 定向 Mock，同时在 [src/test/setup.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/test/setup.ts) 安全合并 `document.queryCommandSupported`、`getComputedStyle`、`HTMLCanvasElement.getContext('2d')` 与 `ResizeObserver` 兼容桩（确保不破坏接口/终端/ES/Redis 现有测试）；
   - 配置 `antd` / `@dnd-kit` 独立 `manualChunks` 保持首屏分包合理。
3. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml) 与 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json)：
   - 迁入 `src-tauri/vendor/{mysql_async,tiberius,deadpool-sqlite,glib}`，将 `vendor/deadpool-sqlite/Cargo.toml` 内的 `rusqlite` 版本升至 `0.43`；
   - 在 `Cargo.toml` 中合并 `rusqlite = { version = "0.43", features = ["bundled", "functions", "hooks"] }`，加入 5 类数据库驱动、TLS、加密、剪贴板插件与 macOS `objc2-foundation`，声明 `[patch.crates-io]`；
   - 在 `capabilities/default.json` 补充 `"clipboard-manager:allow-write-text"`（不放宽任何 CSP 或窗口危险权限）。

### 阶段 2：Rust 数据库引擎后端（103 命令与 1,011 测试）完整迁移
1. 更新 [src-tauri/src/master_key.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/master_key.rs)：
   - `KeyDomain` 新增 `DbVault`（info: `b"db-vault-v1"`）并补充对应单元测试。
2. 创建 `src-tauri/src/db_ws/` 目录，完整迁入 DB Connect 后端：
   - `mod.rs`（整理自 `db-connect/src-tauri/src/lib.rs`，导出 `DbAppState`、`init_db_state`、`confirm_data_task_exit`）；
   - `lifecycle.rs`、`crypto/`、`commands/`（23 文件）、`db/`（73 文件）、`models/`（3 文件）、`util/`（2 文件）。
3. 关键适配调整：
   - 将内部路径 `crate::...` 统一调整为 `crate::db_ws::...`，`tauri::State<'_, AppState>` 统一指向 `DbAppState`；
   - 重命名 5 个冲突命令：`db_test_connection`、`db_save_connection`、`db_reorder_connections`、`db_export_connections`、`db_import_connections`；
   - 将 `crypto/mod.rs` 接入 `MasterKeyProvider`（`KeyDomain::DbVault`），不再独立创建 `db-connect` 钥匙串项；
   - 将 `connections.json`、`table-column-settings.json`、`data_tasks/` 与 `ssh_*known_hosts*` 统一收拢至 `app_data_dir/db/`；
   - 新增 `src-tauri/src/db_ws/terminal_ssh.rs`，在 `SshConfig` 中扩展可选 `terminal_ssh_connection_id` 并在建立隧道时动态从终端 `Database` 解析加密凭据及复用 `app_data_dir/known_hosts`；
   - 适配 `rusqlite 0.43` 与 `base64 0.22` 任何细微 API 差异（确保零编译警告）。
4. 更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：
   - 引入 `mod db_ws;`；
   - macOS 启动前设置 `WebSmartInsertDeleteEnabled = false`；
   - 注册 `tauri_plugin_clipboard_manager::init()`、`DbAppState::new()`、`.setup` 中调用 `db_ws::init_db_state(&app_handle, &master_key)?` 与后台维护协程；
   - 注册全部 103 个 `db_ws::commands::*` 命令（总计 295 个 Tauri 命令）；
   - 接入 `WindowEvent::CloseRequested` 与 `RunEvent::ExitRequested` 的 `db_ws::confirm_data_task_exit` 保护。
5. 运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证全量 Rust 测试（HTTP + 终端 + ES + Redis + 新增 1,011 个 DB 单元/集成测试）全部通过。

### 阶段 3：前端基础层（types / services / stores / hooks / utils / worker）与作用域样式迁移
1. 迁入 `src/workspaces/db/types/`、`services/`、`stores/`、`hooks/`、`utils/`（含 18 个 SQL 补全模块）与 `workers/excelExport.worker.ts`：
   - `services/tauriCommands.ts`：将 5 个重名命令更新为 `db_*`，补充非 Tauri 浏览器预览降级保护，增加加载终端 SSH 主机列表命令封装（复用 `list_connection_summaries`）；
   - `stores/themeStore.ts`：剥离对 `document.documentElement` 的直接写入冲突，改为接收宿主同步并支持回调宿主切换主题；
   - `utils/monacoSetup.ts`：与 ES `monaco-runtime.ts` 兼容合并 `MonacoEnvironment`；
   - `hooks/useKeyboardShortcuts.ts` 与 `hooks/useGlobalErrorHandler.ts`：接入 `DbWorkspaceActiveContext` 守卫。
2. 新增 `src/workspaces/db/workspaceContext.tsx`，提供 `active`、`theme`、`onThemeChange`、`onOpenTerminalSsh` 与 `terminalSshRefreshSeq` 上下文。
3. 整理 `src/workspaces/db/styles/db-workspace.css` 与 `database-compare.css`：
   - 删除全局 `:root` / `html` / `body` / `#root` / `*` / 全局滚动条规则；
   - 全量收拢至 `.db-workspace-root` 与 Ant Design Portal 浮层选择器；
   - 消除 `.app-rail` / `.app-shell` / `.app-brand` / `.app-status-dot` 类名冲突；
   - 将 `.app-shell` 的 `100vh` 改为 `height: 100%; min-height: 0;`。

### 阶段 4：全部 68 个组件与 `<DbWorkspace />` 容器构建
1. 完整迁入 `src/workspaces/db/components/` 下全部 11 个子目录（`common`、`connection`、`database`、`databaseCompare`、`dataTasks`、`foreignKey`、`index`、`layout`、`sql`、`table`、`trigger`）：
   - `layout/AppTitlebar.tsx`：移除独立 `DB Connect` Logo 与重复 `ThemeToggle`，保留连接切换下拉胶囊、`⌘K` 触发条与快捷键按钮；
   - `layout/AppIconRail.tsx`：外层类名调整为 `db-icon-rail` 避免与宿主 `.app-rail` 冲突；
   - `connection/SshTunnelFields.tsx` 与 `ConnectionForm.tsx`：新增「复用终端 SSH 主机 / 手动配置 SSH」模式切换，提供终端主机下拉选择、刷新列表、前往终端管理入口，同时完整保留原有手动 SSH 表单；
   - `database/DatabaseOverview.tsx`、`table/TableContent.tsx`、`database/TableInspectorDrawer.tsx`：键盘监听接入 `workspaceActive` 守卫；
   - `sql/SqlEditor.tsx`：监听 `workspaceActive` 变化，切回 DB 工作台时在 `requestAnimationFrame` 中触发布局重算；
   - `common/ProjectIntroModal.tsx` 等弹窗适度统一品牌文案为 Connect Studio（保留测试语义属性）。
2. 编写 `src/workspaces/db/DbWorkspace.tsx`：
   - 顶部引入 `@ant-design/v5-patch-for-react-19`；
   - 整合 `<ErrorBoundary>` + `<ConfigProvider locale={zhCN} theme={...}>` + `<DbWorkspaceActiveContext.Provider>`；
   - 容器级绑定 `.db-workspace-root`、`onContextMenu` 守卫与容器级 `MutationObserver`（禁用 macOS 自动大写/纠错）；
   - 通过 `forwardRef` + `useImperativeHandle` 向宿主暴露 `openConnections`、`openNewConnection`、`openConnection(connectionId)`、`toggleSidebar`、`refreshTerminalSshHosts`；
   - 回调 `onConnectionsChange`（同步 `#dbBadge` 与全局 `⌘K`）与 `onThemeChange`（与主侧栏主题切换双向联动）；
   - 状态栏移除 `WindowLaunchSetting` 与启动期 `useWindowLaunchState()` 调用，避免干扰宿主 `tauri-plugin-window-state`。

### 阶段 5：Connect Studio 宿主集成与旧模拟原型彻底清理
1. 更新 [src/views/template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts)：
   - 删除 `renderDataWorkspaceSection`、`DB_SECTION` 与 `#dlgMask`；
   - 将 `data-ws="db"` 替换为 `<section class="view db-ws is-on" data-ws="db"><div id="dbWorkspaceRoot" class="db-workspace-mount"></div></section>`。
2. 新增 `src/views/db.ts`：封装 `initDbWorkspace` 挂载 `<DbWorkspace />` 并返回 `DbController`。
3. 清理并更新 [src/views/data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts)、[src/types/index.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/types/index.ts)、[src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 与 [src/styles/main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css)：
   - 移除已无引用的 `src/data/mock.ts`、`src/utils/split.ts`、`initDataWorkspace` 与 `initNewConnDialog`；
   - `initCommandPalette` 新增 `syncDbConnections(connections)` 与 `onSelectDb(connectionId?)`，统一检索真实 DB / Redis / ES 三类连接；
   - [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 用 `initDbWorkspace` 替换旧 `dbCtrl`，串联 `setWs`（`dbCtrl.setActive(name === "db")`）、`applyTheme`（`dbCtrl.setTheme(theme)`）、`#dbBadge`、`palCtrl`、终端主机变更时同步 `dbCtrl.refreshTerminalSshHosts()` 以及精准快捷键隔离；
   - 清理 [main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css) 中已废弃的旧 DB 原型样式，补充 `.db-workspace-mount { flex: 1; min-width: 0; min-height: 0; display: flex; }`；
   - 同步更新 [README.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/README.md) 与 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml) 的项目描述。

### 阶段 6：全量测试迁移与端到端回归验证
1. 完整迁入 DB Connect 的 **187 套 Vitest 测试**至 `src/workspaces/db/` 对应目录，并新增/更新：
   - `src/workspaces/db/DbWorkspace.integration.test.tsx`（主题双向同步、React 19 + AntD 静态 `Modal.confirm`/`message` 验证、非活跃态快捷键与错误处理隔离、连接数同步、终端 SSH 主机复用联动）；
   - 更新 [src/views/data.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.test.ts)（验证 5 工作台均挂载独立 React 容器、全局 `⌘K` 真实 DB / Redis / ES 连接路由）；
   - 核对 [cspPolicy.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/api/lib/cspPolicy.test.ts) 与 [tauriCsp.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/terminal/lib/tauriCsp.test.ts) 保持绿色通过。
2. 全量自动化验证：
   - `npm run test`（接口 + 终端 + ES + Redis + 宿主视图 + 新增 187+ 套 DB Vitest 测试全部通过）
   - `npm run build`（`tsc --noEmit && vite build` 零错误，确认 Monaco 0.55.1 Worker 与 `excelExport.worker.ts` 正常打包）
   - `cargo test --manifest-path src-tauri/Cargo.toml`（HTTP + 终端 + ES + Redis + 新增 1,011 个 DB Rust 测试全部通过）
3. 手动端到端验收（`npm run tauri dev` 及生产构建验证）：
   - **五工作台共存与视觉**：在「终端 / 数据库 / Redis / ES / 接口」间反复切换，浅/深色主题双向切换无串色、无 `.app-rail` 错位、无滚动条溢出、Ant Design Modal/Drawer/Dropdown/Message 在 React 19 下正常渲染；
   - **连接与安全**：MySQL / PostgreSQL / SQLite / SQL Server / ClickHouse 连接 CRUD、分组拖拽排序、TLS/SSL、手动 SSH 隧道与复用终端 SSH 主机、加密导入/导出、空闲超时断开与重启恢复；确认全应用仅触发一次系统钥匙串授权，`#dbBadge` 与全局 `⌘K` 同步准确；
   - **对象浏览与数据编辑**：数据库概览搜索/收藏/建表/编辑库/例程/事件/SQL 文件导入导出；多标签页切换、虚拟滚动分页/排序/Where 筛选/列宽偏好持久化、大字段按需加载、单元格编辑批量提交/删除、复制 SQL/JSON、Web Worker 导出 Excel；
   - **结构 / 索引 / 触发器 / 外键 / SQL**：表结构编辑与 SQL 预览、索引/触发器/外键管理与 Mermaid 关系图、Monaco SQL 编辑器上下文补全/格式化/EXPLAIN/取消查询/常用 SQL 片段；
   - **对比与数据任务**：跨连接数据库结构对比与漂移校验结构同步；跨连接数据同步与数据传输预览冻结、后台执行、进度推送、取消与窗口退出拦截确认；切走其他工作台再切回数据库工作台确认连接、标签页、草稿与后台任务完整保活。

---

## 6. 已确认决策

1. **本地数据目录与系统主密钥隔离（已确认：推荐方案）**：
   - 数据落盘至独立子目录 `app_data_dir/db/`（`connections.json`、`table-column-settings.json`、`data-tasks/`、`ssh_*known_hosts*`），凭据加密接入 Connect Studio 统一 `MasterKeyProvider`（新增 `KeyDomain::DbVault`，全应用保持单钥匙串授权且不触碰本机独立版 DB Connect 的配置与钥匙串）；历史连接通过内置密码加密导入/导出迁移。
2. **SSH 隧道来源策略（已确认：推荐方案）**：
   - 与 ES / Redis 工作台保持一致——支持直接选择「终端」工作台已维护的 SSH 主机（后端动态解密并共享 `app_data_dir/known_hosts`），同时完整保留原 DB Connect 手动 SSH 配置以兼容历史导入文件与既有测试。
3. **顶部标题栏与窗口启动设置收敛（已确认：推荐方案）**：
   - 移除与宿主壳重复的独立 `DB Connect` 应用 Logo、重复主题按钮（改为与主侧栏主题按钮及 `⌘L` 双向同步）以及与 `tauri-plugin-window-state` 冲突的 `WindowLaunchSetting`；保留连接切换胶囊、`⌘K` 搜索框、左侧子功能栏与完整状态栏工具入口。
4. **数据库工作台激活时 `Cmd/Ctrl + K` 与 `Cmd/Ctrl + B` 的归属（已确认：推荐方案）**：
   - 与 Redis 工作台一致——处于数据库工作台时，`Cmd/Ctrl + K` 优先打开 DB Connect 原生 `CommandPalette`（支持搜索表/视图/库/连接/动作），`Cmd/Ctrl + B` 折叠/展开左侧对象树/连接栏；在其他工作台按 `Cmd/Ctrl + K` 打开全局面板时同步展示并直达已保存的真实数据库连接。
