// tableDataStore 切片：单行更新、批量提交、插入与删除，以及写入后的刷新。
import * as api from "../../services/tauriCommands";
import { resultCacheController } from "../../utils/resultCacheBudget";
import { countCacheKey, omitKey, tableKey } from "./keys";
import {
  beginTableWrite,
  canCancelTableLoad,
  currentLoadId,
  discardTableRequests,
  supersedeLoads,
} from "./requests";
import { queryOf, resultView, snapshotFromResult } from "./snapshot";
import type { TableDataSlice, TableDataState } from "./types";

type WriteSliceKeys =
  | "updateCell"
  | "batchUpdateCells"
  | "insertRow"
  | "deleteRows";

/** 视图正显示该表，或没有显示任何表。 */
const isViewing = (state: TableDataState, key: string) =>
  state.activeTableKey === key || state.activeTableKey === null;

export const createWriteSlice: TableDataSlice<WriteSliceKeys> = (set, get) => {
  /** 写入成功后重新读取该表当前页；总数只标记为可能过期，不重新统计。 */
  async function reloadAfterWrite(
    connId: string,
    database: string,
    table: string,
    isCurrent: () => boolean
  ) {
    const key = tableKey(connId, database, table);
    const state = get();
    // 已切到其他表时使用该表自己的快照，避免误用别的表的页码和筛选。
    const source =
      state.activeTableKey === key
        ? state
        : (state.tableDataCache[key] ?? state);
    const query = queryOf(source);
    const isActive = isViewing(state, key);
    const loadId = isActive ? supersedeLoads() : currentLoadId();
    const sourceContext = isActive
      ? state._loadedPageContext
      : state.tableDataCache[key]?.loadedPageContext;
    // 写入完成前发起的计数可能不含这次写入，全部作废；此后发起的计数不受影响。
    discardTableRequests(
      (request) => request.key === key && request.kind === "count"
    );
    if (isActive)
      set({
        _pendingNavigation: null,
        totalCountLoading: false,
        totalCountStale: true,
      });
    const result = await api.queryTableData(
      connId,
      database,
      table,
      query.page,
      query.pageSize,
      query.sortFields.length > 0 ? query.sortFields : undefined,
      query.whereClause || undefined,
      query.lastSelectColumns,
      true
    );
    // 写操作所属标签已关闭/断线时，迟到的重新加载不得复活缓存。
    if (!isCurrent()) return;
    // 新的页面请求或查询条件优先；后台源表重载仍只更新其缓存。
    const current = get();
    const cached = current.tableDataCache[key];
    const viewing = isViewing(current, key);
    if (viewing) {
      if (currentLoadId() !== loadId) return;
    } else if (!cached || cached.loadedPageContext !== sourceContext) {
      return;
    }

    const previous = current.activeTableKey === key ? current : cached;
    const count = {
      total: previous?.total ?? 0,
      totalCountStale: true,
      totalCountUnknown: previous ? !!previous.totalCountUnknown : true,
    };
    const snapshot = snapshotFromResult(key, query, result, count);
    set((s) => ({
      tableDataCache: { ...s.tableDataCache, [key]: snapshot },
      countCache: omitKey(s.countCache, countCacheKey(key, query.whereClause)),
      ...(viewing
        ? {
            ...resultView(snapshot),
            ...count,
            dataError: null,
            _pendingNavigation: null,
          }
        : {}),
    }));
  }

  /**
   * 执行一次写入并刷新。仅写入失败时抛出；已写入但刷新失败只记录 dataError，
   * 避免误导用户重复写入。closed 表示写入期间该表已关闭，未做刷新。
   */
  async function runWrite<T>(
    action: string,
    [connId, database, table]: [string, string, string],
    write: () => Promise<T>
  ): Promise<{ value: T; closed: boolean }> {
    const key = tableKey(connId, database, table);
    const pending = beginTableWrite(key);
    const cacheKey = get().tableDataCache[key]?.cacheKey;
    const unpin = cacheKey ? resultCacheController.pin(cacheKey) : null;
    const recordFailure = (e: unknown) => {
      // 表已关闭后，旧请求的失败不得影响重新打开的同名表。
      if (!pending.isCurrent()) return;
      const msg = String(e);
      console.error(`${action}数据失败:`, msg);
      if (isViewing(get(), key)) set({ dataLoading: false, dataError: msg });
    };
    set({ dataLoading: true, dataError: null, canCancelLoad: false });
    try {
      let value: T;
      try {
        value = await write();
      } catch (e) {
        recordFailure(e);
        throw e;
      }
      const closed = !pending.isCurrent();
      if (!closed) {
        try {
          await reloadAfterWrite(connId, database, table, pending.isCurrent);
        } catch (e) {
          recordFailure(e);
        }
      }
      return { value, closed };
    } finally {
      pending.finish();
      unpin?.();
      set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
    }
  }

  return {
    updateCell: async (connId, database, table, primaryKeys, updates) => {
      try {
        await runWrite("更新", [connId, database, table], () =>
          api.updateRow(connId, database, table, primaryKeys, updates)
        );
      } catch {
        /* 已记录到 dataError */
      }
    },

    batchUpdateCells: async (connId, database, table, rows) => {
      const key = tableKey(connId, database, table);
      const lock = Symbol(key);
      set((s) => ({
        submittingTableKeys: { ...s.submittingTableKeys, [key]: lock },
      }));
      try {
        const { value: affected, closed } = await runWrite(
          "批量更新",
          [connId, database, table],
          () => api.batchUpdateRows(connId, database, table, rows)
        );
        if (closed) {
          // 提交期间关闭过标签。若已重新打开，读到的可能是写入前的行，需要重新读取；
          // 仍处于关闭状态时不读取，以免复活缓存。
          const { activeTableKey, tableDataCache, lastSelectColumns } = get();
          if (activeTableKey === key) {
            void get().loadData(connId, database, table, lastSelectColumns);
          } else if (tableDataCache[key]) {
            set((s) => ({
              staleTableKeys: { ...s.staleTableKeys, [key]: true },
            }));
          }
        }
        return affected;
      } finally {
        set((s) =>
          s.submittingTableKeys[key] === lock
            ? { submittingTableKeys: omitKey(s.submittingTableKeys, key) }
            : s
        );
      }
    },

    insertRow: async (connId, database, table, values) => {
      await runWrite("插入", [connId, database, table], () =>
        api.insertRow(connId, database, table, values)
      );
    },

    deleteRows: async (connId, database, table, primaryKeys) => {
      const { value: affected } = await runWrite(
        "删除",
        [connId, database, table],
        () => api.deleteRows(connId, database, table, primaryKeys)
      );
      return affected;
    },
  };
};
