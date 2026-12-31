# 接口工作台（API Workspace）完整功能搬运计划

> 本文记录最初迁入时的方案。界面后来改用共享组件库，文中的 `Modal`、`FileSelectModal`、`FastTooltip`、`styles/tokens.css` 等已删除，现状见 [UI 与状态管理技术栈收敛](./ui-stack-convergence.md) 阶段 7。

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/apix`（v1.3.5）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标是将 HTTP、WebSocket 和 SSE 调试能力整合到 Connect Studio 的接口工作台。项目迁移使用整体加密备份，外部接口定义通过 OpenAPI / Swagger 导入，分享文档使用脱敏 HTML。

---

## 1. 接口工作台的集成现状

- 宿主通过 [src/views/api.ts](../../src/views/api.ts) 挂载独立的 React 19 根实例。接口组件、Zustand 状态和业务逻辑位于 `src/workspaces/api/`。
- [src/main.ts](../../src/main.ts) 管理五个工作台的切换、快捷键和整体备份。接口控制器负责切换激活状态、折叠侧栏、编辑环境、关闭弹窗、备份前落盘和恢复后刷新。
- Rust 端处理 HTTP 发送与取消、统一密钥派生、敏感字段加解密、OpenAPI 项目事务写入和整体备份。SQLite 表结构与历史容量由接口数据层管理。

---

## 2. 功能清单

| 模块 | Connect Studio 行为 |
| --- | --- |
| **HTTP 请求调试** | GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS；URL 与 Query Params 双向同步（保留 `key=` 空值与尾部 `&` 输入态、保留 `{{变量}}`）；Params / Headers / Body 字段支持勾选启用/禁用及描述；Body 支持 `form-data`（多文件选择弹窗 `FileSelectModal`、`key: value` 批量导入）、`x-www-form-urlencoded`、`raw`（JSON/Text/XML 及 JSON 格式化）、`binary`（本地文件选择）；Rust 侧同源重定向（最多 10 次、禁跨源、禁 Referer）；可选「忽略证书校验」开关。支持按请求 ID 取消，Rust 端默认总超时 30 秒 |
| **WebSocket 调试** | 连接/断开、实时发送文本消息、双向消息流展示（方向、时间戳、内容）、清空消息、空闲超时自动断开（关闭 / 1 / 5 / 10 / 30 分钟） |
| **SSE 流式调试** | 基于 `@tauri-apps/plugin-http` 流式接收 Server-Sent Events，按事件名与数据追加展示、禁止自动跟随 3xx 重定向并提示目标地址、空闲超时自动断开 |
| **cURL 双向能力** | **复制命令**：HTTP 生成 cURL、SSE 生成 `curl -N`、WS 生成 wscat 示例；**导入 cURL**：弹窗粘贴完整 `curl` 命令自动解析 Method / URL / Params / Headers / Body / Form |
| **响应查看器** | 状态码、耗时、响应头列表、响应体展示；JSON 结构化树（`react-json-view-lite`）、HTML 静态沙箱预览与源码切换、原始文本高亮搜索（`Cmd/Ctrl + F`）与复制；上下布局支持展开/还原响应区 |
| **报错收集与脱敏** | 「报错收集」开关，自动收集 HTTP / WS / SSE / 运行时未捕获异常，入库前隐藏认证头/URL 凭据/查询值/原始消息载荷，响应区提供「错误日志」Tab 查看/复制/清空 |
| **项目管理树** | 树形结构「项目 → 模块 → 接口」；实时搜索；一键全部展开/折叠及展开状态持久化；新建/重命名/删除（确认弹窗支持 `Enter` 确认与 `Esc` 关闭）；复制接口、移动接口、模块与接口拖拽排序；点击项目名称展开/收起模块列表并切换环境编辑目标（保留当前请求）；点击模块设置「+ 新建」默认目标模块，未选模块时提示先选择并保留当前草稿；点击接口回填请求并恢复最近一次保存的 HTTP 响应 |
| **项目全局配置与多环境** | 默认提供开发/测试/生产三套环境，支持新增/重命名/删除/切换环境；每环境独立维护 Base URL、全局 Headers、变量列表（支持 `params` / `body` 发送位置），兼容旧版项目级字段回退；支持「项目全局配置页」与「顶部环境快速编辑弹窗」双入口；发送请求前自动保存当前接口草稿、合并全局配置并替换 `{{变量}}`；竞态保护（请求中切换项目/接口不会串写响应） |
| **整体备份与恢复** | 五个工作台共用密码加密备份，支持合并和覆盖。接口部分包括项目、模块、接口、环境配置、最近响应和收藏，历史记录仅存本机 |
| **接口定义与文档** | 支持 OpenAPI 3.x / Swagger 2.0（JSON / YAML）导入，可新建项目或合并到已有项目。按 tag 分模块，路径参数转为 `{{变量}}`。可选模块导出脱敏离线 HTML，最近响应只保留状态码和耗时。无单项目 JSON 导入导出入口 |
| **历史记录与收藏** | HTTP、WebSocket、SSE 各保留最近 100 条，按创建时间和 ID 降序排列。侧栏只查询当前协议，支持回填请求与响应、单条删除、清空；收藏支持新建/编辑回写/删除，发送收藏草稿时自动回写最新内容 |
| **布局与效率** | 侧边栏宽度拖拽持久化；请求区/响应区支持「上下堆叠 / 左右并列」一键切换与拖拽比例持久化；`Cmd/Ctrl + Enter` 发送请求；接口备注（`endpointRemark`） |

---

## 3. 目标目录结构规划

```text
connect-studio/
├── docs/plans/
│   └── api-workspace-migration.md       # 本计划文件
├── src-tauri/
│   ├── Cargo.toml                       # 增加 reqwest、base64 及 8 个 Tauri 插件
│   ├── tauri.conf.json                  # 配置安全 CSP / devCsp（适配 1420 端口）
│   ├── capabilities/default.json        # 增加 http / ws / sql / dialog / fs / opener / theme 权限
│   └── src/
│       ├── lib.rs                       # 注册插件与命令
│       ├── api_vault.rs                 # 统一主密钥派生、字段加密及旧库迁移
│       ├── api_import.rs                # OpenAPI 项目事务导入
│       ├── backup/api.rs                # 整体备份的接口数据读写
│       └── http_client.rs               # 独立拆分 Rust HTTP 执行与重定向策略模块 + 单元测试
└── src/
    ├── main.ts                          # 接入接口工作台生命周期、快捷键分发、主题同步、徽标计数
    ├── views/
    │   ├── template.ts                  # 将 .api-ws 内部替换为干净的 React 挂载容器
    │   └── api.ts                       # React Root 挂载与宿主桥接控制器
    ├── test/
    │   └── setup.ts                     # Vitest + @testing-library/jest-dom 初始化
    └── workspaces/api/
        ├── ApiWorkspace.tsx             # 接口工作台主组件（改造自 Apix App.tsx）
        ├── types/index.ts               # API 域完整 TypeScript 类型定义
        ├── styles/
        │   ├── api-workspace.css        # 作用域隔离后的主样式（映射 Connect Studio 主题变量）
        │   └── tokens.css               # Connect Studio ↔ API 语义颜色 Token 映射
        ├── stores/
        │   ├── requestStore.ts
        │   ├── responseStore.ts
        │   ├── settingsStore.ts
        │   └── errorLogStore.ts
        ├── hooks/
        │   ├── useHttpRequest.ts
        │   ├── useWebSocket.ts
        │   ├── useSSE.ts
        │   ├── useProjectEnvironmentEditor.ts
        │   ├── useEscapeToClose.ts
        │   └── useEnterToConfirm.ts
        ├── lib/
        │   ├── db.ts                    # SQLite 数据层（表结构、CRUD、搜索、排序）
        │   ├── http.ts                  # HTTP 请求桥接与 URL/Query 双向解析
        │   ├── sse.ts / sseRequest.ts
        │   ├── bodyForm.ts
        │   ├── buildCurlCommand.ts / parseCurlCommand.ts
        │   ├── projectMerge.ts
        │   ├── persistProjectEndpoint.ts
        │   ├── historyFavoritePersist.ts
        │   ├── projectImportExport.ts
        │   ├── projectOpenApiImport.ts
        │   ├── projectApiDocHtml.ts
        │   ├── projectExportSanitizer.ts
        │   ├── projectTreeExpandStorage.ts
        │   ├── errorLog.ts / errorLogSanitizer.ts
        │   └── cspPolicy.ts
        └── components/
            ├── RequestBuilder/
            ├── ResponseViewer/          # 含 ResponseJsonView
            ├── StreamViewer/
            ├── ProjectTreePanel/        # 含 projectTreeToolbarIcons
            ├── ProjectGlobalsPanel/
            ├── HistoryPanel/
            ├── FavoritesPanel/
            ├── FileSelectModal/
            ├── Modal/
            ├── FastTooltip/
            └── responseAreaToggleIcons.tsx
