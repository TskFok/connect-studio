// 表数据面板共享常量。

export type InsertOutput = "clipboard" | "file";

/** 表数据分页：每页行数上限（与自定义输入框一致） */
export const TABLE_PAGE_SIZE_MAX = 10000;

/** 稳定的空设置引用，避免 Zustand selector 因返回新对象导致无限重渲染 */
export const EMPTY_TABLE_SETTINGS = {
  columnWidths: {} as Record<string, number>,
  hiddenColumns: [] as string[],
};
export const EMPTY_SELECTED_ROW_KEYS: string[] = [];
/** 行选择列宽度（行+列虚拟化由 VirtualDataTable 内部统一处理，通过 rowSelection.columnWidth 透传） */
export const ROW_SELECTION_COL_WIDTH = 48;

/** 数据列默认宽度 */
export const DEFAULT_COL_WIDTH = 160;
