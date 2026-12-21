// databaseStore 切片：标签页切换与关闭。
import {
  type ConnectionDatabaseState,
  type OpenTabEntry,
} from "../databaseStoreState";
import {
  applyOpenTabDerivedState,
  syncCurrentView,
} from "../databaseStoreView";
import { isSystemDatabase } from "../../utils/systemDatabase";
import type { DatabaseSlice, DatabaseState } from "./types";
import { beginSelection } from "./requests";

function resolveOverviewDatabase(
  state: ConnectionDatabaseState,
  closedEntry: OpenTabEntry
): string | null {
  if (state.viewMode === "overview" && state.selectedDatabase) {
    return state.selectedDatabase;
  }
  if (closedEntry.type === "table") {
    return closedEntry.database;
  }
  if (state.selectedDatabase) {
    return state.selectedDatabase;
  }
  const loadedDatabase = Object.keys(state.tables).find(
    (db) => state.databases.length === 0 || state.databases.includes(db)
  );
  if (loadedDatabase) {
    return loadedDatabase;
  }
  return (
    state.databases.find((db) => !isSystemDatabase(db)) ??
    state.databases[0] ??
    null
  );
}

type TabsSliceKeys =
  | "switchTableTab"
  | "switchTab"
  | "closeTableTab"
  | "closeTab";

export const createTabsSlice: DatabaseSlice<TabsSliceKeys> = (
  set,
  get
) => ({
  switchTableTab: (connId: string, index: number) => {
    get().switchTab(connId, index);
  },

  switchTab: (connId: string, index: number) => {
    beginSelection(connId);
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    const openTabs = state?.openTabs ?? [];
    if (!state || index < 0 || index >= openTabs.length) return;

    const updated: ConnectionDatabaseState = {
      ...state,
      activeTabIndex: index,
      // 切换到任意标签时进入 tab 模式，恢复显示标签内容（离开数据库概览）
      viewMode: "tab",
    };
    const derived = applyOpenTabDerivedState(updated);
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
      activeTabIndex: index,
      viewMode: "tab",
      openTables: derived.openTables ?? state.openTables,
      activeTableTabIndex:
        derived.activeTableTabIndex ?? state.activeTableTabIndex,
      selectedDatabase: updated.selectedDatabase,
      selectedTable: updated.selectedTable,
      tableStructure: updated.tableStructure,
      selectedTableInfo: updated.selectedTableInfo,
    };
    if (activeConnId === connId) {
      Object.assign(res, syncCurrentView(updated));
    }
    set(res);
  },

  closeTableTab: (connId: string, index: number) => {
    get().closeTab(connId, index);
  },

  closeTab: (connId: string, index: number) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    const openTabs = state?.openTabs ?? [];
    if (!state || index < 0 || index >= openTabs.length) return;

    const closedEntry = openTabs[index];
    const newOpenTabs = openTabs.filter((_, i) => i !== index);

    let updated: ConnectionDatabaseState = { ...state, openTabs: newOpenTabs };
    if (closedEntry.type === "table") {
      const closedKey = `${closedEntry.database}|${closedEntry.table}`;
      const newTableStructures = { ...(state.tableStructures ?? {}) };
      const newTableInfos = { ...(state.tableInfos ?? {}) };
      delete newTableStructures[closedKey];
      delete newTableInfos[closedKey];
      updated = {
        ...updated,
        tableStructures: newTableStructures,
        tableInfos: newTableInfos,
      };
    } else {
      const newSqlTabContents = { ...(state.sqlTabContents ?? {}) };
      const newSqlTabResults = { ...(state.sqlTabResults ?? {}) };
      const newSqlTabExecuteNonce = { ...(state.sqlTabExecuteNonce ?? {}) };
      const newSqlTabExecuteDatabases = { ...state.sqlTabExecuteDatabases };
      const newSqlTabExecutions = { ...(state.sqlTabExecutions ?? {}) };
      delete newSqlTabContents[closedEntry.id];
      delete newSqlTabResults[closedEntry.id];
      delete newSqlTabExecuteNonce[closedEntry.id];
      delete newSqlTabExecuteDatabases[closedEntry.id];
      delete newSqlTabExecutions[closedEntry.id];
      updated = {
        ...updated,
        sqlTabContents: newSqlTabContents,
        sqlTabResults: newSqlTabResults,
        sqlTabExecuteNonce: newSqlTabExecuteNonce,
        sqlTabExecuteDatabases: newSqlTabExecuteDatabases,
        sqlTabExecutions: newSqlTabExecutions,
      };
    }

    const newOpenTables = newOpenTabs
      .filter(
        (t): t is { type: "table"; database: string; table: string } =>
          t.type === "table"
      )
      .map((t) => ({ database: t.database, table: t.table }));

    const currentIdx = state.activeTabIndex ?? 0;
    let newIdx = currentIdx;
    if (newOpenTabs.length === 0) {
      newIdx = 0;
    } else if (index < currentIdx) {
      newIdx = currentIdx - 1;
    } else if (index === currentIdx) {
      newIdx = Math.min(currentIdx, newOpenTabs.length - 1);
    }
    updated.activeTabIndex = newIdx;
    updated.openTables = newOpenTables;
    updated.activeTableTabIndex = newOpenTabs
      .slice(0, newIdx)
      .filter((t) => t.type === "table").length;

    if (newOpenTabs.length === 0) {
      const overviewDatabase = resolveOverviewDatabase(state, closedEntry);
      updated.selectedDatabase = overviewDatabase;
      updated.selectedTable = null;
      updated.tableStructure = null;
      updated.selectedTableInfo = null;
      updated.viewMode = overviewDatabase ? "overview" : "tab";
    } else if (state.viewMode !== "overview") {
      const nextEntry = newOpenTabs[newIdx];
      if (nextEntry?.type === "table") {
        const key = `${nextEntry.database}|${nextEntry.table}`;
        updated.selectedDatabase = nextEntry.database;
        updated.selectedTable = nextEntry.table;
        updated.tableStructure = updated.tableStructures?.[key] ?? null;
        updated.selectedTableInfo = updated.tableInfos?.[key] ?? null;
      } else {
        updated.selectedDatabase =
          state.selectedDatabase ??
          (closedEntry.type === "table" ? closedEntry.database : null);
        updated.selectedTable = null;
        updated.tableStructure = null;
        updated.selectedTableInfo = null;
      }
    }

    applyOpenTabDerivedState(updated);
    const newStates = { ...connectionStates, [connId]: updated };
    set(
      activeConnId === connId
        ? {
            connectionStates: newStates,
            ...syncCurrentView(updated),
          }
        : { connectionStates: newStates }
    );
  },
});
