# 数据工作台 · Elasticsearch 完整功能搬运计划

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/esx`（v1.4.6）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标：将 ESX 的全部核心功能（多连接与可复用 SSH 通道管理、系统钥匙串统一凭据金库、4 种 TLS 安全模式、基于 Monaco Editor 的 Kibana Dev Tools 风格 Console 与智能补全/校验引擎、按连接隔离的请求/标签/加密导入导出、集群运维治理 Admin 面板、按需缓存的服务器状态监控 Status 面板、原生流式背压 AI 分析/生成助手、脱敏错误日志诊断、Rust 原生 HTTP/SSH/AI 传输层与冷热分区持久化）完整搬运到 Connect Studio「数据」工作台的 Elasticsearch 模块中，并与数据工作台首页（MySQL / PostgreSQL / Redis 原型）、终端工作台、接口工作台和平共存、视觉统一。

---

## 1. 现状对比与核心架构决策

### 1.1 两边现状差异

| 维度 | Connect Studio（当前） | ESX（参考项目 v1.4.6） |
| --- | --- | --- |
| 前端技术栈 | Vite 8 + React 19 + TypeScript 5.8 + Zustand 5 + Tailwind CSS 3（`preflight: false`）+ React Router 7 + Radix UI + xterm.js（终端与接口工作台已独立 React 挂载，数据工作台仍为原生 DOM） | Vite 7 + React 19 + TypeScript 5.8 + React Router 7 + Tailwind CSS 3 + TanStack Query 5 + TanStack Virtual 3 + Monaco Editor 0.52 + Lucide + Sonner |
| Elasticsearch 现状 | 仅静态模拟原型：[mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts#L105-L149) 的硬编码 `PROTO.es` 视图与 `createMockConns()` 中的模拟 ES 条目，[data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 无真实连接与查询能力 | 约 23,800+ 行生产级前端代码（7 页面、35 组件、65 个领域库、7 组类型定义）+ 96 套 Vitest 单元/组件测试 + 77 个 Rust 单元与安全测试 |
| Rust 后端 | 42 个 Tauri 命令（`get_app_info` + 接口 `http_request` + 40 个终端 SSH/SFTP/文件传输命令）+ `keyring 4.1.2` + `reqwest 0.12` + `rusqlite` + 8 个 Tauri 插件 | 19 个 Tauri 命令（钥匙串凭据金库、ES 直连 HTTP 代理与连接校验、SSH 隧道代理与指纹校验、AI 同步/流式背压代理）+ `http_client_pool` / `http_response_reader` / `ssh_transport` / `ai_stream` + `ssh2` + `rustls` + `tauri-plugin-store` |
| 本地持久化与安全 | 接口：`tauri-plugin-sql`（`connect-studio.db`）；终端：`rusqlite`（`terminal.db`）+ `keyring`（`com.connectstudio.desktop` / `terminal-database-key-v1`） | `tauri-plugin-store` 冷热双分区（`esx-store.json` / `esx-hot.json`）+ 关闭窗口前 `onCloseRequested` 强制落盘 + 系统钥匙串统一金库（`SecretsVault`） |
| 权限与 CSP | 严格 CSP（`script-src: 'self'`，`assetProtocol` 已启用，无 `worker-src`/`child-src`），无 `store:default` 与 `core:window:allow-destroy` | 需要 Monaco Editor Web Worker 所需的 `worker-src: 'self' blob:` / `child-src: 'self' blob:`，以及 `store:default`、`core:window:allow-destroy` |

### 1.2 核心架构方案：数据工作台内嵌独立 ES React 子树（与终端/接口对称）

沿用 [api-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/api-workspace-migration.md) 与 [terminal-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/terminal-workspace-migration.md) 已验证成功的模式，采用 **「数据工作台保留统一连接首页 + Elasticsearch 挂载独立 React 19 常驻子视图」** 方案：

1. **三视图平级共存于 `data-ws="data"`**：
   - 在 [template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L76-L218) 的 `<section class="view" data-ws="data">` 下新增第三个子视图 `<div class="view es-ws" data-dview="es"><div id="esWorkspaceRoot" class="es-workspace-mount"></div></div>`，与 `data-dview="home"`（数据工作台首页）和 `data-dview="focus"`（MySQL / PostgreSQL / Redis 现有原型）平级。
   - **保留 MySQL / PostgreSQL / Redis 零破坏**：非 ES 类型仍走原有 `focus` 视图，为后续逐个替换其他数据库引擎预留清晰边界。
2. **模块化迁入 `src/workspaces/es/` 与 `src-tauri/src/es/`**：
   - 前端将 ESX 的全部页面、组件、Provider、领域库、类型定义、Monaco 运行时与样式完整迁入 `src/workspaces/es/`，并配置独立路径别名 `@es/*`。
   - Rust 后端将 ESX 的 19 个命令与 4 个传输/安全子模块整体收拢至 `src-tauri/src/es/` 命名空间下（与现有 42 个命令零重名冲突，完整保留命令名与 IPC 契约）。
3. **桥接挂载与内部 `MemoryRouter`**：
   - 新增 `src/views/es.ts`，使用 `createRoot()` 挂载 `<QueryClientProvider>` + `<AppStateProvider>` + `<EsWorkspace />`（内部使用 `MemoryRouter` 替代 `HashRouter`，避免污染 Connect Studio 的 `?ws=...` 查询参数）。
   - 向 `data.ts` 与 `main.ts` 暴露标准控制器接口 `EsController`（`setActive`、`setTheme`、`openConnections`、`openNewConnection`、`openConnection`、`toggleSidebar`、`closeModals`、`destroy`）。
   - **常驻保活**：在数据工作台首页、ES 视图、终端工作台、接口工作台之间切换时，`<EsWorkspace />` 仅通过 `.view` 显隐，不卸载组件树，完整保留 Monaco 编辑器状态、未保存草稿、React Query 缓存与进行中的 AI/ES 任务。
4. **数据工作台首页与真实 ES 连接双向联动**：
   - `EsWorkspace` 在加载或变更连接/SSH 配置时，通过 `onConnectionsChange` 回调将真实持久化的 `ConnectionProfile[]` 同步给 `data.ts`；
   - `data.ts` 用真实 ES 连接替换 `createMockConns()` 中的模拟 ES 数据（同时保留 MySQL / PG / Redis 模拟条目）：
     - 在数据首页或 `⌘K` 命令面板点击任意 ES 连接 → 直接进入 `data-dview="es"` 并打开该连接的 **Console 工作台**（`/console?workspace=1`）；
     - 在数据首页点击「Elasticsearch 管理」入口，或在「新建数据连接」弹窗中选择 Elasticsearch 后点击「前往完整 ES 连接配置」→ 直接进入 `data-dview="es"` 的 **连接管理页**（`/connections`），享受完整的认证/TLS/SSH 通道/加密导入导出能力；
     - 在 ES 内部侧边栏（连接管理页与 Console 页）均提供「← 返回数据工作台」按钮，一键回到 `data-dview="home"`。

---

## 2. 完整功能搬运清单（对标 ESX v1.4.6）

| 模块 | 必须搬运的完整功能点 |
| --- | --- |
| **连接与 SSH 通道管理 (`/connections`)** | 多 ES 连接 CRUD（新建/编辑/删除确认/测试连通性/一键进入 Console）；认证方式支持 `Basic`（用户名+密码）、`ApiKey`、`Bearer Token`；4 种 TLS 安全模式（`default` 系统信任链、`insecure` 跳过校验 + 生产环境额外防误操护栏、`caCertificate` 自定义 CA PEM、`certificateFingerprint` SHA-256 证书指纹锁定）；环境标记（`dev`/`test`/`staging`/`prod`）与 `readonly` 只读开关；URL 凭据拦截与同源校验；可复用独立 SSH 通道（`SshProfile`）CRUD 与握手测试，支持密码与私钥认证（原生文件选择器默认 `~/.ssh`）、强制主机密钥 SHA-256 指纹校验（`trustOnFirstUse` / `strict`，指纹变更发送凭据前立即中止）、防 SSH 隧道误配自定义 CA/指纹模式；未保存表单离开确认（Dirty Guard）；连接与 SSH 通道加密导出/导入（AES-GCM 密码加密文件） |
| **Console 请求工作台 (`/console`)** | Kibana Dev Tools 风格单请求编辑器（`METHOD /path` + JSON / NDJSON 请求体，支持多请求文本解析与一键格式化）；本地打包 **Monaco Editor** + Web Worker：自定义 `es-console` 语法高亮、括号匹配、字段代码折叠、查找替换、`⌘D` 删行、`⇧⌥F` 格式化、浅/深色主题联动；工具栏支持运行并保存（`⌘Enter`）、取消运行中请求、插入常用 ES 请求模板（`ConsoleTemplateDialog`）、写/删危险请求安全分级弹窗确认与 `readonly` 保护、`_search` 超大 `size` 风险警告、快捷键帮助弹窗（`?` / `⌘/`）；可拖拽请求/响应分栏比例持久化与小屏抽屉侧栏 |
| **Console 智能补全与实时校验（12 个模块）** | 自动补全 HTTP 方法、ES 常见 API 路径与版本能力（`capabilities`）；基于当前连接缓存的索引、别名与按目标缓存的 Mapping 字段自动补全路径与 JSON 键；NDJSON Bulk 请求专用补全缓存；JSON 路径上下文分析与代码片段（`snippets`）；结合历史请求目标索引排序；异步节流诊断调度器（`validation-scheduler`）实时输出 Monaco 红/黄波浪线错误与警告 |
| **响应查看器与快照留存 (`ResponseViewer`)** | 展示状态码、耗时、时间戳、响应体总字节数；Rust 侧预览/全量双读模式避免超大响应卡死前端，支持超大响应截断提示与按需拉取完整内容；JSON 格式化预览与复制；响应快照持久化保留预算控制（自动淘汰超额历史预览） |
| **按连接隔离的请求管理 (`ConsoleSidebarPanel`)** | 每个连接独立维护请求列表与 600ms 防抖草稿；请求新建、编辑、复制、删除确认、手动拖拽排序与虚拟滚动（`@tanstack/react-virtual`）；标签管理、按名称/路径/标签实时搜索与筛选；多选模式批量追加/移除标签（`ConsoleBulkTagsDialog`）；请求集合导出（JSON 明文或 AES-GCM 加密）与合并/替换导入到任意连接；可拖拽侧栏宽度与展开态持久化 |
| **集群运维治理 (`AdminPanel` / `/admin`)** | 三大治理分区：**1) 索引治理**（创建索引、打开/关闭/删除、Settings 读写、Mapping 查看与 **Mapping Diff 对比**、Alias 原子切换、Rollover、Reindex、Shrink/Split、Force Merge、写阻塞开关、异步 Task 查询）；**2) 模板与管道**（Composable Index Template、Component Template、Ingest Pipeline 读写与 Simulate）；**3) 分析工具**（Analyzer/Tokenizer 分词可视化、Runtime Fields 试算搜索、Pipeline Simulate）；支持请求预览、危险操作确认与一键发送到 Console |
| **服务器状态监控 (`StatusPanel` / `/status`)** | **概览**（集群健康与分片分布）、**运维**（CPU、JVM Heap、磁盘水位等节点指标及历史趋势快照）、**索引**（搜索与多列排序）三大标签；基于 TanStack Query 按标签懒加载与 30 秒缓存，支持单标签定向刷新 |
| **AI 辅助（默认关闭，可选启用）** | **AI 设置**（OpenAI / DeepSeek / Kimi / Ollama / 自定义 OpenAI 兼容服务、拉取模型列表、测试连通性，API Key 按服务 Origin 绑定存于系统钥匙串）；**AI 分析**（`⌘⇧A`，原生 Rust 流式 SSE 通道 + 窗口背压 `WINDOW=8` ACK + 取消控制，失败自动回退本地规则引擎 `request-analyzer`，记录分析历史）；**AI 生成**（结合当前连接索引/别名上下文由自然语言生成可执行 Console 请求并一键插入） |
| **错误日志与诊断 (`ErrorLogsPanel` / `/logs`)** | 开关式采集（默认关闭）；入库与展示前统一脱敏（URL 凭据、Authorization 头、敏感字段）；完整记录连接上下文、SSH 上下文、请求上下文、原始响应与 Rust 底层诊断链路；支持查看详情、复制、清空 |
| **Rust 原生后端引擎（19 个命令）** | 统一密钥金库（`load_secrets_vault` + 9 个密码/凭据/AI Key 命令，复用 Connect Studio `keyring 4.1.2`）；直连 ES HTTP 连接池（LRU-8 + CA 文件 SHA-256 热失效 + 预览/全量响应读取器 + 总超时防慢速滴水攻击）；SSH 隧道代理（`ssh2` 静态 OpenSSL + 并发准入 + 取消与超时 + `sh -s` stdin 传参防命令行泄露凭据）；AI 同步/流式背压通道（`tauri::ipc::Channel`）；77 个 Rust 单元与安全测试 |

---

## 3. 目标目录结构规划

```text
connect-studio/
├── docs/plans/
│   ├── api-workspace-migration.md               # 已有：接口工作台迁移计划
│   ├── terminal-workspace-migration.md          # 已有：终端工作台迁移计划
│   └── es-workspace-migration.md                # 本计划文件
├── tailwind.config.ts                           # 扩展 content 扫描 ./src/workspaces/es/** 与 shadow-panel
├── tsconfig.json                                # 新增路径别名 @es/* -> ./src/workspaces/es/*
├── vite.config.ts                               # 新增 @es 别名 + 仅测试态（process.env.VITEST）启用 Monaco Mock 别名
├── src-tauri/
│   ├── Cargo.toml                               # 补充 reqwest blocking/json/manual-roots、rustls、ring、sha2、ssh2、tauri-plugin-store
│   ├── tauri.conf.json                          # 合并 CSP/devCsp（补充 worker-src 与 child-src，保持生产 script-src 严格 'self'）
│   ├── capabilities/default.json                # 补充 store:default、core:window:allow-destroy
│   └── src/
│       ├── lib.rs                               # 注册 tauri_plugin_store 与 19 个 es::* 命令（与现有 42 个命令并存）
│       ├── http_client.rs                       # 已有：接口工作台 HTTP 引擎
│       ├── terminal/                            # 已有：终端工作台 Rust 后端
│       └── es/                                  # 新增：ESX Rust 后端完整模块收拢
│           ├── mod.rs                           # 19 个 Tauri 命令、凭据金库、TLS/认证/SSH/ES 执行与校验逻辑
│           ├── http_client_pool.rs              # LRU-8 HTTP 连接池与 CA 文件哈希缓存失效
│           ├── http_response_reader.rs          # 预览/全量响应流式读取与总超时防护
│           ├── ssh_transport.rs                 # SSH 并发准入、取消注册表与总超时控制
│           ├── ai_stream.rs                     # AI SSE 异步流式代理、WINDOW=8 背压与取消控制
│           ├── security_tests.rs                # 安全基线 Rust 测试
│           ├── transport_bench.rs               # 传输性能测试
│           └── fixtures/                        # 测试用 CA PEM 证书（pool-ca-a.pem / pool-ca-b.pem）
└── src/
    ├── main.ts                                  # 接入 ES 控制器生命周期、主题同步、快捷键防冲突与 URL 调试参数
    ├── types/index.ts                           # 扩展 ConnItem 可选字段（esConnectionId 等）
    ├── views/
    │   ├── template.ts                          # 在 data-ws="data" 新增 data-dview="es" 挂载容器与 ES 入口按钮
    │   ├── data.ts                              # 接入真实 ES 连接同步、点击跳转 ES Console、新建跳转 ES 连接管理
    │   └── es.ts                                # 新增：ES React Root 挂载与宿主桥接控制器
    ├── test/
    │   ├── setup.ts                             # 合并 RTL afterEach(cleanup)
    │   └── mocks/                               # 迁入 Monaco Vitest Mock（monaco-editor / worker / contribution）
    └── workspaces/es/
        ├── EsWorkspace.tsx                      # ES 工作台根组件（MemoryRouter + QueryClientProvider + AppStateProvider + 主题/激活态/返回桥接）
        ├── styles/
        │   └── es-workspace.css                 # 作用域隔离后的 ES 样式 + 深浅双主题变量与 Monaco 主题适配
        ├── providers/
        │   └── app-state.tsx                    # 状态管理、冷热持久化调度、钥匙串加载与关闭窗口前落盘保护
        ├── types/                               # 完整迁入 ESX 7 个类型定义文件（connections/requests/admin/status/logs/ai-*）
        ├── lib/                                 # 完整迁入 ESX 65 个领域库（含 console-autocomplete/ 12 个模块）
        ├── components/
        │   ├── ui/                              # 7 个基础 UI 组件（button/card/dialog/input/textarea/badge/switch）
        │   ├── connections/                     # 5 个连接与 SSH 管理组件
        │   └── console/                         # 23 个 Console/Admin/Status/Logs/AI 组件
        └── pages/
            ├── root-redirect.tsx
            ├── connections-page.tsx
            ├── connections-page-content.tsx
            ├── console-page.tsx
            ├── admin-page.tsx
            ├── status-page.tsx
            └── error-logs-page.tsx
```

---

## 4. 关键融合与防冲突设计

### 4.1 数据工作台首页（`data.ts`）与 ES 工作台的交互融合

1. **真实连接接管模拟 ES 条目**：
   - `data.ts` 的 `createMockConns()` 保留 MySQL / PostgreSQL / Redis 模拟连接，移除写死的模拟 ES 连接；
   - `EsWorkspace` 加载完毕及每次增删改连接后，通过 `onConnectionsChange(connections, sshProfiles)` 推送给 `data.ts`，转换为 `ConnItem`（保留 `esConnectionId`、真实名称、`baseUrl` 主机端口、对应 `environment` 环境分组、`readonly` 标签、关联 SSH 通道名或 `"local"`、`lastUsedAt`）；
   - 当用户尚未创建任何 ES 连接时，数据首页在「Elasticsearch」筛选态或顶部提供清晰入口按钮「管理 Elasticsearch 连接 / 新建 ES 连接」，一键直达 ES 连接管理页。
2. **无缝跳转与返回**：
   - 在数据首页或 `⌘K` 面板点击某个真实 ES 连接 → 切换至 `data-dview="es"` 并调用 `esCtrl.openConnection(id)` 直接进入该连接的 Console 工作台；
   - 在数据首页点击「Elasticsearch 工作台」或在 `#newConn` 对话框选中 Elasticsearch 触发配置 → 切换至 `data-dview="es"` 并调用 `esCtrl.openConnections()`（或 `openNewConnection()`）；
   - 在 `ConnectionsSidebarPanel` 与 `ConsoleSidebarPanel` 顶部（以及小屏抽屉与收起侧栏后的顶栏）放置「← 返回数据工作台」按钮，点击切回 `data-dview="home"`；
   - 移除 ESX 侧栏冗余的应用级大 Logo 文案（调整为紧凑的「Elasticsearch · 连接管理 / 连接与请求」模块头），消除与 Connect Studio 主侧栏的视觉割裂。
3. **高度与视口适配**：
   - 将 ESX 原版 `.app-shell` 的 `h-dvh` 与加载态 `min-h-screen` 统一改为 `h-full min-h-0` / `min-h-full`，完全贴合 Connect Studio `.stage > .view` 容器尺寸，无外层双滚动条与底部裁切。

### 4.2 Tailwind CSS、深浅主题与 Monaco Editor 严格隔离

经静态比对，`esx/src/styles.css` 与 Connect Studio 现有样式存在三处必须处理的冲突点：
- **冲突 1（全局 CSS 变量与重置）**：`esx/src/styles.css` 定义了全局 `:root` 中的 `--border` / `--accent` / `--background` 等裸 HSL 变量与 `body` / `*` / `select` 全局规则，会直接覆盖宿主 [main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css) 的十六进制变量。
- **冲突 2（自定义 `slate` 色板覆盖）**：`esx/tailwind.config.ts` 覆盖了 Tailwind 默认 `slate-*` 色阶，若直接合并到 `connect-studio/tailwind.config.ts` 会改变终端工作台所有 `slate-*` 控件颜色。
- **冲突 3（ESX 原版仅支持浅色模式）**：ESX 存在大量写死 `bg-white`、`bg-slate-50`、`text-slate-900` 与 `.monaco-editor-background { background: #ffffff !important; }`，在 Connect Studio 切换深色主题时会刺眼反白。

**隔离与主题融合解法**：
1. **复用 Tailwind 无 Preflight 架构**：
   - [tailwind.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tailwind.config.ts) 仅在 `content` 追加 `"./src/workspaces/es/**/*.{ts,tsx}"`、在 `extend.boxShadow` 追加 `panel: "0 8px 22px rgba(23, 51, 105, 0.08)"`，**不覆盖**默认 `slate` 色板；
   - ES 组件内使用的语义类（`border-border`、`bg-background`、`text-primary`、`bg-secondary`、`ring-ring` 等）直接复用已映射到 Connect Studio 浅/深色板的 `--term-*`（或在 `.es-workspace-root` 内覆写为 Connect Studio 统一语义 token），实现三工作台靛蓝主色（`#4B5BF5` / `#7C89FF`）与边框完全一致。
