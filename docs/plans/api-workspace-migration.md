# 接口工作台（API Workspace）完整功能搬运计划

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/apix`（v1.3.5）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标：将 Apix 的全部核心功能（HTTP / WebSocket / SSE 调试、项目-模块-接口树管理、多环境与全局变量、导入导出、历史与收藏、错误日志收集、Rust 后端 HTTP 引擎与 SQLite 持久化等）完整搬运到 Connect Studio 的「接口」工作台，并与现有终端/数据工作台和平共存、视觉统一。

---

## 1. 现状对比与核心架构决策

### 1.1 两边现状差异

| 维度 | Connect Studio（当前） | Apix（参考项目 v1.3.5） |
| --- | --- | --- |
| 前端技术栈 | Vite 6 + TypeScript 5 + 原生 DOM | Vite 8 + React 19 + TypeScript 5.8 + Zustand 5 + `react-json-view-lite` + `yaml` |
| 接口模块现状 | 仅静态 HTML 占位（[template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L245-L308)）与 36 行事件桩（[api.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/api.ts)） | 约 15,000+ 行生产级代码 + 完整 Vitest / Testing Library 测试集 |
| Rust 后端 | 仅 `get_app_info` 占位命令 | `http_request`（`reqwest` + 同源重定向策略 + 可选忽略 TLS 证书 + base64 请求体）+ 8 个 Tauri 插件 |
| 本地持久化 | 无 | SQLite（`@tauri-apps/plugin-sql`）+ `localStorage` |
| 权限与安全 | 仅 `core:default`，CSP 为 `null` | 完整 HTTP/WS/SQL/Dialog/FS/Opener 权限 + 严格 CSP / devCsp |

### 1.2 核心架构方案：嵌入式 React 子树（零破坏集成）

采用 **「宿主壳保持不变 + 接口工作台挂载独立 React 19 根实例」** 方案：

1. **保留现有终端与数据工作台**：[src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts)、[src/views/terminal.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/terminal.ts)、[src/views/data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 保持现有原生 DOM 架构不变。
2. **引入 React + Zustand + Vitest**：为 Vite 配置 `@vitejs/plugin-react`，并将 Apix 代码模块化迁入 `src/workspaces/api/`。
3. **桥接挂载**：重构 [src/views/api.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/api.ts)，使用 `createRoot()` 将 `<ApiWorkspace />` 挂载至 `<section class="view api-ws" data-ws="api">`，并暴露控制器接口（`setActive`、`toggleSidebar`、`openEnvironmentQuickEdit`、`closeModals`）供 `main.ts` 调度。
4. **优势**：
   - 100% 完整保留 Apix 的交互细节与边界处理，避免重写 15,000 行代码引入回归；
   - 可直接迁移 Apix 的 25+ 套 Vitest 单测与 6 个 Rust 单元测试，保证搬运质量；
   - 模块边界清晰，为后续终端/数据工作台演进预留基础能力（SQLite、弹窗、文件系统、测试框架）。

---

## 2. 完整功能搬运清单（对标 Apix v1.3.5）

| 模块 | 必须搬运的完整功能点 |
| --- | --- |
| **HTTP 请求调试** | GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS；URL 与 Query Params 双向同步（保留 `key=` 空值与尾部 `&` 输入态、保留 `{{变量}}`）；Params / Headers / Body 字段支持勾选启用/禁用及描述；Body 支持 `form-data`（多文件选择弹窗 `FileSelectModal`、`key: value` 批量导入）、`x-www-form-urlencoded`、`raw`（JSON/Text/XML 及 JSON 格式化）、`binary`（本地文件选择）；Rust 侧同源重定向（最多 10 次、禁跨源、禁 Referer）；可选「忽略证书校验」开关 |
| **WebSocket 调试** | 连接/断开、实时发送文本消息、双向消息流展示（方向、时间戳、内容）、清空消息、空闲超时自动断开（关闭 / 1 / 5 / 10 / 30 分钟） |
| **SSE 流式调试** | 基于 `@tauri-apps/plugin-http` 流式接收 Server-Sent Events，按事件名与数据追加展示、禁止自动跟随 3xx 重定向并提示目标地址、空闲超时自动断开 |
| **cURL 双向能力** | **复制命令**：HTTP 生成 cURL、SSE 生成 `curl -N`、WS 生成 wscat 示例；**导入 cURL**：弹窗粘贴完整 `curl` 命令自动解析 Method / URL / Params / Headers / Body / Form |
| **响应查看器** | 状态码、耗时、响应头列表、响应体展示；JSON 结构化树（`react-json-view-lite`）、HTML 沙箱预览/源码切换、原始文本高亮搜索（`Cmd/Ctrl + F`）与复制；上下布局支持展开/还原响应区 |
| **报错收集与脱敏** | 「报错收集」开关，自动收集 HTTP / WS / SSE / 运行时未捕获异常，入库前隐藏认证头/URL 凭据/查询值/原始消息载荷，响应区提供「错误日志」Tab 查看/复制/清空 |
| **项目管理树** | 树形结构「项目 → 模块 → 接口」；实时搜索；一键全部展开/折叠及展开状态持久化；新建/重命名/删除（确认弹窗支持 `Enter` 确认与 `Esc` 关闭）；复制接口、移动接口、模块与接口拖拽排序；点击项目名称展开/收起模块列表并切换环境编辑目标（保留当前请求）；点击模块设置「+ 新建」默认目标模块；点击接口回填请求并恢复最近一次保存的 HTTP 响应 |
| **项目全局配置与多环境** | 默认提供开发/测试/生产三套环境，支持新增/重命名/删除/切换环境；每环境独立维护 Base URL、全局 Headers、变量列表（支持 `params` / `body` 发送位置），兼容旧版项目级字段回退；支持「项目全局配置页」与「顶部环境快速编辑弹窗」双入口；发送请求前自动保存当前接口草稿、合并全局配置并替换 `{{变量}}`；竞态保护（请求中切换项目/接口不会串写响应） |
| **导入与导出** | 1) `.apix-project.json` 导出（支持勾选模块，包含全局配置与最近一次 HTTP 响应）与导入（支持新建项目自动重命名 / 合并到已有项目）；2) OpenAPI 3.x / Swagger 2.0（JSON / YAML）导入（提取项目名、Base URL、按 tag 分模块、path 参数转 `{{变量}}`、提取参数与示例 Body）；3) 离线 HTML 接口文档导出（支持选模块，敏感信息脱敏，仅保留状态码与耗时） |
| **历史记录与收藏** | 历史记录自动持久化最近 100 条，支持按协议筛选、回填请求与响应、单条删除、清空；收藏支持新建/编辑回写/删除，发送收藏草稿时自动回写最新内容 |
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
│       ├── lib.rs                       # 注册插件与命令（get_app_info + http_request）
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
     - 「忽略证书」开关（仅 HTTP 协议可见）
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

以下 Apix 全局监听必须绑定 `isActive`（仅当 `activeWorkspace === 'api'` 时生效）：
- `RequestBuilder` 的 `Cmd/Ctrl + Enter`（避免与数据工作台聚焦查询的 `Cmd/Ctrl + Enter` 冲突）；
- `ResponseViewer` 的 `Cmd/Ctrl + F`（避免在终端/数据工作台拦截搜索）；
- `ProjectGlobalsPanel` 的键盘快捷键；
- `contextmenu` 禁用仅绑定在 `.api-workspace-root` 容器元素上，而非 `document`；
- `main.ts` 的 `Cmd/Ctrl + B` 折叠/展开侧边栏：在接口工作台激活时转发给 `apiCtrl.toggleSidebar()`；
- `main.ts` 的 `Escape`：仅关闭当前工作台的弹窗，接口工作台弹窗由 `useEscapeToClose` 消费；
- `main.ts` 的 `1` / `2` / `3` 切换工作台：已通过 `isEditableElement` 过滤输入框，需额外确保在打开接口弹窗（Modal）时不误切换工作台。

### 4.4 非 Tauri 浏览器预览降级

Connect Studio 支持单独运行 `npm run dev` 在浏览器调试 UI。迁入 `db.ts`、`setTheme`、原生文件对话框等依赖 Tauri 运行时的调用时：
- 在 `initDb()` / `isTauriRuntime()` 处做环境检测，非 Tauri 环境下给出温和提示（而非未捕获异常导致白屏），确保前端预览模式与单元测试均正常通过。

### 4.5 品牌与本地存储命名规范

- 对话框标题统一从 `Apix` 改为 `Connect Studio`；
- `localStorage` 键名统一使用 `cs.api.*` 前缀（如 `cs.api.sidebar-width`、`cs.api.layout`、`cs.api.settings`、`cs.api.tree-expand.*`）；
- SQLite 数据库默认路径：`sqlite:connect-studio.db`（表结构与 Apix 完全一致，支持直接通过 `.apix-project.json` 无缝导入原有 Apix 项目数据）。

---

## 5. 分阶段实施步骤

### 阶段 1：工程配置与 Rust 后端能力迁移
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`react`、`react-dom`、`zustand`、`react-json-view-lite`、`yaml`、`@tauri-apps/plugin-dialog`、`@tauri-apps/plugin-fs`、`@tauri-apps/plugin-http`、`@tauri-apps/plugin-opener`、`@tauri-apps/plugin-sql`、`@tauri-apps/plugin-upload`、`@tauri-apps/plugin-websocket`；
   - 新增开发依赖：`@vitejs/plugin-react`、`@types/react`、`@types/react-dom`、`vitest`、`jsdom`、`@testing-library/react`、`@testing-library/jest-dom`；
   - 新增脚本：`test`（`vitest run`）、`test:watch`（`vitest`）。
2. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json)（增加 `"jsx": "react-jsx"`）与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)（启用 `react()` 插件与 `test` 配置，保留 `1420` 端口）。
3. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml)：加入 `reqwest`、`base64` 及全部 Tauri 插件依赖（含桌面端 `tauri-plugin-window-state` 和 macOS release `[profile.release.build-override] strip = "none"`）。
4. 新增 `src-tauri/src/http_client.rs` 并更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：迁移 `http_request` 命令、安全重定向策略、忽略证书支持、6 个 Rust 单测及所有插件注册。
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
   - `cargo test --manifest-path src-tauri/Cargo.toml`（Rust 编译与 6 个 HTTP 单测通过）
3. 手动端到端回归清单（`npm run tauri dev`）：
   - 切换「终端 / 数据 / 接口」三个工作台，确认终端与数据工作台样式、交互与快捷键完全不受影响；
   - HTTP GET/POST（JSON、form-data 多文件、urlencoded、binary）、忽略 TLS 证书、cURL 导入与复制；
   - WebSocket 连接/收发消息/空闲超时断开；SSE 流式接收与断开；
   - 项目 → 模块 → 接口 CRUD、搜索、拖拽排序、复制/移动、关闭重启后 SQLite 数据持久保留；
   - 多环境切换、Base URL/Headers/`{{变量}}` 合并替换、顶部环境快速编辑弹窗；
   - `.apix-project.json` 导入/导出、OpenAPI YAML/JSON 导入、脱敏 HTML 文档导出；
   - 历史记录与收藏回填、报错收集与日志脱敏、上下/左右布局切换、浅/深色主题切换。

---

## 6. 执行前待确认事项

在开始编写代码前，建议确认以下 3 项细节（未特别说明将按推荐方案执行）：

1. **SQLite 数据库文件名**：
   - **推荐**：使用全新 `sqlite:connect-studio.db`（便于后续终端与数据工作台共享或统一管理；老 Apix 数据可通过 `.apix-project.json` 一键导入）。
   - 备选：直接沿用 `sqlite:apix.db` 以读取本机已有 Apix 数据。
2. **配色与视觉融合**：
   - **推荐**：将接口工作台的颜色变量完全映射到 Connect Studio 的浅/深色主题色板（靛蓝主色 `#4B5BF5` / `#7C89FF`），使三个工作台视觉高度统一。
   - 备选：保留 Apix 原版蓝色系配色。
3. **窗口状态持久化（`tauri-plugin-window-state`）**：
   - **推荐**：一并迁入，使 Connect Studio 重启后自动记住窗口尺寸与最大化状态。
