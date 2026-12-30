// tableDataStore 切片：翻页、排序与筛选条件。只改条件，由界面据此重新加载。
import type { TableSortField } from "../../services/tauriCommands";
import { supersedeLoads } from "./requests";
import { clearPageContext, pageQueryKey } from "./snapshot";
import type { TableDataSlice } from "./types";

type QuerySliceKeys =
  | "setPage"
  | "setPageSize"
  | "setSort"
  | "toggleSortColumn"
  | "removeSortField"
  | "shiftSortFieldPriority"
  | "setWhereClause";

function toggleSort(
  prev: TableSortField[],
  column: string,
  additive: boolean
): TableSortField[] {
  if (additive) {
    const current = prev.find((f) => f.column === column);
    if (!current) return [...prev, { column, order: "DESC" }];
    return current.order === "DESC"
      ? prev.map((f) => (f === current ? { ...f, order: "ASC" } : f))
      : prev.filter((f) => f !== current);
  }
  const first = prev[0];
  if (first?.column !== column) return [{ column, order: "DESC" }];
  return first.order === "DESC" ? [{ column, order: "ASC" }] : [];
}

export const createQuerySlice: TableDataSlice<QuerySliceKeys> = (set, get) => {
  /** 条件变化后旧游标失效，从第 1 页重新开始。 */
  const setSortFields = (sortFields: TableSortField[]) => {
    supersedeLoads();
    set({ sortFields, page: 1, ...clearPageContext() });
  };

  return {
    setPage: (page, direction) => {
      const s = get();
      if (page === s.page) return;
      const loaded = s._loadedPageContext;
      const queryKey = pageQueryKey(
        s.activeTableKey ?? "",
        s,
        s.lastSelectColumns
      );
      const adjacent =
        direction === "next" ? page === s.page + 1 : page === s.page - 1;
      const cursor =
        direction === "next"
          ? s.pagination?.next_cursor
          : s.pagination?.previous_cursor;
      const navigation =
        direction &&
        adjacent &&
        !s.dataLoading &&
        loaded?.page === s.page &&
        loaded.queryKey === queryKey &&
        cursor
          ? { page, queryKey, navigation: { direction, cursor } }
          : null;
      supersedeLoads();
      set({ page, _pendingNavigation: navigation });
    },

    setPageSize: (size) => {
      supersedeLoads();
      set({ pageSize: size, page: 1, ...clearPageContext() });
    },

    setSort: (column, order) =>
      setSortFields(column && order ? [{ column, order }] : []),

    toggleSortColumn: (column, additive) =>
      setSortFields(toggleSort(get().sortFields, column, additive)),

    removeSortField: (column) => {
      const { sortFields } = get();
      const next = sortFields.filter((f) => f.column !== column);
      if (next.length !== sortFields.length) setSortFields(next);
    },

    shiftSortFieldPriority: (index, direction) => {
      const next = [...get().sortFields];
      const j = index + direction;
      if (index < 0 || index >= next.length || j < 0 || j >= next.length)
        return;
      [next[index], next[j]] = [next[j]!, next[index]!];
      setSortFields(next);
    },

    setWhereClause: (clause, filterRows) => {
      supersedeLoads();
      set((s) => ({
        whereClause: clause,
        page: 1,
        filterRows:
          filterRows !== undefined ? filterRows : clause ? s.filterRows : [],
        _filterTrigger: s._filterTrigger + 1,
        ...clearPageContext(),
      }));
    },
  };
};
