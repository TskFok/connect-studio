import { useEffect, useCallback, useRef, useLayoutEffect } from "react";
import {
  useTableDataStore,
  type PendingChange,
} from "../../../stores/tableDataStore";
import { rowsToJsonArrayString } from "../../../utils/sqlUtils";
import { hydrateDeferredRows } from "../deferredFields";
import { copyTextWithBreadcrumb } from "../../../utils/crashBreadcrumbs";
import {
  buildPendingChangeKey,
  getRecordPrimaryKeys,
} from "../tableDataRowKeys";
import {
  assertCsvRowWithinLimit,
  exportExcelWithDialog,
} from "../../../utils/excelExport";
import type { DatabaseType } from "../../../types";
import type { MessageInstance } from "antd/es/message/interface";
import type { MutableRefObject } from "react";
import type { TableRowSource } from "../tableRowSource";
import type {
  TableDataState as TableDataStoreState,
  TableSortField as SortField,
} from "../../../stores/tableDataStore";
import type { LoadCompleteRowsForPage } from "./useCompleteRowsLoader";

/**
 * 当前页导出：复制勾选行为 JSON、导出当前页为 Excel。
 * exportGenerationRef 在页面/查询上下文变化时递增，用于让进行中的导出失效。
 */
export function useTableDataExport({
  pinResult,
  connId,
  database,
  table,
  rows,
  rowSource,
  rowSelectionScopeKey,
  visibleColNames,
  primaryKeyColumns,
  currentDatabaseType,
  page,
  pageSize,
  sortFields,
  whereClause,
  _filterTrigger,
  activeTableKey,
  dataLoading,
  dataError,
  tableContentActiveTab,
  pendingChanges,
  pendingChangesRef,
  getSelectedIndices,
  loadCompleteRowsForPage,
  messageApi,
}: {
  pinResult: () => () => void;
  connId: string;
  database: string;
  table: string;
  rows: TableDataStoreState["rows"];
  rowSource: TableRowSource;
  rowSelectionScopeKey: string;
  visibleColNames: string[];
  primaryKeyColumns: string[];
  currentDatabaseType: DatabaseType;
  page: number;
  pageSize: number;
  sortFields: SortField[];
  whereClause: string;
  _filterTrigger: number;
  activeTableKey: string | null;
  dataLoading: boolean;
  dataError: string | null;
  tableContentActiveTab: string;
  pendingChanges: Map<string, PendingChange>;
  pendingChangesRef: MutableRefObject<Map<string, PendingChange>>;
  getSelectedIndices: () => number[];
  loadCompleteRowsForPage: LoadCompleteRowsForPage;
  messageApi: MessageInstance;
}) {
  const exportGenerationRef = useRef(0);
  const exportControllersRef = useRef(new Set<AbortController>());
  const exportColumnsRef = useRef(visibleColNames);
  useLayoutEffect(() => {
    exportColumnsRef.current = visibleColNames;
  }, [visibleColNames]);
  useLayoutEffect(() => {
    exportGenerationRef.current += 1;
  }, [
    rowSource,
    connId,
    database,
    table,
    pageSize,
    sortFields,
    whereClause,
    _filterTrigger,
    activeTableKey,
    dataLoading,
    dataError,
    tableContentActiveTab,
  ]);
  useEffect(() => {
    const controllers = exportControllersRef.current;
    return () => {
      for (const controller of controllers) controller.abort();
      controllers.clear();
    };
  }, []);

  // 复制为 JSON 数组：仅包含当前在列设置中显示的列（与表格可见列一致），值含未提交的单元格编辑
  const handleCopyAsJson = useCallback(async () => {
    const selectedRows = rowSource.materializeRows(
      getSelectedIndices(),
      visibleColNames
    );
    if (selectedRows.length === 0) {
      messageApi.warning("请先勾选要复制的行");
      return;
    }
    if (visibleColNames.length === 0) {
      messageApi.warning("没有可导出的列，请在列设置中至少显示一列");
      return;
    }
    const release = pinResult();
    try {
      const complete = await loadCompleteRowsForPage(
        selectedRows,
        visibleColNames
      );
      const rowsWithPending = complete.rows.map((row) => {
        const merged: Record<string, unknown> = { ...row };
        const primaryKeys = getRecordPrimaryKeys(row, primaryKeyColumns);
        const hasPrimaryKeys = Object.keys(primaryKeys).length > 0;
        for (const col of visibleColNames) {
          const pending = hasPrimaryKeys
            ? pendingChanges.get(buildPendingChangeKey(primaryKeys, col))
            : undefined;
          if (pending) merged[col] = pending.newValue;
        }
        return merged;
      });
      const json = rowsToJsonArrayString(rowsWithPending, visibleColNames);
      await copyTextWithBreadcrumb(json, "table-data-copy-json", {
        database,
        table,
        row_count: rowsWithPending.length,
        column_count: visibleColNames.length,
      });
      messageApi.success("已复制 JSON 数组");
    } catch (e) {
      messageApi.error(`复制 JSON 失败: ${e}`);
    } finally {
      release();
    }
  }, [
    pinResult,
    database,
    getSelectedIndices,
    rowSource,
    loadCompleteRowsForPage,
    messageApi,
    pendingChanges,
    primaryKeyColumns,
    table,
    visibleColNames,
  ]);

  const handleExportPageExcel = useCallback(async () => {
    if (!database || !table) return;
    if (visibleColNames.length === 0) {
      messageApi.warning("没有可导出的列，请在列设置中至少显示一列");
      return;
    }
    if (rowSource.rowCount === 0) {
      messageApi.warning("当前页没有数据");
      return;
    }
    const generation = exportGenerationRef.current;
    const controller = new AbortController();
    exportControllersRef.current.add(controller);
    const safeTable = table.replace(/[^\w.-]+/g, "_");
    let sourceChanged = false;
    const isCurrentSource = (
      state: ReturnType<typeof useTableDataStore.getState>
    ) =>
      state.activeTableKey === rowSelectionScopeKey &&
      state.rows === rows &&
      state.page === page &&
      state.pageSize === pageSize &&
      state.sortFields === sortFields &&
      state.whereClause === whereClause &&
      state._filterTrigger === _filterTrigger &&
      !state.dataLoading &&
      !state.dataError &&
      state.retention !== "evicted";
    const unsubscribe = useTableDataStore.subscribe((state) => {
      if (!isCurrentSource(state)) sourceChanged = true;
    });
    try {
      const ok = await exportExcelWithDialog(
        `${safeTable}_page${page}.xlsx`,
        async () => {
          const current = useTableDataStore.getState();
          if (
            controller.signal.aborted ||
            sourceChanged ||
            generation !== exportGenerationRef.current ||
            !isCurrentSource(current)
          ) {
            throw new Error("页面已变化，请重新发起导出");
          }
          unsubscribe();
          const selectedColumns = [...exportColumnsRef.current];
          if (!selectedColumns.length)
            throw new Error("没有可导出的列，请重新发起导出");
          assertCsvRowWithinLimit(rowSource.rowCount);
          const release = pinResult();
          try {
            const pendingSnapshot = new Map(pendingChangesRef.current);
            const records = rowSource.materializeRows(
              Array.from({ length: rowSource.rowCount }, (_, index) => index),
              selectedColumns
            );
            // 在路径确定后固定上下文；后续切页不改变这次批量回查和编辑快照。
            const completeRows =
              currentDatabaseType === "mysql"
                ? await hydrateDeferredRows(
                    {
                      connId,
                      database,
                      table,
                      primaryKeyColumns,
                      databaseType: currentDatabaseType,
                    },
                    records,
                    selectedColumns
                  )
                : records;
            if (controller.signal.aborted) throw new Error("导出已取消");
            const exportRows = completeRows.map((row) => {
              const primaryKeys = getRecordPrimaryKeys(row, primaryKeyColumns);
              const hasPrimaryKeys = Object.keys(primaryKeys).length > 0;
              return selectedColumns.map((col) => {
                const pending = hasPrimaryKeys
                  ? pendingSnapshot.get(buildPendingChangeKey(primaryKeys, col))
                  : undefined;
                return pending ? pending.newValue : row[col];
              });
            });
            return {
              sheets: [
                { sheet: safeTable, data: [selectedColumns, ...exportRows] },
              ],
              release,
            };
          } catch (error) {
            release();
            throw error;
          }
        },
        controller.signal
      );
      if (ok && !controller.signal.aborted)
        messageApi.success("已导出当前页为 Excel");
    } catch (e) {
      if (!controller.signal.aborted) messageApi.error(String(e));
    } finally {
      unsubscribe();
      exportControllersRef.current.delete(controller);
    }
  }, [
    pinResult,
    database,
    table,
    visibleColNames,
    rowSource,
    rows,
    rowSelectionScopeKey,
    currentDatabaseType,
    connId,
    primaryKeyColumns,
    page,
    pageSize,
    sortFields,
    whereClause,
    _filterTrigger,
    messageApi,
    pendingChangesRef,
  ]);

  return { exportGenerationRef, handleCopyAsJson, handleExportPageExcel };
}
