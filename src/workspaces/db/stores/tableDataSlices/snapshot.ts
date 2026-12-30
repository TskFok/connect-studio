// 单表快照与当前视图之间的转换。都是纯函数，不发请求、不改 store。
import type { TablePageResult } from "../../types";
import type { TableDataSnapshot, TableDataState } from "./types";

/** 决定一页内容的查询条件，不含页码。 */
type PageQuery = Pick<
  TableDataSnapshot,
  "pageSize" | "sortFields" | "whereClause"
>;

/** 加载或重新加载一页所需的全部条件。 */
export type TableQuery = PageQuery &
  Pick<TableDataSnapshot, "page" | "filterRows" | "lastSelectColumns">;

/** 没有打开任何表，或表尚未加载时的视图。 */
export const emptyView = {
  cacheKey: undefined,
  retention: "resident",
  retainedRowCount: 0,
  columns: [],
  rows: [],
  total: 0,
  totalCountUnknown: false,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataLoading: false,
  totalCountLoading: false,
  dataError: null,
  executionTime: null,
  pagination: null,
  executedSql: null,
  _loadedPageContext: null,
  _pendingNavigation: null,
  lastSelectColumns: undefined,
  _filterTrigger: 0,
  canCancelLoad: false,
} satisfies Partial<TableDataState>;

export function clearPageContext() {
  return {
    pagination: null,
    executedSql: null,
    _loadedPageContext: null,
    _pendingNavigation: null,
  };
}

export function pageQueryKey(
  key: string,
  query: PageQuery,
  selectColumns: string[] | undefined
): string {
  return JSON.stringify([
    key,
    query.pageSize,
    query.sortFields,
    query.whereClause,
    selectColumns ?? null,
  ]);
}

/** 两份快照的页码、每页行数、排序、筛选和查询列是否都相同。 */
export function isSamePageQuery(a: TableDataSnapshot, b: TableDataSnapshot) {
  return (
    a.page === b.page &&
    pageQueryKey("", a, a.lastSelectColumns) ===
      pageQueryKey("", b, b.lastSelectColumns)
  );
}

export function queryOf(source: TableQuery): TableQuery {
  return {
    page: source.page,
    pageSize: source.pageSize,
    sortFields: source.sortFields ?? [],
    whereClause: source.whereClause,
    filterRows: source.filterRows ?? [],
    lastSelectColumns: source.lastSelectColumns,
  };
}

let resultGeneration = 0;

/** 查询成功返回的一页；总数由单独的统计请求决定，调用方传入当前已知状态。 */
export function snapshotFromResult(
  key: string,
  query: TableQuery,
  result: TablePageResult,
  count: Pick<
    TableDataState,
    "total" | "totalCountStale" | "totalCountUnknown"
  >
): TableDataSnapshot {
  return {
    ...query,
    ...count,
    cacheKey: `table:${key}:${++resultGeneration}`,
    retention: "resident",
    retainedRowCount: result.rows.length,
    columns: result.columns,
    rows: result.rows,
    dataError: null,
    executionTime: result.execution_time_ms,
    pagination: result.pagination ?? null,
    executedSql: result.executed_sql ?? null,
    loadedPageContext: {
      page: query.page,
      queryKey: pageQueryKey(key, query, query.lastSelectColumns),
    },
  };
}

/** 切走时保存的当前视图。尚未完成的翻页不能把新页码与旧行一起写入。 */
export function snapshotFromView(state: TableDataState): TableDataSnapshot {
  const loaded = state._loadedPageContext;
  const loadedQueryKey = pageQueryKey(
    state.activeTableKey ?? "",
    state,
    state.lastSelectColumns
  );
  return {
    cacheKey: state.cacheKey,
    retention: state.retention,
    retainedRowCount: state.retainedRowCount,
    columns: state.columns,
    rows: state.rows,
    total: state.total,
    page: loaded?.queryKey === loadedQueryKey ? loaded.page : state.page,
    pageSize: state.pageSize,
    sortFields: state.sortFields,
    whereClause: state.whereClause,
    filterRows: state.filterRows,
    dataError: state.dataError,
    executionTime: state.executionTime,
    lastSelectColumns: state.lastSelectColumns,
    totalCountStale: state.totalCountStale,
    totalCountUnknown: state.totalCountUnknown,
    pagination: state.pagination,
    executedSql: state.executedSql,
    loadedPageContext: loaded,
  };
}

/** 新一页的行及其附带信息；查询条件和总数不在其中，它们不随这次响应变化。 */
export function resultView(snapshot: TableDataSnapshot) {
  return {
    cacheKey: snapshot.cacheKey,
    retention: "resident",
    retainedRowCount: snapshot.rows.length,
    columns: snapshot.columns,
    rows: snapshot.rows,
    executionTime: snapshot.executionTime,
    pagination: snapshot.pagination ?? null,
    executedSql: snapshot.executedSql ?? null,
    _loadedPageContext: snapshot.loadedPageContext ?? null,
    dataLoading: false,
  } satisfies Partial<TableDataState>;
}

/** 用快照恢复当前视图，查询条件与行一起恢复，避免旧行与新条件混用。 */
export function viewFromSnapshot(snapshot: TableDataSnapshot) {
  return {
    ...queryOf(snapshot),
    cacheKey: snapshot.cacheKey,
    retention: snapshot.retention ?? "resident",
    retainedRowCount: snapshot.retainedRowCount ?? snapshot.rows.length,
    columns: snapshot.columns,
    rows: snapshot.rows,
    total: snapshot.total,
    totalCountStale: snapshot.totalCountStale ?? false,
    totalCountUnknown: snapshot.totalCountUnknown ?? false,
    dataError: snapshot.dataError,
    executionTime: snapshot.executionTime,
    pagination: snapshot.pagination ?? null,
    executedSql: snapshot.executedSql ?? null,
    _loadedPageContext: snapshot.loadedPageContext ?? null,
    _pendingNavigation: null,
  } satisfies Partial<TableDataState>;
}

/** 只保留查询条件等上下文，释放行和游标；恢复时须重新加载。 */
export function evictedSnapshot(
  snapshot: TableDataSnapshot
): TableDataSnapshot {
  return {
    ...snapshot,
    rows: [],
    retention: "evicted",
    pagination: null,
    loadedPageContext: null,
  };
}
