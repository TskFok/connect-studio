import {
  useEffect,
  useCallback,
  useRef,
  useMemo,
  useLayoutEffect,
} from "react";
import type { MessageInstance } from "antd/es/message/interface";
import type {
  TableDataState as TableDataStoreState,
  TableSortField as SortField,
} from "../../../stores/tableDataStore";

/**
 * 表数据的加载时机：切表时优先从缓存恢复，分页/排序/筛选变化时重新加载，
 * 以及刷新、中断加载、刷新分页三个手动操作。
 */
export function useTableDataQuery({
  connId,
  database,
  table,
  tableContentActiveTab,
  selectColumns,
  sortFields,
  page,
  pageSize,
  whereClause,
  _filterTrigger,
  activeTableKey,
  canCancelLoad,
  loadData,
  cancelLoad,
  refreshPagination,
  switchToTable,
  clearPendingChanges,
  messageApi,
}: {
  connId: string;
  database: string;
  table: string;
  tableContentActiveTab: string;
  selectColumns: string[] | undefined;
  sortFields: SortField[];
  page: number;
  pageSize: number;
  whereClause: string;
  _filterTrigger: number;
  activeTableKey: string | null;
  canCancelLoad: boolean;
  loadData: TableDataStoreState["loadData"];
  cancelLoad: TableDataStoreState["cancelLoad"];
  refreshPagination: TableDataStoreState["refreshPagination"];
  switchToTable: TableDataStoreState["switchToTable"];
  clearPendingChanges: TableDataStoreState["clearPendingChanges"];
  messageApi: MessageInstance;
}) {
  // selectColumns ref：保证 effect 中始终使用最新值，同时不触发额外 re-render
  const selectColumnsRef = useRef(selectColumns);
  selectColumnsRef.current = selectColumns;
  const sortFieldsSerialized = useMemo(
    () =>
      sortFields
        .map((f) => `${encodeURIComponent(f.column)}:${f.order}`)
        .join("|"),
    [sortFields]
  );

  const queryEffectStateRef = useRef<{
    tableKey: string;
    page: number;
    pageSize: number;
    sortFieldsSerialized: string;
    whereClause: string;
    filterTrigger: number;
    activeTab: string;
  } | null>(null);
  const skipRestoredQueryForTableRef = useRef<string | null>(null);

  // 当表切换时：先尝试从缓存恢复，否则加载数据。仅在数据 tab 激活时加载，避免切换到结构/SQL 等 tab 时发起 count 请求
  const restoredFromCacheRef = useRef(false);
  useLayoutEffect(() => {
    if (connId && database && table) {
      const fromCache = switchToTable(connId, database, table);
      if (!fromCache && tableContentActiveTab === "data") {
        void loadData(connId, database, table, selectColumnsRef.current);
        // 本轮恢复已发起读取，后续查询条件 effect 不应因子页切换重复读取。
        skipRestoredQueryForTableRef.current = `${connId}|${database}|${table}`;
        restoredFromCacheRef.current = false;
      } else if (fromCache) {
        restoredFromCacheRef.current = true;
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connId, database, table, tableContentActiveTab]);

  // tableStructure 就绪后，如果有隐藏列且首次加载使用了 SELECT *，则用优化列重新加载。仅在数据 tab 时加载
  const hasReloadedForColumns = useRef(false);
  useEffect(() => {
    if (!connId || !database || !table || tableContentActiveTab !== "data")
      return;
    if (hasReloadedForColumns.current) return;
    if (restoredFromCacheRef.current) {
      hasReloadedForColumns.current = true;
      return;
    }
    if (selectColumns && selectColumns.length > 0) {
      hasReloadedForColumns.current = true;
      void loadData(connId, database, table, selectColumns);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectColumns, tableContentActiveTab]);
  // 表切换时重置标记
  useEffect(() => {
    hasReloadedForColumns.current = false;
  }, [connId, database, table]);

  // 分页/排序/筛选变化时重新加载 & 清空待提交。表切换会同时恢复 page/whereClause 等查询状态，
  // 但那属于切表恢复上下文，不应清理任何表的待提交修改。
  useEffect(() => {
    const currentTableKey =
      connId && database && table ? `${connId}|${database}|${table}` : "";
    const nextQueryState = {
      tableKey: currentTableKey,
      page,
      pageSize,
      sortFieldsSerialized,
      whereClause,
      filterTrigger: _filterTrigger,
      activeTab: tableContentActiveTab,
    };
    const previous = queryEffectStateRef.current;

    if (!currentTableKey || tableContentActiveTab !== "data") {
      queryEffectStateRef.current = nextQueryState;
      skipRestoredQueryForTableRef.current = null;
      if (restoredFromCacheRef.current) restoredFromCacheRef.current = false;
      return;
    }

    if (activeTableKey && activeTableKey !== currentTableKey) {
      queryEffectStateRef.current = nextQueryState;
      skipRestoredQueryForTableRef.current = currentTableKey;
      return;
    }

    if (!previous) {
      queryEffectStateRef.current = nextQueryState;
      if (restoredFromCacheRef.current) restoredFromCacheRef.current = false;
      return;
    }

    if (previous.tableKey !== currentTableKey) {
      queryEffectStateRef.current = nextQueryState;
      skipRestoredQueryForTableRef.current = currentTableKey;
      return;
    }

    const queryChanged =
      previous.page !== page ||
      previous.pageSize !== pageSize ||
      previous.sortFieldsSerialized !== sortFieldsSerialized ||
      previous.whereClause !== whereClause ||
      previous.filterTrigger !== _filterTrigger ||
      previous.activeTab !== tableContentActiveTab;

    if (!queryChanged) {
      queryEffectStateRef.current = nextQueryState;
      if (skipRestoredQueryForTableRef.current === currentTableKey) {
        skipRestoredQueryForTableRef.current = null;
      }
      if (restoredFromCacheRef.current) restoredFromCacheRef.current = false;
      return;
    }

    if (
      restoredFromCacheRef.current ||
      skipRestoredQueryForTableRef.current === currentTableKey
    ) {
      restoredFromCacheRef.current = false;
      skipRestoredQueryForTableRef.current = null;
      queryEffectStateRef.current = nextQueryState;
      return;
    }

    queryEffectStateRef.current = nextQueryState;
    void loadData(connId, database, table, selectColumnsRef.current);
    clearPendingChanges(connId, database, table);
  }, [
    activeTableKey,
    canCancelLoad,
    clearPendingChanges,
    connId,
    database,
    table,
    loadData,
    page,
    pageSize,
    sortFieldsSerialized,
    whereClause,
    _filterTrigger,
    tableContentActiveTab,
  ]);

  // 刷新数据
  const handleRefresh = useCallback(() => {
    if (connId && database && table) {
      void loadData(connId, database, table, selectColumnsRef.current);
      clearPendingChanges(connId, database, table);
    }
  }, [clearPendingChanges, connId, database, table, loadData]);

  const handleCancelLoad = useCallback(async () => {
    // 中断可能恢复上次成功加载的查询条件，避免将恢复误判为新查询。
    // canCancelLoad 变化也会同步 effect 状态，以便随后正常翻页和筛选。
    queryEffectStateRef.current = null;
    try {
      await cancelLoad();
      messageApi.info("已中断加载");
    } catch (error) {
      messageApi.warning(
        error instanceof Error ? error.message : String(error)
      );
    }
  }, [cancelLoad, messageApi]);

  // 刷新分页（仅重新统计总行数）
  const handleRefreshPagination = useCallback(async () => {
    if (!connId || !database || !table) return;
    try {
      if (await refreshPagination(connId, database, table)) {
        messageApi.success("分页已刷新");
      }
    } catch {
      messageApi.error("刷新分页失败");
    }
  }, [connId, database, table, refreshPagination, messageApi]);

  return {
    restoredFromCacheRef,
    handleRefresh,
    handleCancelLoad,
    handleRefreshPagination,
  };
}
