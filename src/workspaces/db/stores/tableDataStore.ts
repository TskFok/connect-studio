// 表数据 store：当前显示的结果页与各表的结果缓存。action 按功能拆分到 ./tableDataSlices，
// 未提交的编辑、行勾选和滚动位置在 ./tableUiStore。
import { create } from "zustand";
import { createCacheSlice } from "./tableDataSlices/cacheSlice";
import { createLoadSlice } from "./tableDataSlices/loadSlice";
import { createQuerySlice } from "./tableDataSlices/querySlice";
import { trackTableResults } from "./tableDataSlices/retention";
import { emptyView } from "./tableDataSlices/snapshot";
import type { TableDataState } from "./tableDataSlices/types";
import { createWriteSlice } from "./tableDataSlices/writeSlice";

export type { TableSortField } from "../services/tauriCommands";
export type { TableDataState } from "./tableDataSlices/types";

export const useTableDataStore = create<TableDataState>((set, get) => ({
  ...emptyView,
  activeTableKey: null,
  visibleTableKey: null,
  tableDataCache: {},
  staleTableKeys: {},
  countCache: {},
  totalCountStale: false,

  ...createQuerySlice(set, get),
  ...createLoadSlice(set, get),
  ...createWriteSlice(set, get),
  ...createCacheSlice(set, get),
}));

trackTableResults(useTableDataStore);
