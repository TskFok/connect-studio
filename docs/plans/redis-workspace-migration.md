# Redis 工作台（Redis Workspace）完整功能搬运计划

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/redix`（v1.2.9）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标：将 Redix 的全部非 Cloud 生产级功能（Standalone / Sentinel / Cluster 连接与 TLS/mTLS/SSH 隧道、AES-256-GCM 凭据金库与主机密钥挑战核验、全二进制安全 Key Browser 与多格式解码 Worker、Hash/List/Set/ZSet/Stream/JSON/Array/VectorSet 深度读写、RediSearch 索引与向量/聚合查询、Workbench 命令工作台与 TimeSeries/Geo 可视化、独立持久 CLI 会话、Cluster 拓扑监控、实例概览与后台数据库分析、Slow Log / PubSub / Profiler 实时观测、Query Library 与连接标签、后台批量任务与快捷键命令面板）完整搬运到 Connect Studio 的「Redis」工作台，并与终端、数据库、Elasticsearch、接口工作台和平共存、视觉统一。

---

## 1. 现状对比与核心架构决策

### 1.1 两边现状差异

| 维度 | Connect Studio（当前） | Redix（参考项目 v1.2.9） |
| --- | --- | --- |
| 工作台格局与前端栈 | 五大平级工作台（`term` / `db` / `redis` / `es` / `api`）；Vite 8 + React 19 + TypeScript 5.8 + Zustand 5 + Tailwind CSS 3（`preflight: false`）+ React Router 7 + Monaco + xterm.js；`term`/`es`/`api` 已独立 React 挂载，`db` 与 `redis` 仍复用原生 DOM 原型 | Vite 7 + React 19 + TypeScript 5.8 + 原生语义化 CSS（13 个样式文件，原生浅/深双主题）+ `buffer` / `json-bigint` / `lz4js` / `msgpackr` / `protobufjs` + 结构化解码 Web Worker |
| Redis 模块现状 | 仅静态模拟原型：[template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L174-L186) 的 `REDIS_SECTION`、[mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts) 的模拟 Redis 条目与 [data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 的占位视图，无真实 Redis 连接、协议与数据读写能力 | 约 25,000+ 行前端代码（11 个功能子页、完整二进制安全 IPC 层、74 套 Vitest 单元/组件测试）+ 约 33,900 行 Rust 后端代码（128 个 Tauri 命令、302 个 Rust 单元/集成测试） |
| Rust 后端 | 64 个 Tauri 命令（`get_app_info` + 接口 `http_request` + 40 个终端命令 + 22 个 ES 命令）+ `keyring 4.1.2` + `ssh2 0.9.5` + `ring 0.17.14` + `rustls 0.23.46` + `tokio 1.53.3` + 9 个 Tauri 插件 | 128 个 Tauri 命令（连接/SSH/主机密钥/Browser/String 解码/集合/Stream/JSON/Array/VectorSet/Search/聚合/Workbench/CLI/拓扑/实例概览/后台分析/SlowLog/PubSub/Profiler/BulkTask/QueryLibrary/设置）+ `redis 1.5` + `flate2` + `tokio-rustls` + `rustls-native-certs` + `futures-util` |
| 本地持久化与安全 | 接口：`connect-studio.db`；终端：`terminal.db` + `app_data_dir/known_hosts`；ES：`cs-es-store.json` / `cs-es-hot.json`；三者共享 `com.connectstudio.desktop` 钥匙串命名空间 | `app_data_dir` 下 8 个私密 JSON/文本文件（`0o700` / Windows ACL）+ `CredentialVault`（`ring` AES-256-GCM + 系统 `keyring` 主密钥）+ 独立 `known_hosts` 与主机密钥挑战机制 |
| 权限与 CSP | 已配置严格 CSP（含 `worker-src: 'self' blob:`、`child-src: 'self' blob:`），已开启 `dialog:default`、`core:event:default` | 仅需 `core:default`、`core:event:default`（Pub/Sub 与 Profiler 事件流）与 `dialog:allow-open`（本地证书/私钥文件选择器），Connect Studio 现有权限与 CSP 已完全覆盖 |

### 1.2 核心架构方案：嵌入式独立 Redis React 工作台（与终端 / ES / 接口完全对称）

沿用 [api-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/api-workspace-migration.md)、[terminal-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/terminal-workspace-migration.md) 与 [es-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/es-workspace-migration.md) 验证成熟的架构模式，采用 **「主侧边栏五工作台格局不变 + Redis 工作台挂载独立 React 19 常驻根实例」** 方案：

1. **零破坏替换旧 Redis 原型**：
   - 将 [template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L174-L186) 中的 `REDIS_SECTION` 替换为干净的 React 挂载容器：
     `<section class="view redis-ws" data-ws="redis"><div id="redisWorkspaceRoot" class="redis-workspace-mount"></div></section>`；
   - **完整保留 `db`（数据库工作台，MySQL / PostgreSQL 原型）零破坏**：[data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 继续服务 `db` 工作台，`#dlgMask` 专用于数据库原型，移除 [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 中旧 `redisCtrl` 实例；
   - 顶栏/侧边栏 `#redisBadge` 动态展示真实已保存 Redis 连接数，宿主 `⌘K` 全局命令面板支持同步并直达真实 Redis 连接。
2. **模块化迁入 `src/workspaces/redis/` 与 `src-tauri/src/redis_ws/`**：
   - 前端将 Redix 全部 11 个功能子模块、基础组件、二进制安全 IPC 层、Web Worker、样式与 74 套 Vitest 测试完整迁入 `src/workspaces/redis/`，并配置独立路径别名 `@redis/*`；
   - Rust 后端将 Redix 全部 `commands`、`domain`、`persistence`、`redis`、`error` 模块收拢至 `src-tauri/src/redis_ws/`（避免外层目录名与第三方 `redis` crate 冲突，最大程度保持原模块结构与 302 个 Rust 测试完整可运行）。
