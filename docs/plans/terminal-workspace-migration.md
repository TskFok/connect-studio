# 终端工作台（Terminal Workspace）完整功能搬运计划

> 参考来源：`/Volumes/CaseSensitive/workspace/myself/sshx`（v1.3.10）  
> 目标工程：`/Volumes/CaseSensitive/workspace/myself/connect-studio`  
> 目标：将 SSHX 的全部核心功能（SSH 连接与分组管理、加密凭据与主机密钥信任、多标签 xterm.js 终端与流控、SFTP 快速传文件、双栏文件传输与队列/历史、动态壁纸与 Symphony 主题设置、实时诊断日志、macOS OpenSSH PTY 与非 macOS russh 双后端引擎）完整搬运到 Connect Studio 的「终端」工作台，并与现有数据工作台、接口工作台和平共存、视觉统一。

---

## 1. 现状对比与核心架构决策

### 1.1 两边现状差异

| 维度 | Connect Studio（当前） | SSHX（参考项目 v1.3.10） |
| --- | --- | --- |
| 前端技术栈 | Vite 8 + React 19 + TypeScript 5.8 + Zustand 5 + 原生 CSS（接口工作台已独立 React 挂载） | Vite 8 + React 18 + TypeScript 5.9 + Zustand 5 + React Router 7 + Tailwind CSS 3 + Radix UI (shadcn/ui) + `lucide-react` + `@xterm/xterm` / `addon-fit` / `addon-webgl` |
| 终端模块现状 | 静态 HTML 占位（[template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L50-L98) + `#hostMask`）与 165 行模拟事件桩（[terminal.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/terminal.ts)） | 5,500+ 行前端页面与 30+ 领域库 + 43 套 Vitest 单元/组件测试 |
| Rust 后端 | `get_app_info` + `http_client::http_request` + 8 个 Tauri 插件 | 40 个 Tauri 命令：连接/分组 CRUD、加密导入导出、SSH 会话与流控、交互认证、主机密钥信任、SFTP 与双栏文件传输、终端设置、诊断日志；双后端引擎（macOS `portable-pty` + `nix` OpenSSH；非 macOS `russh` + `russh-sftp`） |
| 本地持久化与安全 | SQLite（`@tauri-apps/plugin-sql`，`connect-studio.db`） | 独立 `rusqlite` SQLite + AES-256-GCM 凭据加密（系统钥匙串/凭据库 `keyring`）+ 独立应用级 `known_hosts` |
| 权限与 CSP | 严格 CSP（支持接口工作台 HTML 沙箱 `frame-src: 'self'`），未开启 `assetProtocol` | 开启 `protocol-asset` 与 `assetProtocol`（支持终端动态壁纸本地图片读取与取色），`core:event:default` |

### 1.2 核心架构方案：嵌入式 React 子树（与接口工作台对称）

沿用 [api-workspace-migration.md](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/docs/plans/api-workspace-migration.md) 验证通过的架构模式，采用 **「宿主壳保持不变 + 终端工作台挂载独立 React 19 根实例」** 方案：

1. **保持宿主与其他工作台零破坏**：[src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts)、[src/views/data.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/data.ts) 与 `src/workspaces/api/` 保持现有架构不变。
2. **模块化迁入 `src/workspaces/terminal/`**：将 SSHX 的前端页面、组件、Hooks、Zustand Store、领域库和样式整体模块化迁入 `src/workspaces/terminal/`；Rust 后端收拢至 `src-tauri/src/terminal/` 命名空间下（保留与 SSHX 完全一致的 40 个 Tauri 命令名与事件名）。
3. **桥接挂载**：重写 [src/views/terminal.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/terminal.ts)，使用 `createRoot()` 将 `<TerminalWorkspace />` 挂载至 `<section class="view term-ws" data-ws="term">` 内的 `#terminalWorkspaceRoot`，并向 `main.ts` 暴露控制器接口（`setActive`、`setTheme`、`toggleSidebar`、`openNewConnection`、`closeModals`、`destroy`），与 [src/views/api.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/api.ts) 完全对称。
4. **内部导航使用 `MemoryRouter`**：在 `<TerminalWorkspace />` 内部使用 `react-router-dom` 的 `MemoryRouter` 管理「连接管理 / 文件传输 / 终端 / 设置 / 诊断日志」五个子视图，不读写浏览器 `location.pathname`，彻底避免与 Connect Studio 的调试查询参数（`?ws=...`）冲突；并完整保留 SSHX 原有的 **终端页 & 文件传输页持久化常驻保活** 机制（切换子页或切到数据/接口工作台时不断开 SSH 会话与传输任务）。

---

