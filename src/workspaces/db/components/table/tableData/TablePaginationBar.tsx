import {
  cloneElement,
  isValidElement,
  type ReactElement,
  type MouseEvent as ReactMouseEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { Space, Typography, InputNumber, Pagination } from "antd";
import { TABLE_PAGE_SIZE_MAX } from "./constants";

const { Text } = Typography;

/** 底部分页条：总数过期提示、自定义每页行数与页码切换。 */
export function TablePaginationBar({
  page,
  pageSize,
  total,
  dataLoading,
  totalCountLoading,
  totalCountStale,
  onCustomPageSizeChange,
  onCaptureDirection,
  onPageChange,
}: {
  page: number;
  pageSize: number;
  total: number;
  dataLoading: boolean;
  totalCountLoading: boolean;
  totalCountStale: boolean;
  onCustomPageSizeChange: (value: number | null) => void;
  onCaptureDirection: (
    event: ReactMouseEvent<HTMLDivElement> | ReactKeyboardEvent<HTMLDivElement>
  ) => void;
  onPageChange: (page: number, pageSize?: number) => void;
}) {
  return (
    <div
      style={{
        display: "flex",
        justifyContent: "space-between",
        alignItems: "center",
        flexWrap: "wrap",
        gap: 12,
        paddingTop: 8,
      }}
    >
      <div style={{ flex: 1, minWidth: 0 }}>
        {totalCountStale && !totalCountLoading && (
          <Text type="warning" style={{ fontSize: 12 }}>
            总数可能已变化，点击刷新分页更新
          </Text>
        )}
      </div>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 12,
        }}
      >
        <Space size={4} align="center">
          <Text type="secondary" style={{ fontSize: 12 }}>
            每页
          </Text>
          <InputNumber
            min={1}
            max={TABLE_PAGE_SIZE_MAX}
            precision={0}
            size="small"
            value={pageSize}
            aria-label="每页行数"
            style={{ width: 88 }}
            onChange={onCustomPageSizeChange}
          />
          <Text type="secondary" style={{ fontSize: 12 }}>
            条
          </Text>
        </Space>
        <div
          onClickCapture={onCaptureDirection}
          onKeyDownCapture={onCaptureDirection}
        >
          <Pagination
            size="small"
            current={page}
            pageSize={pageSize}
            total={total}
            disabled={dataLoading}
            itemRender={(_page, type, originalElement) => {
              if (
                (type === "prev" || type === "next") &&
                isValidElement(originalElement)
              ) {
                return cloneElement(
                  originalElement as ReactElement<{
                    "data-table-page-direction"?: string;
                  }>,
                  {
                    "data-table-page-direction":
                      type === "prev" ? "previous" : "next",
                  }
                );
              }
              return originalElement;
            }}
            showQuickJumper
            showSizeChanger={false}
            showTotal={() =>
              totalCountLoading
                ? "正在统计行数…"
                : `共 ${total.toLocaleString()} 行`
            }
            onChange={onPageChange}
          />
        </div>
      </div>
    </div>
  );
}