3. **桥接挂载与常驻保活**：
   - 新增 `src/views/redis.ts`，使用 `createRoot()` 挂载 `<RedisWorkspace />`，向 `main.ts` 暴露标准控制器接口 `RedisController`（`setActive`、`setTheme`、`openConnections`、`openConnection`、`openNewConnection`、`toggleSidebar`、`closeModals`、`refreshTerminalSshHosts`、`destroy`）；
   - **常驻保活**：在「终端 / 数据库 / Redis / Elasticsearch / 接口」五个工作台之间切换时，`<RedisWorkspace />` 仅通过 `.stage > .view` 显隐，不卸载组件树，完整保留已建立的 Redis 连接、Browser 扫描列表与编辑态、独立 CLI 持久会话、Workbench 历史、Pub/Sub 与 Profiler 实时流以及进行中的后台批量删除/分析任务。

---

## 2. 完整功能搬运清单（对标 Redix v1.2.9）

| 模块 | 必须搬运的完整功能点 |
| --- | --- |
| **连接管理与安全传输 (`connections`)** | Standalone / Sentinel（多哨兵种子回退、主节点自动发现、独立认证、Sentinel TLS）/ Cluster（1~32 种子节点、`read_from_replicas`）三种拓扑；TLS / 自定义 CA PEM / 双向 mTLS 证书与可选跳过校验；SSH 隧道（Standalone/Sentinel 支持 Agent / Password / PrivateKey 内存或文件 + 私钥口令，支持组合 TLS，Cluster 自动防误配提示；支持与终端主机列表联动扩展）；严格 `known_hosts` 主机密钥校验与交互式 SHA-256 指纹挑战确认弹窗（`get_ssh_host_key_challenge` / `trust_ssh_host_key` / `discard_ssh_host_key` / `clear_ssh_known_hosts`）；连接 CRUD、连接测试、连接标签（key/value 筛选与无标签过滤）、无敏感信息 JSON 导出与容错导入（自动忽略并提示敏感字段）；AES-256-GCM 凭据金库（`CredentialVault`）+ 系统钥匙串主密钥 |
| **全二进制安全 Key Browser (`browser`)** | 任意二进制字节键名（含空键、NUL、非 UTF-8 字节）全链路无损处理（`binaryIpc` / `redisBytes`）；游标分页 SCAN、全量 SCAN、Cluster 跨全部主节点完整 SCAN；键列表与**可配置分隔符键树**（默认 `:`，最多 16 字符）一键切换、虚拟滚动大列表（`VirtualKeyRows`）、2/5/10/30 秒自动刷新（默认关闭，查看/编辑/隐藏窗口时自动暂停）；扫描过滤弹窗（模式/类型筛选）、DB 0–15 切换器（带切换中态保护）；新建键弹窗（含类型与 TTL）、改名、单删/多选批量删除、TTL 设置、键详情元信息、键集合 JSON 导入/导出（支持 `{base64}` 二进制线格式） |
| **全数据类型与多格式解码 (`browser` Details)** | **String**：原始字节读取/保存、UTF-8 / ASCII / Hex / Binary / Base64 / JSON 双向编辑、Gzip / Zlib / Deflate 压缩解压、隔离 Web Worker（`valueCodec.worker.ts`，超时 2s、4MiB 限制、并发 ≤2）只读解码 MessagePack（含 C# LZ4）、PHP Serialized、无 Schema Protobuf（含 `json-bigint` 精度保护），超大截断值禁止误保存；**Hash / List / Set / ZSet**：游标分页浏览、原位增量增删改、Hash 字段级 TTL、全二进制成员/字段支持；**Stream**：范围分页浏览、XADD/XDEL、Consumer Groups（XGROUP 创建/删除/SETID）、Consumers、Pending 分页与高级 XCLAIM（IDLE/TIME/RETRYCOUNT/FORCE/JUSTID）；**RedisJSON**：根文档与 JSONPath 读写/数组追加/删除、可折叠 `JsonTree` 节点定位与特殊键安全路径；**Array** 与 **Vector Set**：摘要/范围/扫描/元素读写与属性编辑、相似度检索与向量 Embedding 下载 |
| **RediSearch 索引与向量/聚合查询 (`search`)** | 自动检测模块能力（`get_module_capabilities`）；索引列表/详情/创建/删除（支持 HASH / JSON、`AS` 别名、FLAT / HNSW 向量字段完整参数与同连接版本校验）；可视化查询构建器（Text / Tag / Numeric / Geo 过滤与回填）；文档表格展示与查看关联索引；**向量相似度 KNN 搜索**（typed 二进制 PARAMS、FLOAT32/FLOAT64、K≤200、距离排序）；**FT.AGGREGATE 聚合查询面板** |
| **命令工作台 (`workbench`)** | 多行命令/批处理执行（`execute_command` / `execute_commands`、支持遇错继续开关、注释行忽略、`Ctrl/Cmd+Enter` 执行）；内置命令目录（`get_command_catalog`）与光标行智能补全提示（`CommandSuggestions`）、模块命令帮助；RESP 结构化结果查看（Raw / Text / JSON / 树表切换）；内置白名单 **TimeSeries / Geo 可视化图表**（有界 2,000 点 / 20 序列，形状异常自动回退原始结果）；按连接持久化的命令历史查询/回填/单删/清空 |
| **独立持久 CLI 会话 (`cli`)** | 独立专用 Socket 会话（`open_cli_session` / `execute_cli_command` / `close_cli_session`）；Standalone/Sentinel 完整持久连接态，Cluster 路由普通命令并前置拦截不支持的 Socket 状态命令（事务/WATCH/SELECT）；历史上下翻页、`Enter` 即时执行 |
| **Cluster 拓扑视图 (`topology`)** | 16,384 槽位分布、主从节点拓扑结构、角色/状态/延迟/内存/版本/总键数等节点指标提取与一键刷新（仅 Cluster 连接激活） |
| **实例概览与数据库分析 (`database` & `database-analysis`)** | **Database**：实例概览、实例详情（INFO 分段解析）、DB 0–15 键数分布与切换、120 点内存/OPS/客户端实时趋势图（默认关闭自动刷新）；**Database Analysis**：支持同步/后台可取消带总超时的键空间分析任务（`start_analysis_task` / `list_analysis_tasks` / `get_analysis_task` / `cancel_analysis_task`），按前缀/类型/过期分布统计内存与 Top Keys、基于阈值的可解释优化建议、历史分析记录持久化与对比趋势（`analysis_history`） |
| **运维观测 (`observability`)** | **Slow Log**：慢日志查询、清空、阈值与长度配置读写；**Pub/Sub**：实时订阅/模式订阅（Tauri `redix://pubsub/message` / `redix://pubsub/status` 事件流）、消息发布、暂停/恢复信息流与导出；**Profiler（MONITOR）**：实时命令流采集（`redix://profiler/event` / `redix://profiler/status`）、暂停缓冲与导出（Cluster 下自动提示受限） |
| **Query Library、后台批量任务与偏好 (`query-library` / `tasks` / `settings` / `shortcuts`)** | **Query Library**：保存常用命令模板 CRUD、搜索过滤、一键填充到 Workbench、版本化查询包 JSON 导入导出（`export_query_package` / `import_query_package`）；**Bulk Tasks**：选中键后台并发删除（最多 10,000 键、4 并发、20 条会话记录）、实时进度/取消/未知结果计数及完成通知刷新 Browser；**Settings**：主题、默认结果格式（Raw/Text/JSON）、SCAN 批量计数（10–10,000）、批量命令遇错继续开关；**ShortcutPalette**：工作区快速跳转与输入聚焦命令面板 |
| **Rust 原生后端引擎（128 个命令）** | 完整搬运 22 个命令模块、24 个领域模型模块、10 个持久化安全模块、27 个 Redis 传输/集群/观测引擎模块，保留全部 **302 个 Rust 单元/集成测试** |