## 2. 完整功能搬运清单（对标 SSHX v1.3.10）

| 模块 | 必须搬运的完整功能点 |
| --- | --- |
| **连接与分组管理 (`Connections`)** | 连接 CRUD（新建/编辑/删除）、实时搜索过滤、重点连接标记与高亮边框（`isImportant`）；分组 CRUD（名称 + 自定义颜色）、分组折叠状态持久化、分组与组内连接拖拽排序（`reorder_groups` / `reorder_connections`）；认证方式支持 `password`、`key`（原生私钥文件选择器 + 路径规范化）、`key_password`（私钥 + passphrase，macOS 遵循 SSH agent 安全策略，非 macOS 本地解密）；Keepalive 配置（`keepaliveIntervalSecs` / `keepaliveMax`）；保存前测试连接（`test_connection`）；单主机「清除主机密钥缓存」（`HostKeyCacheControl`）；连接加密导出/导入（Argon2 + AES-256-GCM v2 密文文件，自动去重并反馈导入/跳过统计）；一键打开终端会话或进入文件传输 |
| **多标签 SSH 终端 (`TerminalPage`)** | 基于 `@xterm/xterm` + `@xterm/addon-fit` + `@xterm/addon-webgl`；多标签管理（新建、切换、`Shift+单击` 关闭标签、连接选择器浮层、空态引导）；Rust 侧输出流控背压（`ssh_output_ready` / `ssh_ack_output`）与前端有序输入队列（`terminalInputQueue`）；`keyboard-interactive` 动态交互认证弹窗（`AuthPromptDialog`，支持 2FA/堡垒机验证码）；服务端断开与主动断开区分提示、断线后按回车快速重连；终端字体缩放（`Cmd/Ctrl + = / + / - / 0` + 缩放浮动提示）、Windows 风格剪贴板快捷键（`windowsTerminalClipboard`）、悬停显示滚动条；终端内一键 SFTP 上传与远程当前目录快照下载（`sftp_get_remote_pwd` / `sftp_list_remote_dir` / `sftp_upload` / `sftp_download`）；快捷切换配色方案与动态壁纸透明度叠加 |
| **双栏文件传输 (`FileTransferWorkspace` & `FileTransferPage`)** | 多连接文件传输标签栏与页面常驻保活（`Shift+单击` 关闭、返回连接列表）；本地/远程双栏目录浏览、搜索过滤、虚拟列表窗口渲染（`fileListWindow`，支持大目录流畅滚动）与键盘上下导航；多选文件、本地目标解析（`file_transfer_resolve_local_targets`）、并发与队列调度（`fileTransferQueue`）；实时进度事件（字节数、百分比、瞬时速度）、取消传输（`file_transfer_cancel`）、同名文件覆盖策略弹窗（覆盖/跳过/全部应用）；连接断开提示条（`FileTransferConnectionAlert`）与一键快速重连恢复目录；传输历史查询与展示（`file_transfer_list_history`，应用启动时自动将异常中断的 `running` 记录修正为 `failed`） |
| **终端与外观设置 (`Settings`)** | 字体大小、字体族、光标样式（Block / Underline / Bar）、滚动历史行数上限（1,000～500,000 行，保存后立即应用至所有已打开终端）；远程终端字符集（`utf-8` / `gbk` / `gb2312` / `gb18030` / `big5`，后端 `encoding_rs` 实时编解码）；配色方案（内置 `legacy` + 全套 Symphony 预设主题 + `dynamic` 动态壁纸 Matugen 风格自动取色）；动态壁纸选择与透明度滑块（0–100%）+ 实时终端预览（`TerminalPreview`）；主题模式同步 |
| **实时诊断日志 (`Diagnostics`)** | 开关式日志收集（默认关闭，持久化于 `settings` 表）；Rust 侧 2,500 条环形缓冲与 `diagnostic-log` 事件流式推送；按日志级别着色（ERROR/WARN/INFO/DEBUG）、自动滚底开关、刷新、一键复制、清空日志（`diagnostic_logs_get` / `diagnostic_logs_clear`） |
| **安全体系与主机密钥信任** | 应用内主机密钥首次核验弹窗（`HostKeyTrustDialog`，展示主机/端口/算法/SHA256 指纹、必须勾选核验后才允许信任并连接，支持拒绝与超时处理）；独立应用数据目录 `known_hosts`（不读取/修改系统 `~/.ssh/known_hosts`，支持哈希主机名匹配与精准清除）；连接密码、私钥路径、私钥口令使用 AES-256-GCM 加密存库，主密钥存于系统凭据库（macOS Keychain / Windows Credential Manager / Linux Secret Service），凭据库不可用时拒绝回退明文 |
| **Rust 双引擎后端（40 个命令）** | macOS：基于 `portable-pty` + `nix` 驱动系统 OpenSSH（支持 ControlMaster 通道复用、`ProxyJump`/`ProxyCommand`、SFTP 批处理与流式进度）；Windows / Linux：基于 `russh` + `russh-sftp` 原生异步实现（含老旧堡垒机兼容算法协商）；完整迁移全部 40 个 Tauri IPC 命令与事件协议 |

