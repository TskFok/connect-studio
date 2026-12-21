import { useEffect, useState, useCallback, useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import {
  useTableColumnSettingsStore,
  type TableColumnSettings,
} from "../../../stores/tableColumnSettingsStore";
import type { ColumnInfo } from "../../../types";
import type {
  TableDataState as TableDataStoreState,
} from "../../../stores/tableDataStore";
import { EMPTY_TABLE_SETTINGS } from "./constants";

/**
 * 列宽与列可见性：按稳定的 config.id 持久化到 tableColumnSettingsStore，
 * 并据此计算需要查询的列（隐藏列存在时只查可见列）。
 */
export function useTableColumnSettings({
  stableConnId,
  connId,
  database,
  table,
  columns,
  tableStructure,
  loadData,
}: {
  stableConnId: string;
  connId: string;
  database: string;
  table: string;
  columns: string[];
  tableStructure: ColumnInfo[] | null;
  loadData: TableDataStoreState["loadData"];
}) {
  // 列宽与列可见性：使用稳定的 config.id 作为 key（connId 每次连接都是新 UUID，无法跨会话持久化）
  const tableKey =
    stableConnId && database && table
      ? `${stableConnId}|${database}|${table}`
      : "";
  const storedSettings = useTableColumnSettingsStore(
    (s: { settings: Record<string, TableColumnSettings> }) =>
      tableKey ? (s.settings[tableKey] ?? EMPTY_TABLE_SETTINGS) : null
  );
  const {
    setColumnWidth: setStoreColumnWidth,
    setHiddenColumns: setStoreHiddenColumns,
    toggleColumnVisibility: storeToggleColumnVisibility,
  } = useTableColumnSettingsStore(
    useShallow((s) => ({
      setColumnWidth: s.setColumnWidth,
      setHiddenColumns: s.setHiddenColumns,
      toggleColumnVisibility: s.toggleColumnVisibility,
    }))
  );

  const columnWidths = useMemo(() => {
    if (!storedSettings || !columns.length) return {};
    const widths: Record<string, number> = {};
    for (const col of columns) {
      if (storedSettings.columnWidths[col] != null) {
        widths[col] = storedSettings.columnWidths[col];
      }
    }
    return widths;
  }, [storedSettings, columns]);

  // 全部列名（从 tableStructure 获取，而非查询结果）用于列设置 UI 和 selectColumns 计算
  const allColumnNames = useMemo(
    () => tableStructure?.map((c) => c.name) ?? [],
    [tableStructure]
  );

  const hiddenColumns = useMemo(() => {
    if (!storedSettings || !allColumnNames.length) return new Set<string>();
    const colSet = new Set(allColumnNames);
    return new Set(
      storedSettings.hiddenColumns.filter((c: string) => colSet.has(c))
    );
  }, [storedSettings, allColumnNames]);

  // 计算 selectColumns：有隐藏列时仅查询可见列（后端自动合并主键列），否则 undefined 使用 SELECT *
  const selectColumns = useMemo(() => {
    if (!allColumnNames.length || hiddenColumns.size === 0) return undefined;
    return allColumnNames.filter((c) => !hiddenColumns.has(c));
  }, [allColumnNames, hiddenColumns]);

  const [columnSearchText, setColumnSearchText] = useState("");

  // 当表切换时，重置列设置搜索框（列宽和列可见性由持久化 store 按表加载）
  useEffect(() => {
    setColumnSearchText("");
  }, [connId, database, table]);

  // 列宽调节 (原生 mousedown 实现)，持久化到 store
  const handleResize = useCallback(
    (colName: string) => (newWidth: number) => {
      setStoreColumnWidth(stableConnId, database, table, colName, newWidth);
    },
    [stableConnId, database, table, setStoreColumnWidth]
  );

  // 列可见性切换，持久化到 store。显示原来隐藏的列时触发重新加载（因其数据未被查询）
  const toggleColumnVisibility = useCallback(
    (colName: string) => {
      const wasHidden = hiddenColumns.has(colName);
      storeToggleColumnVisibility(
        stableConnId,
        database,
        table,
        colName,
        hiddenColumns
      );
      if (wasHidden && connId && database && table) {
        const newHidden = new Set(hiddenColumns);
        newHidden.delete(colName);
        const newSelectCols =
          newHidden.size === 0
            ? undefined
            : allColumnNames.filter((c) => !newHidden.has(c));
        void loadData(connId, database, table, newSelectCols);
      }
    },
    [
      stableConnId,
      database,
      table,
      hiddenColumns,
      storeToggleColumnVisibility,
      connId,
      allColumnNames,
      loadData,
    ]
  );

  // 可见列名（按显示顺序），用于 Tab 导航计算
  const visibleColNames = useMemo(
    () => columns.filter((c) => !hiddenColumns.has(c)),
    [columns, hiddenColumns]
  );

  return {
    columnWidths,
    allColumnNames,
    hiddenColumns,
    selectColumns,
    visibleColNames,
    columnSearchText,
    setColumnSearchText,
    setStoreHiddenColumns,
    handleResize,
    toggleColumnVisibility,
  };
}