---

## 3. 目标目录结构规划

```text
connect-studio/
├── docs/plans/
│   ├── api-workspace-migration.md               # 已有：接口工作台迁移计划
│   ├── terminal-workspace-migration.md          # 已有：终端工作台迁移计划
│   ├── es-workspace-migration.md                # 已有：ES 工作台迁移计划
│   └── redis-workspace-migration.md             # 本计划文件
├── package.json                                 # 新增 buffer、json-bigint、lz4js、msgpackr、protobufjs
├── tsconfig.json                                # 新增路径别名 @redis/* -> ./src/workspaces/redis/*
├── vite.config.ts                               # 新增 @redis 路径别名（保持现有 Vitest 与 Monaco 配置不变）
├── src-tauri/
│   ├── Cargo.toml                               # 新增 redis 1.5、flate2、futures-util、tempfile、tokio-rustls、rustls-native-certs、Windows windows-sys 与 dev-dep tauri test
│   └── src/
│       ├── lib.rs                               # 注册 redis_ws 模块、RedisAppState 初始化与 128 个 Redis 命令（总计 192 个命令）
│       ├── http_client.rs                       # 已有：接口工作台 HTTP 引擎
│       ├── terminal/                            # 已有：终端工作台 Rust 后端
│       ├── es/                                  # 已有：ES 工作台 Rust 后端
│       └── redis_ws/                            # 新增：Redix Rust 后端完整收拢（避免与 redis crate 命名冲突）
│           ├── mod.rs                           # 导出 RedisAppState、init_redis_state 与子模块
│           ├── error.rs                         # AppError 及序列化错误码/诊断信息
│           ├── commands/                        # 22 个命令模块（128 个命令；2 个重名命令改为 redis_delete_connection / redis_test_connection）
│           ├── domain/                          # 24 个领域模型与二进制编解码模块
│           ├── persistence/                     # 10 个持久化模块（独立 app_data_dir/redis/ 与 com.connectstudio.desktop 钥匙串）
│           └── redis/                           # 27 个 Redis 连接/Cluster/Sentinel/SSH/TLS/CLI/分析/观测引擎模块
└── src/
    ├── main.ts                                  # 替换旧 redisCtrl 为 initRedisWorkspace，同步主题/徽标/快捷键/命令面板
    ├── types/index.ts                           # 扩展 PaletteItem 可选 redisConnectionId，收敛 DataWorkspaceKind 为 "db"
    ├── data/mock.ts                             # 移除写死的模拟 Redis 连接与 PAL 中的模拟 Redis 项（保留 MySQL / PG 原型）
    ├── styles/main.css                          # 补充 .redis-workspace-mount 布局样式
    ├── views/
    │   ├── template.ts                          # 将 REDIS_SECTION 替换为 <section class="view redis-ws" data-ws="redis"><div id="redisWorkspaceRoot" class="redis-workspace-mount"></div></section>
    │   ├── data.ts                              # 命令面板新增 syncRedisConnections 联动，db 工作台零破坏
    │   ├── data.test.ts                         # 更新侧边栏与命令面板测试，验证 Redis 独立 React 挂载点与真实连接同步
    │   └── redis.ts                             # 新增：Redis React Root 挂载与宿主桥接控制器（RedisController）
    └── workspaces/redis/
        ├── RedisWorkspace.tsx                   # Redis 工作台根组件（改造自 Redix App.tsx，接入宿主主题/激活态/连接同步回调）
        ├── RedisWorkspace.integration.test.tsx  # 新增：Connect Studio 宿主集成、主题同步与快捷键隔离测试
        ├── workspaceContext.tsx                 # 新增：RedisWorkspaceActiveContext（工作台激活态与 Portal 容器/主题上下文）
        ├── styles/
        │   └── redis-workspace.css              # 作用域隔离后的 Redix 主样式（.redis-workspace-root / .redis-portal + Connect Studio 深浅色映射）
        ├── lib/                                 # tauri.ts / binaryIpc.ts / redisBytes.ts / localProductsApi.ts / pickLocalFile.ts / types.ts + 单测
        ├── components/                          # Select / Toast / useConfirmDialog / useFeedbackState / useTransientFeedback + 作用域化 CSS + 单测
        └── features/                            # 完整迁入全部 12 个功能目录（含 74 套 Vitest 测试）
            ├── connections/
            ├── browser/                         # 含 valueCodec.worker.ts 与结构化解码器
            ├── search/
            ├── workbench/
            ├── cli/
            ├── topology/
            ├── database/
            ├── database-analysis/
            ├── observability/
            ├── query-library/
            ├── tasks/
            ├── settings/
            └── shortcuts/
```