2. **样式严格作用域化（`src/workspaces/es/styles/es-workspace.css`）**：
   - 删除 `esx/src/styles.css` 中的 `@tailwind` 指令（已由全局 Tailwind 注入）、`:root` 全局变量及 `html`/`body`/`*` 全局规则；
   - 所有组件辅助类（`.glass-panel`、`.app-shell`、`.app-sidebar`、`.workspace-main`、`.editor-panel-heading`、`.console-workspace-split`、`.workspace-resizer`）与基础边框/字体兜底全部限定在 `.es-workspace-root` 下；
   - `Sonner` `<Toaster />` 挂载在 `.es-workspace-root` 内并同步传入 `theme={currentTheme}`（避免浅/深色错配）。
3. **完整深色模式支持（含 Monaco Editor）**：
   - `ConsoleEditor` 同时注册 `es-console-theme`（浅色 `vs`）和 `es-console-theme-dark`（深色 `vs-dark`，背景对齐 Connect Studio 深色表面 `#161A23`），随宿主 `theme` 实时切换；
   - 在 `es-workspace.css` 中移除硬编码的 `.monaco-editor-background { background: #ffffff !important; }`（改为分浅/深色变量控制），并为 `[data-theme="dark"] .es-workspace-root` 中的 `glass-panel`、表单控件、Dialog、侧栏、响应区与 Monaco 浮层（`.es-console-overflow-widgets`）提供高对比度深色适配。