```

---

## 4. 关键融合与防冲突设计

### 4.1 宿主壳与工具栏融合

1. **移除旧原型冲突代码**：
   - 清空 `template.ts` 中 `<section class="view api-ws" data-ws="api">` 内部的静态集合/请求/响应 HTML，改为 `<div id="apiWorkspaceRoot" class="api-workspace-root"></div>`；
   - 移除 `main.ts` 中旧的 `splitApi = makeSplit(document.getElementById("gutterApi"), ...)` 绑定，由 `ApiWorkspace` 内部接管上下/左右拖拽分隔条。
2. **接口工作台子工具条**：
   - 在 `ApiWorkspace` 顶部保留一条紧凑的工具条（不重复显示 Logo 与主题开关），集中放置接口专属控制项：
     - 当前项目环境快速编辑按钮（`环境 · <当前环境名>`）
     - 「报错收集」开关
     - 「忽略证书」开关（HTTP、WebSocket、SSE 均可见并生效）
     - 「空闲超时」选择（仅 WS / SSE 协议可见）
     - 「布局：上下 / 左右」切换按钮
   - 同时将当前活跃项目环境名称同步至 Connect Studio 顶栏 `#envBtn`（在接口工作台激活时点击 `#envBtn` 也可打开「环境快速编辑弹窗」）。