---

## 4. 关键融合与防冲突设计

### 4.1 宿主壳、五工作台导航与全局命令面板融合

1. **主侧边栏与徽标无缝衔接**：
   - Connect Studio 左侧 `app-rail` 已有独立的 Redis 图标按钮（`data-ws="redis"`、快捷键 `3`、`#redisBadge`），替换 `REDIS_SECTION` 后无需改动主侧边栏结构；
   - `RedisWorkspace` 在初始加载及每次新增/编辑/删除/导入连接后，通过 `onConnectionsChange(profiles)` 回调通知 `main.ts`：
     - 实时更新 `#redisBadge` 显示真实连接总数；
     - 同步推送给 `palCtrl.syncRedisConnections(profiles)`，使在其他工作台通过全局 `⌘K` 搜索时也能检索并一键跳转到指定 Redis 连接的 Browser 视图。
2. **去除双层 Logo 与 `100dvh` 裁切**：
   - Redix 原版 `.app-shell` 与 `.app-shell-home` 使用了 `height: 100dvh`，在 Connect Studio 容器内改为 `height: 100%; min-height: 0;` 彻底避免滚动溢出；
   - 移除 Redix 原版顶部/侧栏中冗长的 `AppBrand`（`"Redix / Redis desktop client"`）应用大标题，替换为紧凑的模块标识头（「Redis 工作台」+ 当前连接名 / 返回连接管理），与终端、ES、接口工作台视觉层级对齐；
   - 将面向用户的品牌文案中硬编码的 `Redix` 按需适配为 `Connect Studio`（同时保留所有 `aria-label`、按钮文案与交互结构以确保 74 套迁移测试与既有交互语义不回归）。
3. **非 Tauri 浏览器预览降级**：
   - 在 `src/workspaces/redis/lib/tauri.ts` 入口处增加 `isTauriRuntime()` 检测，在纯浏览器 `npm run dev` 模式下对 `list_connections` / `get_app_settings` / `list_connection_tags` 等初始读取返回安全空值或温和提示，防止未捕获异常导致白屏（单测环境仍直走 `@tauri-apps/api/core` mock）。

### 4.2 Rust 后端命名冲突消解、依赖统一与存储隔离

经静态比对 Connect Studio（64 命令）与 Redix（128 命令），发现并必须处理的 **4 处后端集成关键点**：

1. **精确消解 2 个 Tauri 命令名冲突**：
   - 冲突命令清单：
     - `delete_connection`（已被 `terminal::commands::connection::delete_connection` 占用）
     - `test_connection`（已被 `terminal::commands::ssh::test_connection` 占用）
   - 解法：在 `src-tauri/src/redis_ws/commands/connections.rs` 中将这两个命令分别重命名为 **`redis_delete_connection`** 与 **`redis_test_connection`**，并同步更新 `src/workspaces/redis/lib/tauri.ts`（第 160 / 174 行）及 3 个直接断言命令名的测试文件（`tauri.test.ts`、`clearSshKnownHosts.test.tsx`、`sshHostKeyConfirmation.test.tsx`）。其余 126 个 Redis 命令零冲突，完整保留原命令名与 IPC 契约。
2. **数据目录与 `known_hosts` 物理隔离**：
   - Connect Studio 终端工作台已占用 `app_data_dir/known_hosts` 与 `terminal.db`，ES 占用 `cs-es-store.json` / `cs-es-hot.json`，接口占用 `connect-studio.db`；
   - 在 `src-tauri/src/lib.rs` 的 `.setup(...)` 中，为 Redis 分配专属子目录 **`app_data_dir/redis/`**，再调用 `redis_ws::persistence::prepare_sensitive_storage(&redis_data_dir)` 并初始化 `RedisAppState::with_data_dir(profiles, secrets, redis_data_dir)`；
   - Redix 全部 8 个文件（`connections.json`、`connection-secrets.json`、`known_hosts`、`analysis-history.json`、`workbench-history.json`、`query-library.json`、`connection-tags.json`、`settings.json`）均落盘于 `app_data_dir/redis/`，既避免覆盖终端 `known_hosts`，又保证 `0o700` / Windows ACL 目录权限收敛仅作用于 Redis 专属目录。