### 4.3 全局事件、快捷键与 `contextmenu` 隔离

ESX 内部存在多处 `window` 级监听（`ConsolePage` 的 `⌘B` / `⌘⇧A` / `?` / `⌘/`、`App.tsx` 的 `contextmenu` 与 `meta+click`、`Dialog` 的 `Esc` / `Enter`），必须按工作台激活态（`esActive = currentWs === "data" && currentDataView === "es"`）严格隔离：

1. **注入 `EsWorkspaceActiveContext`**：
   - `ConsolePage` 的键盘监听检查 `workspaceActive`：当处于数据首页、MySQL/Redis 焦点视图、终端或接口工作台时，不响应 `?`、`⌘/`、`⌘⇧A`、`⌘B`；
   - `contextmenu` 与 `meta+click` 禁用从 `window` 收拢至 `.es-workspace-root` 容器元素，不影响其他工作台。
2. **宿主 `main.ts` 快捷键精准协同**：
   - `Cmd/Ctrl + B`：当 `currentWs === "data"` 且 `data-dview="es"` 激活时，转发给 `esCtrl.toggleSidebar()`（不再操作 `#dataSide`）；
   - `Cmd/Ctrl + Enter`：当 `data-dview="es"` 激活时，放行给 Monaco Editor 内部 `es-console` 命令执行「运行并保存」，不再触发旧 `dataCtrl.runQuery()`；
   - `Cmd/Ctrl + I`：当 `data-dview="es"` 激活时，放行（不弹出旧数据行详情 Inspector）；
   - `Cmd/Ctrl + K`：若焦点位于 `.monaco-editor` 内，放行给 Monaco 组合快捷键；其余场景仍可打开数据工作台命令面板；
   - `Escape`：当 `data-dview="es"` 激活且宿主弹窗（`#palMask` / `#dlgMask`）均未打开时，放行给 ES 内部 `Dialog`、抽屉或 Monaco 补全弹窗自行消费；
   - `1` / `2` / `3` 切工作台：确保在 `.monaco-editor` 与 ES 弹窗（`[role="dialog"]`）内绝不误切工作台（现有 `hasModalOpen` 与 `isEditableElement` 已覆盖大部分情况，补充 `.monaco-editor` 判断即可）。
