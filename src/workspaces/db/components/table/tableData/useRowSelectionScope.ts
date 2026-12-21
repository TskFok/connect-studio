import { useCallback, useMemo } from "react";
import { sameRowSelectionKeys } from "../tableDataRowKeys";
import type {
  TableDataState as TableDataStoreState,
} from "../../../stores/tableDataStore";
import { EMPTY_SELECTED_ROW_KEYS, ROW_SELECTION_COL_WIDTH } from "./constants";

/** 当前表（connId|database|table）范围内的行勾选状态，持久化在 tableDataStore 中。 */
export function useRowSelectionScope({
  connId,
  database,
  table,
  rowSelectionScopeKey,
  rowSelectionCache,
  setRowSelection,
  clearRowSelection,
}: {
  connId: string;
  database: string;
  table: string;
  rowSelectionScopeKey: string;
  rowSelectionCache: Record<string, string[]>;
  setRowSelection: TableDataStoreState["setRowSelection"];
  clearRowSelection: TableDataStoreState["clearRowSelection"];
}) {
  const selectedRowKeys = useMemo(
    () =>
      rowSelectionScopeKey
        ? (rowSelectionCache[rowSelectionScopeKey] ?? EMPTY_SELECTED_ROW_KEYS)
        : EMPTY_SELECTED_ROW_KEYS,
    [rowSelectionCache, rowSelectionScopeKey]
  );

  const setSelectedRowKeysForCurrentScope = useCallback(
    (nextKeys: string[] | ((prev: string[]) => string[])) => {
      if (!connId || !database || !table) return;
      const currentKeys = rowSelectionScopeKey
        ? (rowSelectionCache[rowSelectionScopeKey] ?? [])
        : [];
      const resolvedKeys =
        typeof nextKeys === "function" ? nextKeys(currentKeys) : nextKeys;

      if (sameRowSelectionKeys(currentKeys, resolvedKeys)) {
        return;
      }

      if (resolvedKeys.length === 0) {
        clearRowSelection(connId, database, table);
        return;
      }

      setRowSelection(connId, database, table, resolvedKeys);
    },
    [
      clearRowSelection,
      connId,
      database,
      rowSelectionCache,
      rowSelectionScopeKey,
      setRowSelection,
      table,
    ]
  );

  const handleRowSelectionChange = useCallback(
    (keys: string[]) => setSelectedRowKeysForCurrentScope(keys),
    [setSelectedRowKeysForCurrentScope]
  );
  const vdtRowSelection = useMemo(
    () => ({
      selectedRowKeys,
      onChange: handleRowSelectionChange,
      columnWidth: ROW_SELECTION_COL_WIDTH,
    }),
    [selectedRowKeys, handleRowSelectionChange]
  );

  return { selectedRowKeys, setSelectedRowKeysForCurrentScope, vdtRowSelection };
}