3. **系统钥匙串金库隔离**：
   - 将 `SystemVaultKeyStore` 的 `keyring::Entry::new(...)` 统一为服务名 **`"com.connectstudio.desktop"`**、账户名 **`"redis-vault-master-key-v1"`**（与终端 `terminal-database-key-v1`、ES `es-secrets-vault` 同属 Connect Studio 命名空间且互不冲突，且绝不触碰本机独立版 Redix 的 `redix.vault` / `redix` 钥匙串条目）；
   - 将 `CredentialVault` 的 `legacy` 依赖在 Connect Studio 运行时注入空实现（不读取/删除独立版 Redix 的旧钥匙串），同时保留 `CredentialVault` 自身对 `legacy` 参数的泛型结构以完整通过原有加密与迁移单测。
4. **Rust 依赖与 `rustls` CryptoProvider 统一**：
   - 复用的现有依赖：`tokio 1.53.3`、`keyring 4.1.2`（`v1`）、`ring 0.17.14`、`rustls 0.23.46`、`ssh2 0.9.5`（`vendored-openssl`）、`base64 0.22`、`uuid 1`、`thiserror 2`、`tauri-plugin-dialog`；
   - 新增依赖：`redis = { version = "1.5", features = ["tokio-comp", "tokio-rustls-comp", "tls-rustls-insecure", "cluster-async"] }`、`flate2 = "1.1.9"`、`futures-util = { version = "0.3", default-features = false, features = ["std"] }`、`tempfile = "3"`、`tokio-rustls = "0.26.4"`、`rustls-native-certs = "0.8.3"`，以及 Windows 目标的 `windows-sys 0.61`；
   - **关键兼容性点 1（`rustls` CryptoProvider）**：Connect Studio 当前 `rustls` 使用 `default-features = false, features = ["ring", "std", "tls12"]`，而 Redix `standalone_transport.rs:498` 直接调用了 `rustls::crypto::aws_lc_rs::default_provider()`。迁移时统一改为 `rustls::crypto::ring::default_provider()`（并配置 `tokio-rustls` `default-features = false, features = ["ring", "tls12"]` 及验证 `redis` 1.5 特性），避免引入 `aws-lc-sys` 编译依赖导致跨平台构建膨胀或双 Provider 冲突；
   - **关键兼容性点 2（`tauri::test`）**：Redix 的 6 个 Rust 测试使用了 `tauri::test::mock_builder()` / `get_ipc_response()`，在 `src-tauri/Cargo.toml` 的 `[dev-dependencies]` 中声明 `tauri = { version = "2", features = ["test"] }`，保证 `cargo test` 完整通过而不影响生产二进制。
5. **Tauri 实时事件流兼容**：
   - Redix 使用的 4 个事件名（`redix://pubsub/message`、`redix://pubsub/status`、`redix://profiler/event`、`redix://profiler/status`）均带有独立协议前缀，与终端（`ssh_output_ready`、`diagnostic-log`、传输进度）及 ES（`tauri::ipc::Channel`）零冲突；Connect Studio 现有 `capabilities/default.json` 已开启 `core:event:default`，无需新增高危权限。

### 4.3 CSS 作用域严格隔离、Portal 样式与深浅主题双向同步

经静态扫描对比，Redix 的 13 个 CSS 文件存在三类高风险全局污染点：
- **全局 `:root` / `.theme-light` 变量污染**：`redix/src/styles.css` 在 `:root` 定义了 `--color-background`、`--color-surface`、`--color-border`、`--color-text`、`--color-primary` 等变量，会直接覆盖 `api-workspace` 的 `--color-*` 体系；
- **全局元素与滚动条重置**：`styles.css` 存在 `*`、`html/body/#root`、`button`、`input`、`select`、`textarea`、`::-webkit-scrollbar` 全局规则，会直接破坏宿主壳与其余四个工作台；
- **类名重叠与 5 处 `createPortal` 浮层**：与 `main.css` 重叠 `.field` / `.toast`，与 `es-workspace.css` 重叠 `.app-shell` / `.app-sidebar` / `.panel-heading`；且 `Toast`、`Select`、`useConfirmDialog`、`AddKey`、`ScanFilterDialog` 均通过 `createPortal(..., document.body)` 挂载在根节点之外。

**隔离与主题融合解法**：
1. **双根作用域隔离（`.redis-workspace-root` + `.redis-portal`）**：
   - 将 `styles.css` 及 12 个功能/组件 CSS 中的所有规则重构到 `.redis-workspace-root` 作用域下（移除全局 `html`/`body`/`#root`/`*` 规则，滚动条规则限定在 `.redis-workspace-root ::-webkit-scrollbar*`）；
   - 为 5 个 `createPortal` 浮层组件的最外层容器统一附加 `.redis-portal` 类（与终端工作台的 `.terminal-portal` 模式一致），在 `redis-workspace.css` 中对 `.redis-workspace-root, .redis-portal` 同步声明完整的语义变量与局部控件基础样式，保证下拉菜单、确认弹窗、新建键弹窗、扫描过滤弹窗与 Toast 样式 100% 完整且零外泄。
2. **主题变量映射与双向同步**：
   - **移除** Redix `App.tsx` 中操作 `document.documentElement.dataset.theme` 与 `classList`（含卸载时 `delete root.dataset.theme`！）的副作用，彻底防止污染宿主主题；
   - 在 `.redis-workspace-root` 与 `.redis-portal` 上根据宿主 `theme`（`[data-theme="light"]` / `[data-theme="dark"]`）将 `--color-*` 映射到 Connect Studio 统一浅/深色板（靛蓝主色 `#4B5BF5` / `#7C89FF` 与中性灰表面），与终端、数据库、ES、接口工作台视觉浑然一体；
   - Redis「设置」页修改主题时，通过 `onThemeChange` 回调通知 `main.ts` 的 `applyTheme()`；点击 Connect Studio 侧边栏主题按钮时，通过 `redisCtrl.setTheme(theme)` 实时同步 Redis 工作台。

