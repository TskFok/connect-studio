// tableDataStore 切片：读取一页数据、统计总数与中断加载。
import * as api from "../../services/tauriCommands";
import { countCacheKey, omitKey, tableKey } from "./keys";
import {
  activeTableRequests,
  beginTableRequest,
  canCancelTableLoad,
  currentLoadId,
  discardEarlierCounts,
  finishTableRequest,
  isCounting,
  supersedeLoads,
  type TableRequest,
} from "./requests";
import {
  clearPageContext,
  pageQueryKey,
  queryOf,
  resultView,
  snapshotFromResult,
  viewFromSnapshot,
} from "./snapshot";
import type { TableDataSlice, TableDataState } from "./types";

type LoadSliceKeys = "loadData" | "cancelLoad" | "refreshPagination";

function isShowingQuery(
  state: TableDataState,
  { key, whereClause }: TableRequest
) {
  return state.activeTableKey === key && state.whereClause === whereClause;
}

export const createLoadSlice: TableDataSlice<LoadSliceKeys> = (set, get) => {
  const finishRequest = (request: TableRequest) => {
    finishTableRequest(request);
    set({ canCancelLoad: canCancelTableLoad(get().activeTableKey) });
  };

  /**
   * 写回统计结果。总数只取决于表和筛选条件，翻页或切到其他表后仍然有效；
   * 仅当前显示的正是该查询时才更新视图。调用前须确认请求未被取消，且尚未移出登记。
   */
  const applyTotalCount = (request: TableRequest, total: number) => {
    const { key, whereClause } = request;
    discardEarlierCounts(request);
    const counted = { total, totalCountStale: false, totalCountUnknown: false };
    set((s) => {
      const cached = s.tableDataCache[key];
      return {
        countCache: {
          ...s.countCache,
          [countCacheKey(key, whereClause)]: total,
        },
        ...(cached?.whereClause === whereClause
          ? {
              tableDataCache: {
                ...s.tableDataCache,
                [key]: { ...cached, ...counted },
              },
            }
          : {}),
        ...(isShowingQuery(s, request)
          ? {
              ...counted,
              totalCountLoading: isCounting(key, whereClause, request),
            }
          : {}),
      };
    });
  };

  /** 统计失败：已有总数标记为可能过期，从未统计成功的保持未知。 */
  const applyTotalCountFailure = (request: TableRequest) => {
    const { key, whereClause } = request;
    // 同条件的另一次统计仍在进行，由它决定最终状态。
    if (isCounting(key, whereClause, request)) return;
    set((s) => {
      const cached = s.tableDataCache[key];
      return {
        ...(cached?.whereClause === whereClause && !cached.totalCountUnknown
          ? {
              tableDataCache: {
                ...s.tableDataCache,
                [key]: { ...cached, totalCountStale: true },
              },
            }
          : {}),
        ...(isShowingQuery(s, request)
          ? {
              totalCountLoading: false,
              totalCountStale: s.totalCountStale || !s.totalCountUnknown,
            }
          : {}),
      };
    });
  };

  return {
    loadData: async (connId, database, table, selectColumns) => {
      const { countCache, tableDataCache, _pendingNavigation, ...state } =
        get();
      const query = { ...queryOf(state), lastSelectColumns: selectColumns };
      const { page, pageSize, sortFields, whereClause } = query;
      const key = tableKey(connId, database, table);
      const cachedTotal = countCache[countCacheKey(key, whereClause)];
      const loadId = supersedeLoads();
      const navigation =
        _pendingNavigation?.page === page &&
        _pendingNavigation.queryKey === pageQueryKey(key, query, selectColumns)
          ? _pendingNavigation.navigation
          : undefined;

      const previous = tableDataCache[key];
      const knownTotal =
        cachedTotal ??
        (previous?.whereClause === whereClause && !previous.totalCountUnknown
          ? previous.total
          : undefined);

      const dataRequest = beginTableRequest(connId, key, "data", whereClause);
      // 翻页或排序不影响总数，同条件的统计仍在进行时直接沿用。
      const countRequest =
        cachedTotal === undefined && !isCounting(key, whereClause)
          ? beginTableRequest(connId, key, "count", whereClause)
          : null;

      set({
        dataLoading: true,
        canCancelLoad: canCancelTableLoad(key),
        total: knownTotal ?? 0,
        totalCountUnknown: knownTotal === undefined,
        totalCountLoading: cachedTotal === undefined,
        dataError: null,
        lastSelectColumns: selectColumns,
        activeTableKey: key,
        _pendingNavigation: null,
      });

      const dataPromise = api.queryTableData(
        connId,
        database,
        table,
        page,
        pageSize,
        sortFields.length > 0 ? sortFields : undefined,
        whereClause || undefined,
        selectColumns,
        true,
        navigation,
        dataRequest.executionId
      );
      const countPromise = countRequest
        ? api.queryTableCount(
            connId,
            database,
            table,
            whereClause || undefined,
            countRequest.executionId
          )
        : null;

      const isLatest = () =>
        currentLoadId() === loadId && !dataRequest.cancelled;

      dataPromise
        .then((result) => {
          finishRequest(dataRequest);
          if (!isLatest()) return;
          // 本次加载仍是最新，当前总数及其状态即属于这个查询。
          const { total, totalCountStale, totalCountUnknown } = get();
          const snapshot = snapshotFromResult(key, query, result, {
            total,
            totalCountStale,
            totalCountUnknown,
          });
          set((s) => ({
            ...resultView(snapshot),
            tableDataCache: { ...s.tableDataCache, [key]: snapshot },
            staleTableKeys: omitKey(s.staleTableKeys, key),
          }));
        })
        .catch((e) => {
          finishRequest(dataRequest);
          if (!isLatest()) return;
          const msg = String(e);
          console.error("加载表数据失败:", msg);
          set({ dataLoading: false, dataError: msg });
        });

      if (!countRequest || !countPromise) return;

      countPromise
        .then((total) => {
          if (!countRequest.cancelled) applyTotalCount(countRequest, total);
          finishRequest(countRequest);
        })
        .catch((e) => {
          if (!countRequest.cancelled) {
            console.error("统计总行数失败:", e);
            applyTotalCountFailure(countRequest);
          }
          finishRequest(countRequest);
        });
    },

    cancelLoad: async () => {
      const { canCancelLoad, activeTableKey, tableDataCache } = get();
      if (!canCancelLoad) return;
      const requests = activeTableRequests(activeTableKey);
      if (requests.length === 0) return;
      const cancelledData = requests.some(
        ({ kind, loadId }) => kind === "data" && loadId === currentLoadId()
      );
      const cancelledCount = requests.some(({ kind }) => kind === "count");
      for (const request of requests) {
        request.cancelled = true;
        finishTableRequest(request);
      }
      supersedeLoads();
      const snapshot = activeTableKey
        ? tableDataCache[activeTableKey]
        : undefined;
      // 翻页、排序或筛选尚未成功时恢复整份快照，避免旧行与新查询条件混用。
      const restored: Partial<TableDataState> = !cancelledData
        ? {}
        : snapshot
          ? viewFromSnapshot(snapshot)
          : {
              columns: [],
              rows: [],
              executionTime: null,
              ...clearPageContext(),
            };
      set((s) => ({
        ...restored,
        dataLoading: false,
        totalCountLoading: false,
        canCancelLoad: false,
        dataError: null,
        _pendingNavigation: null,
        totalCountStale: cancelledCount || s.totalCountStale,
        tableDataCache:
          cancelledCount && snapshot && activeTableKey
            ? {
                ...s.tableDataCache,
                [activeTableKey]: { ...snapshot, totalCountStale: true },
              }
            : s.tableDataCache,
      }));
      const results = await Promise.allSettled(
        requests.map((request) =>
          api.cancelTableQuery(request.connId, request.executionId)
        )
      );
      const failure = results.find((result) => result.status === "rejected");
      if (failure?.status === "rejected") {
        throw new Error(
          `已停止加载，但后端中断失败：${String(failure.reason)}`
        );
      }
    },

    refreshPagination: async (connId, database, table) => {
      const key = tableKey(connId, database, table);
      const { whereClause, activeTableKey } = get();
      const request = beginTableRequest(connId, key, "count", whereClause);

      if (activeTableKey === key) {
        set({
          totalCountLoading: true,
          canCancelLoad: canCancelTableLoad(key),
        });
      }

      try {
        const total = await api.queryTableCount(
          connId,
          database,
          table,
          whereClause || undefined,
          request.executionId
        );
        if (request.cancelled) return false;
        applyTotalCount(request, total);
        const { page, pageSize } = get();
        const maxPage = Math.max(1, Math.ceil(total / pageSize));
        if (isShowingQuery(get(), request) && page > maxPage) {
          supersedeLoads();
          set({ page: maxPage, ...clearPageContext() });
        }
        return true;
      } catch (e) {
        if (request.cancelled) return false;
        console.error("刷新分页失败:", e);
        applyTotalCountFailure(request);
        throw e;
      } finally {
        finishRequest(request);
      }
    },
  };
};
