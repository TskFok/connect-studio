import {
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type HTMLAttributes,
  type ReactNode,
} from "react";
import { DndContext, closestCenter } from "@dnd-kit/core";
import {
  SortableContext,
  horizontalListSortingStrategy,
} from "@dnd-kit/sortable";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, ChevronsUpDown } from "lucide-react";
import { SpinnerIcon } from "../../../../components/connection-editor/ConnectionEditor";
import { cn } from "@/lib/utils";
import type { useListTableSettings } from "../../hooks/useListTableSettings";
import { SortableResizableTableHeaderCell } from "./SortableResizableTableHeaderCell";

export type SortDirection = "asc" | "desc";

export interface DataColumn<T> {
  key: string;
  title: string;
  /** 未指定时占用剩余空间，横向滚动按 FLEXIBLE_COLUMN_WIDTH 估算。 */
  width?: number;
  align?: "center" | "right";
  /** 超长内容截断显示；内容为纯文本时可悬停查看全文。 */
  ellipsis?: boolean;
  /** 横向滚动时固定在右侧。 */
  pinned?: boolean;
  /** 升序比较；提供后可点击表头排序。 */
  compare?: (a: T, b: T) => number;
  /** 首次点击表头时的排序方向，默认升序。 */
  firstSort?: SortDirection;
  render: (row: T) => ReactNode;
}

export interface DataTableProps<T> {
  label: string;
  columns: DataColumn<T>[];
  rows: T[];
  rowKey: (row: T) => string;
  loading?: boolean;
  emptyText?: string;
  className?: string;
  defaultSort?: { key: string; direction: SortDirection };
  rowProps?: (row: T) => HTMLAttributes<HTMLTableRowElement>;
  /** 替换默认的 `<tr>`，用于需要接管行元素的场景（如拖动排序）。 */
  rowComponent?: ComponentType<
    HTMLAttributes<HTMLTableRowElement> & { rowKey: string }
  >;
  /** 提供固定行高后只渲染可见行，用于行数很多的列表。 */
  virtualRowHeight?: number;
  /** 变化时滚回顶部，如翻页。 */
  scrollResetKey?: string | number;
  /** 提供后表头可拖动调整列宽与列顺序。 */
  customization?: Pick<
    ReturnType<typeof useListTableSettings>,
    "handleColumnResize" | "dnd"
  > & { getAutoFitWidth: (columnKey: string) => number };
}

const FLEXIBLE_COLUMN_WIDTH = 200;

const HEADER_CELL =
  "sticky top-0 z-[1] h-9 border-0 border-b border-solid border-border bg-surface-subtle px-2 text-left text-xs font-semibold text-muted-foreground";
const BODY_CELL =
  "border-0 border-b border-solid border-border px-2 py-1 text-xs";

function alignClass(align: DataColumn<unknown>["align"]) {
  return align === "right"
    ? "text-right"
    : align === "center"
      ? "text-center"
      : undefined;
}