3. **顶栏接口总数徽标联动**：
   - `ApiWorkspace` 每次加载/刷新项目树时，通过回调更新 `#wsNav button[data-ws="api"] .n` 显示真实接口总数。

### 4.2 主题同步与 CSS 严格隔离

经静态扫描对比，`connect-studio/src/styles/main.css` 与 `apix/src/App.css` 的冲突极小：
- 重叠类名仅 3 个：`.primary`、`.danger`、`.muted`
- 重叠 CSS 变量仅 1 个：`--danger`

处理策略：
1. **作用域隔离**：
   - 移除 `App.css` 中的全局 `html` / `body` / `#root` 规则；
   - 将所有元素选择器（`input`、`textarea`、`select`、`button:focus-visible`）及组件类统一限定在 `.api-workspace-root` 下；
   - `FastTooltip` 使用 `createPortal` 渲染至 `document.body`，单独为 `.fast-tooltip-portal` 保留轻量独立样式与变量映射。
2. **视觉与主题统一**：
   - 在 `.api-workspace-root` 及 `.fast-tooltip-portal` 上将 Apix 的 `--color-*` 变量映射到 Connect Studio 的主题变量（如 `--color-surface: var(--surface)`、`--color-bg: var(--bg-app)`、`--color-border: var(--border)`、`--color-text: var(--text-1)`、`--color-primary: var(--accent)` 等），确保浅色/深色主题切换完全无缝；
   - 在 `main.ts` 切换主题时，同步持久化 `localStorage` 并调用 `@tauri-apps/api/app` 的 `setTheme()` 同步 macOS/Windows 原生标题栏外观。

### 4.3 全局事件与快捷键隔离

接口组件通过 `workspaceActive` 将全局快捷键限制在接口工作台激活期间。
- `RequestBuilder` 的 `Cmd/Ctrl + Enter` 负责发送或取消 HTTP 请求、连接或断开 WS / SSE；
- `ResponseViewer` 的 `Cmd/Ctrl + F`（避免在终端/数据工作台拦截搜索）；
- `ProjectGlobalsPanel` 的键盘快捷键；
- `contextmenu` 禁用仅绑定在 `.api-workspace-root` 容器元素上，而非 `document`；
- `main.ts` 的 `Cmd/Ctrl + B` 折叠/展开侧边栏：在接口工作台激活时转发给 `apiCtrl.toggleSidebar()`；
- `main.ts` 的 `Escape`：仅关闭当前工作台的弹窗，接口工作台弹窗由 `useEscapeToClose` 消费；
- `main.ts` 通过 `1` / `2` / `3` / `4` / `5` 依次切换终端、数据库、Redis、Elasticsearch、接口。输入框、终端会话、Monaco 聚焦时和弹窗打开时不触发。

