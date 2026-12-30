// tableDataStore 切片：按表保存的界面状态——未提交的编辑、行勾选与滚动位置。
import { omitKey, tableKey } from "./keys";
import type { TableDataSlice } from "./types";

type EditSliceKeys =
  | "setPendingChange"
  | "removePendingChange"
  | "clearPendingChanges"
  | "getPendingChangesForTable"
  | "setRowSelection"
  | "clearRowSelection"
  | "setScrollPosition";

export const createEditSlice: TableDataSlice<EditSliceKeys> = (set, get) => ({
  setPendingChange: (connId, database, table, changeKey, change) => {
    const key = tableKey(connId, database, table);
    if (get().submittingTableKeys[key]) return;
    set((s) => ({
      pendingChangesCache: {
        ...s.pendingChangesCache,
        [key]: { ...s.pendingChangesCache[key], [changeKey]: change },
      },
    }));
  },

  removePendingChange: (connId, database, table, changeKey) => {
    const key = tableKey(connId, database, table);
    const { submittingTableKeys, pendingChangesCache } = get();
    const pending = pendingChangesCache[key];
    if (submittingTableKeys[key] || !pending || !(changeKey in pending)) return;
    const next = omitKey(pending, changeKey);
    set({
      pendingChangesCache:
        Object.keys(next).length === 0
          ? omitKey(pendingChangesCache, key)
          : { ...pendingChangesCache, [key]: next },
    });
  },

  clearPendingChanges: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    const { submittingTableKeys, pendingChangesCache } = get();
    if (submittingTableKeys[key] || !(key in pendingChangesCache)) return;
    set({ pendingChangesCache: omitKey(pendingChangesCache, key) });
  },

  getPendingChangesForTable: (connId, database, table) =>
    new Map(
      Object.entries(
        get().pendingChangesCache[tableKey(connId, database, table)] ?? {}
      )
    ),

  setRowSelection: (connId, database, table, rowKeys) =>
    set((s) => ({
      rowSelectionCache: {
        ...s.rowSelectionCache,
        [tableKey(connId, database, table)]: rowKeys,
      },
    })),

  clearRowSelection: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    const { rowSelectionCache } = get();
    if (key in rowSelectionCache)
      set({ rowSelectionCache: omitKey(rowSelectionCache, key) });
  },

  setScrollPosition: (connId, database, table, position) => {
    const key = tableKey(connId, database, table);
    const { scrollPositionCache } = get();
    const previous = scrollPositionCache[key];
    if (previous?.top === position.top && previous.left === position.left)
      return;
    set({ scrollPositionCache: { ...scrollPositionCache, [key]: position } });
  },
});
