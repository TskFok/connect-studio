// tableDataStore 切片：切换当前表，以及表、数据库、连接变化后的失效。
import { resultCacheController } from "../../utils/resultCacheBudget";
import { hasPendingChanges, useTableUiStore } from "../tableUiStore";
import { countCacheKey, omitKey, omitPrefix, tableKey } from "./keys";
import {
  activeTableRequests,
  canCancelTableLoad,
  discardTableRequests,
  discardTableWrites,
  forgetAllTableRequests,
  hasTableWrite,
  isCounting,
  supersedeLoads,
} from "./requests";
import {
  clearPageContext,
  emptyView,
  evictedSnapshot,
  isSamePageQuery,
  snapshotFromView,
  viewFromSnapshot,
} from "./snapshot";
import type { TableDataSlice } from "./types";

type CacheSliceKeys =
  | "setVisibleTable"
  | "switchToTable"
  | "afterTableDataCleared"
  | "markTableDataStale"
  | "removeTableFromCache"
  | "dropTableCache"
  | "renameTableCache"
  | "dropDatabaseCache"
  | "renameDatabaseCache"
  | "removeConnectionCache"
  | "reset";

/** 先移除结果再清理界面状态，否则解除保护会先触发一次多余的回收。 */
const ui = () => useTableUiStore.getState();