3. **切回 ES 视图后 Monaco 尺寸重排**：
   - 因非活跃视图使用 `display: none` 隐藏，切回 `data-dview="es"` 且 `workspaceActive` 变为 `true` 时，在 `requestAnimationFrame` 中触发布局重算（`editor.layout()`），防止隐藏期间缩放窗口后 Monaco 画布宽度异常。

### 4.4 Rust 后端共存、依赖统一与 CSP / 权限合并

1. **零冲突复用 `keyring 4.1.2` 与 `reqwest 0.12`**：
   - Connect Studio 已锁定 `keyring = "4.1.2"`（`features = ["v1"]`，兼容 `Entry::new` / `get_password` / `set_password` / `delete_credential` / `Error::NoEntry`），**不引入**重复的 `keyring 3.6.3`；
   - `reqwest = "0.12"` 合并特性为 `["blocking", "json", "rustls-tls", "rustls-tls-manual-roots", "gzip", "brotli", "deflate"]`，同时新增 `rustls`（`0.23`，`ring` + `std` + `tls12`）、`ring`（`0.17`）、`sha2`（`0.10`）、`ssh2`（`0.9.5`，`vendored-openssl`）、`tauri-plugin-store`（`2`）；
   - **不引入** `tauri-plugin-prevent-default`（避免全局禁用右键影响终端与接口工作台），改由 `.es-workspace-root` 容器级监听处理右键策略。
