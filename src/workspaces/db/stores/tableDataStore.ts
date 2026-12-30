import { create } from "zustand";
import {
  estimateResultBytes,
  resultCacheController,
} from "../utils/resultCacheBudget";
import * as api from "../services/tauriCommands";
import type { TableSortField } from "../services/tauriCommands";
import type {
  TablePageInfo,
  TablePageNavigation,
  TablePageResult,
} from "../types";
import type { WhereFilterConfig } from "../utils/whereFilterUtils";

export type { TableSortField };

/** 单表数据区域的纵向和横向滚动偏移 */
export interface TableScrollPosition {
  top: number;
  left: number;
}

interface LoadedPageContext {
  page: number;
  queryKey: string;
}

interface PendingPageNavigation extends LoadedPageContext {
  navigation: TablePageNavigation;
}

/** 单表的快照数据，用于切换时恢复 */
interface TableDataSnapshot {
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

function omitKey<T>(record: Record<string, T>, key: string): Record<string, T> {
  const next = { ...record };
  delete next[key];
  return next;
}

function omitPrefix<T>(
  record: Record<string, T>,
  prefix: string
): Record<string, T> {
  return Object.fromEntries(
    Object.entries(record).filter(([key]) => !key.startsWith(prefix))
  );
}

function tableKey(connId: string, database: string, table: string): string {
  return `${connId}|${database}|${table}`;
}

/** count 的缓存 key：仅表+whereClause 决定总数，换页/排序不变化 */
function countCacheKey(key: string, whereClause: string): string {
  return `${key}|${whereClause}`;
}

function pageQueryKey(
  key: string,
  params: Pick<TableDataSnapshot, "pageSize" | "sortFields" | "whereClause">,
  selectColumns: string[] | undefined
): string {
  return JSON.stringify([
    key,
    params.pageSize,
    params.sortFields,
    params.whereClause,
    selectColumns ?? null,
  ]);
}

/** 只保留查询条件等上下文，释放行和游标；恢复时须重新加载。 */
function evictedSnapshot(snapshot: TableDataSnapshot): TableDataSnapshot {
  return {
    ...snapshot,
    rows: [],
    retention: "evicted",
    pagination: null,
    loadedPageContext: null,
  };
}

/** 两份快照的页码、每页行数、排序、筛选和查询列是否都相同。 */
function isSamePageQuery(a: TableDataSnapshot, b: TableDataSnapshot) {
  return (
    a.page === b.page &&
    pageQueryKey("", a, a.lastSelectColumns) ===
      pageQueryKey("", b, b.lastSelectColumns)
  );
}

function clearPageContext() {
  return {
    pagination: null,
    executedSql: null,
    _loadedPageContext: null,
    _pendingNavigation: null,
  };
}

/** 重新加载某张表数据时分页/筛选参数：当前视图即该表时用全局状态，否则用该表快照（避免切换标签后误用其它表的 page/where） */
type ReloadQueryParams = Pick<
  TableDataSnapshot,
  | "page"
  | "pageSize"
  | "sortFields"
  | "whereClause"
  | "filterRows"
  | "lastSelectColumns"
>;

function getReloadQueryParams(
  get: () => TableDataState,
  connId: string,
  database: string,
  table: string
): ReloadQueryParams {
  const key = tableKey(connId, database, table);
  const s = get();
  if (s.activeTableKey === key) {
    return {
      page: s.page,
      pageSize: s.pageSize,
      sortFields: s.sortFields,
      whereClause: s.whereClause,
      filterRows: s.filterRows,
      lastSelectColumns: s.lastSelectColumns,
    };
  }
  const cached = s.tableDataCache[key];
  if (cached) {
    return {
      page: cached.page,
      pageSize: cached.pageSize,
      sortFields: cached.sortFields ?? [],
      whereClause: cached.whereClause,
      filterRows: cached.filterRows ?? [],
      lastSelectColumns: cached.lastSelectColumns,
    };
  }
  return {
    page: s.page,
    pageSize: s.pageSize,
    sortFields: s.sortFields,
    whereClause: s.whereClause,
    filterRows: s.filterRows,
    lastSelectColumns: s.lastSelectColumns,
  };
}

function applyCrudDataReload(
  set: (
    partial:
      | Partial<TableDataState>
      | ((state: TableDataState) => Partial<TableDataState>)
  ) => void,
  get: () => TableDataState,
  key: string,
  rp: ReloadQueryParams,
  result: TablePageResult
) {
  const ccKey = countCacheKey(key, rp.whereClause);
  const previous =
    get().activeTableKey === key ? get() : get().tableDataCache[key];
  const prevTotal = previous?.total ?? 0;
  const totalCountUnknown = previous ? !!previous.totalCountUnknown : true;

  const snapshot: TableDataSnapshot = {
    cacheKey: `table:${key}:${++tableResultGeneration}`,
    retention: "resident",
    retainedRowCount: result.rows.length,
    columns: result.columns,
    rows: result.rows,
    total: prevTotal,
    page: rp.page,
    pageSize: rp.pageSize,
    sortFields: rp.sortFields,
    whereClause: rp.whereClause,
    filterRows: rp.filterRows,
    dataError: null,
    executionTime: result.execution_time_ms,
    lastSelectColumns: rp.lastSelectColumns,
    totalCountStale: true,
    totalCountUnknown,
    pagination: result.pagination ?? null,
    executedSql: result.executed_sql ?? null,
    loadedPageContext: {
      page: rp.page,
      queryKey: pageQueryKey(key, rp, rp.lastSelectColumns),
    },
  };

  set((s) => {
    const nextCount = { ...s.countCache };
    delete nextCount[ccKey];
    const nextCache = { ...s.tableDataCache, [key]: snapshot };
    const navigatedAway = s.activeTableKey !== null && s.activeTableKey !== key;
    if (navigatedAway) {
      return { tableDataCache: nextCache, countCache: nextCount };
    }
    return {
      cacheKey: snapshot.cacheKey,
      retention: "resident",
      retainedRowCount: snapshot.retainedRowCount ?? 0,
      columns: result.columns,
      rows: result.rows,
      total: prevTotal,
      executionTime: result.execution_time_ms,
      dataLoading: false,
      dataError: null,
      totalCountStale: true,
      totalCountUnknown,
      pagination: snapshot.pagination ?? null,
      executedSql: snapshot.executedSql ?? null,
      _loadedPageContext: snapshot.loadedPageContext ?? null,
      _pendingNavigation: null,
      tableDataCache: nextCache,
      countCache: nextCount,
    };
  });
}

async function reloadAfterMutation(
  set: (
    partial:
      | Partial<TableDataState>
      | ((state: TableDataState) => Partial<TableDataState>)
  ) => void,
  get: () => TableDataState,
  connId: string,
  database: string,
  table: string,
  key: string,
  isCurrent: () => boolean
) {
  const rp = getReloadQueryParams(get, connId, database, table);
  const isActive =
    get().activeTableKey === key || get().activeTableKey === null;
  const loadId = isActive ? ++_loadCounter : _loadCounter;
  const sourceContext = isActive
    ? get()._loadedPageContext
    : get().tableDataCache[key]?.loadedPageContext;
  // 写入完成前发起的计数可能不含这次写入，全部作废；此后发起的计数不受影响。
  for (const request of pendingTableRequests)
    if (request.key === key && request.kind === "count")
      request.cancelled = true;
  if (isActive)
    set({
      _pendingNavigation: null,
      totalCountLoading: false,
      totalCountStale: true,
    });
  const result = await api.queryTableData(
    connId,
    database,
    table,
    rp.page,
    rp.pageSize,
    rp.sortFields.length > 0 ? rp.sortFields : undefined,
    rp.whereClause || undefined,
    rp.lastSelectColumns,
    true
  );
  // 写操作所属标签已关闭/断线时，迟到的重新加载不得复活缓存。
  if (!isCurrent()) return;
  // 新的页面请求或查询条件优先；后台源表重载仍只更新其缓存。
  const current = get();
  if (current.activeTableKey === key || current.activeTableKey === null) {
    if (_loadCounter !== loadId) return;
  } else {
    const cached = current.tableDataCache[key];
    if (!cached || cached.loadedPageContext !== sourceContext) return;
  }
  applyCrudDataReload(set, get, key, rp, result);
}

const initialSlice = {
  cacheKey: undefined as string | undefined,
  retention: "resident" as "resident" | "evicted",
  retainedRowCount: 0,
  columns: [] as string[],
  rows: [] as unknown[][],
  total: 0,
  totalCountUnknown: false,
  page: 1,
  pageSize: 50,
  sortFields: [] as TableSortField[],
  whereClause: "",
  filterRows: [] as WhereFilterConfig[],
  dataError: null as string | null,
  executionTime: null as number | null,
  pagination: null as TablePageInfo | null,
  executedSql: null as string | null,
  _loadedPageContext: null as LoadedPageContext | null,
  _pendingNavigation: null as PendingPageNavigation | null,
  lastSelectColumns: undefined as string[] | undefined,
  _filterTrigger: 0,
  canCancelLoad: false,
};

let tableResultGeneration = 0;
let _loadCounter = 0;
let _requestCounter = 0;

interface PendingTableRequest {
  connId: string;
  key: string;
  executionId: string;
  loadId: number;
  kind: "data" | "count";
  whereClause: string;
  cancelled: boolean;
}

const pendingTableRequests = new Set<PendingTableRequest>();
const pendingTableWrites = new Set<{ key: string }>();

function registerTableWrite(key: string) {
  const write = { key };
  pendingTableWrites.add(write);
  const cacheKey = useTableDataStore.getState().tableDataCache[key]?.cacheKey;
  const release = cacheKey ? resultCacheController.pin(cacheKey) : () => {};
  return Object.assign(
    () => {
      pendingTableWrites.delete(write);
      release();
    },
    {
      isCurrent: () => pendingTableWrites.has(write),
    }
  );
}

function registerTableRequest(
  connId: string,
  key: string,
  kind: PendingTableRequest["kind"],
  whereClause: string
): PendingTableRequest {
  const request = {
    connId,
    key,
    kind,
    whereClause,
    executionId:
      globalThis.crypto?.randomUUID?.() ??
      `table-${Date.now()}-${++_requestCounter}`,
    loadId: _loadCounter,
    cancelled: false,
  };
  pendingTableRequests.add(request);
  return request;
}

function currentTableRequests(key: string | null) {
  return [...pendingTableRequests].filter(
    (request) => request.key === key && !request.cancelled
  );
}

function canCancelTableLoad(key: string | null) {
  return (
    ![...pendingTableWrites].some((write) => write.key === key) &&
    currentTableRequests(key).length > 0
  );
}

/** 除 except 外，是否仍有对同一张表、同一筛选条件且结果有效的统计。 */
function isCounting(
  key: string,
  whereClause: string,
  except?: PendingTableRequest
) {
  return currentTableRequests(key).some(
    (request) =>
      request !== except &&
      request.kind === "count" &&
      request.whereClause === whereClause
  );
}

function isShowingQuery(
  state: TableDataState,
  { key, whereClause }: PendingTableRequest
) {
  return state.activeTableKey === key && state.whereClause === whereClause;
}

/**
 * 写回统计结果。总数只取决于表和筛选条件，翻页或切到其他表后仍然有效；
 * 仅当前显示的正是该查询时才更新视图。调用前须确认请求未被取消，且尚未移出登记。
 */
function applyTotalCount(request: PendingTableRequest, total: number) {
  const { key, whereClause } = request;
  // 更早发起的同条件统计已过时，迟到时不得覆盖本次结果。
  for (const other of pendingTableRequests) {
    if (other === request) break;
    if (
      other.kind === "count" &&
      other.key === key &&
      other.whereClause === whereClause
    )
      other.cancelled = true;
  }
  const counted = { total, totalCountStale: false, totalCountUnknown: false };
  useTableDataStore.setState((s) => {
    const cached = s.tableDataCache[key];
    return {
      countCache: { ...s.countCache, [countCacheKey(key, whereClause)]: total },
      ...(cached?.whereClause === whereClause
        ? {
            tableDataCache: {
              ...s.tableDataCache,
              [key]: { ...cached, ...counted },
            },
          }
        : {}),
      ...(isShowingQuery(s, request)
        ? {
            ...counted,
            totalCountLoading: isCounting(key, whereClause, request),
          }
        : {}),
    };
  });
}

/** 统计失败：已有总数标记为可能过期，从未统计成功的保持未知。 */
function applyTotalCountFailure(request: PendingTableRequest) {
  const { key, whereClause } = request;
  // 同条件的另一次统计仍在进行，由它决定最终状态。
  if (isCounting(key, whereClause, request)) return;
  useTableDataStore.setState((s) => {
    const cached = s.tableDataCache[key];
    return {
      ...(cached?.whereClause === whereClause && !cached.totalCountUnknown
        ? {
            tableDataCache: {
              ...s.tableDataCache,
              [key]: { ...cached, totalCountStale: true },
            },
          }
        : {}),
      ...(isShowingQuery(s, request)
        ? {
            totalCountLoading: false,
            totalCountStale: s.totalCountStale || !s.totalCountUnknown,
          }
        : {}),
    };
  });
}

export const useTableDataStore = create<TableDataState>((set, get) => ({
  activeTableKey: null,
  visibleTableKey: null,
  setVisibleTable: (visibleTableKey) => set({ visibleTableKey }),
  tableDataCache: {},
  staleTableKeys: {},
  pendingChangesCache: {},
  submittingTableKeys: {},
  rowSelectionCache: {},
  scrollPositionCache: {},
  countCache: {},
  ...initialSlice,
  dataLoading: false,
  totalCountLoading: false,
  totalCountStale: false,

  loadData: async (
    connId: string,
    database: string,
    table: string,
    selectColumns?: string[]
  ) => {
    const {
      page,
      pageSize,
      sortFields,
      whereClause,
      countCache,
      tableDataCache,
      _pendingNavigation,
      filterRows,
    } = get();
    const key = tableKey(connId, database, table);
    const ccKey = countCacheKey(key, whereClause);
    const cachedTotal = countCache[ccKey];
    const myLoadId = ++_loadCounter;
    const queryKey = pageQueryKey(
      key,
      { pageSize, sortFields, whereClause },
      selectColumns
    );
    const navigation =
      _pendingNavigation?.page === page &&
      _pendingNavigation.queryKey === queryKey
        ? _pendingNavigation.navigation
        : undefined;

    const previous = tableDataCache[key];
    const knownTotal =
      cachedTotal ??
      (previous?.whereClause === whereClause && !previous.totalCountUnknown
        ? previous.total
        : undefined);

    const dataRequest = registerTableRequest(connId, key, "data", whereClause);
    // 翻页或排序不影响总数，同条件的统计仍在进行时直接沿用。
    const countRequest =
      cachedTotal === undefined && !isCounting(key, whereClause)
        ? registerTableRequest(connId, key, "count", whereClause)
        : null;
    const finishRequest = (request: PendingTableRequest) => {
      pendingTableRequests.delete(request);
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    };

    set({
      dataLoading: true,
      canCancelLoad: canCancelTableLoad(key),
      total: knownTotal ?? 0,
      totalCountUnknown: knownTotal === undefined,
      totalCountLoading: cachedTotal === undefined,
      dataError: null,
      lastSelectColumns: selectColumns,
      activeTableKey: key,
      _pendingNavigation: null,
    });

    const queryArgs = [
      connId,
      database,
      table,
      page,
      pageSize,
      sortFields.length > 0 ? sortFields : undefined,
      whereClause || undefined,
      selectColumns,
      true,
    ] as const;
    const dataPromise = api.queryTableData(
      ...queryArgs,
      navigation,
      dataRequest.executionId
    );

    const countPromise = countRequest
      ? api.queryTableCount(
          connId,
          database,
          table,
          whereClause || undefined,
          countRequest.executionId
        )
      : null;

    const isLatest = () => _loadCounter === myLoadId && !dataRequest.cancelled;

    dataPromise
      .then((result) => {
        finishRequest(dataRequest);
        if (!isLatest()) return;
        // 本次加载仍是最新，当前总数及其状态即属于这个查询。
        const { total, totalCountStale, totalCountUnknown } = get();
        const loadedPageContext = { page, queryKey };
        const snapshot: TableDataSnapshot = {
          cacheKey: `table:${key}:${++tableResultGeneration}`,
          retention: "resident",
          retainedRowCount: result.rows.length,
          columns: result.columns,
          rows: result.rows,
          total,
          totalCountStale,
          totalCountUnknown,
          page,
          pageSize,
          sortFields,
          whereClause,
          filterRows,
          dataError: null,
          executionTime: result.execution_time_ms,
          lastSelectColumns: selectColumns,
          pagination: result.pagination ?? null,
          executedSql: result.executed_sql ?? null,
          loadedPageContext,
        };
        set((s) => ({
          cacheKey: snapshot.cacheKey,
          retention: "resident",
          retainedRowCount: snapshot.retainedRowCount ?? 0,
          columns: result.columns,
          rows: result.rows,
          executionTime: result.execution_time_ms,
          dataLoading: false,
          pagination: result.pagination ?? null,
          executedSql: result.executed_sql ?? null,
          _loadedPageContext: loadedPageContext,
          tableDataCache: { ...s.tableDataCache, [key]: snapshot },
          staleTableKeys: Object.fromEntries(
            Object.entries(s.staleTableKeys).filter(([table]) => table !== key)
          ),
        }));
      })
      .catch((e) => {
        finishRequest(dataRequest);
        if (!isLatest()) return;
        const msg = String(e);
        console.error("加载表数据失败:", msg);
        set({ dataLoading: false, dataError: msg });
      });

    if (!countRequest || !countPromise) return;

    countPromise
      .then((total) => {
        if (!countRequest.cancelled) applyTotalCount(countRequest, total);
        finishRequest(countRequest);
      })
      .catch((e) => {
        if (!countRequest.cancelled) {
          console.error("统计总行数失败:", e);
          applyTotalCountFailure(countRequest);
        }
        finishRequest(countRequest);
      });
  },

  cancelLoad: async () => {
    if (!get().canCancelLoad) return;
    const { activeTableKey, tableDataCache } = get();
    const requests = currentTableRequests(activeTableKey);
    if (requests.length === 0) return;
    const cancelledData = requests.some(
      (request) => request.kind === "data" && request.loadId === _loadCounter
    );
    const cancelledCount = requests.some((request) => request.kind === "count");
    for (const request of requests) {
      request.cancelled = true;
      pendingTableRequests.delete(request);
    }
    ++_loadCounter;
    const snapshot = activeTableKey
      ? tableDataCache[activeTableKey]
      : undefined;
    // 翻页、排序或筛选尚未成功时恢复整份快照，避免旧行与新查询条件混用。
    const restored: Partial<TableDataState> = !cancelledData
      ? {}
      : snapshot
        ? {
            cacheKey: snapshot.cacheKey,
            retention: snapshot.retention ?? "resident",
            retainedRowCount: snapshot.retainedRowCount ?? snapshot.rows.length,
            columns: snapshot.columns,
            rows: snapshot.rows,
            total: snapshot.total,
            totalCountUnknown: snapshot.totalCountUnknown ?? false,
            page: snapshot.page,
            pageSize: snapshot.pageSize,
            sortFields: snapshot.sortFields,
            whereClause: snapshot.whereClause,
            filterRows: snapshot.filterRows,
            executionTime: snapshot.executionTime,
            lastSelectColumns: snapshot.lastSelectColumns,
            pagination: snapshot.pagination ?? null,
            executedSql: snapshot.executedSql ?? null,
            _loadedPageContext: snapshot.loadedPageContext ?? null,
          }
        : { columns: [], rows: [], executionTime: null, ...clearPageContext() };
    set((s) => ({
      ...restored,
      dataLoading: false,
      totalCountLoading: false,
      canCancelLoad: false,
      dataError: null,
      _pendingNavigation: null,
      totalCountStale: cancelledCount || s.totalCountStale,
      tableDataCache:
        cancelledCount && snapshot && activeTableKey
          ? {
              ...s.tableDataCache,
              [activeTableKey]: { ...snapshot, totalCountStale: true },
            }
          : s.tableDataCache,
    }));
    const results = await Promise.allSettled(
      requests.map((request) =>
        api.cancelTableQuery(request.connId, request.executionId)
      )
    );
    const failure = results.find((result) => result.status === "rejected");
    if (failure?.status === "rejected") {
      throw new Error(`已停止加载，但后端中断失败：${String(failure.reason)}`);
    }
  },

  refreshPagination: async (
    connId: string,
    database: string,
    table: string
  ) => {
    const key = tableKey(connId, database, table);
    const { whereClause, activeTableKey } = get();
    const request = registerTableRequest(connId, key, "count", whereClause);

    if (activeTableKey === key) {
      set({ totalCountLoading: true, canCancelLoad: canCancelTableLoad(key) });
    }

    try {
      const total = await api.queryTableCount(
        connId,
        database,
        table,
        whereClause || undefined,
        request.executionId
      );
      if (request.cancelled) return false;
      applyTotalCount(request, total);
      set((s) => {
        const maxPage = Math.max(1, Math.ceil(total / s.pageSize));
        if (!isShowingQuery(s, request) || s.page <= maxPage) return {};
        ++_loadCounter;
        return { page: maxPage, ...clearPageContext() };
      });
      return true;
    } catch (e) {
      if (request.cancelled) return false;
      console.error("刷新分页失败:", e);
      applyTotalCountFailure(request);
      throw e;
    } finally {
      pendingTableRequests.delete(request);
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    }
  },

  setPage: (page: number, direction) => {
    const s = get();
    if (page === s.page) return;
    const loaded = s._loadedPageContext;
    const queryKey = pageQueryKey(
      s.activeTableKey ?? "",
      s,
      s.lastSelectColumns
    );
    const adjacent =
      direction === "next" ? page === s.page + 1 : page === s.page - 1;
    const cursor =
      direction === "next"
        ? s.pagination?.next_cursor
        : s.pagination?.previous_cursor;
    const navigation =
      direction &&
      adjacent &&
      !s.dataLoading &&
      loaded?.page === s.page &&
      loaded.queryKey === queryKey &&
      cursor
        ? { page, queryKey, navigation: { direction, cursor } }
        : null;
    ++_loadCounter;
    set({ page, _pendingNavigation: navigation });
  },

  setPageSize: (size: number) => {
    ++_loadCounter;
    set({ pageSize: size, page: 1, ...clearPageContext() });
  },

  setSort: (column, order) => {
    ++_loadCounter;
    if (!column || !order) {
      set({ sortFields: [], page: 1, ...clearPageContext() });
    } else {
      set({ sortFields: [{ column, order }], page: 1, ...clearPageContext() });
    }
  },

  toggleSortColumn: (column: string, additive: boolean) => {
    ++_loadCounter;
    set((s) => {
      const prev = s.sortFields;
      let next: TableSortField[];
      if (additive) {
        const idx = prev.findIndex((f) => f.column === column);
        if (idx < 0) {
          next = [...prev, { column, order: "DESC" }];
        } else {
          const cur = prev[idx]!;
          if (cur.order === "DESC") {
            next = prev.map((f, i) =>
              i === idx ? { ...f, order: "ASC" as const } : f
            );
          } else {
            next = prev.filter((_, i) => i !== idx);
          }
        }
      } else {
        const first = prev[0];
        if (prev.length === 0 || first?.column !== column) {
          next = [{ column, order: "DESC" }];
        } else if (first.order === "DESC") {
          next = [{ column, order: "ASC" }];
        } else {
          next = [];
        }
      }
      return { sortFields: next, page: 1, ...clearPageContext() };
    });
  },

  removeSortField: (column: string) => {
    set((s) => {
      const next = s.sortFields.filter((f) => f.column !== column);
      if (next.length === s.sortFields.length) return {};
      ++_loadCounter;
      return { sortFields: next, page: 1, ...clearPageContext() };
    });
  },

  shiftSortFieldPriority: (index: number, direction: -1 | 1) => {
    set((s) => {
      const prev = s.sortFields;
      const j = index + direction;
      if (index < 0 || index >= prev.length || j < 0 || j >= prev.length)
        return {};
      ++_loadCounter;
      const next = [...prev];
      [next[index], next[j]] = [next[j]!, next[index]!];
      return { sortFields: next, page: 1, ...clearPageContext() };
    });
  },

  setWhereClause: (clause: string, filterRows?: WhereFilterConfig[]) => {
    ++_loadCounter;
    set((s) => ({
      whereClause: clause,
      page: 1,
      filterRows:
        filterRows !== undefined ? filterRows : clause ? s.filterRows : [],
      _filterTrigger: s._filterTrigger + 1,
      ...clearPageContext(),
    }));
  },

  updateCell: async (connId, database, table, primaryKeys, updates) => {
    const key = tableKey(connId, database, table);
    const finishWrite = registerTableWrite(key);
    try {
      set({ dataLoading: true, dataError: null, canCancelLoad: false });
      await api.updateRow(connId, database, table, primaryKeys, updates);
      if (!finishWrite.isCurrent()) return;
      await reloadAfterMutation(
        set,
        get,
        connId,
        database,
        table,
        key,
        finishWrite.isCurrent
      );
    } catch (e) {
      if (!finishWrite.isCurrent()) return;
      const msg = String(e);
      console.error("更新数据失败:", msg);
      set((s) => {
        const navigatedAway =
          s.activeTableKey !== null && s.activeTableKey !== key;
        if (navigatedAway) return {};
        return { dataLoading: false, dataError: msg };
      });
    } finally {
      finishWrite();
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    }
  },

  batchUpdateCells: async (connId, database, table, rows) => {
    const key = tableKey(connId, database, table);
    const finishWrite = registerTableWrite(key);
    const lock = Symbol(key);
    /** 实际命中的行数；写入成功前为 null。 */
    let affected: number | null = null;
    set((s) => ({
      dataLoading: true,
      dataError: null,
      canCancelLoad: false,
      submittingTableKeys: { ...s.submittingTableKeys, [key]: lock },
    }));
    try {
      affected = await api.batchUpdateRows(connId, database, table, rows);
      if (!finishWrite.isCurrent()) {
        // 提交期间关闭过标签。若已重新打开，读到的可能是写入前的行，需要重新读取；
        // 仍处于关闭状态时不读取，以免复活缓存。
        const { activeTableKey, tableDataCache, lastSelectColumns } = get();
        if (activeTableKey === key) {
          void get().loadData(connId, database, table, lastSelectColumns);
        } else if (tableDataCache[key]) {
          set((s) => ({
            staleTableKeys: { ...s.staleTableKeys, [key]: true },
          }));
        }
        return affected;
      }
      await reloadAfterMutation(
        set,
        get,
        connId,
        database,
        table,
        key,
        finishWrite.isCurrent
      );
      return affected;
    } catch (e) {
      if (!finishWrite.isCurrent()) {
        // 已写入，只是标签关闭后的刷新失败：按成功结束，避免保留已写入的待提交项。
        if (affected !== null) return affected;
        throw e;
      }
      const msg = String(e);
      console.error("批量更新数据失败:", msg);
      set((s) => {
        const navigatedAway =
          s.activeTableKey !== null && s.activeTableKey !== key;
        if (navigatedAway) return {};
        return { dataLoading: false, dataError: msg };
      });
      // 已写入但刷新失败时按成功结束；否则重新抛出，由调用方提示整批回滚并保留待提交项。
      if (affected !== null) return affected;
      throw e;
    } finally {
      finishWrite();
      set((s) => ({
        canCancelLoad: canCancelTableLoad(s.activeTableKey),
        submittingTableKeys:
          s.submittingTableKeys[key] === lock
            ? omitKey(s.submittingTableKeys, key)
            : s.submittingTableKeys,
      }));
    }
  },

  insertRow: async (connId, database, table, values) => {
    const key = tableKey(connId, database, table);
    const finishWrite = registerTableWrite(key);
    let written = false;
    try {
      set({ dataLoading: true, dataError: null, canCancelLoad: false });
      await api.insertRow(connId, database, table, values);
      written = true;
      if (!finishWrite.isCurrent()) return;
      await reloadAfterMutation(
        set,
        get,
        connId,
        database,
        table,
        key,
        finishWrite.isCurrent
      );
    } catch (e) {
      if (!finishWrite.isCurrent()) {
        if (written) return;
        throw e;
      }
      const msg = String(e);
      console.error("插入数据失败:", msg);
      set((s) => {
        const navigatedAway =
          s.activeTableKey !== null && s.activeTableKey !== key;
        if (navigatedAway) return {};
        return { dataLoading: false, dataError: msg };
      });
      if (!written) throw e;
    } finally {
      finishWrite();
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    }
  },

  deleteRows: async (connId, database, table, primaryKeys) => {
    const key = tableKey(connId, database, table);
    const finishWrite = registerTableWrite(key);
    /** 实际删除的行数；写入成功前为 null。 */
    let affected: number | null = null;
    try {
      set({ dataLoading: true, dataError: null, canCancelLoad: false });
      affected = await api.deleteRows(connId, database, table, primaryKeys);
      if (!finishWrite.isCurrent()) return affected;
      await reloadAfterMutation(
        set,
        get,
        connId,
        database,
        table,
        key,
        finishWrite.isCurrent
      );
      return affected;
    } catch (e) {
      if (!finishWrite.isCurrent()) {
        if (affected !== null) return affected;
        throw e;
      }
      const msg = String(e);
      console.error("删除数据失败:", msg);
      set((s) => {
        const navigatedAway =
          s.activeTableKey !== null && s.activeTableKey !== key;
        if (navigatedAway) return {};
        return { dataLoading: false, dataError: msg };
      });
      if (affected === null) throw e;
      return affected;
    } finally {
      finishWrite();
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    }
  },

  reset: () => {
    ++_loadCounter;
    for (const request of pendingTableRequests) request.cancelled = true;
    pendingTableRequests.clear();
    pendingTableWrites.clear();
    set({
      activeTableKey: null,
      visibleTableKey: null,
      tableDataCache: {},
      staleTableKeys: {},
      pendingChangesCache: {},
      submittingTableKeys: {},
      rowSelectionCache: {},
      scrollPositionCache: {},
      countCache: {},
      ...initialSlice,
      dataLoading: false,
      totalCountLoading: false,
      totalCountStale: false,
    });
  },

  switchToTable: (connId: string, database: string, table: string) => {
    const key = tableKey(connId, database, table);
    const { activeTableKey, tableDataCache } = get();
    // 同一张表切换数据/结构页时，保留在途请求，不能用旧快照清掉加载状态。
    if (
      activeTableKey === key &&
      (currentTableRequests(key).length > 0 ||
        [...pendingTableWrites].some((write) => write.key === key))
    ) {
      set({ canCancelLoad: canCancelTableLoad(key) });
      return true;
    }
    if (activeTableKey !== key) ++_loadCounter;
    const loaded = get()._loadedPageContext;
    // 尚未完成的翻页不能把新页码与旧行一起写入切表快照。
    const snapshotPage =
      loaded?.queryKey ===
      pageQueryKey(activeTableKey ?? "", get(), get().lastSelectColumns)
        ? loaded.page
        : get().page;

    const snapshot: TableDataSnapshot = {
      cacheKey: get().cacheKey,
      retention: get().retention,
      retainedRowCount: get().retainedRowCount,
      columns: get().columns,
      rows: get().rows,
      total: get().total,
      page: snapshotPage,
      pageSize: get().pageSize,
      sortFields: get().sortFields,
      whereClause: get().whereClause,
      filterRows: get().filterRows,
      dataError: get().dataError,
      executionTime: get().executionTime,
      lastSelectColumns: get().lastSelectColumns,
      totalCountStale: get().totalCountStale,
      totalCountUnknown: get().totalCountUnknown,
      pagination: get().pagination,
      executedSql: get().executedSql,
      loadedPageContext: get()._loadedPageContext,
    };

    let newCache = tableDataCache;
    if (
      activeTableKey &&
      activeTableKey !== key &&
      (get().rows.length > 0 || get().columns.length > 0)
    ) {
      // 缓存中是上次成功加载的快照，当前行即来自它。此后查询已变而新结果未返回，
      // 或表已清空（快照随之移除）时，旧行不再有效：只保留查询条件，切回时重新加载。
      const lastLoaded = tableDataCache[activeTableKey];
      newCache = {
        ...tableDataCache,
        [activeTableKey]:
          lastLoaded && isSamePageQuery(lastLoaded, snapshot)
            ? snapshot
            : evictedSnapshot(snapshot),
      };
    }

    const cached = newCache[key];
    if (cached) {
      const ccKey = countCacheKey(key, cached.whereClause);
      // 切走前发起的统计仍会写回本表，继续显示统计中并允许中断。
      const counting = isCounting(key, cached.whereClause);
      set((s) => ({
        activeTableKey: key,
        tableDataCache: newCache,
        cacheKey: cached.cacheKey,
        retention: cached.retention ?? "resident",
        retainedRowCount: cached.retainedRowCount ?? cached.rows.length,
        columns: cached.columns,
        rows: cached.rows,
        total: cached.total,
        page: cached.page,
        pageSize: cached.pageSize,
        sortFields: cached.sortFields ?? [],
        whereClause: cached.whereClause,
        filterRows: cached.filterRows ?? [],
        dataError: cached.dataError,
        executionTime: cached.executionTime,
        lastSelectColumns: cached.lastSelectColumns,
        dataLoading: false,
        canCancelLoad: counting && canCancelTableLoad(key),
        totalCountLoading: counting,
        totalCountStale: cached.totalCountStale ?? false,
        totalCountUnknown: cached.totalCountUnknown ?? false,
        pagination: cached.pagination ?? null,
        executedSql: cached.executedSql ?? null,
        _loadedPageContext: cached.loadedPageContext ?? null,
        _pendingNavigation: null,
        countCache:
          cached.total > 0 &&
          !cached.totalCountStale &&
          !cached.totalCountUnknown &&
          !s.staleTableKeys[key]
            ? { ...s.countCache, [ccKey]: cached.total }
            : s.countCache,
      }));
      if (cached.cacheKey) resultCacheController.touch(cached.cacheKey);
      return (
        cached.retention !== "evicted" &&
        (!get().staleTableKeys[key] ||
          Object.keys(get().pendingChangesCache[key] ?? {}).length > 0)
      );
    }

    set({
      activeTableKey: key,
      tableDataCache: newCache,
      ...initialSlice,
      dataLoading: false,
      totalCountLoading: false,
      totalCountStale: false,
    });
    return false;
  },

  afterTableDataCleared: (connId, database, table) => {
    const tk = tableKey(connId, database, table);
    const prefix = `${tk}|`;
    for (const request of pendingTableRequests)
      if (request.key === tk) request.cancelled = true;
    set((s) => {
      const nextCount = { ...s.countCache };
      for (const k of Object.keys(nextCount)) {
        if (k.startsWith(prefix)) {
          delete nextCount[k];
        }
      }
      const nextTableCache = { ...s.tableDataCache };
      const nextPendingChangesCache = { ...s.pendingChangesCache };
      const nextRowSelectionCache = { ...s.rowSelectionCache };
      delete nextTableCache[tk];
      delete nextPendingChangesCache[tk];
      delete nextRowSelectionCache[tk];
      return {
        countCache: nextCount,
        tableDataCache: nextTableCache,
        pendingChangesCache: nextPendingChangesCache,
        rowSelectionCache: nextRowSelectionCache,
      };
    });
    const { activeTableKey, lastSelectColumns } = get();
    if (activeTableKey === tk) {
      ++_loadCounter;
      set(clearPageContext());
      void get().loadData(connId, database, table, lastSelectColumns);
    }
  },

  markTableDataStale: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    for (const request of pendingTableRequests)
      if (request.key === key) request.cancelled = true;
    if (get().activeTableKey === key) ++_loadCounter;
    set((state) => {
      const hasPending =
        Object.keys(state.pendingChangesCache[key] ?? {}).length > 0;
      const warning = hasPending
        ? "目标数据已被数据任务修改，未提交编辑已保留，请核对后再提交"
        : "目标数据已变化，请刷新数据";
      const cached = state.tableDataCache[key];
      return {
        staleTableKeys: { ...state.staleTableKeys, [key]: true },
        countCache: Object.fromEntries(
          Object.entries(state.countCache).filter(
            ([k]) => !k.startsWith(`${key}|`)
          )
        ),
        tableDataCache: cached
          ? {
              ...state.tableDataCache,
              [key]: {
                ...cached,
                totalCountStale: true,
                dataError: warning,
                pagination: null,
                loadedPageContext: null,
              },
            }
          : state.tableDataCache,
        ...(state.activeTableKey === key
          ? {
              totalCountStale: true,
              dataError: warning,
              dataLoading: false,
              totalCountLoading: false,
              canCancelLoad: false,
              ...clearPageContext(),
            }
          : {}),
      };
    });
  },

  removeTableFromCache: (connId: string, database: string, table: string) => {
    const key = tableKey(connId, database, table);
    for (const request of pendingTableRequests)
      if (request.key === key) request.cancelled = true;
    for (const write of pendingTableWrites)
      if (write.key === key) pendingTableWrites.delete(write);
    const {
      tableDataCache,
      pendingChangesCache,
      submittingTableKeys,
      rowSelectionCache,
      scrollPositionCache,
      countCache,
      activeTableKey,
    } = get();
    const newCache = { ...tableDataCache };
    const newPendingChangesCache = { ...pendingChangesCache };
    const newRowSelectionCache = { ...rowSelectionCache };
    const newScrollPositionCache = { ...scrollPositionCache };
    delete newCache[key];
    // 已发出的提交无法撤回，重新打开后须仍能看到这些项，失败时才能重试。
    if (!submittingTableKeys[key]) delete newPendingChangesCache[key];
    delete newRowSelectionCache[key];
    delete newScrollPositionCache[key];
    const prefix = `${key}|`;
    const newCountCache = Object.fromEntries(
      Object.entries(countCache).filter(([k]) => !k.startsWith(prefix))
    );
    set({
      tableDataCache: newCache,
      pendingChangesCache: newPendingChangesCache,
      rowSelectionCache: newRowSelectionCache,
      scrollPositionCache: newScrollPositionCache,
      countCache: newCountCache,
    });
    if (activeTableKey === key) {
      ++_loadCounter;
      set({
        activeTableKey: null,
        ...initialSlice,
        dataLoading: false,
        totalCountLoading: false,
      });
    }
  },

  dropTableCache: (connId, database, table) => {
    get().removeTableFromCache(connId, database, table);
    set((s) => ({
      pendingChangesCache: omitKey(
        s.pendingChangesCache,
        tableKey(connId, database, table)
      ),
    }));
  },

  renameTableCache: (connId, database, oldName, newName) => {
    const changes =
      get().pendingChangesCache[tableKey(connId, database, oldName)];
    get().dropTableCache(connId, database, oldName);
    if (!changes) return;
    set((s) => ({
      pendingChangesCache: {
        ...s.pendingChangesCache,
        [tableKey(connId, database, newName)]: changes,
      },
    }));
  },

  dropDatabaseCache: (connId, database) =>
    removeCachesByPrefix(tableKey(connId, database, "")),

  renameDatabaseCache: (connId, oldName, newName) => {
    const oldPrefix = tableKey(connId, oldName, "");
    const newPrefix = tableKey(connId, newName, "");
    const moved = Object.fromEntries(
      Object.entries(get().pendingChangesCache)
        .filter(([key]) => key.startsWith(oldPrefix))
        .map(([key, changes]) => [
          newPrefix + key.slice(oldPrefix.length),
          changes,
        ])
    );
    removeCachesByPrefix(oldPrefix);
    set((s) => ({
      pendingChangesCache: { ...s.pendingChangesCache, ...moved },
    }));
  },

  removeConnectionCache: (connId: string) => {
    const prefix = `${connId}|`;
    removeCachesByPrefix(prefix);
    set((s) => ({
      submittingTableKeys: omitPrefix(s.submittingTableKeys, prefix),
    }));
  },

  setPendingChange: (connId, database, table, changeKey, change) => {
    const key = tableKey(connId, database, table);
    if (get().submittingTableKeys[key]) return;
    set((s) => ({
      pendingChangesCache: {
        ...s.pendingChangesCache,
        [key]: {
          ...(s.pendingChangesCache[key] ?? {}),
          [changeKey]: change,
        },
      },
    }));
  },

  removePendingChange: (connId, database, table, changeKey) => {
    const key = tableKey(connId, database, table);
    if (get().submittingTableKeys[key]) return;
    set((s) => {
      const tablePending = s.pendingChangesCache[key];
      if (!tablePending || !(changeKey in tablePending)) return s;

      const nextTablePending = { ...tablePending };
      delete nextTablePending[changeKey];

      const nextPendingChangesCache = { ...s.pendingChangesCache };
      if (Object.keys(nextTablePending).length === 0) {
        delete nextPendingChangesCache[key];
      } else {
        nextPendingChangesCache[key] = nextTablePending;
      }

      return { pendingChangesCache: nextPendingChangesCache };
    });
  },

  clearPendingChanges: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    if (get().submittingTableKeys[key]) return;
    set((s) => {
      if (!(key in s.pendingChangesCache)) return s;
      const nextPendingChangesCache = { ...s.pendingChangesCache };
      delete nextPendingChangesCache[key];
      return { pendingChangesCache: nextPendingChangesCache };
    });
  },

  getPendingChangesForTable: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    return new Map(Object.entries(get().pendingChangesCache[key] ?? {}));
  },

