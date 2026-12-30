# UI 与状态管理技术栈收敛

> 状态：阶段 1（图标统一 + 防扩散护栏）、阶段 2（共享组件库）与阶段 3（db 迁出 antd，antd 已从项目移除）已完成，下一步是阶段 4。

## 1. 现状（2026-12）

| 工作台 | 组件库 | 图标 | 状态管理 |
| --- | --- | --- | --- |
| 终端 `terminal` | 共享组件库 `src/components/ui`（Radix + Tailwind） | lucide | zustand（`@terminal/store`） |
| Elasticsearch `es` | 共享组件库 `src/components/ui`（紧凑尺寸档） | lucide | react-query + 大型 Context（`providers/app-state.tsx`，约 350 行） |
| 数据库 `db` | 共享组件库 `src/components/ui` | lucide | zustand（11 个 store） |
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

- db 工作台的 71 种 antd 图标全部换成 lucide。当时用的适配层 `components/common/icons.tsx` 已随阶段 3 删除，现在直接从 `lucide-react` 导入。
- 图标放在共享 `Button`、菜单项内时由组件统一尺寸；其他位置用 `size` 指定，要随字号缩放就写 `size="1em"`。`svg` 作为 flex 子项会被压缩到 0 宽，容器可能变窄时要加 `shrink-0`。
- ESLint `no-restricted-imports` 全局禁止 `antd`、`antd/*`、`@ant-design/*`。

### 阶段 2：合并共享组件库（已完成）

- 组件集中在 `src/components/ui`，`cn` 在 `src/lib/utils.ts`，统一用 `@/` 别名导入；终端与 ES 不再各自维护 `components/ui`。
- Tailwind 入口从终端的 `index.css` 移到 `src/styles/tailwind.css`，由 `main.ts` 插入到 `<body>` 开头，排在所有工作台样式之后。共享焦点样式为 `.ui-focus`，Portal 内容的基础样式为 `.ui-portal`。
- Preflight 是关闭的，因此共享组件凡用到边框都显式写 `border-solid` 和颜色，不依赖所在工作台的兜底样式。
- 尺寸差异用变体表达：`Button` 的 `compact` / `compact-sm` / `compact-icon`，`Input`、`Textarea` 的 `size="compact"`。颜色与悬停态以终端为准。
- 弹窗有两种，按归属选择：
  - `Dialog`：Radix 原语，模态，挂到 body；
  - `WorkspaceDialog`：受控的“标题 + 正文 + 底部操作”，基于 Radix 非模态模式，渲染在工作台内并随其显隐。原计划叫 `ConfirmDialog`，但多数用法是表单或说明而非确认框。不用模态是因为弹窗打开时仍可用 Cmd+K 切换工作台，焦点陷阱和 body 点击锁定会使命令面板与其他工作台无法操作。

### 阶段 3：db 工作台逐步迁出 antd（已完成）

按依赖从叶到根、每次一个功能域，单独提交。各功能域留下的约定：

1. 设置类与小型弹窗：
   - 已迁：`IdleTimeoutSetting`、`ShortcutsHelpModal`、`CrashIssueUploadModal`、`DeferredFeatureBoundary`、`ErrorBoundary`、`SqlPreviewModal`、`QuerySqlPreviewModal`、`TableSqlExamples`、`CreateTableSql`、`SqlEditorLazy`；
   - `SafeInput` 已随最后一个使用方删除，改用共享 `Input`、`Textarea` 加 `readSafeInputValue`（弯引号还原）；
   - `ThemeToggle`、`WindowLaunchSetting` 没有生产代码引用，已直接删除；
2. 连接管理（`components/connection` 与 `FilePathInput`，已迁）：
   - 不引入表单库。表单值、校验、生成连接配置是 `connectionFormState.ts` 里的纯函数，组件只持有一份 React state；
   - 表单项用共享的 `ConnectionEditorField`（标签、必填、错误、说明与控件的无障碍关联），二次确认用共享的 `ConfirmDialog`；
   - 连接列表与连接首页共用 `useConnectionDialogs`（分组命名、删除分组、删除连接）；
3. 对象列表与概览（`components/database`、`trigger`、`index`、`foreignKey`，已迁）：
   - 列表用 `components/common/DataTable`：列宽拖拽、列排序、行内省略，传 `virtualRowHeight` 时启用虚拟滚动。例程、事件和表列表的列宽与列顺序仍由 `useListTableSettings` 持久化；
   - 对象树是 `ObjectTree`（`@tanstack/react-virtual`），只支持“数据库 → 表”两级，不做通用树组件；
   - 弹窗由调用方按条件挂载，不接收 `open`，打开时即为初始状态，切换连接或数据库时关闭；
   - SQL 文件导入导出的确认、进度、结果都是状态驱动的弹窗。任务结束时若已离开概览页，结果改用消息提示；
   - 收藏与已保存 SQL 共用 `SidebarListPopover`；