### 4.4 全局快捷键、右键策略与 Web Worker 隔离

Redix 内部存在多处全局事件监听（`main.tsx` 的 `document` 级 `contextmenu` 禁用、`ShortcutPalette` 的 `window` 级 `Ctrl/Cmd+K` / `Ctrl/Cmd+1..4` / `Ctrl/Cmd+,` / `Ctrl/Cmd+Shift+F`、`AddKey` / `ScanFilterDialog` / `useConfirmDialog` 的 `document` 级 `Escape` 监听），必须严格按工作台激活态隔离：

1. **注入 `RedisWorkspaceActiveContext`**：
   - `ShortcutPalette` 监听 `keydown` 时首先校验 `workspaceActive`（即 `currentWs === "redis"`）：当处于终端、数据库、ES 或接口工作台时完全不拦截 `Ctrl/Cmd+K`、`Ctrl/Cmd+1..4`、`Ctrl/Cmd+,`、`Ctrl/Cmd+Shift+F`；
   - `contextmenu` 禁用从 `document` 收拢到 `.redis-workspace-root` 容器元素，不影响其他工作台。
2. **宿主 `main.ts` 快捷键精准协同**：
   - `Escape`：当 `currentWs === "redis"` 且宿主弹窗（`.mask.is-on`）均未打开时，放行给 Redis 内部的 `ShortcutPalette` / `useConfirmDialog` / `AddKey` / `ScanFilterDialog` / `Select` 自行消费；
   - `Cmd/Ctrl + K`：当 `currentWs === "redis"` 时，放行给 Redis 内置 `ShortcutPalette`（同时保留宿主在其他工作台按 `Cmd/Ctrl + K` 时可搜索真实 Redis 连接的能力）；
   - `Cmd/Ctrl + B`：当 `currentWs === "redis"` 时，转发给 `redisCtrl.toggleSidebar()` 折叠/展开 Redis 内部侧边栏（进入连接工作区后生效）；
   - `Cmd/Ctrl + Enter`：在 Redis 工作台内放行给 Workbench 命令编辑器；
   - `1`~`5` 切换工作台：现有 `hasModalOpen` 检测补充 `.shortcuts-backdrop, .confirm-dialog-backdrop, .modal-backdrop` 或确保 Redis 所有模态框均带 `role="dialog"`（经核对 Redix 对话框已规范使用 `role="dialog"`，可再做显式回归测试）。
3. **Web Worker 与 CSP 零冲突验证**：
   - `valueCodecApi.ts` 使用 `new Worker(new URL("./valueCodec.worker.ts", import.meta.url), { type: "module" })` 加载结构化解码 Worker（依赖 `buffer`、`json-bigint`、`lz4js`、`msgpackr`、`protobufjs`）；
   - Connect Studio 的 [tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json#L31-L32) 已配置 `"worker-src": "'self' blob:"` 与 `"child-src": "'self' blob:"`，且 `script-src` 保持严格 `'self'`，无需放宽任何 CSP 策略；需在 `npm run build` 后验证 Vite 8 打包产物中 Worker 正常生成且运行零报错。

---

## 5. 分阶段实施步骤

### 阶段 1：工程依赖、构建/路径别名与 Cargo 依赖整合
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`buffer`、`json-bigint`、`lz4js`、`msgpackr`、`protobufjs`。
2. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json) 与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)：
   - 新增 `@redis/*` 路径别名指向 `./src/workspaces/redis/*`；
   - 保持现有 `@terminal`、`@es` 与 Vitest Monaco Mock 别名零变更。
3. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml)：
   - 新增 `redis`（`1.5`，`tokio-comp`、`tokio-rustls-comp`、`tls-rustls-insecure`、`cluster-async`）、`flate2`、`futures-util`、`tempfile`、`tokio-rustls`、`rustls-native-certs`；
   - 新增 Windows 平台条件依赖 `windows-sys`；
   - 在 `[dev-dependencies]` 中补充 `tauri = { version = "2", features = ["test"] }`。
4. 核对 [src-tauri/tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json) 与 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json)（确认 `worker-src`、`core:event:default`、`dialog:default` 已满足 Redis 全部需求，不放宽任何安全基线）。

### 阶段 2：Rust Redis 后端（128 命令与 302 测试）完整迁移
1. 创建 `src-tauri/src/redis_ws/` 目录，完整迁入 Redix 后端：
   - `mod.rs`（整理自 `redix/src-tauri/src/lib.rs`，导出 `RedisAppState` 与 `init_redis_state(&app_handle)`）；
   - `error.rs`、`commands/`（22 文件）、`domain/`（24 文件）、`persistence/`（10 文件）、`redis/`（27 文件）。
2. 关键适配调整：
   - 将内部引用路径从 `crate::...` 调整为 `crate::redis_ws::...`（并检查 `tauri::State<'_, AppState>` 统一指向 `RedisAppState`）；
   - 将重名命令 `delete_connection` → `redis_delete_connection`、`test_connection` → `redis_test_connection`；
   - 将 `SystemVaultKeyStore` 钥匙串条目切换为 `("com.connectstudio.desktop", "redis-vault-master-key-v1")`，生产环境禁用独立版 `redix` 旧钥匙串回退；
   - 将 `standalone_transport.rs` 的 `rustls` Provider 统一适配为 `ring`（或与 `redis` 1.5 特性编译对齐）；
   - （若确认复用终端 SSH 主机）新增 `terminal_ssh` 桥接模块，支持从 `State<'_, Database>` 读取终端 SSH 主机凭据并复用 `app_data_dir/known_hosts`。
