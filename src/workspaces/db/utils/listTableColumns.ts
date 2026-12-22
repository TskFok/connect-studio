import { arrayMove } from "@dnd-kit/sortable";
import type { DataColumn } from "../components/common/DataTable";

/** 各列表在 settingsStore 中的持久化 key */
export const LIST_TABLE_IDS = {
  DATABASE_TABLE_LIST: "database-table-list",
  ROUTINE_LIST: "routine-list",
  EVENT_LIST: "event-list",
} as const;

export type ListTableId = (typeof LIST_TABLE_IDS)[keyof typeof LIST_TABLE_IDS];

/** 解析列宽：持久化值 > 默认值 > fallback */
export function resolveListColumnWidth(
  columnKey: string,
  storedWidths: Record<string, number>,
  defaultWidths: Record<string, number>,
  fallback = 120
): number {
  return (
    storedWidths[columnKey] ?? defaultWidths[columnKey] ?? fallback
  );
}

/**
 * 合并持久化列顺序与默认顺序：保留已知列的相对顺序，新增列追加在末尾。
 */
export function resolveListColumnOrder(
  defaultOrder: readonly string[],
  storedOrder?: readonly string[]
): string[] {
  if (!storedOrder || storedOrder.length === 0) {
    return [...defaultOrder];
  }
  const defaultSet = new Set(defaultOrder);
  const ordered = storedOrder.filter((key) => defaultSet.has(key));
  for (const key of defaultOrder) {
    if (!ordered.includes(key)) {
      ordered.push(key);
    }
  }
  return ordered;
}

/** 拖动表头后重排列 key 顺序 */
export function reorderListColumnKeys(
  order: readonly string[],
  activeId: string,
  overId: string
): string[] | null {
  const oldIndex = order.indexOf(activeId);
  const newIndex = order.indexOf(overId);
  if (oldIndex < 0 || newIndex < 0 || oldIndex === newIndex) {
    return null;
  }
  return arrayMove([...order], oldIndex, newIndex);
}

export type ListColumnDefinitions<T> = Record<
  string,
  Omit<DataColumn<T>, "key" | "width">
>;

/** 按用户调整后的顺序与宽度生成列。 */
export function arrangeListColumns<T>(
  definitions: ListColumnDefinitions<T>,
  order: readonly string[],
  getColumnWidth: (key: string) => number
): DataColumn<T>[] {
  return order.flatMap((key) => {
    const definition = definitions[key];
    return definition
      ? [{ ...definition, key, width: getColumnWidth(key) }]
      : [];
  });
}
