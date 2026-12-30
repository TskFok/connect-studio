// tableDataStore 的状态与 action 类型，供各切片共享。
import type { StoreApi } from "zustand";
import type { TableSortField } from "../../services/tauriCommands";
import type { TablePageInfo, TablePageNavigation } from "../../types";
import type { WhereFilterConfig } from "../../utils/whereFilterUtils";

/** 单表数据区域的纵向和横向滚动偏移 */
export interface TableScrollPosition {
  top: number;
  left: number;
}

export interface LoadedPageContext {
  page: number;
  queryKey: string;
}

export interface PendingPageNavigation extends LoadedPageContext {
  navigation: TablePageNavigation;
}

/** 单表的快照数据，用于切换时恢复 */
export interface TableDataSnapshot {
  cacheKey?: string;
  retention?: "resident" | "evicted";
  retainedRowCount?: number;
  columns: string[];
  rows: unknown[][];
  total: number;
  page: number;
  pageSize: number;
  /** 排序键列表，顺序即为 ORDER BY 优先级 */
  sortFields: TableSortField[];
  whereClause: string;
  /** 筛选器 UI 的行配置，用于标签页/表切换后恢复输入框 */
  filterRows: WhereFilterConfig[];
  dataError: string | null;
  executionTime: number | null;
  lastSelectColumns: string[] | undefined;
  /** 含义同 TableDataState 的同名字段 */
  totalCountStale?: boolean;
  totalCountUnknown?: boolean;
  pagination?: TablePageInfo | null;
  executedSql?: string | null;
  loadedPageContext?: LoadedPageContext | null;
}

/** 一条待提交的单元格修改记录 */
export interface PendingChange {
  /** 数据行索引，仅用于提交确认弹窗展示 */
  rowKey: number;
  /** 列名 */
  colName: string;
  /** 原始值 */
  oldValue: unknown;
  /** 新值 */
  newValue: unknown;
  /** 该行的主键值 */
  primaryKeys: Record<string, unknown>;
}

export interface TableDataState {
  cacheKey?: string;
  retention: "resident" | "evicted";
  retainedRowCount: number;
  visibleTableKey: string | null;
  setVisibleTable: (key: string | null) => void;
  /** 当前表标识 connId|database|table */
  activeTableKey: string | null;
  /** 按表缓存的快照（切换时不重新加载） */
  tableDataCache: Record<string, TableDataSnapshot>;
  /** 数据任务使结果过期的表，刷新成功后移除。 */
  staleTableKeys: Record<string, true>;
  /** 按表缓存的待提交修改，key=connId|database|table */
  pendingChangesCache: Record<string, Record<string, PendingChange>>;
  /**
   * 正在提交待提交修改的表。请求发出后无法撤回，期间忽略对该表待提交项的增删改，
   * 使显示的内容与已发出的请求一致；放在 store 中，切表或关闭标签后仍保留到请求结束。
   * 值标识持有锁定的那次提交，迟到的旧请求据此不会解除后来的锁定。
   */
  submittingTableKeys: Record<string, symbol>;
  /** 按表缓存的行勾选 key，避免组件重挂载后丢失 */
  rowSelectionCache: Record<string, string[]>;
  /** 按表缓存的滚动位置，避免切换表后回到顶部 */
  scrollPositionCache: Record<string, TableScrollPosition>;
  /** count 缓存：key=tableKey|whereClause，换页/排序时复用，不重复请求 */
  countCache: Record<string, number>;
  /** 列名列表 */
  columns: string[];
  /** 行数据 */
  rows: unknown[][];
  /** 满足条件的总行数；totalCountUnknown 为 true 时没有意义 */
  total: number;
  /** 当前页码 (从 1 开始) */
  page: number;
  /** 每页行数 */
  pageSize: number;
  /** 排序字段（多列排序时按数组顺序） */
  sortFields: TableSortField[];
  /** WHERE 条件 */
  whereClause: string;
  /** 筛选器行配置（用于切换表/标签页后恢复 UI） */
  filterRows: WhereFilterConfig[];
  /** 是否正在加载数据 */
  dataLoading: boolean;
  /** 是否正在加载总数（与数据分离请求时，count 可能晚于数据返回） */
  totalCountLoading: boolean;
  /** 当前表存在可中断的只读加载请求（不包含写入）。 */
  canCancelLoad: boolean;
  /** 增删改后或重新统计失败、中断时，已有总数可能已过期，需手动刷新分页 */
  totalCountStale: boolean;
  /** 当前表和筛选条件还没有统计成功过（统计中、失败或被中断） */
  totalCountUnknown: boolean;
  /** 数据加载错误 */
  dataError: string | null;
  /** 最近一次查询耗时 (毫秒) */
  executionTime: number | null;
  /** 与成功返回的行一起更新的分页边界和实际 SQL */
  pagination: TablePageInfo | null;
  executedSql: string | null;
  /** 仅成功加载页面可以作为相邻导航的起点 */
  _loadedPageContext: LoadedPageContext | null;
  /** setPage 创建、loadData 消费的一次性导航，刷新不会重复使用 */
  _pendingNavigation: PendingPageNavigation | null;
  /** 最近一次查询使用的 selectColumns（用于后续 reload 保持一致） */
  lastSelectColumns: string[] | undefined;
  /** 筛选触发计数器：每次 setWhereClause 调用时递增，确保相同条件也能触发重新加载 */
  _filterTrigger: number;