2. **凭据金库、本地存储文件与 `localStorage` 命名隔离**：
   - 系统钥匙串服务名统一为 `com.connectstudio.desktop`、账户名 `es-secrets-vault`（与终端的 `terminal-database-key-v1` 及独立版 ESX 的 `com.tskfok.esx` 完全隔离；保留向独立版 ESX 通过「加密导出/导入」一键迁移连接与请求的能力）；
   - `tauri-plugin-store` 持久化文件命名为 `cs-es-store.json`（冷数据）与 `cs-es-hot.json`（热数据），保留完整 V2 冷热分区与恢复校验机制；
   - `localStorage` 键名统一使用 `cs.es.*` 前缀（或保留内部常量集中定义便于单测同步更新）；
   - 非 Tauri 浏览器预览模式（`!isTauri()`）下，`storage.ts` 安全回退为内存空状态，避免 `npm run dev` 在浏览器打开报错白屏。
3. **CSP 合并（兼顾 Monaco Web Worker 与三工作台安全基线）**：
   - 在 [src-tauri/tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json) 的 `csp` 与 `devCsp` 中新增：
     - `"worker-src": "'self' blob:"`
     - `"child-src": "'self' blob:"`
   - **保持生产 `script-src` 严格为 `'self'`**（不放宽 `'unsafe-eval'` 或 `'unsafe-inline'`），保持 `dangerousDisableAssetCspModification` 未启用，并验证 Monaco 0.52 本地 ESM + `?worker` 在生产构建下零 CSP 报错；
   - 同步更新 [cspPolicy.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/api/lib/cspPolicy.test.ts) 与 [tauriCsp.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/terminal/lib/tauriCsp.test.ts) 断言统一后的三工作台安全基线。
