// databaseStore 切片：树展开、排序、搜索等视图状态，以及连接切换与重置。
import { emptyConnState } from "../databaseStoreState";
import { syncCurrentView } from "../databaseStoreView";
import {
  invalidateMetadataRequestScope,
} from "../../utils/sqlCompletionInvalidation";
import type { DatabaseSlice } from "./types";
import {
  loadingRequests,
  forgetConnectionRequests,
  forgetAllRequests,
} from "./requests";

type ViewSliceKeys =
  | "setExpandedKeys"
  | "setDatabaseSortOrder"
  | "setTableSortOrder"
  | "setTableSearch"
  | "setTableContentActiveTab"
  | "switchToConnection"
  | "removeConnectionState"
  | "reset";

export const createViewSlice: DatabaseSlice<ViewSliceKeys> = (
  set,
  get
) => ({
  setExpandedKeys: (keys: string[]) => {
    const { activeConnId, connectionStates } = get();
    if (!activeConnId) return;
    const state = connectionStates[activeConnId] ?? emptyConnState();
    const updated = { ...state, expandedKeys: keys };
    const newStates = { ...connectionStates, [activeConnId]: updated };
    set({
      connectionStates: newStates,
      expandedKeys: keys,
    });
  },

  setDatabaseSortOrder: (order: "asc" | "desc") => {
    const { activeConnId, connectionStates } = get();
    if (!activeConnId) return;
    const state = connectionStates[activeConnId] ?? emptyConnState();
    const updated = { ...state, databaseSortOrder: order };
    const newStates = { ...connectionStates, [activeConnId]: updated };
    set({
      connectionStates: newStates,
      databaseSortOrder: order,
    });
  },

  setTableSortOrder: (order: "asc" | "desc") => {
    const { activeConnId, connectionStates } = get();
    if (!activeConnId) return;
    const state = connectionStates[activeConnId] ?? emptyConnState();
    const updated = { ...state, tableSortOrder: order };
    const newStates = { ...connectionStates, [activeConnId]: updated };
    set({
      connectionStates: newStates,
      tableSortOrder: order,
    });
  },

  setTableSearch: (connId, database, search) => {
    set((s) => {
      const state = s.connectionStates[connId] ?? emptyConnState();
      return {
        connectionStates: {
          ...s.connectionStates,
          [connId]: {
            ...state,
            tableSearchByDatabase: {
              ...state.tableSearchByDatabase,
              [database]: {
                ...(state.tableSearchByDatabase?.[database] ?? {
                  visible: false,
                  keyword: "",
                }),
                ...search,
              },
            },
          },
        },
      };
    });
  },

  setTableContentActiveTab: (tab: string) => {
    set({ tableContentActiveTab: tab });
  },

  switchToConnection: (connId: string) => {
    const { connectionStates } = get();
    const state = connectionStates[connId];
    set({
      activeConnId: connId,
      treeLoading: loadingRequests.treeLoading.has(connId),
      structureLoading: loadingRequests.structureLoading.has(connId),
      ...(state
        ? syncCurrentView(state)
        : {
            databases: [],
            tables: {},
            selectedDatabase: null,
            selectedTable: null,
            tableStructure: null,
            selectedTableInfo: null,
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
            expandedKeys: [],
            databaseInfo: null,
          }),
    });
  },

  removeConnectionState: (connId: string) => {
    invalidateMetadataRequestScope(connId);
    forgetConnectionRequests(connId);
    const { connectionStates, activeConnId } = get();
    const newStates = { ...connectionStates };
    delete newStates[connId];
    set({ connectionStates: newStates });
    if (activeConnId === connId) {
      set({
        activeConnId: null,
        treeLoading: false,
        structureLoading: false,
        databases: [],
        tables: {},
        selectedDatabase: null,
        selectedTable: null,
        tableStructure: null,
        selectedTableInfo: null,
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
        expandedKeys: [],
        structureError: null,
        databaseInfo: null,
      });
    }
  },

  reset: () => {
    forgetAllRequests();
    for (const connId of Object.keys(get().connectionStates))
      invalidateMetadataRequestScope(connId);
    set({
      activeConnId: null,
      connectionStates: {},
      databases: [],
      tables: {},
      selectedDatabase: null,
      selectedTable: null,
      tableStructure: null,
      selectedTableInfo: null,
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
      treeLoading: false,
      structureLoading: false,
      structureError: null,
      expandedKeys: [],
      databaseSortOrder: "asc",
      tableSortOrder: "asc",
      tableContentActiveTab: "data",
      databaseInfo: null,
      databaseInfoLoading: false,
    });
  },
});
