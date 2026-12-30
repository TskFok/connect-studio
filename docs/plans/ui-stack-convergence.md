# UI 与状态管理技术栈收敛

> 状态：阶段 1（图标统一 + 防扩散护栏）、阶段 2（共享组件库）、阶段 3（db 迁出 antd，antd 已从项目移除）、阶段 4（状态管理按约定收敛）与阶段 5（单一 React root）已完成。剩余的是 Redis 与接口工作台迁移到共享组件库。

## 1. 现状（2026-12）

| 工作台 | 组件库 | 图标 | 状态管理 |
| --- | --- | --- | --- |
| 终端 `terminal` | 共享组件库 `src/components/ui`（Radix + Tailwind） | lucide | zustand（`@terminal/store`） |
| Elasticsearch `es` | 共享组件库 `src/components/ui`（紧凑尺寸档） | lucide | zustand（业务状态，每个 Provider 一份）+ react-query（集群查询）；Context 只传递 store 与动作 |
| 数据库 `db` | 共享组件库 `src/components/ui` | lucide | zustand（10 个 store）+ react-query（对象信息） |
| Redis `redis` | 手写 CSS | 内联 SVG | 组件内 state + 轻量 Context |
| 接口 `api` | 手写 CSS | 内联 SVG | zustand（4 个 store）+ react-query（历史、收藏、项目树） |

外壳是 `src/views/AppShell.tsx`，与五个工作台在同一个 React root 中；全应用只有 `src/main.tsx` 调用一次 `createRoot`。结构与约定见阶段 5。

## 2. 目标

- **组件库**：Radix 原语 + Tailwind，组件集中在一处（目标位置 `src/components/ui`），各工作台不再各自维护同名组件。
- **图标**：只用 `lucide-react`。
- **状态管理**，按数据性质分工，而不是按工作台各选一套：
  - 后端数据（Tauri 命令的查询结果、需要缓存/失效/重试）→ react-query；
  - 跨组件共享的客户端状态（标签页、选中项、偏好）→ zustand；
  - Context 只用于依赖注入与命令式句柄（如工作台 handle、主题、回调），不承载频繁变化的业务状态。
- **外壳**：单一 React root，五个工作台作为常驻（不卸载）的子树，共享主题、快捷键和错误处理。

zustand 与 react-query 同时存在本身不是问题——两者职责不同；问题在于同一类数据在不同工作台用了不同方案，以及把业务状态塞进大型 Context。

## 3. 分阶段计划

### 阶段 1：图标统一 + 防扩散（已完成）

- db 工作台的 71 种 antd 图标全部换成 lucide。当时用的适配层 `components/common/icons.tsx` 已随阶段 3 删除，现在直接从 `lucide-react` 导入。
- 图标放在共享 `Button`、菜单项内时由组件统一尺寸；其他位置用 `size` 指定，要随字号缩放就写 `size="1em"`。`svg` 作为 flex 子项会被压缩到 0 宽，容器可能变窄时要加 `shrink-0`。
- ESLint `no-restricted-imports` 全局禁止 `antd`、`antd/*`、`@ant-design/*`。

### 阶段 2：合并共享组件库（已完成）

- 组件集中在 `src/components/ui`，`cn` 在 `src/lib/utils.ts`，统一用 `@/` 别名导入；终端与 ES 不再各自维护 `components/ui`。
- Tailwind 入口从终端的 `index.css` 移到 `src/styles/tailwind.css`，由 `main.tsx` 插入到 `<body>` 开头，排在所有工作台样式之后。共享焦点样式为 `.ui-focus`，Portal 内容的基础样式为 `.ui-portal`。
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

### 阶段 4：状态管理按约定收敛（已完成）

查询的约定：