  setRowSelection: (connId, database, table, rowKeys) => {
    const key = tableKey(connId, database, table);
    set((s) => ({
      rowSelectionCache: { ...s.rowSelectionCache, [key]: rowKeys },
    }));
  },

  clearRowSelection: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    set((s) => {
      if (!(key in s.rowSelectionCache)) return s;
      const nextRowSelectionCache = { ...s.rowSelectionCache };
      delete nextRowSelectionCache[key];
      return { rowSelectionCache: nextRowSelectionCache };
    });
  },

  setScrollPosition: (connId, database, table, position) => {
    const key = tableKey(connId, database, table);
    set((s) => {
      const previous = s.scrollPositionCache[key];
      if (previous?.top === position.top && previous.left === position.left) {
        return s;
      }
      return {
        scrollPositionCache: { ...s.scrollPositionCache, [key]: position },
      };
    });
  },
}));

/** 移除整个连接或数据库的表缓存与待提交修改；提交锁定由调用方决定是否解除。 */
function removeCachesByPrefix(prefix: string) {
  for (const request of pendingTableRequests)
    if (request.key.startsWith(prefix)) request.cancelled = true;
  for (const write of pendingTableWrites)
    if (write.key.startsWith(prefix)) pendingTableWrites.delete(write);
  useTableDataStore.setState((s) => {
    const activeRemoved = s.activeTableKey?.startsWith(prefix) ?? false;
    if (activeRemoved) ++_loadCounter;
    return {
      tableDataCache: omitPrefix(s.tableDataCache, prefix),
      pendingChangesCache: omitPrefix(s.pendingChangesCache, prefix),
      rowSelectionCache: omitPrefix(s.rowSelectionCache, prefix),
      scrollPositionCache: omitPrefix(s.scrollPositionCache, prefix),
      countCache: omitPrefix(s.countCache, prefix),
      ...(activeRemoved
        ? {
            activeTableKey: null,
            ...initialSlice,
            dataLoading: false,
            totalCountLoading: false,
          }
        : {}),
    };
  });
}