4. **权限补齐**：
   - 在 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json) 中补充：
     - `"store:default"`（供 `tauri-plugin-store` 读写冷热分区文件）
     - `"core:window:allow-destroy"`（供 `AppStateProvider` 关闭窗口前强制落盘后安全销毁窗口）
5. **Vite 与 Vitest 配置分离保护**：
   - 在 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts) 中仅当 `process.env.VITEST` 为真时注入 Monaco Editor Mock 别名（`monaco-editor`、`editor.api`、`editor.worker.js?worker` 与 14 个 `contrib/*.js`），确保 `vite dev` / `vite build` 始终打包真实 Monaco 运行时与 Worker，而 `vitest run` 零耗时运行全部 96 套测试。

---

## 5. 分阶段实施步骤

### 阶段 1：工程依赖、构建/测试配置与 CSP/权限基线更新
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`@monaco-editor/react`、`monaco-editor`、`@tanstack/react-query`、`@tanstack/react-virtual`、`@tauri-apps/plugin-store`、`sonner`；
   - 新增开发依赖：`@testing-library/dom`。
2. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json) 与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)：
   - 配置 `@es/*` 路径别名；
   - 迁入 `src/test/mocks/monaco-{editor,worker,contribution}.ts`，并在 `vite.config.ts` 中通过 `Boolean(process.env.VITEST)` 条件启用 Monaco 测试别名；
   - 在 [src/test/setup.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/test/setup.ts) 补充 `afterEach(() => cleanup())`。
3. 更新 [tailwind.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tailwind.config.ts)：在 `content` 加入 `./src/workspaces/es/**/*.{ts,tsx}`，在 `extend.boxShadow` 补充 `panel`。
4. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml)、[src-tauri/tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json) 与 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json)（合并依赖、CSP `worker-src`/`child-src` 与 `store:default`、`core:window:allow-destroy` 权限）。
5. 同步更新 [cspPolicy.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/api/lib/cspPolicy.test.ts) 与 [tauriCsp.test.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/workspaces/terminal/lib/tauriCsp.test.ts)。

### 阶段 2：Rust Elasticsearch / SSH 代理 / 凭据金库 / AI 流式后端完整迁移
1. 创建 `src-tauri/src/es/` 目录，完整迁入 ESX 的 Rust 代码：
   - `mod.rs`（整理自 `esx/src-tauri/src/lib.rs`，导出 19 个 `#[tauri::command]` 及子模块）；
   - `http_client_pool.rs`、`http_response_reader.rs`、`ssh_transport.rs`、`ai_stream.rs`；
   - `security_tests.rs`、`transport_bench.rs` 与 `fixtures/pool-ca-{a,b}.pem`。
2. 适配调整：
   - 统一内部模块引用路径（`crate::es::...`）；
   - 对接 Connect Studio 已有的 `keyring 4.1.2`，将 `KEYRING_SERVICE` 设为 `com.connectstudio.desktop`、`VAULT_ACCOUNT` 设为 `es-secrets-vault`（不触发原独立版 `com.tskfok.esx` 遗留条目删除，保证两套应用数据互不破坏）；
   - 验证 `reqwest 0.12` 同时启用 `rustls-tls`、`rustls-tls-manual-roots`、`blocking`、`json` 时与现有 `http_client.rs` 编译无冲突。