  // Actions
  /** 加载表数据，selectColumns 为可见列列表（后端自动合并主键列），为空时 SELECT * */
  loadData: (
    connId: string,
    database: string,
    table: string,
    selectColumns?: string[]
  ) => Promise<void>;
  /** 立即停止当前表的加载状态，并请求后端取消尚未完成的查询。 */
  cancelLoad: () => Promise<void>;
  /** 仅重新统计总行数（刷新分页），不重新加载当前页数据 */
  refreshPagination: (
    connId: string,
    database: string,
    table: string
  ) => Promise<boolean>;
  /** 切换页码 */
  setPage: (page: number, direction?: "next" | "previous") => void;
  /** 切换每页大小 */
  setPageSize: (size: number) => void;
  /**
   * 设置排序（单列表便捷方法，会覆盖多列排序）
   */
  setSort: (
    column: string | undefined,
    order: "ASC" | "DESC" | undefined
  ) => void;
  /**
   * 表头排序交互：additive=false 时与原先单击一致（主序列循环 DESC→ASC→清除）；
   * additive=true（如按住 Shift）时在末尾追加次要排序键，或对已存在列在其位置上循环 DESC→ASC→移除该项。
   */
  toggleSortColumn: (column: string, additive: boolean) => void;
  /** 从多列排序中移除指定列（其余顺序不变） */
  removeSortField: (column: string) => void;
  /** 将 sortFields 中下标为 index 的项与相邻项交换（-1 前移，+1 后移） */
  shiftSortFieldPriority: (index: number, direction: -1 | 1) => void;
  /** 设置 WHERE 条件；可选传入筛选行配置以在切换表/标签页后恢复 UI */
  setWhereClause: (clause: string, filterRows?: WhereFilterConfig[]) => void;
  /** 更新一行 (保存到后端) */
  updateCell: (
    connId: string,
    database: string,
    table: string,
    primaryKeys: Record<string, unknown>,
    updates: Record<string, unknown>
  ) => Promise<void>;
  /**
   * 在单个事务中批量更新多行（任一行失败则整批回滚）。成功后刷新当前页。
   * 期间锁定该表的待提交修改，请求结束、断开连接或 reset 后解除；关闭标签不解除。
   * 仅写入失败时抛出，此时不会发生部分提交；已写入但刷新失败只记录 dataError。
   * 返回实际命中的行数；目标行已不存在时会少于提交的行数。
   */
  batchUpdateCells: (
    connId: string,
    database: string,
    table: string,
    rows: {
      primaryKeys: Record<string, unknown>;
      updates: Record<string, unknown>;
    }[]
  ) => Promise<number>;
  /** 插入新行。仅写入失败时抛出；已写入但刷新失败只记录 dataError，避免误导用户重复插入。 */
  insertRow: (
    connId: string,
    database: string,
    table: string,
    values: Record<string, unknown>
  ) => Promise<void>;
  /** 删除多行，返回实际删除的行数。失败约定同 insertRow。 */
  deleteRows: (
    connId: string,
    database: string,
    table: string,
    primaryKeys: Record<string, unknown>[]
  ) => Promise<number>;
  /** 重置状态 */
  reset: () => void;
  /** 切换到指定表，恢复缓存或准备加载；返回是否从缓存恢复（无需 reload） */
  switchToTable: (connId: string, database: string, table: string) => boolean;
  /**
   * TRUNCATE 等清空表数据后：清除该表 count 缓存；若当前数据视图正是此表则重新 loadData。
   */
  afterTableDataCleared: (
    connId: string,
    database: string,
    table: string
  ) => void;
  /** 外部数据任务完成：仅使查询结果过期，保留所有编辑草稿。 */
  markTableDataStale: (connId: string, database: string, table: string) => void;
  /** 关闭标签时移除该表的缓存；待提交修改一并丢弃，正在提交的除外（保留到请求结束） */
  removeTableFromCache: (
    connId: string,
    database: string,
    table: string
  ) => void;
  /**
   * 表已删除：移除该表的缓存和全部待提交修改，以免重建同名表后重新出现。
   * 正在提交的也丢弃；提交锁定仍在请求结束时解除。
   */
  dropTableCache: (connId: string, database: string, table: string) => void;
  /** 表已重命名：待提交修改按主键和列定位，仍然有效，转到新表名；其余缓存移除 */
  renameTableCache: (
    connId: string,
    database: string,
    oldName: string,
    newName: string
  ) => void;
  /** 数据库已删除：对库内所有表的处理同 dropTableCache */
  dropDatabaseCache: (connId: string, database: string) => void;
  /** 数据库已重命名：对库内所有表的处理同 renameTableCache，表名不变 */
  renameDatabaseCache: (
    connId: string,
    oldName: string,
    newName: string
  ) => void;
  /** 连接断开时移除该连接下所有缓存，保留其他连接标签页内容 */
  removeConnectionCache: (connId: string) => void;
  /** 设置指定表的一条待提交修改（该表提交期间忽略，下面两个方法同理） */
  setPendingChange: (
    connId: string,
    database: string,
    table: string,
    changeKey: string,
    change: PendingChange
  ) => void;
  /** 移除指定表的一条待提交修改 */
  removePendingChange: (
    connId: string,
    database: string,
    table: string,
    changeKey: string
  ) => void;
  /** 清空指定表的待提交修改 */
  clearPendingChanges: (
    connId: string,
    database: string,
    table: string
  ) => void;
  /** 获取指定表的待提交修改 Map */
  getPendingChangesForTable: (
    connId: string,
    database: string,
    table: string
  ) => Map<string, PendingChange>;
  /** 更新指定表的行勾选缓存 */
  setRowSelection: (
    connId: string,
    database: string,
    table: string,
    rowKeys: string[]
  ) => void;
  /** 清空指定表的行勾选缓存 */
  clearRowSelection: (connId: string, database: string, table: string) => void;
  /** 更新指定表的滚动位置 */
  setScrollPosition: (
    connId: string,
    database: string,
    table: string,
    position: TableScrollPosition
  ) => void;
}

export type TableDataSet = StoreApi<TableDataState>["setState"];
export type TableDataGet = StoreApi<TableDataState>["getState"];
/** 按功能拆分的 store 切片：只负责 TableDataState 中列出的那部分 action。 */
export type TableDataSlice<K extends keyof TableDataState> = (
  set: TableDataSet,
  get: TableDataGet
) => Pick<TableDataState, K>;