/** 表头固定、内容自行滚动的数据表格；父容器需为纵向 flex 或给定高度。 */
export function DataTable<T>({
  label,
  columns,
  rows,
  rowKey,
  loading = false,
  emptyText = "暂无数据",
  className,
  defaultSort,
  rowProps,
  rowComponent: Row,
  virtualRowHeight,
  scrollResetKey,
  customization,
}: DataTableProps<T>) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [sort, setSort] = useState(defaultSort ?? null);

  const sortedRows = useMemo(() => {
    const compare = columns.find((column) => column.key === sort?.key)?.compare;
    if (!compare) return rows;
    const sign = sort?.direction === "desc" ? -1 : 1;
    return [...rows].sort((a, b) => sign * compare(a, b));
  }, [columns, rows, sort]);

  const virtualizer = useVirtualizer({
    enabled: virtualRowHeight !== undefined,
    count: sortedRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => virtualRowHeight ?? 0,
    overscan: 10,
  });
  // 行高变化不会让虚拟列表自动重算位置。
  useLayoutEffect(() => {
    virtualizer.measure();
  }, [virtualizer, virtualRowHeight]);
  useLayoutEffect(() => {
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [scrollResetKey]);
  const virtualRows = virtualizer.getVirtualItems();
  const visibleRows =
    virtualRowHeight === undefined
      ? sortedRows
      : virtualRows.map((item) => sortedRows[item.index]!);
  const paddingTop = virtualRows[0]?.start ?? 0;
  const paddingBottom =
    virtualRowHeight === undefined
      ? 0
      : virtualizer.getTotalSize() - (virtualRows.at(-1)?.end ?? 0);

  /** 依次切换：首选方向 → 相反方向 → 不排序。 */
  const toggleSort = ({ key, firstSort = "asc" }: DataColumn<T>) =>
    setSort((current) => {
      if (current?.key !== key) return { key, direction: firstSort };
      if (current.direction !== firstSort) return null;
      return { key, direction: firstSort === "asc" ? "desc" : "asc" };
    });

  const renderTitle = (column: DataColumn<T>) => {
    if (!column.compare) return column.title;
    const direction = sort?.key === column.key ? sort.direction : null;
    const Icon =
      direction === "asc"
        ? ArrowUp
        : direction === "desc"
          ? ArrowDown
          : ChevronsUpDown;
    return (
      <button
        type="button"
        className={cn(
          "inline-flex max-w-full items-center gap-1 rounded-sm bg-transparent p-0 font-[inherit] text-inherit hover:text-foreground ui-focus",
          direction && "text-foreground"
        )}
        onClick={() => toggleSort(column)}
      >
        <span className="truncate">{column.title}</span>
        <Icon
          className={cn("h-3 w-3 shrink-0", !direction && "opacity-50")}
          aria-hidden="true"
        />
      </button>
    );
  };

  const headerRow = (
    <tr>
      {columns.map((column) => {
        const props = {
          scope: "col",
          "aria-sort":
            column.compare && sort?.key === column.key
              ? sort.direction === "asc"
                ? ("ascending" as const)
                : ("descending" as const)
              : undefined,
          className: cn(
            HEADER_CELL,
            alignClass(column.align),
            column.pinned && "right-0 z-[2]"
          ),
        };
        return customization ? (
          <SortableResizableTableHeaderCell
            key={column.key}
            {...props}
            columnKey={column.key}
            sortable
            width={column.width}
            onResize={customization.handleColumnResize(column.key)}
            onAutoFit={() =>
              customization.handleColumnResize(column.key)(
                customization.getAutoFitWidth(column.key)
              )
            }
          >
            {renderTitle(column)}
          </SortableResizableTableHeaderCell>
        ) : (
          <th key={column.key} {...props}>
            {renderTitle(column)}
          </th>
        );
      })}
    </tr>
  );

  const spacer = (height: number) =>
    height > 0 ? (
      <tr aria-hidden="true">
        <td className="border-0 p-0" style={{ height }} colSpan={columns.length} />
      </tr>
    ) : null;

  const table = (
    <table
      aria-label={label}
      aria-rowcount={sortedRows.length + 1}
      className="w-full table-fixed border-separate border-spacing-0"
      style={{
        minWidth: columns.reduce(
          (sum, column) => sum + (column.width ?? FLEXIBLE_COLUMN_WIDTH),
          0
        ),
      }}
    >
      <colgroup>
        {columns.map((column) => (
          <col key={column.key} style={{ width: column.width }} />
        ))}
      </colgroup>
      <thead>
        {customization ? (
          <SortableContext
            items={columns.map((column) => column.key)}
            strategy={horizontalListSortingStrategy}
          >
            {headerRow}
          </SortableContext>
        ) : (
          headerRow
        )}
      </thead>
      <tbody>
        {spacer(paddingTop)}
        {visibleRows.map((row) => {
          const { className: rowClassName, style, ...rest } = rowProps?.(row) ?? {};
          const key = rowKey(row);
          const trProps = {
            ...rest,
            className: cn(
              "group bg-surface hover:bg-surface-subtle",
              rowClassName
            ),
            style: { ...style, height: virtualRowHeight },
          };
          const cells = columns.map((column) => {
            const content = column.render(row);
            return (
              <td
                key={column.key}
                className={cn(
                  BODY_CELL,
                  alignClass(column.align),
                  virtualRowHeight !== undefined && "py-0",
                  column.ellipsis && "truncate",
                  column.pinned &&
                    "sticky right-0 bg-surface group-hover:bg-surface-subtle"
                )}
                title={
                  column.ellipsis && typeof content === "string"
                    ? content
                    : undefined
                }
              >
                {content}
              </td>
            );
          });
          return Row ? (
            <Row key={key} rowKey={key} {...trProps}>
              {cells}
            </Row>
          ) : (
            <tr key={key} {...trProps}>
              {cells}
            </tr>
          );
        })}
        {spacer(paddingBottom)}
      </tbody>
    </table>
  );

  return (
    <div
      className={cn("relative flex min-h-0 flex-1 flex-col", className)}
      aria-busy={loading}
    >
      <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto">
        {customization ? (
          <DndContext
            sensors={customization.dnd.sensors}
            collisionDetection={closestCenter}
            onDragEnd={customization.dnd.onDragEnd}
          >
            {table}
          </DndContext>
        ) : (
          table
        )}
        {rows.length === 0 && !loading ? (
          <div className="sticky left-0 px-4 py-10 text-center text-xs text-muted-foreground">
            {emptyText}
          </div>
        ) : null}
      </div>
      {loading ? (
        <div className="pointer-events-none absolute inset-x-0 top-9 flex justify-center pt-6 text-primary">
          <SpinnerIcon size={20} />
        </div>
      ) : null}
    </div>
  );
}