3. 更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：
   - 引入 `mod redis_ws;`；
   - 在 `.setup(...)` 中调用 `redis_ws::init_redis_state(&app_handle)?`（数据目录为 `app_data_dir/redis/`）；
   - 在 `invoke_handler` 中注册全部 128 个 `redis_ws::commands::*` 命令（总计 192 个 Tauri 命令）。
4. 运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证全量 Rust 编译与测试（HTTP + 终端 + ES + 新增 302 个 Redis 单元/集成测试）全部通过。

### 阶段 3：前端基础层、二进制 IPC、解码 Worker 与作用域样式迁移
1. 迁入 `src/workspaces/redis/lib/` 全部 6 个核心库（`types.ts`、`redisBytes.ts`、`binaryIpc.ts`、`tauri.ts`、`localProductsApi.ts`、`pickLocalFile.ts`）：
   - `tauri.ts` 将 `deleteConnection` / `testConnection` 对应命令更新为 `redis_delete_connection` / `redis_test_connection`；
   - 增加非 Tauri 浏览器预览降级保护。
2. 迁入 `src/workspaces/redis/components/` 全部基础组件（`Select`、`Toast`、`useConfirmDialog`、`useFeedbackState`、`useTransientFeedback`）：
   - 为 `Select`、`Toast`、`useConfirmDialog` 的 Portal 根节点附加 `.redis-portal` 类名；
   - 接入 `RedisWorkspaceActiveContext` 保护全局键盘监听。
3. 新增 `src/workspaces/redis/workspaceContext.tsx`，提供 `active` 与 `theme` 上下文。
4. 整理 `src/workspaces/redis/styles/redis-workspace.css`（整合原 `styles.css` 与组件/功能局部 CSS 的变量体系）：
   - 移除全局 `:root` / `html` / `body` / `*` / `::-webkit-scrollbar` 污染规则；
   - 全量收拢至 `.redis-workspace-root` 与 `.redis-portal`；
   - 完成浅/深双主题变量向 Connect Studio 统一色板的映射；
   - 将 `.app-shell` 的 `100dvh` 改为 `height: 100%; min-height: 0;`。

### 阶段 4：全部 12 个功能模块与 `<RedisWorkspace />` 容器构建
1. 完整迁入 `src/workspaces/redis/features/` 下全部 12 个功能模块：
   - `connections/`（连接列表、表单、标签、SSH 主机密钥确认弹窗；支持向宿主同步连接列表与打开指定连接）；
   - `browser/`（键列表、键树、虚拟行、扫描过滤、DB 切换、导入导出、批量动作、AddKey、KeyDetails、StringValueEditor、valueCodec.worker.ts、CollectionDetails、JsonTree/JsonPathEditor、StreamEntries/ConsumerGroups/AdvancedPanel、ArrayDetails、VectorSetDetails；为 `AddKey` 与 `ScanFilterDialog` 的 Portal 附加 `.redis-portal`）；
   - `search/`（SearchPage、SearchQueryBuilder、SearchDocumentTable、VectorIndexOptions、VectorSearchPanel、AggregatePanel）；
   - `workbench/`（WorkbenchPage、CommandInput、CommandSuggestions、CommandResult、RespResult、BuiltinVisualization）；
   - `cli/`（CliPage）；
   - `topology/`（TopologyPage）；
   - `database/`（DatabasePage、InstanceTrends）；
   - `database-analysis/`（DatabaseAnalysisPage、AnalysisHistory、AnalysisRecommendations、AnalysisTrends）；
   - `observability/`（ObservabilityPage、usePausedFeed、observabilityExport）；
   - `query-library/`（QueryLibraryPage、QueryPackage）；
   - `tasks/`（BulkTaskPanel、StartBulkDeleteButton）；
   - `settings/`（SettingsPage，主题变更同步回调宿主）与 `shortcuts/`（ShortcutPalette，接入 `workspaceActive` 守卫）。
2. 编写 `src/workspaces/redis/RedisWorkspace.tsx`：
   - 改造自 Redix `App.tsx`，移除对 `document.documentElement.dataset.theme` 的直接写入/清理；
   - 容器级绑定 `.redis-workspace-root` 与 `onContextMenu` 守卫；
   - 通过 `forwardRef` + `useImperativeHandle` 向宿主暴露 `openConnections`、`openNewConnection`、`openConnection(connectionId)`、`toggleSidebar`、`closeModals`；
   - 回调 `onConnectionsChange`（同步 `#redisBadge` 与全局 `⌘K`）与 `onThemeChange`（与顶栏主题切换双向联动）；
   - 支持侧边栏折叠/展开状态（响应宿主 `Cmd/Ctrl+B`）。

### 阶段 5：Connect Studio 宿主集成与旧原型清理
1. 更新 [src/views/template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts)：
   - 删除 `REDIS_SECTION` 静态 HTML 模板；
   - 替换为 `<section class="view redis-ws" data-ws="redis"><div id="redisWorkspaceRoot" class="redis-workspace-mount"></div></section>`；
   - 简化 `DataWorkspaceSectionConfig`（仅服务 `db` 原型，保持数据库工作台零破坏）。
2. 新增 `src/views/redis.ts`：封装 `initRedisWorkspace` 挂载 `<RedisWorkspace />` 并返回 `RedisController`。
3. 更新 [src/types/index.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/types/index.ts)、[src/data/mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts) 与 [src/views/data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts)：
   - `PaletteItem` 新增可选 `redisConnectionId?: string`；
   - 从 `createMockConns()` 与 `PAL` 移除硬编码的模拟 Redis 连接与模拟 Redis key（保留 MySQL / PostgreSQL 模拟项）；
   - `initCommandPalette` 新增 `syncRedisConnections(profiles)`，在全局 `⌘K` 面板中动态注入真实 Redis 连接，点击触发 `onSelectRedis(connectionId)` 切至 Redis 工作台并直达该连接。