4. 表结构、SQL 编辑器周边（`TableStructure`、`TableContent`、`TableTabsBar`、`SqlEditor`，已迁）：
   - 标签栏用 `components/common/ScrollTabsList`（基于共享 `Tabs`）：标签过多时横向滚动，当前标签自动滚入可见，不做“更多”下拉。表详情里打开过的面板保持挂载；
   - 分页用 `components/common/Pagination`，SQL 结果表用 `DataTable` 的虚拟滚动。结果区拆为 `SqlResultPanel`，分页状态也在其中；
   - `DataTable` 新增 `rowComponent`（替换行元素，表结构的拖拽排序用它）和 `scrollResetKey`（换结果或翻页时回到顶部）；
   - 新增、编辑列共用 `ColumnEditorDialog`，SQL 预览与保存用同一份请求。表单不显示的类型参数（如 PostgreSQL 的 `varchar` 长度）原样保留，不随保存丢失；
   - 高危 SQL 确认是状态驱动的 `ConfirmDialog`，离开标签或切换连接视为取消；
5. 数据同步与传输（`components/dataTasks`，已迁）：
   - 数据库与源表选择用 `components/common/SearchableSelect`（可搜索、虚拟滚动，支持多选和数量上限）；表名、字段名仍可自由输入，候选项用原生 `datalist`；
   - `WorkspaceDialog` 关闭时会卸载内容，向导未提交的配置由 `DataTaskPanel` 以 `DataTaskDraft` 保存，重开后恢复步骤、端点与映射；
   - 共享组件新增 `Progress`（SQL 文件导入导出共用）和 `Alert` 的 `success` 样式；
6. 结构对比（`components/databaseCompare`，已迁）：
   - 关闭即清空端点、结果与同步计划，执行期间两层弹窗都不能关闭。这些状态在 `DatabaseCompareModal` 中，不受 `WorkspaceDialog` 卸载影响；
   - 同步预览与对比弹窗并列渲染，靠先后顺序叠放，Escape 只关闭最上层；
   - 差异表改为可展开的列表，展开后用 `DataTable` 显示字段差异，因此 `DataTable` 不需要支持展开行；
   - 共享组件的补充：`Progress` 不传 `percent` 时显示未知进度，`Checkbox` 支持半选，`WorkspaceDialog` 可指定关闭按钮名称，`Pagination` 可固定每页数量并指定名称与单位，`SearchableSelect` 可禁用；
7. 表数据网格（`components/table` 其余部分，已迁）：
   - `VirtualDataTable` 仍是自行实现的虚拟滚动网格，样式改由 `db-workspace.css` 的类和外壳主题变量驱动。单元格内不挂 Radix 组件，提示一律用原生 `title`；
   - 单元格编辑弹窗挂到最近的 `data-cell-dialog-host`（数据面板根节点）：留在单元格内会受虚拟滚动卸载和单元格样式影响；
   - 日期时间用 `TemporalInput`：始终可编辑的文本框保存数据库原文，旁边的按钮打开自制的 `TemporalPanel`（日历加时分秒）。不用原生 `datetime-local`，因为它最多到毫秒、格式随系统变化；也不新增依赖，日期计算用已有的 `dayjs`；
   - 筛选值编辑器 `FilterValueEditor` 改为按需挂载的弹窗，与筛选弹窗叠放，Escape 只关闭最上层；
   - 删除行用共享 `ConfirmDialog`；`ReviewChangesModal` 用 `DataTable`；`Pagination` 新增 `disabled`、`summary`，并在上一页、下一页时传出方向，供后端游标翻页；
   - 工具栏中只在加载时出现的“中断加载”放在列显示设置之后：Radix 浮层会跟随触发按钮移动，按钮被推开时浮层会从指针下移走；
8. 外壳（`DbWorkspace`、`AppTitlebar`，已迁）：
   - 主题完全由外壳的 CSS 变量驱动，不再需要 `ConfigProvider` 和主题换算；
   - 连接切换菜单用共享 `DropdownMenu` 的非模态模式，打开时仍可用 Cmd+K；
   - 标题栏按钮的提示用原生 `title`。禁用的按钮不响应悬停，提示放在外层元素上。

消息提示的约定：

- 显示容器是共享的 `Toaster`（`src/components/ui/toaster.tsx`，基于 sonner），ES 与 db 共用外观和位置，用 `id` 区分归属，避免串到其他工作台；
- db 内统一调用 `utils/toast` 的 `toast.success / info / warning / error`；
- db 的容器放在错误边界之外并挂到 body，崩溃页的提示才能显示，切到其他工作台后也仍能看到。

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

- 不一次性重写：每个阶段、每个功能域单独提交，并在合并前完成对应的测试与人工检查。