### 4.4 非 Tauri 浏览器预览降级

Connect Studio 支持单独运行 `npm run dev` 在浏览器调试 UI。迁入 `db.ts`、`setTheme`、原生文件对话框等依赖 Tauri 运行时的调用时：
- 在 `initDb()` / `isTauriRuntime()` 处做环境检测，非 Tauri 环境下给出温和提示（而非未捕获异常导致白屏），确保前端预览模式与单元测试均正常通过。

### 4.5 品牌与本地存储命名规范

- 对话框标题统一从 `Apix` 改为 `Connect Studio`；
- `localStorage` 键名统一使用 `cs.api.*` 前缀（如 `cs.api.sidebar-width`、`cs.api.workspace-layout`、`cs.api.settings`、`cs.api.project-tree-expanded-projects`）。
- SQLite 使用 `sqlite:connect-studio.db`。初始化先读取 `PRAGMA user_version`。版本 0 会按表检查并补齐旧字段、建立索引、按协议裁剪历史，再标记为版本 1。遇到未知的较新版本时拒绝写入。
- 结构检查后调用 `migrate_api_vault`，即使结构已升级也会检查旧明文。迁移失败时阻止读写，后续初始化可重试。
- Rust 的 `ApiVault` 从系统钥匙串统一主密钥通过 HKDF-SHA256 派生独立密钥，以 AES-256-GCM 加密全局配置、请求头、参数、请求体、响应头和响应体。名称、URL、备注等仍为明文。
- 整体备份用导出密码和 Argon2id 派生的密钥加密，恢复时用目标设备的 `ApiVault` 重新加密敏感字段。

---

## 5. 分阶段实施步骤

### 阶段 1：工程配置与 Rust 后端能力迁移
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`react`、`react-dom`、`zustand`、`react-json-view-lite`、`yaml`、`@tauri-apps/plugin-dialog`、`@tauri-apps/plugin-fs`、`@tauri-apps/plugin-http`、`@tauri-apps/plugin-opener`、`@tauri-apps/plugin-sql`、`@tauri-apps/plugin-upload`、`@tauri-apps/plugin-websocket`；
   - 新增开发依赖：`@vitejs/plugin-react`、`@types/react`、`@types/react-dom`、`vitest`、`jsdom`、`@testing-library/react`、`@testing-library/jest-dom`；
   - 新增脚本：`test`（`vitest run`）、`test:watch`（`vitest`）。
2. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json)（增加 `"jsx": "react-jsx"`）与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)（启用 `react()` 插件与 `test` 配置，保留 `1420` 端口）。
3. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml)：加入 `reqwest`、`base64` 及全部 Tauri 插件依赖（含桌面端 `tauri-plugin-window-state` 和 macOS release `[profile.release.build-override] strip = "none"`）。
4. 新增 `src-tauri/src/http_client.rs` 并更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：迁移 `http_request` 命令、安全重定向策略、忽略证书支持、取消与超时处理及插件注册。
5. 更新 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json) 与 [src-tauri/tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json)（权限配置与 CSP / devCsp）。
6. 安装依赖并运行 `cargo test` 验证后端编译与单测通过。

### 阶段 2：API 核心领域层（types / lib / stores / hooks）迁移
1. 迁入 `src/workspaces/api/types/index.ts`。
2. 迁入全部 `src/workspaces/api/lib/*.ts`（18 个核心库文件），同步调整数据库文件名、错误提示文案及非 Tauri 环境保护。
3. 迁入 `src/workspaces/api/stores/*.ts`（`requestStore`、`responseStore`、`settingsStore`、`errorLogStore`）。
4. 迁入 `src/workspaces/api/hooks/*.ts`（`useHttpRequest`、`useWebSocket`、`useSSE`、`useProjectEnvironmentEditor`、`useEscapeToClose`、`useEnterToConfirm`）。