3. 更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：
   - 引入 `mod es;`；
   - 注册 `.plugin(tauri_plugin_store::Builder::default().build())`；
   - 在 `invoke_handler` 中注册全部 19 个 `es::*` 命令（总计 61 个 Tauri 命令）。
4. 运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证 Rust 编译及全量测试（原有 HTTP + 终端测试 + 新增 77 个 ES 单元与安全测试）全部通过。

### 阶段 3：前端类型、领域库（65 个模块）、Provider 与样式迁移
1. 迁入 `src/workspaces/es/types/*.ts`（7 个类型文件）。
2. 迁入 `src/workspaces/es/lib/*.ts` 与 `src/workspaces/es/lib/console-autocomplete/*.ts`（全部 65 个领域库文件）：
   - 更新 `storage.ts` 的冷热文件名（`cs-es-store.json` / `cs-es-hot.json`）并增加 `!isTauri()` 浏览器预览降级保护；
   - 检查 `monaco-runtime.ts` 在 Vite 8 下的 worker 导入与本地配置。
3. 迁入 `src/workspaces/es/providers/app-state.tsx`，保持全部分区订阅（`useAppStateField`）、600ms 持久化队列、钥匙串启动加载与关闭窗口前落盘逻辑不变，并支持外部只读订阅连接变更（供数据首页同步）。
4. 编写 `src/workspaces/es/styles/es-workspace.css`，完成 `.es-workspace-root` 作用域隔离、浅/深双主题变量对接与 Monaco 编辑器深色样式适配。

### 阶段 4：全套 UI 组件与 7 个页面迁移及深色/作用域适配
1. 迁入 `src/workspaces/es/components/ui/*`（7 个基础组件）、`components/connections/*`（5 个连接与 SSH 组件）与 `components/console/*`（23 个 Console / Admin / Status / ErrorLogs / AI 组件）：
   - `ConsoleEditor` 增加 `theme` 响应（切换 `es-console-theme` / `es-console-theme-dark`）与工作台重新显示后的 `editor.layout()`；
   - `ConnectionsSidebarPanel` 与 `ConsoleSidebarPanel` 适配 Connect Studio 嵌入头部并新增「← 返回数据工作台」按钮；
   - 适配组件内的深色主题表面与文字对比度。
2. 迁入 7 个页面（`root-redirect.tsx`、`connections-page.tsx`、`connections-page-content.tsx`、`console-page.tsx`、`admin-page.tsx`、`status-page.tsx`、`error-logs-page.tsx`）：
   - 将 `.app-shell` 的 `h-dvh` 改为 `h-full min-h-0`；
   - `ConsolePage` 接入 `EsWorkspaceActiveContext` 保护全局快捷键，并暴露侧栏切换句柄；
   - 统一品牌文案适配 Connect Studio，完整保留所有交互细节与测试语义属性（`role` / `aria-label`）。
3. 编写 `src/workspaces/es/EsWorkspace.tsx`：
   - 整合 `QueryClientProvider`、`AppStateProvider`、`MemoryRouter`、`Toaster` 与 `PageLoadBoundary`；
   - 将 `contextmenu` / `meta+click` 守卫限定在 `.es-workspace-root`；
   - 通过 `forwardRef` + `useImperativeHandle` 暴露 `openConnections`、`openNewConnection`、`openConnection(id)`、`toggleSidebar`、`closeModals`，并回调 `onConnectionsChange` 与 `onBackToDataHome`。

### 阶段 5：数据工作台与 Connect Studio 宿主集成
1. 更新 [src/views/template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts)：
   - 在 `<section class="view" data-ws="data">` 内新增 `<div class="view es-ws" data-dview="es"><div id="esWorkspaceRoot" class="es-workspace-mount"></div></div>`；
   - 在数据首页顶部操作区补充「Elasticsearch 工作台」快捷入口按钮（或管理入口），为数据 Tab 徽标补充 `id="dataBadge"`。
2. 新增 `src/views/es.ts`：封装 `initEsWorkspace` 挂载 `<EsWorkspace />` 并返回 `EsController`。
3. 更新 [src/types/index.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/types/index.ts) 与 [src/data/mock.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/data/mock.ts)：
   - 为 `ConnItem` 增加可选 `esConnectionId?: string` 字段；
   - 从 `createMockConns()` 与 `PAL` 中移除硬编码的模拟 ES 项（改为由真实 ES 连接动态注入）。
4. 更新 [src/views/data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts)：
   - 接入 `esCtrl`，实现 `syncEsConnections(connections, sshProfiles)` 动态刷新首页列表、统计数、筛选结果与 `⌘K` 命令面板；
   - 点击任意 ES 连接 → 打开 `data-dview="es"` 并直达该连接 Console；
   - 在 `#newConn` 弹窗选中 Elasticsearch 或点击 ES 空态/快捷按钮 → 打开 `data-dview="es"` 的 ES 连接管理页；
   - 同步提供 `isEsViewActive()` 与 `setDataWorkspaceActive(active)` 供 `main.ts` 精确管理 ES 激活态。