export const createCacheSlice: TableDataSlice<CacheSliceKeys> = (set, get) => {
  /** 移除整个连接或数据库的表缓存与待提交修改；提交锁定由调用方决定是否解除。 */
  const removeByPrefix = (prefix: string) => {
    discardTableRequests(({ key }) => key.startsWith(prefix));
    discardTableWrites((key) => key.startsWith(prefix));
    const activeRemoved = get().activeTableKey?.startsWith(prefix) ?? false;
    if (activeRemoved) supersedeLoads();
    set((s) => ({
      tableDataCache: omitPrefix(s.tableDataCache, prefix),
      countCache: omitPrefix(s.countCache, prefix),
      ...(activeRemoved ? { ...emptyView, activeTableKey: null } : {}),
    }));
    ui().closeTablesByPrefix(prefix);
  };

  return {
    setVisibleTable: (visibleTableKey) => set({ visibleTableKey }),

    switchToTable: (connId, database, table) => {
      const key = tableKey(connId, database, table);
      const state = get();
      const { activeTableKey } = state;
      // 同一张表切换数据/结构页时，保留在途请求，不能用旧快照清掉加载状态。
      if (
        activeTableKey === key &&
        (activeTableRequests(key).length > 0 || hasTableWrite(key))
      ) {
        set({ canCancelLoad: canCancelTableLoad(key) });
        return true;
      }
      if (activeTableKey !== key) supersedeLoads();

      let tableDataCache = state.tableDataCache;
      if (
        activeTableKey &&
        activeTableKey !== key &&
        (state.rows.length > 0 || state.columns.length > 0)
      ) {
        // 缓存中是上次成功加载的快照，当前行即来自它。此后查询已变而新结果未返回，
        // 或表已清空（快照随之移除）时，旧行不再有效：只保留查询条件，切回时重新加载。
        const snapshot = snapshotFromView(state);
        const lastLoaded = tableDataCache[activeTableKey];
        tableDataCache = {
          ...tableDataCache,
          [activeTableKey]:
            lastLoaded && isSamePageQuery(lastLoaded, snapshot)
              ? snapshot
              : evictedSnapshot(snapshot),
        };
      }

      const cached = tableDataCache[key];
      if (!cached) {
        set({
          ...emptyView,
          activeTableKey: key,
          tableDataCache,
          totalCountStale: false,
        });
        return false;
      }

      // 切走前发起的统计仍会写回本表，继续显示统计中并允许中断。
      const counting = isCounting(key, cached.whereClause);
      const isStale = !!state.staleTableKeys[key];
      set((s) => ({
        ...viewFromSnapshot(cached),
        activeTableKey: key,
        tableDataCache,
        dataLoading: false,
        canCancelLoad: counting && canCancelTableLoad(key),
        totalCountLoading: counting,
        countCache:
          cached.total > 0 &&
          !cached.totalCountStale &&
          !cached.totalCountUnknown &&
          !isStale
            ? {
                ...s.countCache,
                [countCacheKey(key, cached.whereClause)]: cached.total,
              }
            : s.countCache,
      }));
      if (cached.cacheKey) resultCacheController.touch(cached.cacheKey);
      return (
        cached.retention !== "evicted" &&
        (!isStale || hasPendingChanges(key))
      );
    },

    afterTableDataCleared: (connId, database, table) => {
      const key = tableKey(connId, database, table);
      discardTableRequests((request) => request.key === key);
      set((s) => ({
        tableDataCache: omitKey(s.tableDataCache, key),
        countCache: omitPrefix(s.countCache, countCacheKey(key, "")),
      }));
      ui().invalidateRows(key, { discardChanges: true });
      const { activeTableKey, lastSelectColumns, loadData } = get();
      if (activeTableKey === key) {
        supersedeLoads();
        set(clearPageContext());
        void loadData(connId, database, table, lastSelectColumns);
      }
    },

    markTableDataStale: (connId, database, table) => {
      const key = tableKey(connId, database, table);
      discardTableRequests((request) => request.key === key);
      if (get().activeTableKey === key) supersedeLoads();
      set((state) => {
        const warning = hasPendingChanges(key)
          ? "目标数据已被数据任务修改，未提交编辑已保留，请核对后再提交"
          : "目标数据已变化，请刷新数据";
        const cached = state.tableDataCache[key];
        return {
          staleTableKeys: { ...state.staleTableKeys, [key]: true },
          countCache: omitPrefix(state.countCache, countCacheKey(key, "")),
          tableDataCache: cached
            ? {
                ...state.tableDataCache,
                [key]: {
                  ...cached,
                  totalCountStale: true,
                  dataError: warning,
                  pagination: null,
                  loadedPageContext: null,
                },
              }
            : state.tableDataCache,
          ...(state.activeTableKey === key
            ? {
                totalCountStale: true,
                dataError: warning,
                dataLoading: false,
                totalCountLoading: false,
                canCancelLoad: false,
                ...clearPageContext(),
              }
            : {}),
        };
      });
    },

    removeTableFromCache: (connId, database, table) => {
      const key = tableKey(connId, database, table);
      discardTableRequests((request) => request.key === key);
      discardTableWrites((writeKey) => writeKey === key);
      const activeRemoved = get().activeTableKey === key;
      if (activeRemoved) supersedeLoads();
      set((s) => ({
        tableDataCache: omitKey(s.tableDataCache, key),
        countCache: omitPrefix(s.countCache, countCacheKey(key, "")),
        ...(activeRemoved ? { ...emptyView, activeTableKey: null } : {}),
      }));
      ui().closeTable(key);
    },

    dropTableCache: (connId, database, table) => {
      get().removeTableFromCache(connId, database, table);
      ui().invalidateRows(tableKey(connId, database, table), {
        discardChanges: true,
      });
    },

    renameTableCache: (connId, database, oldName, newName) => {
      const changes =
        ui().pendingChangesCache[tableKey(connId, database, oldName)];
      get().dropTableCache(connId, database, oldName);
      if (!changes) return;
      ui().restorePendingChanges({
        [tableKey(connId, database, newName)]: changes,
      });
    },

    dropDatabaseCache: (connId, database) =>
      removeByPrefix(tableKey(connId, database, "")),

    renameDatabaseCache: (connId, oldName, newName) => {
      const oldPrefix = tableKey(connId, oldName, "");
      const newPrefix = tableKey(connId, newName, "");
      const moved = Object.fromEntries(
        Object.entries(ui().pendingChangesCache)
          .filter(([key]) => key.startsWith(oldPrefix))
          .map(([key, changes]) => [
            newPrefix + key.slice(oldPrefix.length),
            changes,
          ])
      );
      removeByPrefix(oldPrefix);
      ui().restorePendingChanges(moved);
    },

    removeConnectionCache: (connId) => {
      const prefix = `${connId}|`;
      removeByPrefix(prefix);
      ui().unlockByPrefix(prefix);
    },

    reset: () => {
      forgetAllTableRequests();
      set({
        ...emptyView,
        activeTableKey: null,
        visibleTableKey: null,
        tableDataCache: {},
        staleTableKeys: {},
        countCache: {},
        totalCountStale: false,
      });
      ui().reset();
    },
  };
};
