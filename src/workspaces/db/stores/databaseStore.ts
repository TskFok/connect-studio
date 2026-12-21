// 数据库工作台主 store：状态初值与订阅在此，action 按功能拆分到 ./databaseSlices。
import { create } from "zustand";
import { resultCacheController } from "../utils/resultCacheBudget";
import {
  emptyConnState,
  type ConnectionDatabaseState,
  type OpenTabEntry,
  type OpenTableEntry,
  type SqlStatementResult,
  type ViewMode,
} from "./databaseStoreState";
import type { DatabaseState } from "./databaseSlices/types";
import { createMetadataSlice } from "./databaseSlices/metadataSlice";
import { createSqlTabsSlice } from "./databaseSlices/sqlTabsSlice";
import { createTabsSlice } from "./databaseSlices/tabsSlice";
import { createSchemaSlice } from "./databaseSlices/schemaSlice";
import { createDatabasesSlice } from "./databaseSlices/databasesSlice";
import { createViewSlice } from "./databaseSlices/viewSlice";

// 状态形状与纯派生逻辑拆分到 ./databaseStoreState，便于维护并复用；此处重新导出以保持既有导入路径不变
export { emptyConnState };
export type {
  ConnectionDatabaseState,
  OpenTabEntry,
  OpenTableEntry,
  SqlStatementResult,
  ViewMode,
};

export const useDatabaseStore = create<DatabaseState>((set, get) => ({
  activeConnId: null,
  connectionStates: {},
  databases: [],
  tables: {},
  selectedDatabase: null,
  selectedTable: null,
  tableStructure: null,
  selectedTableInfo: null,
  treeLoading: false,
  structureLoading: false,
  structureError: null,
  expandedKeys: [],
  databaseSortOrder: "asc",
  tableSortOrder: "asc",
  tableContentActiveTab: "data",
  openTables: [],
  activeTableTabIndex: 0,
  openTabs: [],
  activeTabIndex: 0,
  sqlTabContents: {},
  sqlTabResults: {},
  sqlTabExecuteNonce: {},
  sqlTabExecutions: {},
  viewMode: "tab",
  tableInfos: {},
  databaseInfo: null,
  databaseInfoLoading: false,

  ...createMetadataSlice(set, get),
  ...createSqlTabsSlice(set, get),
  ...createTabsSlice(set, get),
  ...createSchemaSlice(set, get),
  ...createDatabasesSlice(set, get),
  ...createViewSlice(set, get),
}));


let sqlCacheKeys = new Set<string>();
let visibleSqlKey: string | undefined;
let releaseVisibleSql: (() => void) | undefined;
useDatabaseStore.subscribe((state, previous) => {
  if (
    state.connectionStates === previous.connectionStates &&
    state.activeConnId === previous.activeConnId
  )
    return;
  const keys = new Set<string>();
  for (const conn of Object.values(state.connectionStates)) {
    for (const tab of Object.values(conn.sqlTabResults)) {
      for (const result of tab.statementResults ?? []) {
        if (result.cacheKey && result.retention !== "evicted")
          keys.add(result.cacheKey);
      }
    }
  }
  const conn = state.activeConnId
    ? state.connectionStates[state.activeConnId]
    : undefined;
  const tab =
    conn?.viewMode === "tab" ? conn.openTabs[conn.activeTabIndex] : undefined;
  const result = tab?.type === "sql" ? conn?.sqlTabResults[tab.id] : undefined;
  const visible = result?.statementResults?.[result.activeResultIndex ?? 0];
  const nextVisibleKey =
    visible?.retention !== "evicted" ? visible?.cacheKey : undefined;
  const previousRelease =
    nextVisibleKey !== visibleSqlKey ? releaseVisibleSql : undefined;
  if (nextVisibleKey !== visibleSqlKey) {
    visibleSqlKey = nextVisibleKey;
    releaseVisibleSql = nextVisibleKey
      ? resultCacheController.pin(nextVisibleKey)
      : undefined;
    if (nextVisibleKey) resultCacheController.touch(nextVisibleKey);
  }
  const removed = [...sqlCacheKeys].filter((key) => !keys.has(key));
  sqlCacheKeys = keys;
  for (const key of removed) resultCacheController.remove(key);
  previousRelease?.();
});
