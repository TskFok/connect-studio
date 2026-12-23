import { useCallback } from "react";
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
  const handlePageChange = useCallback(
    (
      newPage: number,
      _pageSize: number,
      direction?: "next" | "previous"
    ) => {
      if (dataLoading || newPage === page) return;
      restoredFromCacheRef.current = false;
      if (direction) setPage(newPage, direction);
      else setPage(newPage);
    },
    [page, dataLoading, setPage, restoredFromCacheRef]
  );

  const handlePageSizeChange = useCallback(
    (value: number) => {
      if (Number.isNaN(value)) return;
      const n = Math.min(TABLE_PAGE_SIZE_MAX, Math.max(1, Math.floor(value)));
      if (n === pageSize) return;
      restoredFromCacheRef.current = false;
      setPageSize(n);
    },
    [pageSize, setPageSize, restoredFromCacheRef]
  );

  return {
    handlePageChange,
    handlePageSizeChange,
  };
}
