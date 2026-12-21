import { useEffect, useCallback, useRef } from "react";
import { useTableDataStore } from "../../../stores/tableDataStore";
import { fetchCompleteRows, hydrateDeferredRows } from "../deferredFields";
import type { DatabaseType } from "../../../types";
import type {
  TableDataState as TableDataStoreState,
  TableSortField as SortField,
} from "../../../stores/tableDataStore";

/**
 * 读取当前页行的完整值（MySQL 延迟字段、未查询的列）。请求期间页面一旦变化即放弃结果。
 */
export function useCompleteRowsLoader({
  pinResult,
  connId,
  database,
  table,
  primaryKeyColumns,
  currentDatabaseType,
  rowSelectionScopeKey,
  rows,
  page,
  pageSize,
  sortFields,
  whereClause,
  _filterTrigger,
}: {
  pinResult: () => () => void;
  connId: string;
  database: string;
  table: string;
  primaryKeyColumns: string[];
  currentDatabaseType: DatabaseType;
  rowSelectionScopeKey: string;
  rows: TableDataStoreState["rows"];
  page: number;
  pageSize: number;
  sortFields: SortField[];
  whereClause: string;
  _filterTrigger: number;
}) {
  const fullValueMountedRef = useRef(true);
  useEffect(() => {
    fullValueMountedRef.current = true;
    return () => {
      fullValueMountedRef.current = false;
    };
  }, []);

  // 请求期间监视页面变化，迟到的完整值不能用于新页面的编辑或导出。
  const loadCompleteRowsForPage = useCallback(
    async (
      records: Record<string, unknown>[],
      selectedColumns: string[],
      missingColumns: string[] = []
    ) => {
      const initial = useTableDataStore.getState();
      const isCurrent = (state: typeof initial) =>
        state.activeTableKey === rowSelectionScopeKey &&
        state.rows === rows &&
        state.page === page &&
        state.pageSize === pageSize &&
        state.sortFields === sortFields &&
        state.whereClause === whereClause &&
        state._filterTrigger === _filterTrigger &&
        !state.dataLoading &&
        !state.dataError;
      if (!isCurrent(initial))
        throw new Error("页面已变化，请在加载完成后重试");
      const release = pinResult();
      let stale = false;
      const unsubscribe = useTableDataStore.subscribe((state) => {
        if (!isCurrent(state)) stale = true;
      });
      try {
        const context = {
          connId,
          database,
          table,
          primaryKeyColumns,
          databaseType: currentDatabaseType,
        };
        // 页数据里没有的列必须按列名回查；不带列名的 SELECT * 不会返回普通 INVISIBLE 列。
        let loadedRecords = records;
        if (missingColumns.length > 0 && primaryKeyColumns.length > 0) {
          const fetched = await fetchCompleteRows(
            context,
            loadedRecords,
            missingColumns
          );
          loadedRecords = fetched.rows;
        }
        const complete = {
          columns: selectedColumns,
          rows:
            currentDatabaseType === "mysql"
              ? await hydrateDeferredRows(
                  context,
                  loadedRecords,
                  selectedColumns
                )
              : loadedRecords,
        };
        if (stale || !fullValueMountedRef.current)
          throw new Error("页面已变化，已取消完整值读取");
        return complete;
      } finally {
        unsubscribe();
        release();
      }
    },
    [
      pinResult,
      connId,
      database,
      table,
      primaryKeyColumns,
      currentDatabaseType,
      rowSelectionScopeKey,
      rows,
      page,
      pageSize,
      sortFields,
      whereClause,
      _filterTrigger,
    ]
  );

  return { loadCompleteRowsForPage, fullValueMountedRef };
}

export type LoadCompleteRowsForPage = ReturnType<
  typeof useCompleteRowsLoader
>["loadCompleteRowsForPage"];
