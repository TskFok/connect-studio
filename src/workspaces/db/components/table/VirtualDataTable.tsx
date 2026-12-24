import { useVirtualizer } from "@tanstack/react-virtual";
import { Checkbox } from "@/components/ui/checkbox";
import { BusyOverlay } from "../common/BusyOverlay";
import type { TableRowSource } from "./tableRowSource";
import {
  memo,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

/** 行选择列默认宽度 */
const DEFAULT_ROW_SELECTION_WIDTH = 48;
const MIN_COL_WIDTH = 60;
const MAX_COL_WIDTH = 800;

/** 默认行高 */
const DEFAULT_ROW_HEIGHT = 32;
const HEADER_HEIGHT = 39;

export interface VirtualDataTableRowSelection {
  selectedRowKeys: string[];
  onChange: (keys: string[]) => void;
  columnWidth?: number;
}

export interface VirtualDataTableColumn {
  key: string;
  title: ReactNode;
  width?: number;
  ellipsis?: boolean;
  onHeaderCell?: () => { onResize?: (width: number) => void };
  renderCell: (rowIndex: number) => ReactNode;
}

export interface VirtualDataTableProps {
  columns: VirtualDataTableColumn[];
  rowSource: TableRowSource;
  loading?: boolean;
  /** 表格主体（不含表头）的可用高度 */
  height: number;
  /** 行高，默认 32 */
  rowHeight?: number;
  /** 列默认宽度（当列未指定 width 时使用） */
  defaultColWidth?: number;
  /** 行选择配置；为 undefined 表示不展示行选择列（如只读连接） */
  rowSelection?: VirtualDataTableRowSelection;
  /** 行内容为空时的占位 */
  emptyText?: ReactNode;
  /** 外部渲染依赖变化时用于穿透 React.memo 的内部修订值 */
  renderRevision?: unknown;
  /** 自定义行 className（与当前实现的 row 样式覆盖） */
  rowClassName?: (index: number) => string;
  /** 用于附加额外属性，比如 data-testid */
  testId?: string;
  /** 本次挂载要恢复的滚动位置 */
  initialScrollPosition?: { top: number; left: number };
  /** 目标表的数据就绪后再恢复，避免被上一表或加载中的内容截断 */
  scrollRestoreReady?: boolean;
  onScrollPositionChange?: (position: { top: number; left: number }) => void;
}

interface ResolvedColumn {
  key: string;
  width: number;
  title: ReactNode;
  /** 列宽调节回调（来自 onHeaderCell({...,onResize}) 或显式 props） */
  onResize?: (newWidth: number) => void;
  /** 单元格渲染函数 */
  render: (rowIndex: number) => ReactNode;
  /** 是否启用文本省略（默认 true，避免内容撑开 cell 高度） */
  ellipsis: boolean;
  /** 是否为内部行选择列；不参与列宽调节也不可隐藏 */
  isSelection?: boolean;
}

/** 统一解析按索引渲染的列定义 */
function resolveColumn(
  col: VirtualDataTableColumn,
  defaultColWidth: number
): ResolvedColumn {
  const key = col.key;
  const width = typeof col.width === "number" ? col.width : defaultColWidth;
  let onResize: ((newWidth: number) => void) | undefined;
  if (typeof col.onHeaderCell === "function") {
    try {
      const props = col.onHeaderCell() as
        | { onResize?: (w: number) => void }
        | undefined;
      onResize = props?.onResize;
    } catch {
      onResize = undefined;
    }
  }
  return {
    key,
    width,
    title: col.title,
    onResize,
    render: col.renderCell,
    ellipsis: col.ellipsis !== false,
  };
}

/** 列宽调节手柄：原生 mousedown 监听以兼容 macOS Tauri */
function ColumnResizer({
  columnKey,
  width,
  onResize,
  onPreview,
}: {
  columnKey: string;
  width: number;
  onResize: (newWidth: number) => void;
  onPreview: (columnKey: string, width: number | null) => void;
}) {
  const handleRef = useRef<HTMLDivElement>(null);
  const latestRef = useRef({ width, onResize });

  useLayoutEffect(() => {
    latestRef.current = { width, onResize };
  }, [width, onResize]);

  useLayoutEffect(() => {
    const el = handleRef.current;
    if (!el) return;
    let cancelDrag: (() => void) | undefined;

    const onMouseDown = (e: MouseEvent) => {
      if (e.button !== 0 || cancelDrag) return;
      e.preventDefault();
      e.stopPropagation();
      // 拖动开始时固定提交目标；父级重渲染只更新下一次拖动的配置。
      const { width: startWidth, onResize: commitWidth } = latestRef.current;
      const startX = e.clientX;
      let nextWidth = startWidth;
      let frame: number | null = null;
      const previousCursor = document.body.style.cursor;
      const previousUserSelect = document.body.style.userSelect;

      const onMouseMove = (moveEvent: MouseEvent) => {
        const delta = moveEvent.clientX - startX;
        const newWidth = Math.round(
          Math.max(MIN_COL_WIDTH, Math.min(MAX_COL_WIDTH, startWidth + delta))
        );
        if (newWidth === nextWidth) return;
        nextWidth = newWidth;
        if (frame === null) {
          frame = requestAnimationFrame(() => {
            frame = null;
            onPreview(columnKey, nextWidth);
          });
        }
      };

      const cleanup = () => {
        if (frame !== null) cancelAnimationFrame(frame);
        frame = null;
        document.removeEventListener("mousemove", onMouseMove, true);
        document.removeEventListener("mouseup", onMouseUp, true);
        document.body.style.cursor = previousCursor;
        document.body.style.userSelect = previousUserSelect;
        cancelDrag = undefined;
        onPreview(columnKey, null);
      };

      const onMouseUp = () => {
        cleanup();
        // 使用最后一次事件的宽度，不依赖尚未执行的 rAF / React 渲染。
        if (nextWidth !== startWidth) commitWidth(nextWidth);
      };

      cancelDrag = cleanup;
      document.addEventListener("mousemove", onMouseMove, true);
      document.addEventListener("mouseup", onMouseUp, true);
      document.body.style.cursor = "col-resize";
      document.body.style.userSelect = "none";
    };

    el.addEventListener("mousedown", onMouseDown, true);
    return () => {
      el.removeEventListener("mousedown", onMouseDown, true);
      cancelDrag?.();
    };
  }, [columnKey, onPreview]);

  return (
    <div
      ref={handleRef}
      role="separator"
      aria-orientation="vertical"
      aria-label="拖动调节列宽"
      title="拖动调节列宽"
      className="virtual-data-table-resize-handle"
    />
  );
}

/**
 * 自研虚拟化表格：基于 @tanstack/react-virtual 同时虚拟化行与列。
 *
 * 设计要点：
 * - 单一横向滚动容器，header 与 body 共用，通过 sticky 让表头跟随纵向滚动。
 * - 行虚拟化：rowVirtualizer 监听容器纵向滚动。
 * - 列虚拟化：columnVirtualizer 监听容器横向滚动；header 与 body 共享同一个 virtualizer。
 * - 按行索引读取二维页快照，仅渲染可见行列。
 */
function VirtualDataTableInner({
  columns,
  rowSource,
  loading,
  height,
  rowHeight = DEFAULT_ROW_HEIGHT,
  defaultColWidth = 160,
  rowSelection,
  emptyText,
  rowClassName,
  testId,
  initialScrollPosition,
  scrollRestoreReady = true,
  onScrollPositionChange,
}: VirtualDataTableProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const initialScrollPositionRef = useRef(initialScrollPosition);
  const scrollRestoredRef = useRef(false);
  /** Shift 范围选择的锚点：最近一次单独勾选/取消的行键（不用索引，避免排序或翻页后指向其他行） */
  const selectionAnchorKeyRef = useRef<string | null>(null);
  const [resizePreview, setResizePreview] = useState<{
    columnKey: string;
    width: number;
  } | null>(null);
  const handleResizePreview = useCallback(
    (columnKey: string, width: number | null) => {
      setResizePreview((current) => {
        if (width === null)
          return current?.columnKey === columnKey ? null : current;
        if (current?.columnKey === columnKey && current.width === width)
          return current;
        return { columnKey, width };
      });
    },
    []
  );

  // 解析列；行选择列作为虚拟列固定在最左，参与虚拟化但其宽度由 rowSelection 决定
  const baseColumns: ResolvedColumn[] = useMemo(() => {
    const userCols = columns.map((c) => resolveColumn(c, defaultColWidth));
    if (!rowSelection) return userCols;
    const selectionWidth =
      rowSelection.columnWidth ?? DEFAULT_ROW_SELECTION_WIDTH;
    return [
      {
        key: "__row_selection",
        width: selectionWidth,
        title: null,
        render: () => null,
        ellipsis: false,
        isSelection: true,
      },
      ...userCols,
    ];
  }, [columns, defaultColWidth, rowSelection]);

  // 拖动预览仅作用于本表，避免每帧触发持久化和父级列定义重建。
  const resolvedColumns = useMemo(
    () =>
      resizePreview
        ? baseColumns.map((column) =>
            column.key === resizePreview.columnKey
              ? { ...column, width: resizePreview.width }
              : column
          )
        : baseColumns,
    [baseColumns, resizePreview]
  );

  const totalWidth = useMemo(
    () => resolvedColumns.reduce((s, c) => s + c.width, 0),
    [resolvedColumns]
  );

  // 行虚拟化
  const rowVirtualizer = useVirtualizer({
    count: rowSource.rowCount,
    getScrollElement: () => containerRef.current,
    estimateSize: () => rowHeight,
    overscan: 6,
    initialOffset: initialScrollPositionRef.current?.top ?? 0,
  });

  // 列虚拟化
  const columnVirtualizer = useVirtualizer({
    count: resolvedColumns.length,
    horizontal: true,
    getScrollElement: () => containerRef.current,
    estimateSize: (index) => resolvedColumns[index]?.width ?? defaultColWidth,
    overscan: 4,
    initialOffset: initialScrollPositionRef.current?.left ?? 0,
  });

  // 列宽变化时重新测量列虚拟化的尺寸（否则旧 estimateSize 缓存依然生效）
  useLayoutEffect(() => {
    columnVirtualizer.measure();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [resolvedColumns]);

  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container || !scrollRestoreReady || scrollRestoredRef.current) return;

    const position = initialScrollPositionRef.current;
    if (position) {
      // 虚拟器初始化早于父组件恢复表缓存；数据就绪后重新设置实际 DOM 偏移。
      container.scrollTop = position.top;
      container.scrollLeft = position.left;
    }
    scrollRestoredRef.current = true;
    if (position) {
      // 偏移被浏览器夹到原值时不会触发原生事件，需同步两个虚拟器的实际偏移。
      container.dispatchEvent(new Event("scroll"));
    }
  }, [scrollRestoreReady]);

  // 选中态：将 selectedRowKeys 转 Set 以便快速查询
  const selectedKeySet = useMemo(
    () => new Set(rowSelection?.selectedRowKeys ?? []),
    [rowSelection?.selectedRowKeys]
  );

  const visibleColumns = columnVirtualizer.getVirtualItems();
  const visibleRows = rowVirtualizer.getVirtualItems();

  const rowSelectionEnabled = rowSelection != null;
  // 空选择不扫描整页；滚动不会重算全选状态。
  const selectionState = useMemo(() => {
    if (
      !rowSelectionEnabled ||
      selectedKeySet.size === 0 ||
      rowSource.rowCount === 0
    ) {
      return { allSelected: false, indeterminate: false };
    }
    let selectedCount = 0;
    for (let index = 0; index < rowSource.rowCount; index++) {
      if (selectedKeySet.has(rowSource.getRowKey(index))) selectedCount++;
    }
    return {
      allSelected: selectedCount === rowSource.rowCount,
      indeterminate: selectedCount > 0 && selectedCount < rowSource.rowCount,
    };
  }, [rowSource, selectedKeySet, rowSelectionEnabled]);
  const { allSelected, indeterminate } = selectionState;

  const handleToggleAll = useCallback(
    (checked: boolean) => {
      if (!rowSelection) return;
      selectionAnchorKeyRef.current = null;
      rowSelection.onChange(
        checked
          ? Array.from({ length: rowSource.rowCount }, (_, index) =>
              rowSource.getRowKey(index)
            )
          : []
      );
    },
    [rowSelection, rowSource]
  );

  const handleToggleRow = useCallback(
    (targetIndex: number, extendRange: boolean) => {
      if (!rowSelection) return;
      const targetKey = rowSource.getRowKey(targetIndex);
      const next = new Set(rowSelection.selectedRowKeys);
      const checked = !next.has(targetKey);

      // 锚点已不在当前页时退化为单行切换。
      let anchorIndex = targetIndex;
      if (extendRange && selectionAnchorKeyRef.current !== null) {
        for (let index = 0; index < rowSource.rowCount; index++) {
          if (rowSource.getRowKey(index) === selectionAnchorKeyRef.current) {
            anchorIndex = index;
            break;
          }
        }
      }

      // 整段统一为目标行切换后的状态，因此也可用 Shift 批量取消。
      const start = Math.min(anchorIndex, targetIndex);
      const end = Math.max(anchorIndex, targetIndex);
      for (let index = start; index <= end; index++) {
        const key = rowSource.getRowKey(index);
        if (checked) next.add(key);
        else next.delete(key);
      }
      selectionAnchorKeyRef.current = targetKey;
      rowSelection.onChange(Array.from(next));
    },
    [rowSelection, rowSource]
  );

  const isEmpty = !loading && rowSource.rowCount === 0;

  return (
    <BusyOverlay busy={!!loading}>
      <div
        ref={containerRef}
        data-testid={testId}
        className="virtual-data-table-container"
        onScroll={(event) => {
          if (!scrollRestoreReady || !scrollRestoredRef.current) return;
          onScrollPositionChange?.({
            top: event.currentTarget.scrollTop,
            left: event.currentTarget.scrollLeft,
          });
        }}
        style={{ height }}
      >
        {/* 内容包裹层：宽度=所有列总和，高度=表头 + 所有行 */}
        <div
          style={{
            position: "relative",
            width: totalWidth,
            height: HEADER_HEIGHT + rowVirtualizer.getTotalSize(),
          }}
        >
          {/* 表头：sticky 跟随纵向滚动 */}
          <div
            className="virtual-data-table-header"
            style={{ width: totalWidth, height: HEADER_HEIGHT }}
          >
            {visibleColumns.map((vCol) => {
              const col = resolvedColumns[vCol.index];
              if (!col) return null;
              const headerInner =
                col.isSelection && rowSelection ? (
                  <Checkbox
                    checked={allSelected}
                    indeterminate={indeterminate}
                    onChange={(e) => handleToggleAll(e.target.checked)}
                    aria-label="全选当前页"
                  />
                ) : (
                  col.title
                );
              return (
                <div
                  key={vCol.key}
                  className="virtual-data-table-header-cell"
                  style={{ left: vCol.start, width: col.width }}
                >
                  <div className="virtual-data-table-header-content">
                    {headerInner}
                  </div>
                  {col.onResize && !col.isSelection ? (
                    <ColumnResizer
                      columnKey={col.key}
                      width={col.width}
                      onResize={col.onResize}
                      onPreview={handleResizePreview}
                    />
                  ) : null}
                </div>
              );
            })}
          </div>

          {/* 表体：所有可见行 × 可见列 */}
          {!isEmpty &&
            visibleRows.map((vRow) => {
              if (vRow.index >= rowSource.rowCount) return null;
              const key = rowSource.getRowKey(vRow.index);
              const selected = selectedKeySet.has(key);
              const isOdd = vRow.index % 2 === 1;
              const rowExtraClass = rowClassName?.(vRow.index) ?? "";
              const rowClass = [
                "virtual-data-table-row",
                isOdd
                  ? "virtual-data-table-row--odd"
                  : "virtual-data-table-row--even",
                selected ? "virtual-data-table-row--selected" : "",
                rowExtraClass,
              ]
                .filter(Boolean)
                .join(" ");
              return (
                <div
                  key={key}
                  data-row-key={key}
                  className={rowClass}
                  style={{
                    top: HEADER_HEIGHT + vRow.start,
                    width: totalWidth,
                    height: vRow.size,
                  }}
                >
                  {visibleColumns.map((vCol) => {
                    const col = resolvedColumns[vCol.index];
                    if (!col) return null;
                    return (
                      <div
                        key={vCol.key}
                        className={
                          col.ellipsis
                            ? "virtual-data-table-cell"
                            : "virtual-data-table-cell virtual-data-table-cell--wrap"
                        }
                        style={{ left: vCol.start, width: col.width }}
                      >
                        {col.isSelection && rowSelection ? (
                          <Checkbox
                            checked={selected}
                            // React 的复选框 change 由原生 click 触发，可直接读取修饰键。
                            onChange={(e) =>
                              handleToggleRow(
                                vRow.index,
                                (e.nativeEvent as MouseEvent).shiftKey
                              )
                            }
                            title="按住 Shift 单击可批量选择或取消一段连续的行"
                            aria-label={`选择行 ${key}`}
                          />
                        ) : (
                          <div className="virtual-data-table-cell-content">
                            {col.render(vRow.index)}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              );
            })}

          {/* 空数据占位 */}
          {isEmpty && (
            <div
              className="virtual-data-table-empty"
              style={{
                top: HEADER_HEIGHT,
                height: Math.max(120, height - HEADER_HEIGHT - 8),
              }}
            >
              {emptyText ?? "暂无数据"}
            </div>
          )}
        </div>
      </div>
    </BusyOverlay>
  );
}

export const VirtualDataTable = memo(VirtualDataTableInner);