5. 更新 [src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 与 [src/styles/main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css)：
   - `setWs` 联动更新 `esCtrl.setActive(name === "data" && dataCtrl.isEsViewActive())`；
   - `applyTheme` 同步调用 `esCtrl.setTheme(theme)`；
   - 完善 `keydown` 快捷键隔离（ES 激活时 `Cmd/Ctrl+B`、`Cmd/Ctrl+Enter`、`Cmd/Ctrl+I`、`Esc`、`.monaco-editor` 内 `Cmd/Ctrl+K` 与数字切页防护）；
   - 兼容 `?p=es` 调试参数直接打开 ES 视图；
   - 补充 `.es-workspace-mount { flex: 1; min-width: 0; min-height: 0; display: flex; }` 样式规则并更新 [README.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/README.md)。

### 阶段 6：全量测试迁移与端到端回归验证
1. 完整迁入 ESX 的 **96 套 Vitest 单元与组件测试** 至 `src/workspaces/es/` 对应目录（按需通过文件头 `@vitest-environment node` / `jsdom` 保持测试环境一致），并新增 Connect Studio 集成测试（ES 视图切换、主题同步、快捷键隔离、数据首页连接同步）。
2. 全量自动化验证：
   - `npm run test`（接口 + 终端 + ES 全部 Vitest 测试通过）
   - `npm run build`（`tsc --noEmit && vite build` 零错误，确认 Monaco Editor 与 Worker 产物完整打包）
   - `cargo test --manifest-path src-tauri/Cargo.toml`（HTTP + 终端 + ES 77 个单测与安全测试全部通过）
3. 手动端到端验收（`npm run tauri dev` 及生产打包验证）：
   - **三工作台共存与视觉**：在终端 / 数据（首页 / MySQL / Redis / ES）/ 接口间反复切换，浅色与深色主题切换无串色、无布局溢出、Monaco 编辑器配色与重排正常；
   - **连接与 SSH 通道**：新建/编辑/测试/删除 ES 连接（Basic / ApiKey / Bearer + 4 种 TLS 模式）与可复用 SSH 通道（密码 / 私钥 + SHA-256 指纹校验），重启应用后连接与钥匙串凭据自动恢复，数据首页实时同步展示真实 ES 连接；
   - **Console 与补全**：`METHOD /path` + JSON/NDJSON 编写、智能补全（方法/路径/索引/别名/Mapping 字段）、实时错误诊断、格式化、模板插入、写/删危险确认、`_search` 大 `size` 提醒、`⌘Enter` 运行并保存、取消运行、超大响应预览与完整加载；
   - **请求管理与导入导出**：拖拽排序、虚拟列表、标签筛选、多选批量改标签、明文/AES-GCM 加密导出与合并/替换导入；
   - **Admin / Status / AI / Logs**：索引治理与 Mapping Diff、模板/管道 Simulate、分词器与 Runtime Fields；状态页三标签按需缓存与刷新；AI 设置/流式分析（含本地回退）/自然语言生成；错误日志开关采集、脱敏与底层诊断链路展示；
   - **CSP 零违规**：生产构建打开 ES Console 验证 Monaco Worker 与样式加载零 CSP 错误。

---

## 6. 已确认决策

1. **凭据金库与本地存储文件隔离（已确认：推荐方案）**：
   - 使用 Connect Studio 独立存储文件 `cs-es-store.json` / `cs-es-hot.json` 与独立钥匙串条目（`com.connectstudio.desktop` / `es-secrets-vault`），与本机独立安装版 ESX 彻底解耦；原有 ESX 连接与请求可通过内置「加密导出/导入」一键迁移。
2. **数据工作台首页中的 ES 连接展示方式（已确认：推荐方案）**：
   - 移除首页写死的模拟 ES 数据，由真实持久化的 ES 连接动态同步展示到数据首页（MySQL / PostgreSQL / Redis 保留现有模拟数据），点击任意 ES 连接直达 Console，同时提供「Elasticsearch 工作台 / 新建 ES 连接」入口直达完整连接管理页。
3. **视觉主题与深色模式适配（已确认：推荐方案）**：
   - 将 ES 工作台外框与控件主题变量映射到 Connect Studio 统一浅/深色板（靛蓝主色 `#4B5BF5` / `#7C89FF`），并为 Monaco Editor 补充深色主题 `es-console-theme-dark`，跟随顶栏主题按钮无缝切换。
4. **SSH 通道来源策略（已确认：复用终端工作台 SSH 主机）**：
   - ES 连接的 SSH 通道直接复用「终端」工作台 `terminal.db` 中维护的 SSH 主机列表（前端仅读取 `list_connection_summaries`，不接触明文密码/私钥口令）；
   - Rust 后端新增 `execute_es_terminal_ssh_http_request`、`validate_terminal_ssh_tunnel`、`trust_terminal_ssh_host_key` 三个命令：执行请求时直接从 `State<'_, Database>` 解密目标 SSH 主机凭据，并与终端共享 `app_data_dir/known_hosts` 主机密钥信任库（未信任主机支持一键核验指纹并写入 `known_hosts`，指纹变更立即中止）；
   - ES 连接表单提供「选择终端 SSH 主机」「刷新主机列表」「前往终端管理 SSH 主机」与「测试通道」入口；同时向下保留原 ESX `SshProfile` 与 `execute_ssh_http_request` / `validate_ssh_tunnel` 兼容路径以兼容历史 ESX 导出文件及全部既有测试。