### 阶段 3：UI 组件与隔离样式迁移
1. 迁入 `src/workspaces/api/components/` 下全部 10 组组件与图标文件（`RequestBuilder`、`ResponseViewer` + `ResponseJsonView`、`StreamViewer`、`ProjectTreePanel`、`ProjectGlobalsPanel`、`HistoryPanel`、`FavoritesPanel`、`FileSelectModal`、`Modal`、`FastTooltip`、`responseAreaToggleIcons`）。
2. 为需要响应全局键盘事件的组件（`RequestBuilder`、`ResponseViewer`、`ProjectGlobalsPanel`）注入 `workspaceActive` 保护，防止跨工作台误触发。
3. 整理 `src/workspaces/api/styles/tokens.css` 与 `api-workspace.css`，完成 `.api-workspace-root` 作用域隔离与 Connect Studio 浅/深色主题变量对接。
4. 编写 `src/workspaces/api/ApiWorkspace.tsx`，整合侧栏（项目/历史/收藏 + `+ 新建`）、侧栏与主区拖拽、上下/左右布局切换、工具条、环境快速编辑弹窗与外部控制器回调。

### 阶段 4：Connect Studio 宿主集成
1. 更新 [src/views/template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts)：简化 `.api-ws` 内部结构为 React 挂载点。
2. 重写 [src/views/api.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/api.ts)：挂载 `<ApiWorkspace />` 并向 `main.ts` 暴露控制器。
3. 更新 [src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts)：
   - 工作台切换 `setWs` 时同步通知 `apiCtrl.setActive(name === "api")`；
   - `Cmd/Ctrl + B` 支持折叠/展开接口侧边栏；
   - 顶栏主题按钮持久化主题并调用 `setTauriTheme`；
   - 顶栏 `#envBtn` 在接口工作台激活时展示当前项目环境并可触发快速编辑；
   - 顶栏「接口」Tab 徽标动态显示真实接口数量；
   - 移除旧 `gutterApi` 绑定，更新 `README.md` 文档说明。

### 阶段 5：测试迁移与全面验证
1. 迁移 Apix 的 Vitest 单元与组件测试（涵盖 `http`、`db`、`bodyForm`、`buildCurlCommand`、`parseCurlCommand`、`projectMerge`、`projectImportExport`、`projectOpenApiImport`、`projectApiDocHtml`、`sse`、`sseRequest`、`persistProjectEndpoint`、`projectTreeExpandStorage`、`cspPolicy`、`tauriCapability`、stores、hooks、关键组件），并补充工作台切换与快捷键隔离测试。
2. 自动化验证命令：
   - `npm run test`（全部 Vitest 单测通过）
   - `npm run build`（`tsc --noEmit && vite build` 零错误）
   - `cargo test --manifest-path src-tauri/Cargo.toml`（验证后端编译与单元测试）
3. 手动端到端回归清单（`npm run tauri dev`）：
   - 切换终端、数据库、Redis、Elasticsearch、接口五个工作台，检查样式、交互与快捷键隔离；
   - HTTP GET/POST（JSON、form-data 多文件、urlencoded、binary）、取消和超时、忽略 TLS 证书、cURL 导入与复制；
   - WebSocket 连接/收发消息/空闲超时断开；SSE 流式接收与断开；
   - 项目 → 模块 → 接口 CRUD、搜索、拖拽排序、复制/移动、关闭重启后 SQLite 数据持久保留；
   - 多环境切换、Base URL/Headers/`{{变量}}` 合并替换、顶部环境快速编辑弹窗；
   - 整体加密备份与恢复（合并和覆盖）、OpenAPI / Swagger YAML 或 JSON 导入、脱敏 HTML 文档导出；
   - 历史记录与收藏回填、报错收集与日志脱敏、上下/左右布局切换、浅/深色主题切换。

---

## 6. 持续验证

`.github/workflows/ci.yml` 在推送和拉取请求时执行前端依赖安装、类型检查、全量 Vitest 与生产构建，并在 Linux、macOS 和 Windows 上运行 Rust 编译检查。桌面回归时还需验证终端动态壁纸和 HTML 预览。壁纸使用宿主的 `assetProtocol` 和 `img-src`，预览使用空沙箱和独立 CSP，仅允许内联样式与 data 图片、字体。
