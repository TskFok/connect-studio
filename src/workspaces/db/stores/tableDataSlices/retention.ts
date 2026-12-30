// 把已缓存的结果页登记到全局内存预算，并在回收时释放行数据。
import type { StoreApi } from "zustand";
import {
  estimateResultBytes,
  resultCacheController,
} from "../../utils/resultCacheBudget";
import { hasPendingChanges, useTableUiStore } from "../tableUiStore";
import { evictedSnapshot } from "./snapshot";
import type { TableDataState } from "./types";

function evictTableResult(
  store: StoreApi<TableDataState>,
  tableIdentity: string,
  cacheKey: string
) {
  const snapshot = store.getState().tableDataCache[tableIdentity];
  if (snapshot?.cacheKey !== cacheKey || snapshot.retention === "evicted")
    return;
  snapshot.rows.length = 0;
  store.setState((state) => ({
    tableDataCache: {
      ...state.tableDataCache,
      [tableIdentity]: evictedSnapshot(snapshot),
    },
    ...(state.cacheKey === cacheKey
      ? {
          rows: [],
          retention: "evicted",
          pagination: null,
          _loadedPageContext: null,
          _pendingNavigation: null,
        }
      : {}),
  }));
  useTableUiStore.getState().invalidateRows(tableIdentity);
}

/** 正在显示或有待提交修改的结果页不回收，其余按最近使用顺序参与回收。 */
export function trackTableResults(store: StoreApi<TableDataState>) {
  const tracked = new Set<string>();
  const protections = new Map<string, () => void>();
  const sync = () => {
    const { tableDataCache, visibleTableKey } = store.getState();
    const retained = new Set<string>();
    const protectedKeys = new Set<string>();
    for (const [identity, snapshot] of Object.entries(tableDataCache)) {
      if (!snapshot.cacheKey || snapshot.retention === "evicted") continue;
      retained.add(snapshot.cacheKey);
      if (
        visibleTableKey === identity || hasPendingChanges(identity)
      )
        protectedKeys.add(snapshot.cacheKey);
    }
    // 先保护新页，再释放上一页，避免换页接收阶段同步回收可见数据。
    for (const key of protectedKeys)
      if (!protections.has(key))
        protections.set(key, resultCacheController.pin(key));
    for (const key of tracked) {
      if (!retained.has(key)) {
        tracked.delete(key);
        resultCacheController.remove(key);
      }
    }
    for (const [identity, snapshot] of Object.entries(tableDataCache)) {
      const key = snapshot.cacheKey;
      if (!key || snapshot.retention === "evicted" || tracked.has(key))
        continue;
      tracked.add(key);
      resultCacheController.track({
        key,
        estimatedBytes: estimateResultBytes(snapshot.columns, snapshot.rows),
        evict: () => evictTableResult(store, identity, key),
      });
    }
    for (const [key, release] of protections) {
      if (!protectedKeys.has(key)) {
        protections.delete(key);
        release();
      }
    }
  };
  store.subscribe((state, previous) => {
    if (
      state.tableDataCache !== previous.tableDataCache ||
      state.visibleTableKey !== previous.visibleTableKey
    )
      sync();
  });
  useTableUiStore.subscribe((state, previous) => {
    if (state.pendingChangesCache !== previous.pendingChangesCache) sync();
  });
}