- 全应用共用 `src/lib/queryClient.ts` 的 `queryClient`。查询键以工作台名开头（`["es", …]`、`["db", …]`、`["api", …]`），清理缓存时按前缀删除，不调用会波及其他工作台的 `clear()`。
- 默认 `networkMode: "always"`：请求都经由 Tauri 命令发出，目标可能就在本机，浏览器判断为离线时也要执行。默认不重试，窗口获得焦点时不刷新。
- 写入后用 `refreshQueries(queryKey)` 重新读取。只调用 `invalidateQueries` 时，尚未完成首次加载的查询会沿用旧请求。
- `QueryClientProvider` 在 `AppShell` 最外层，查询 hook 不传入 `queryClient`；store 等组件之外的代码直接导入同一个实例。单独渲染带查询的组件时，测试用 `src/test/renderWithQueries` 的 `render`。
- 两个 vitest 环境的 `setup.ts` 在每个用例后清空共用的 `queryClient`，用例之间不共享缓存。

各工作台：

1. ES：
   - `providers/app-state.tsx` 只剩 Provider、与宿主的数据交换和三个 hook。状态、写盘、首次读取与备份导入、各类动作分别在 `app-state-internal/` 的 `store`、`persistence`、`lifecycle-actions` 和 `*-actions`，由 `create-app-state` 组装；
   - 每个 Provider 创建一份 store，不是模块级单例，测试之间和重建工作台时不会共享状态。组件用 `useAppStateField(字段)` 订阅，动作引用始终不变；
   - 需要持久化的状态整体放在 `data` 中，写盘按冷热分区比较引用，因此更新必须返回新对象，没有变化时返回原对象；
   - 读取成功之前不写盘，读取结束之前不上报连接；
   - 索引与字段元数据留在 store：它要随连接持久化，并供补全同步读取。
2. db 的表数据，按职责拆分但不使用 react-query：
   - `tableDataStore` 由 `tableDataSlices/` 组合：`requests`（进行中的请求与失效）、`querySlice`（页码、筛选、排序）、`loadSlice`（读取、总数、大字段）、`writeSlice`（写入后重新读取）、`cacheSlice`（切换与失效）、`retention`（内存预算）；
   - 未提交的编辑、勾选和滚动位置在 `tableUiStore`，由 `tableDataStore` 单向通知它清理；
   - 不用 react-query 的原因：取消要通知后端并整体恢复到上一页；同一筛选的各页共用总数；游标翻页依赖上一页；缓存按结果大小而非时间淘汰。这些都要在 react-query 之外另写一套，只会增加代码。
3. db 的对象信息：索引、触发器、外键、事件、例程、建表语句和表预览用 `useSchemaQuery`。读取范围（连接、库、表）是查询键，切换后不会再显示先前的数据。对象可能被其他客户端修改，因此每次打开都重新读取，不保留缓存。
4. 接口工作台：历史、收藏、项目树的查询在 `lib/queries.ts`，写入方调用 `refreshHistory`、`refreshFavorites`、`refreshProjects`，取代 store 中的刷新计数器。项目树的展开状态由保存的记录与当前树推导，不在每次读取后重写。

评估后保留手写的部分：

| 位置 | 理由 |
| --- | --- |
| db `connectionStore` | 建立、断开、重连是有先后顺序的命令，成功后还要更新多个 store；连接列表随这些命令更新，没有独立的缓存或失效 |
| db `favoriteStore`、`savedSqlStore`、`settingsStore` | 保存在本机的客户端状态，不是后端查询 |
| db `databaseSlices` 的库、表与表结构 | 与标签页、选中项和 DDL 失效一起更新，已有请求归属与合并；拆出后要双向同步 |
| db `dataTaskStore` | 后端事件推送的任务快照 |
| db `SessionInfoDialog`、`DataSyncPreview`、`SshTunnelFields`、结构对比 | 只在弹窗内读取一次或由用户触发，已处理迟到的响应或没有可变参数，迁移不减少代码 |
| api `requestStore`、`responseStore` | 表单编辑状态、串行写入和流式响应 |
| api 项目树搜索 | 带输入防抖的一次性查询，忽略过期结果只需几行 |