---

## 3. 目标目录结构规划

```text
connect-studio/
├── docs/plans/
│   ├── api-workspace-migration.md               # 已有：接口工作台迁移计划
│   └── terminal-workspace-migration.md          # 本计划文件
├── postcss.config.js                            # 新增：PostCSS（Tailwind CSS + Autoprefixer）
├── tailwind.config.ts                           # 新增：严格限定作用域与关闭 Preflight 的 Tailwind 配置
├── src-tauri/
│   ├── Cargo.toml                               # 新增终端后端依赖（启用 tauri protocol-asset）
│   ├── tauri.conf.json                          # 合并 CSP / devCsp 与启用 assetProtocol
│   ├── capabilities/default.json                # 补充 core:event:default（复用 dialog / opener）
│   └── src/
│       ├── lib.rs                               # 注册 terminal 模块、State、setup 初始化及 40 个终端命令
│       ├── http_client.rs                       # 已有：接口工作台 HTTP 引擎
│       └── terminal/                            # 新增：SSHX Rust 后端完整模块收拢
│           ├── mod.rs
│           ├── crypto.rs                        # Argon2 + AES-256-GCM 备份加解密
│           ├── diagnostic.rs                    # 环形日志缓冲与 Tauri 事件派发
│           ├── models.rs                        # 连接/分组/设置/SSH/SFTP/文件传输领域模型
│           ├── terminal_charset.rs              # UTF-8 / GBK / GB2312 / GB18030 / Big5 编解码
│           ├── db/
│           │   ├── mod.rs                       # rusqlite 初始化（独立数据库文件）
│           │   ├── migration.rs                 # v1~v5 表结构与索引迁移
│           │   ├── credentials.rs               # AES-256-GCM + 系统 keyring 凭据加密层
│           │   ├── connection.rs
│           │   ├── group.rs
│           │   └── file_transfer.rs
│           ├── ssh/
│           │   ├── mod.rs
│           │   ├── auth.rs
│           │   ├── config.rs                    # 兼容算法与 SSH 参数配置
│           │   ├── host_key.rs / host_key_prompt.rs
│           │   ├── known_hosts.rs               # 应用级独立 known_hosts 读写与清除
│           │   ├── keyboard_interactive.rs
│           │   ├── manager.rs                   # SessionManager 会话生命周期管理
│           │   ├── path_secure.rs               # 远程路径穿越防护
│           │   ├── prompt.rs                    # AuthPromptManager
│           │   └── session/
│           │       ├── mod.rs
│           │       ├── lifecycle.rs
│           │       ├── openssh.rs               # macOS OpenSSH PTY + SFTP 引擎
│           │       ├── openssh_host_key.rs
│           │       ├── openssh_auth_tests.rs
│           │       ├── openssh_benchmark.rs
│           │       └── russh_session.rs         # 非 macOS russh + russh-sftp 引擎
│           └── commands/
│               ├── mod.rs
│               ├── connection.rs                # 13 个连接/分组/导入导出命令
│               ├── ssh.rs                       # 9 个 SSH 连接/读写/流控/认证/测试命令
│               ├── host_key.rs                  # 3 个主机密钥挂起/响应/清除命令
│               ├── sftp.rs                      # 4 个终端内快速 SFTP 命令
│               ├── file_transfer.rs             # 6 个双栏文件传输与历史命令
│               ├── transfer_progress.rs         # 进度节流与事件上报
│               ├── transfer_targets.rs          # 1 个本地传输目标解析命令
│               ├── settings.rs                  # 2 个设置读写命令
│               └── diagnostic.rs                # 2 个诊断日志读取/清空命令
└── src/
    ├── main.ts                                  # 接入终端工作台生命周期、主题同步、快捷键隔离、徽标联动
    ├── views/
    │   ├── template.ts                          # 清空旧 .term-ws 与 #hostMask，改为 React 挂载容器
    │   └── terminal.ts                          # React Root 挂载与宿主桥接控制器
    └── workspaces/terminal/
        ├── TerminalWorkspace.tsx                # 终端工作台根组件（MemoryRouter + HostKeyTrustDialog + 主题/激活态同步）
        ├── styles/
        │   └── terminal-workspace.css           # --term-* 变量映射 + Tailwind 指令 + xterm 滚动条与壁纸规则
        ├── store/
        │   └── index.ts                         # Zustand 状态（侧栏、主题、连接目录、分组、活跃会话）
        ├── hooks/
        │   ├── useSSH.ts
        │   └── useTerminal.ts
        ├── lib/                                 # 完整迁入 SSHX 全部 27 个领域库及对应单测
        ├── components/
        │   ├── layout/                          # MainLayout（适配 h-full）、Sidebar、LazyPage、workspaceMount
        │   ├── ssh/                             # AuthPromptDialog、HostKeyTrustDialog、HostKeyCacheControl
        │   ├── file-transfer/                   # FileTransferConnectionAlert
        │   ├── settings/                        # TerminalPreview
        │   └── ui/                              # 15 个 Radix/shadcn UI 组件
        └── pages/
            ├── Connections.tsx
            ├── TerminalPage.tsx
            ├── FileTransferWorkspace.tsx
            ├── FileTransferPage.tsx
            ├── Settings.tsx
            └── Diagnostics.tsx
```