function evictTableResult(tableIdentity: string, cacheKey: string) {
  useTableDataStore.setState((state) => {
    const snapshot = state.tableDataCache[tableIdentity];
    if (snapshot?.cacheKey !== cacheKey || snapshot.retention === "evicted")
      return {};
    snapshot.rows.length = 0;
    const rowSelectionCache = { ...state.rowSelectionCache };
    delete rowSelectionCache[tableIdentity];
    return {
      tableDataCache: {
        ...state.tableDataCache,
        [tableIdentity]: evictedSnapshot(snapshot),
      },
      rowSelectionCache,
      ...(state.cacheKey === cacheKey
        ? {
            rows: [],
            retention: "evicted" as const,
            pagination: null,
            _loadedPageContext: null,
            _pendingNavigation: null,
          }
        : {}),
    };
  });
}

const tableCacheKeys = new Set<string>();
const tableProtection = new Map<string, () => void>();
useTableDataStore.subscribe((state, previous) => {
  if (
    state.tableDataCache === previous.tableDataCache &&
    state.pendingChangesCache === previous.pendingChangesCache &&
    state.visibleTableKey === previous.visibleTableKey
  )
    return;
  const retained = new Set<string>();
  const protectedKeys = new Set<string>();
  for (const [identity, snapshot] of Object.entries(state.tableDataCache)) {
    if (!snapshot.cacheKey || snapshot.retention === "evicted") continue;
    retained.add(snapshot.cacheKey);
    if (
      state.visibleTableKey === identity ||
      Object.keys(state.pendingChangesCache[identity] ?? {}).length > 0
    )
      protectedKeys.add(snapshot.cacheKey);
  }
  // 先保护新页，再释放上一页，避免换页接收阶段同步回收可见数据。
  for (const key of protectedKeys)
    if (!tableProtection.has(key))
      tableProtection.set(key, resultCacheController.pin(key));
  for (const key of tableCacheKeys) {
    if (!retained.has(key)) {
      tableCacheKeys.delete(key);
      resultCacheController.remove(key);
    }
  }
  for (const [identity, snapshot] of Object.entries(state.tableDataCache)) {
    const key = snapshot.cacheKey;
    if (!key || snapshot.retention === "evicted" || tableCacheKeys.has(key))
      continue;
    tableCacheKeys.add(key);
    resultCacheController.track({
      key,
      estimatedBytes: estimateResultBytes(snapshot.columns, snapshot.rows),
      evict: () => evictTableResult(identity, key),
    });
  }
  for (const [key, release] of tableProtection) {
    if (!protectedKeys.has(key)) {
      tableProtection.delete(key);
      release();
    }
  }
});