首屏 JS：外壳入口的静态依赖不变（约 116 KB）；默认打开的数据库工作台连同外壳由 1126 KB 增至 1158 KB（gzip 366 KB → 379 KB），增量是 react-query。

### 阶段 5：单一 React root（已完成）

结构：

```text
main.tsx                      查询启动失败的工作台，createShell，唯一的 createRoot
└─ AppShell                   不订阅状态，只渲染一次；最外层是 QueryClientProvider
   ├─ ShellPart › Titlebar    导航、徽标、环境按钮、主题
   ├─ WorkspacePane × 5       常驻，用 .is-on 控制显隐
   │  └─ ErrorScopeContext › WorkspaceErrorBoundary › Suspense › 工作台
   ├─ ShellPart › CommandPalette
   ├─ ShellPart › FeatureIntroDialog
   └─ ShellPart › BackupDialog
```

状态与接口：

- 外壳状态在 `views/shell.ts` 的 zustand store 中，每次 `createShell` 新建一份；`ShellProvider` 只传递 store 与操作。不用组件 state，是因为“切换后立即执行操作”和快捷键都要同步读到最新状态。组件用 `useShellState(选择器)` 订阅，因此切换工作台只重新渲染切出、切入的两个，徽标、环境和搜索变化不会重新渲染工作台。
- 工作台组件的属性是 `WorkspaceViewProps`：`active`、`theme`、`host`（回调，引用始终不变）和 `ref`。提供给外壳的操作是 `WorkspaceHandle`，可选方法就是可选能力，外壳不按工作台名称判断。
- 加载、重试、操作排队和“备份期间不挂载”在 `workspaceSlot.ts`。工作台渲染出错后 `ref` 变为空，期间的操作同样排队，恢复后执行。
- `flushesBeforeBackup` 标记备份前必须落盘的工作台（ES、接口）：已打开却无法落盘时中止备份，不会遗漏数据。

隔离：

- 错误边界都继承 `ScopedErrorBoundary`，所属名称来自 `ErrorScopeContext`。React 只在根上统一上报，靠边界自带的名称标明来源；`reportsOwnErrors` 的边界已自行上报，统一上报会跳过。
- `onUncaughtError` 与 `onRecoverableError` 不提供边界，日志标为“应用”，需要从组件堆栈判断来源。
- 不能用 `<Activity>` 隐藏工作台：它会清理 effect，使终端会话、快捷键和自动保存停止。
- Portal 中的 React 事件会沿组件树冒泡，因此工作台的祖先节点不绑定任何 React 事件。
- 全局快捷键集中在 `useGlobalShortcuts`，用 `useLayoutEffect` 注册：监听顺序要早于工作台在 `document` 上的监听，才能阻止同一次 Escape 继续传递。

保留命令式写法的部分：

| 位置 | 理由 |
| --- | --- |
| 备份与功能介绍用原生 `<dialog>`，由 ref 打开 | 位于浏览器顶层，自行使背景不可操作；换成共享 `Dialog` 会改动工作台节点的 `aria-hidden` 与滚动状态，外观也会变 |
| 主题写到 `<html>`（`shell.ts` 的 `applyTheme`） | `<html>` 不在 React 树中；要先写入再通知界面，工作台的 effect 才能读到新的 CSS 变量 |
| `main.tsx` 插入工具类样式、添加 `is-mac-tauri` | 渲染之前执行一次，与界面状态无关 |
| `utils/dom.ts` 的 `toast` | 只有接口工作台的环境按钮提示在用；改用共享 `Toaster` 会改变外观，随接口工作台迁移到共享组件库时处理 |

## 4. 不做什么

- 不一次性重写：每个阶段、每个功能域单独提交，并在合并前完成对应的测试与人工检查。