---

## 4. 关键融合与防冲突设计

### 4.1 宿主壳、布局与子导航融合

1. **移除旧原型冲突 DOM**：
   - 清空 [template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L50-L98) 中 `<section class="view term-ws" data-ws="term">` 内部的静态主机侧栏/模拟终端，改为 `<div id="terminalWorkspaceRoot" class="terminal-workspace-mount"></div>`；
   - 移除 [template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts#L259-L300) 中旧的 `#hostMask` 对话框（经全仓扫描，数据/接口工作台均未引用 `#hostMask`）；
   - 将顶栏终端徽标更新为 `<span class="n" id="termBadge">0</span>`，在 `TerminalWorkspace` 加载连接或开启/关闭会话时同步更新（优先反映活跃终端会话数或已保存主机数）。
2. **高度与侧栏适配（消除双 Logo 与 `100vh` 溢出）**：
   - SSHX 原版 `MainLayout` 与 `Sidebar` 使用了 `h-screen`，在 Connect Studio 内部因顶部存在 `56px` `.topbar`，全部改为 `h-full min-h-0`，确保底部状态栏与终端最后一行不被裁切；
   - 终端工作台内嵌 `Sidebar` 不再重复展示 “SX / SSHX” 应用大标题栏，顶部保留紧凑子导航区（连接管理、文件传输、终端、设置、诊断日志）与底部「收起/展开侧栏」按钮，视觉轻盈统一；
   - 保留向数据工作台暴露连接目录的扩展点（例如在 `TerminalWorkspace` 加载完连接后提供只读回调或复用 `list_connection_summaries` 命令，便于后续数据工作台「基于已有 SSH 主机建隧道」直接使用真实主机列表）。

### 4.2 Tailwind CSS 与现有样式严格隔离（零冲突方案）

经静态对比发现两处**高风险样式冲突**，必须在迁移阶段根治：
- **冲突 1（CSS 变量重名且格式不兼容）**：Connect Studio [main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css#L1-L26) 定义了十六进制 `--border: #E6E9EE` 与 `--accent: #4B5BF5`，而 SSHX 的 Tailwind 定义了 HSL 三元组 `--border: 214.3 31.8% 91.4%` 与 `--accent: 210 40% 96.1%`。若直接引入全局 `:root`，会立即破坏 Connect Studio 顶栏、数据工作台和接口工作台的所有边框与主色。
- **冲突 2（Tailwind Preflight 全局重置）**：`@tailwind base` 默认注入 Preflight，会覆盖宿主 `main.css` 与 `api-workspace.css` 的排版与控件默认表现。

**隔离解法**：
1. **变量命名空间化**：将终端工作台所有 Tailwind 语义变量统一重命名为 `--term-*`（`--term-background`、`--term-foreground`、`--term-border`、`--term-accent`、`--term-primary`、`--term-sidebar-*` 等），并在 `tailwind.config.ts` 中将颜色映射指向 `hsl(var(--term-*))`，与宿主 `--border` / `--accent` 零交集。
2. **关闭全局 Preflight + 精准内容扫描**：
   - `tailwind.config.ts` 设置 `content: ["./src/workspaces/terminal/**/*.{ts,tsx}"]`；
   - 设置 `corePlugins: { preflight: false }`；
   - 设置 `darkMode: ["selector", '[data-theme="dark"]']`，直接跟随宿主 `document.documentElement.dataset.theme` 切换深浅模式。
3. **Portal 兼容与作用域补齐**：
   - Radix UI（`Dialog` / `Select` / `DropdownMenu` / `Tooltip`）默认通过 Portal 挂至 `document.body`。通过在 `:root` 与 `[data-theme="dark"]` 上声明无冲突的 `--term-*` 变量，并为 Radix Portal 根内容附加 `.terminal-portal` 类（补齐 `border-style: solid` 与 `border-color: hsl(var(--term-border))`），保证弹窗与下拉菜单样式 100% 完整且不外泄；
   - 在 `terminal-workspace.css` 中仅对 `.terminal-workspace-root` 及 `.terminal-portal` 内部提供必要边框/字体兜底，并迁入 xterm 滚动条与 `.sshx-terminal-mount--wallpaper` 规则；
   - 终端工作台的 `--term-primary` / `--term-background` / `--term-muted` / `--term-border` 对齐 Connect Studio 浅/深色主题色板（靛蓝主色 `#4B5BF5` / `#7C89FF` 与中性灰表面），使三大工作台视觉浑然一体。

### 4.3 全局事件、快捷键与终端尺寸联动隔离

1. **主题双向同步**：
   - [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 在初始化和点击 `#themeBtn` 时，通过 `termCtrl.setTheme(theme)` 通知终端工作台更新 `useTerminalStore.theme`；
   - 终端「设置」页修改主题（浅色/深色/跟随系统）时，通过回调同步调用宿主 `applyTheme()`，避免顶栏与工作台主题脱节。
2. **事件监听作用域化**：
   - 移除 SSHX 原版 `document.addEventListener("contextmenu", ...)` 全局禁用，改为仅绑定在 `.terminal-workspace-root` 容器元素上；
   - `TerminalPage` 的 `Cmd/Ctrl + = / + / - / 0` 缩放监听增加 `workspaceActive && isTerminalRoute` 守卫，在数据/接口工作台激活时不触发终端缩放。
3. **宿主快捷键防误触**：
   - [main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts) 的模态框检测 `hasModalOpen` 扩展为同时检查 `.modal-overlay, .file-select-overlay, [role="dialog"], [data-radix-popper-content-wrapper]`，防止在终端弹窗内按 `1`/`2`/`3` 误切工作台；
   - `Escape` 键：当 `currentWs === "term"` 且宿主弹窗均未打开时，直接放行给 xterm.js（保证 Vim/tmux/less 内 `Esc` 正常工作）或由 Radix Dialog 自行消费；
   - `Cmd/Ctrl + B`：在 `currentWs === "term"` 时，macOS 仅在 `e.metaKey` 触发 `termCtrl.toggleSidebar()`（将 `Ctrl + B` 完整保留给 tmux 前缀键！），非 macOS 在 `e.ctrlKey && e.shiftKey` 或未聚焦终端时触发；
   - `Cmd/Ctrl + K` / `Cmd/Ctrl + I`：当焦点位于 `.xterm` 终端输入区时，不强行切走去打开数据工作台命令面板/检查器，确保终端内 `Ctrl+K`（剪切到行尾）等 Shell 快捷键完好无损。
4. **切回终端工作台自动 `fitAddon.fit()`**：
   - Connect Studio 切换工作台时使用 `.view { display: none }` 隐藏非活跃工作台。当 `workspaceActive` 从 `false` 变为 `true` 且当前处于终端子页时，在 `requestAnimationFrame` 中自动调用活跃终端的 `fitAddon.fit()` 与 `focus()`，保证窗口在隐藏期间缩放后终端行列数仍精准对齐。

### 4.4 Rust 后端共存、数据隔离与 CSP / 权限合并

1. **SQLite 依赖与数据文件共存**：
   - 经比对 `Cargo.lock`，Connect Studio 的 `tauri-plugin-sql` 与 SSHX 的 `rusqlite 0.43` 共享完全相同版本的 `libsqlite3-sys 0.40.0`，无 C 符号或链接冲突；
   - 终端模块使用独立数据库文件 `app_data_dir/terminal.db`（由 `rusqlite` 管理 `connection_groups`、`connections`、`settings`、`file_transfer_history` 四张表），与接口工作台的 `connect-studio.db`（由 `tauri-plugin-sql` 管理）物理分离，零锁竞争。
2. **凭据加密与主机密钥目录**：
   - 系统凭据库（`keyring`）服务名统一为 `com.connectstudio.desktop`（与 `tauri.conf.json` 的 `identifier` 一致），账户名 `terminal-database-key-v1`，不覆盖本机独立安装版 SSHX 的钥匙串条目；
   - 保留与 SSHX 完全一致的 v2 加密导入导出协议（Argon2 + AES-256-GCM），用户可将原 SSHX 中的所有主机与分组一键加密导出并无缝导入 Connect Studio；
   - 主机密钥缓存位于 `app_data_dir/known_hosts`，复用 SSHX 完整的独立校验、哈希匹配与精准清除机制。
3. **CSP 与 Asset Protocol 合并**：
   - `src-tauri/Cargo.toml` 为 `tauri` 开启 `features = ["protocol-asset"]`；
   - `src-tauri/tauri.conf.json` 开启 `app.security.assetProtocol = { "enable": true, "scope": ["**"] }`；
   - 合并 `csp` / `devCsp`（兼顾接口工作台 HTML 沙箱预览与终端工作台动态壁纸）：
     - `img-src` 合并为 `'self' asset: http://asset.localhost https://asset.localhost data: blob:`（`devCsp` 追加 `http://localhost:1420`）；
     - `font-src` 合并为 `'self' data:`；
     - `frame-src` 保持 `'self'`（接口工作台 HTML 沙箱所需，不允许外部 `http:`/`https:`）；
     - 其余严格限制（`script-src: 'self'`、`object-src: 'none'`、`frame-ancestors: 'none'`）保持不变；
   - 同步更新 `src/workspaces/api/lib/cspPolicy.test.ts` 与终端侧 `tauriCsp.test.ts`，统一断言合并后的安全基线。
4. **插件与权限精简**：
   - SSHX 前端未调用 `@tauri-apps/plugin-shell`（且 Connect Studio 已内置 `tauri-plugin-opener`），因此**不引入**多余的 `tauri-plugin-shell`；
   - [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json) 补充 `core:event:default`，复用已配置的 `dialog:default`。
5. **非 Tauri 浏览器预览与路径别名**：
   - 在 `tsconfig.json` 与 `vite.config.ts` 中配置路径别名 `@terminal/*` → `src/workspaces/terminal/*`（替代 SSHX 的 `@/*`，避免污染宿主全局根别名）；
   - 在 `loadConnectionCatalog` / `get_settings` / `diagnostic_logs_get` 等调用处针对非 Tauri 浏览器预览模式做安全降级，确保 `npm run dev` 在浏览器打开不会白屏崩溃。

---

## 5. 分阶段实施步骤

### 阶段 1：工程依赖、Tailwind 隔离配置与 Rust 依赖整合
1. 更新 [package.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/package.json)：
   - 新增依赖：`@radix-ui/react-accordion`（核对 `accordion.tsx` 是否需要，按需添加）、`@radix-ui/react-avatar`、`@radix-ui/react-dialog`、`@radix-ui/react-dropdown-menu`、`@radix-ui/react-label`、`@radix-ui/react-scroll-area`、`@radix-ui/react-select`、`@radix-ui/react-separator`、`@radix-ui/react-slot`、`@radix-ui/react-tabs`、`@radix-ui/react-tooltip`、`@xterm/xterm`、`@xterm/addon-fit`、`@xterm/addon-webgl`、`class-variance-authority`、`clsx`、`lucide-react`、`react-router-dom`、`tailwind-merge`；
   - 新增开发依赖：`tailwindcss@^3.4.19`、`tailwindcss-animate`、`postcss`、`autoprefixer`。
2. 新增 `postcss.config.js` 与 `tailwind.config.ts`（开启 `preflight: false`、`darkMode: ["selector", '[data-theme="dark"]']`、`--term-*` 变量映射、限定扫描 `./src/workspaces/terminal/**/*.{ts,tsx}`）。
3. 更新 [tsconfig.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/tsconfig.json) 与 [vite.config.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/vite.config.ts)，配置 `@terminal` 路径别名。
4. 更新 [src-tauri/Cargo.toml](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/Cargo.toml)：
   - 为 `tauri` 启用 `features = ["protocol-asset"]`；
   - 新增 `tokio`、`rusqlite`（`bundled`, `functions`）、`keyring`、`aes-gcm`、`argon2`、`uuid`、`log`、`thiserror`、`async-trait`、`encoding_rs`、`hmac`、`sha1`；
   - 新增平台条件依赖：macOS 启用 `portable-pty` + `nix`；非 macOS 启用 `russh` + `russh-sftp`；`dev-dependencies` 启用 `rusqlite` `trace` feature。
5. 更新 [src-tauri/capabilities/default.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/capabilities/default.json) 与 [src-tauri/tauri.conf.json](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/tauri.conf.json)（合并 CSP / devCsp 与 `assetProtocol`）。

### 阶段 2：Rust 终端/SSH/SFTP/安全后端完整迁移
1. 创建 `src-tauri/src/terminal/` 目录，完整迁入 SSHX 的 `crypto.rs`、`diagnostic.rs`、`models.rs`、`terminal_charset.rs`、`db/*`、`ssh/*`（含 `session/*`）、`commands/*`。
2. 调整模块路径为 `crate::terminal::...`，将数据库文件名设为 `terminal.db`、Keyring 服务名设为 `com.connectstudio.desktop`（账户 `terminal-database-key-v1`），保留全部测试用 `create_test_db` 与内存 KeyStore 隔离逻辑；将面向用户的错误文案中 `SSHX` 适度统一为 `Connect Studio`。
3. 更新 [src-tauri/src/lib.rs](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src-tauri/src/lib.rs)：
   - 挂载 `SessionManager`、`AuthPromptManager`、`HostKeyPromptManager`、`TransferCancellationManager` 状态；
   - 在 `.setup(...)` 中调用 `terminal::db::init_database(&app_handle)?` 与 `terminal::diagnostic::init(&app_handle, 2500, capture_on)`；
   - 在 `invoke_handler` 中注册全部 40 个终端相关命令（与现有 `get_app_info`、`http_client::http_request` 并存）。
4. 运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证 Rust 编译及全量后端单测（含原有 6 个 HTTP 单测 + 全部 SSHX 后端单测）通过。

### 阶段 3：前端领域层、Store、Hooks 与基础 UI 组件迁移
1. 迁入 `src/workspaces/terminal/store/index.ts`（调整主题与侧栏动作，支持与宿主主题同步）。
2. 迁入 `src/workspaces/terminal/lib/` 下全部 27 个领域库（将 `localStorage` 键名规范为 `cs.terminal.connections.collapsedGroupIds`，同步兼容/更新导入路径为 `@terminal/*`）。
3. 迁入 `src/workspaces/terminal/hooks/useSSH.ts` 与 `useTerminal.ts`。
4. 迁入 `src/workspaces/terminal/components/ui/*`（15 个 Radix/shadcn 组件，为 Portal 组件添加 `.terminal-portal` 类并确保 React 19 类型无警告）、`components/ssh/*`、`components/settings/TerminalPreview.tsx`、`components/file-transfer/FileTransferConnectionAlert.tsx`。
5. 编写 `src/workspaces/terminal/styles/terminal-workspace.css`，完成 `--term-*` 主题变量映射、Tailwind 指令引入、xterm 滚动条与动态壁纸样式隔离。

### 阶段 4：五大功能页面与终端工作台容器构建
1. 迁入并适配 `Connections.tsx`、`TerminalPage.tsx`、`FileTransferWorkspace.tsx`、`FileTransferPage.tsx`、`Settings.tsx`、`Diagnostics.tsx`：
   - 统一路径别名为 `@terminal/*`；
   - `TerminalPage.tsx` 接入 `workspaceActive` 上下文：仅在工作台激活且处于 `/terminal` 子页时消费缩放快捷键，并在工作台重新可见时自动 `fitAddon.fit()`；
   - `Settings.tsx` 主题修改同步通知宿主壳；
   - 将相关文案统一适配 Connect Studio 品牌规范（保留原 SSHX 全部功能与交互细节）。
2. 迁入并适配 `components/layout/MainLayout.tsx`、`Sidebar.tsx`、`LazyPage.tsx`、`workspaceMount.ts`（将 `h-screen` 改为 `h-full min-h-0`，去除重复 Logo 头，保留常驻保活机制）。
3. 编写 `src/workspaces/terminal/TerminalWorkspace.tsx`：
   - 以 `MemoryRouter` 包裹子路由并挂载全局 `<HostKeyTrustDialog />`；
   - 在容器上绑定作用域化 `contextmenu` 禁用；
   - 通过 `forwardRef` + `useImperativeHandle` 向宿主暴露 `toggleSidebar`、`openNewConnection`、`closeModals` 与状态回调（连接/会话数量变化、主题变化）。

### 阶段 5：Connect Studio 宿主集成与防冲突收口
1. 更新 [src/views/template.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/template.ts)：替换 `.term-ws` 为 `<div id="terminalWorkspaceRoot" class="terminal-workspace-mount"></div>`，移除 `#hostMask`，为顶栏终端徽标添加 `id="termBadge"`。
2. 重写 [src/views/terminal.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/views/terminal.ts)：挂载 `<TerminalWorkspace />` 并暴露标准控制器。
3. 更新 [src/main.ts](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/main.ts)：
   - `setWs` 同步调用 `termCtrl.setActive(name === "term")`；
   - `applyTheme` 同步调用 `termCtrl.setTheme(theme)`；
   - 顶栏终端徽标动态更新；
   - 完善 `keydown` 快捷键隔离（模态框检测、xterm 聚焦保护、macOS `Cmd+B` 与 tmux `Ctrl+B` 分离、`Esc` 放行给终端）；
   - 兼容 `?host=1` 调试参数转发至 `termCtrl.openNewConnection()`。
4. 清理 [src/styles/main.css](file:///Volumes/CaseSensitive/workspace/myself/connect-studio/src/styles/main.css) 中已废弃的原型 `.term-ws` 样式（如 `.term` / `.term-foot` / `#hostMask` 等冗余规则），保留 `.terminal-workspace-mount { flex: 1; min-width: 0; min-height: 0; display: flex; }`。

### 阶段 6：全量测试迁移与端到端回归验证
1. 迁入 SSHX 的 43 套 Vitest 单元/组件测试至 `src/workspaces/terminal/` 对应目录（处理 `happy-dom` vs `jsdom` 差异，必要时对个别依赖 DOM 特性的测试用 `@vitest-environment` 或补齐 mock）。
2. 更新合并后的 CSP 策略测试（`src/workspaces/api/lib/cspPolicy.test.ts` 与 `src/workspaces/terminal/lib/tauriCsp.test.ts`），新增工作台切换、主题同步与快捷键隔离集成测试。
3. 运行全量自动化验证：
   - `npm run test`（接口工作台 + 终端工作台全部 Vitest 测试通过）
   - `npm run build`（`tsc --noEmit && vite build` 零错误）
   - `cargo test --manifest-path src-tauri/Cargo.toml`（HTTP + SSH/SFTP/DB/加密/主机密钥全部 Rust 测试通过）
4. 手动端到端验收（`npm run tauri dev`）：
   - 在「终端 / 数据 / 接口」三个工作台间反复切换，确认三大工作台视觉无串色、无样式错位、快捷键互不干扰；
   - 连接管理：新建/编辑/删除连接与分组、拖拽排序、重点标星、私钥文件选择、测试连接、加密导出与重新导入；
   - 主机密钥信任：首次连接陌生主机弹出指纹核验窗、勾选确认后写入应用 `known_hosts`、编辑连接中可清除单主机缓存；
   - 终端交互：多标签打开/切换/`Shift+单击` 关闭、大输出滚动与流控、`Cmd/Ctrl + +/-/0` 缩放、断线后按回车重连、Vim 内 `Esc` 与 tmux `Ctrl+B` 正常、`keyboard-interactive` 验证码弹窗、终端内快速 SFTP 上传/下载；
   - 文件传输：多连接标签保活、本地/远程双栏浏览与搜索、多选上传/下载、进度条与取消、同名覆盖弹窗、断线快捷重连、历史记录持久保留；
   - 设置与诊断：字体/光标/scrollback/字符集实时生效、Symphony 配色与动态壁纸取色及透明度预览正常、诊断日志开启/实时推送/复制/清空正常；
   - 切到接口或数据工作台再切回终端工作台：已有 SSH 会话与文件传输任务不断开，窗口缩放后终端自动 `fit` 对齐。

---

## 6. 执行前待确认事项

在开始编写代码前，建议确认以下 4 项细节（若无特别说明将按 **推荐方案** 执行）：

1. **数据库文件与系统凭据库（Keyring）隔离**：
   - **推荐**：使用独立 `terminal.db` + `com.connectstudio.desktop` 钥匙串条目，与独立安装版 SSHX 完全解耦；原有 SSHX 连接可通过「加密导出/导入」一键迁移。
   - 备选：沿用 `sshx.db` 与 `com.tskfok.sshx` 钥匙串条目（注意会与单独运行的 SSHX 共享同一份钥匙串与配置）。
2. **进入「终端」工作台时的默认子视图**：
   - **推荐**：默认进入「连接管理」（`/connections`，与 SSHX 默认体验一致，点击任意主机即可一键打开终端或文件传输）。
   - 备选：默认进入「终端」（`/terminal`，通过连接选择器打开会话）。
3. **视觉配色融合策略**：
   - **推荐**：终端工作台的外壳控件（按钮、侧栏、卡片、弹窗）映射到 Connect Studio 浅/深色主题色板（靛蓝主色 `#4B5BF5` / `#7C89FF`），而终端画布内部 100% 保留 SSHX 的 Symphony 主题与动态壁纸取色系统。
   - 备选：完整保留 SSHX 原版蓝黑侧栏与配色方案。
4. **`Cmd/Ctrl + B` 侧栏折叠快捷键**：
   - **推荐**：在终端工作台激活时，macOS 仅响应用 `Cmd + B` 折叠侧栏，把 `Ctrl + B` 完整放行给终端内的 `tmux`；在终端聚焦时同样放行 `Ctrl + K` 给 Shell。
   - 备选：保持与当前 `main.ts` 完全一致的全局快捷键拦截。
