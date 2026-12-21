# UI 与状态管理技术栈收敛

> 状态：第一阶段已落地（图标统一 + 防扩散护栏），后续阶段按工作台逐步推进。

## 1. 现状（2026-12）

| 工作台 | 组件库 | 图标 | 状态管理 |
| --- | --- | --- | --- |
| 终端 `terminal` | Radix + Tailwind（`components/ui`，shadcn 风格，15 个组件） | lucide | zustand（`@terminal/store`） |
| Elasticsearch `es` | Tailwind 自写组件（`components/ui`，7 个，同名但 API 与终端不同） | lucide | react-query + 大型 Context（`providers/app-state.tsx`，约 350 行） |
| 数据库 `db` | **antd 5**（约 90 个文件，打包约 1.2 MB，另需 `@ant-design/v5-patch-for-react-19`） | lucide（经 `components/common/icons` 适配，见下） | zustand（11 个 store） |
| Redis `redis` | 手写 CSS | 内联 SVG | 组件内 state + 轻量 Context |
| 接口 `api` | 手写 CSS | 内联 SVG | zustand（4 个 store） |

外壳是原生 DOM（`src/main.ts` + `src/views/template.ts`），通过 `src/views/*.ts` 控制器挂载五个独立 React root（统一经 `mountWorkspaceRoot` 包错误边界与错误上报）。主题由外壳写 `data-theme` / `.dark`，再经各控制器 `setTheme` 推给各 root。

## 2. 目标

- **组件库**：Radix 原语 + Tailwind，组件集中在一处（目标位置 `src/components/ui`），各工作台不再各自维护同名组件。
- **图标**：只用 `lucide-react`。
- **状态管理**，按数据性质分工，而不是按工作台各选一套：
  - 后端数据（Tauri 命令的查询结果、需要缓存/失效/重试）→ react-query；
  - 跨组件共享的客户端状态（标签页、选中项、偏好）→ zustand；
  - Context 只用于依赖注入与命令式句柄（如工作台 handle、主题、回调），不承载频繁变化的业务状态。
- **长期**：外壳改为单一 React root，五个工作台作为常驻（不卸载）的子树，共享主题、快捷键和错误处理。

zustand 与 react-query 同时存在本身不是问题——两者职责不同；问题在于同一类数据在不同工作台用了不同方案，以及把业务状态塞进大型 Context。

## 3. 分阶段计划

### 阶段 1：图标统一 + 防扩散（已完成）

- db 工作台的 71 种 antd 图标全部换成 lucide，经 `src/workspaces/db/components/common/icons.tsx` 适配：保留 antd 的 `span.anticon` 外壳、`1em` 尺寸、`spin` 和 `aria-label`，使 antd 组件内的排版和现有测试不受影响；导出名沿用 antd 命名，组件只改导入来源。
- 从 `package.json` 移除 `@ant-design/icons` 直接依赖（antd 自身仍会间接依赖它，打包体积变化很小）。
- ESLint `no-restricted-imports`：`antd` / `@ant-design/*` 只允许在 `src/workspaces/db` 内使用；任何地方都不能再直接导入 `@ant-design/icons`。

### 阶段 2：合并共享组件库

- 以终端的 Radix 组件为基线建立 `src/components/ui`，把 `cn` 一并上移；Tailwind `content` 加入该目录。
- ES 的 `Dialog` 是受控的“标题 + 确认/取消”封装，与终端的 Radix 原语 API 不同：在共享库中提供 Radix 原语，再在其上实现同等的 `ConfirmDialog`，ES 改用后者。
- 两边按钮、输入框的字号/高度不同（ES 偏紧凑 `text-xs`，终端用 `--cs-font-size-base`），合并时以 size 变体区分，**需要人工逐屏核对视觉**。
- 验证：`tsc`、现有组件测试、两个工作台人工过一遍。

### 阶段 3：db 工作台逐步迁出 antd

按依赖从叶到根、每次一个功能域，单独提交：

1. 设置类与小型弹窗（`common/*Setting.tsx`、`CrashIssueUploadModal` 等）；
2. 连接管理（`components/connection`）；
3. 对象列表与概览（`components/database`、`trigger`、`index`、`foreignKey`）；
4. 表结构、SQL 编辑器周边；
5. 最难的放最后：表数据网格（antd `Table`，依赖虚拟滚动、列宽拖拽、单元格编辑）、结构/数据对比弹窗。需要先在共享库里补齐 Table/Tree/Form/Message 等缺失件（基于 `@tanstack/react-virtual` 和 Radix）。

每迁完一个文件，就把它的图标导入从 `components/common/icons` 改为直接 `lucide-react`。全部迁完后删除 `antd`、`@ant-design/v5-patch-for-react-19`、db 测试 setup 中的 antd 兼容代码和 `vite.config.ts` 中的 antd 分包，并把 ESLint 规则改为全局禁止。

### 阶段 4：状态管理按约定收敛

- ES：把 `providers/app-state.tsx` 中频繁变化的业务状态拆到 zustand store，Context 只留依赖注入；后端查询继续用 react-query。
- db / api：把直接在 zustand 里手写的“请求 + loading + 缓存”逐步改成 react-query，store 只保留客户端状态。
- 前提：阶段 5 之前每个 root 各自有 `QueryClientProvider`；单 root 后共用一个 `QueryClient`。

### 阶段 5：单一 React root

- 用一个 `AppShell` React 组件替代 `template.ts` + `main.ts` 的 DOM 操作（侧栏、工作台切换、主题、全局快捷键、命令面板、备份视图）。
- 五个工作台作为常驻子树，用 `hidden`/CSS 显隐，不卸载（保持连接、编辑器、终端会话）。
- 主题改为 Context，全局快捷键集中注册，错误边界按工作台分层。
- `src/views/*.ts` 控制器的命令式接口（`openConnection` 等）改为组件 props / ref。

## 4. 不做什么

- 不升级到 antd 6 来去掉 React 19 补丁包：这会在要移除的依赖上继续投入。
- 不一次性重写：每个阶段、每个功能域单独提交，并在合并前完成对应的测试与人工检查。