4. 更新 [src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 与 [src/styles/main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css)：
   - 用 `initRedisWorkspace` 替换旧 `redisCtrl`，联动 `setWs`（`redisCtrl.setActive(name === "redis")`）、`applyTheme`（`redisCtrl.setTheme(theme)`）、`#redisBadge` 与 `palCtrl`；
   - 完善 `keydown` 快捷键隔离（Redis 激活时 `Escape`、`Cmd/Ctrl+K`、`Cmd/Ctrl+B`、`Cmd/Ctrl+Enter`、`1`~`5` 弹窗保护）；
   - 兼容 `?ws=redis` 与 `?p=redis` 调试参数；
   - 补充 `.redis-workspace-mount { flex: 1; min-width: 0; min-height: 0; display: flex; }` 并更新 [README.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/README.md)。

### 阶段 6：全量测试迁移与端到端回归验证
1. 完整迁入 Redix 的 **74 套 Vitest 单元/组件测试** 至 `src/workspaces/redis/` 对应目录（同步更新 3 处重命名命令断言 `redis_delete_connection` / `redis_test_connection`），并新增：
   - `src/workspaces/redis/RedisWorkspace.integration.test.tsx`（主题双向同步、非活跃态快捷键隔离、连接数同步、Portal 作用域验证）；
   - 更新 [src/views/data.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.test.ts)（验证 5 工作台结构、`#redisWorkspaceRoot` 挂载点及全局 `⌘K` 真实 Redis 连接路由）。
2. 全量自动化验证：
   - `npm run test`（接口 + 终端 + ES + 数据库视图 + 新增 74+ 套 Redis Vitest 测试全部通过）
   - `npm run build`（`tsc --noEmit && vite build` 零错误，确认 `valueCodec.worker.ts` 正常打包）
   - `cargo test --manifest-path src-tauri/Cargo.toml`（HTTP + 终端 + ES + 新增 302 个 Redis Rust 测试全部通过）
3. 手动端到端验收（`npm run tauri dev` 及生产构建验证）：
   - **五工作台共存与视觉**：在「终端 / 数据库 / Redis / ES / 接口」间反复切换，浅/深色主题双向切换无串色、无滚动条溢出、各 Portal 浮层样式完整；
   - **连接与安全**：Standalone / Sentinel / Cluster 连接 CRUD、TLS/mTLS、SSH 隧道与主机密钥指纹弹窗、标签过滤、JSON 导入导出，重启后连接与凭据自动恢复，`#redisBadge` 与全局 `⌘K` 同步准确；
   - **Browser 与解码**：普通键与二进制键 SCAN、键树切换、自动刷新、String 多格式编解码（含压缩与 Worker 解码 MessagePack/PHP/Protobuf）、Hash/List/Set/ZSet/Stream（含 Consumer Groups & Pending）/JSON 树/Array/VectorSet 读写、后台批量删除任务；
   - **Search / Workbench / CLI / 运维**：RediSearch 索引创建与向量/聚合查询；Workbench 批处理/补全/TimeSeries & Geo 图表；CLI 独立持久会话；Cluster 拓扑；实例概览趋势与可取消后台数据库分析；Slow Log / PubSub / Profiler 实时事件流；Query Library 查询包导入导出；切走再切回 Redis 工作台确认会话与实时流保活不断开。

---

## 6. 已确认决策

1. **本地数据目录与系统钥匙串隔离（已确认：推荐方案）**：
   - 使用独立目录 `app_data_dir/redis/` 与统一钥匙串条目（`com.connectstudio.desktop` / `redis-vault-master-key-v1`），与独立版 Redix 以及终端/ES/接口数据彻底隔离；老 Redix 连接可通过内置 JSON 导入/导出迁移。
2. **SSH 隧道来源策略（已确认：使用终端工作台已维护的 SSH 主机）**：
   - Redis 连接的 SSH 隧道直接复用「终端」工作台 `terminal.db` 中维护的 SSH 主机列表（前端仅读取 `list_connection_summaries`，不接触明文密码/私钥口令）；
   - 连接配置 `SshConfig` 扩展可选 `terminal_ssh_connection_id` 字段：当绑定终端 SSH 主机时，Rust 后端在建立/测试连接时直接从 `State<'_, Database>` 解密目标 SSH 主机凭据并动态解析连接参数，与终端共享 `app_data_dir/known_hosts` 主机密钥信任库（未信任主机支持交互式指纹核验并写入 `known_hosts`，指纹变更立即中止）；
   - Redis 连接表单开启 SSH 隧道时提供「选择终端 SSH 主机」「刷新主机列表」「前往终端管理 SSH 主机」入口；同时向下保留原 Redix 手动 SSH 兼容路径以兼容历史导入文件与既有测试。
3. **Redis 工作台激活时 `Ctrl/Cmd + K` 的归属（已确认：推荐方案）**：
   - 当处于 Redis 工作台时，`Ctrl/Cmd + K` 优先打开 Redix 原生 `ShortcutPalette`（支持快速切换 11 个子页及聚焦输入框）；在其他工作台按 `Ctrl/Cmd + K` 打开 Connect Studio 全局面板时，同步展示并支持一键直达已保存的真实 Redis 连接。
4. **视觉配色融合策略（已确认：推荐方案）**：
   - 将 Redis 工作台的 `--color-*` 变量映射到 Connect Studio 统一浅/深色板（靛蓝主色 `#4B5BF5` / `#7C89FF` 与中性灰表面），并在侧边栏主题按钮与 Redis「设置」页之间双向同步。
