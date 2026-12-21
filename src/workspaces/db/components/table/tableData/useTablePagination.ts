import {
  useCallback,
  useRef,
  type MouseEvent as ReactMouseEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import type { MutableRefObject } from "react";
import type {
  TableDataState as TableDataStoreState,
} from "../../../stores/tableDataStore";
import { TABLE_PAGE_SIZE_MAX } from "./constants";

/** 底部分页条：页码切换（区分上一页/下一页按钮与跳页）与自定义每页行数。 */
export function useTablePagination({
  page,
  pageSize,
  dataLoading,
  setPage,
  setPageSize,
  restoredFromCacheRef,
}: {
  page: number;
  pageSize: number;
  dataLoading: boolean;
  setPage: TableDataStoreState["setPage"];
  setPageSize: TableDataStoreState["setPageSize"];
  restoredFromCacheRef: MutableRefObject<boolean>;
}) {
  // 底部分页条（页码由 Pagination 控制，每页行数由 InputNumber 自定义）
  const paginationDirectionRef = useRef<"next" | "previous" | undefined>(undefined);
  // Pagination 的 onChange 不区分按钮与跳页。在捕获阶段记录按钮意图，
  // 同时支持按钮内部点击和聚焦分页项后的 Enter 键。
  const capturePaginationDirection = useCallback(
    (
      event:
        | ReactMouseEvent<HTMLDivElement>
        | ReactKeyboardEvent<HTMLDivElement>
    ) => {
      const target = event.target;
      const marker =
        target instanceof Element
          ? (target.closest("[data-table-page-direction]") ??
            target.closest("li")?.querySelector("[data-table-page-direction]"))
          : null;
      const direction = marker?.getAttribute("data-table-page-direction");
      paginationDirectionRef.current =
        direction === "next" || direction === "previous"
          ? direction
          : undefined;
    },
    []
  );
  const handlePaginationBarChange = useCallback(
    (newPage: number, newPageSize?: number) => {
      const direction = paginationDirectionRef.current;
      paginationDirectionRef.current = undefined;
      if (dataLoading) return;
      restoredFromCacheRef.current = false;
      if (newPageSize !== undefined && newPageSize !== pageSize) {
        setPageSize(newPageSize);
      }
      if (newPage !== page) {
        if (
          direction &&
          (newPageSize === undefined || newPageSize === pageSize)
        ) {
          setPage(newPage, direction);
        } else {
          setPage(newPage);
        }
      }
    },
    [page, pageSize, dataLoading, setPage, setPageSize, restoredFromCacheRef]
  );

  const handleCustomPageSizeChange = useCallback(
    (value: number | null) => {
      if (value == null || Number.isNaN(value)) return;
      const n = Math.min(TABLE_PAGE_SIZE_MAX, Math.max(1, Math.floor(value)));
      if (n === pageSize) return;
      restoredFromCacheRef.current = false;
      setPageSize(n);
    },
    [pageSize, setPageSize, restoredFromCacheRef]
  );

  return {
    capturePaginationDirection,
    handlePaginationBarChange,
    handleCustomPageSizeChange,
  };
}
