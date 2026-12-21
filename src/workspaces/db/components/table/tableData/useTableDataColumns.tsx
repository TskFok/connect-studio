import { useCallback, useRef, useMemo } from "react";
import { Button, Tooltip } from "antd";
import { CopyOutlined } from "../../common/icons";
import { type PendingChange } from "../../../stores/tableDataStore";
import { isDeferredField } from "../deferredFields";
import { copyTextWithBreadcrumb } from "../../../utils/crashBreadcrumbs";
import { isStringColumnType } from "../../../utils/whereFilterUtils";
import { type VirtualDataTableColumn } from "../VirtualDataTable";
import { buildPendingChangeKey } from "../tableDataRowKeys";
import {
  visualizeInvisibleChars,
  filterVisibleColumns,
} from "../tableDataUtils";
import { MemoEditableCell } from "../EditableCell";
import { getTemporalKind } from "../../../utils/temporalValue";
import { TAB_NAVIGATE_EDIT } from "../tableDataEditEvents";
import { buildColumnHeaderTooltipLines } from "../tableDataColumnHints";
import type { ColumnInfo, DatabaseType } from "../../../types";
import type { MessageInstance } from "antd/es/message/interface";
import type { MutableRefObject } from "react";
import type { TableRowSource } from "../tableRowSource";
import type {
  TableDataState as TableDataStoreState,
  TableSortField as SortField,
} from "../../../stores/tableDataStore";
import { DEFAULT_COL_WIDTH } from "./constants";
import { SortIndicator } from "./SortIndicator";
import type { LoadCompleteRowsForPage } from "./useCompleteRowsLoader";

/**
 * 数据表格的列定义：表头（主键标记、复制字段名、排序指示器）与可编辑单元格。
 * 不依赖 pendingChanges 本身，而是通过 ref 读取最新值，避免每次编辑都重建全部列。
 */
export function useTableDataColumns({
  columns,
  rowSource,
  columnWidths,
  columnMetadataByName,
  columnTypesByName,
  hiddenColumns,
  visibleColNames,
  primaryKeyColumns,
  sortFields,
  toggleSortColumn,
  handleResize,
  handleCellEdit,
  loadCompleteRowsForPage,
  pinResult,
  rowOperationsAllowed,
  noPrimaryKeyDisabledReason,
  showInvisibleChars,
  currentDatabaseType,
  rowSelectionScopeKey,
  restoredFromCacheRef,
  pendingChangesRef,
  messageApi,
}: {
  columns: string[];
  rowSource: TableRowSource;
  columnWidths: Record<string, number>;
  columnMetadataByName: Map<string, ColumnInfo>;
  columnTypesByName: Record<string, string>;
  hiddenColumns: Set<string>;
  visibleColNames: string[];
  primaryKeyColumns: string[];
  sortFields: SortField[];
  toggleSortColumn: TableDataStoreState["toggleSortColumn"];
  handleResize: (colName: string) => (newWidth: number) => void;
  handleCellEdit: (
    rowKey: number,
    colName: string,
    oldValue: unknown,
    newValue: unknown,
    primaryKeys: Record<string, unknown>
  ) => void;
  loadCompleteRowsForPage: LoadCompleteRowsForPage;
  pinResult: () => () => void;
  rowOperationsAllowed: boolean;
  noPrimaryKeyDisabledReason: string;
  showInvisibleChars: boolean;
  currentDatabaseType: DatabaseType;
  rowSelectionScopeKey: string;
  restoredFromCacheRef: MutableRefObject<boolean>;
  pendingChangesRef: MutableRefObject<Map<string, PendingChange>>;
  messageApi: MessageInstance;
}) {
  const messageApiRef = useRef(messageApi);
  messageApiRef.current = messageApi;

  // Tab 导航：根据当前 cellKey 和方向计算下一格并派发自定义事件
  const handleTabNavigate = useCallback(
    (cellKey: string, direction: "next" | "prev") => {
      const firstColon = cellKey.indexOf(":");
      if (firstColon < 0) return;
      const rowKey = cellKey.slice(0, firstColon);
      const colName = cellKey.slice(firstColon + 1);
      const idx = visibleColNames.indexOf(colName);
      if (idx < 0) return;
      const nextIdx = direction === "next" ? idx + 1 : idx - 1;
      if (nextIdx < 0 || nextIdx >= visibleColNames.length) return;
      const nextColName = visibleColNames[nextIdx];
      const nextCellKey = `${rowKey}:${nextColName}`;
      document.dispatchEvent(
        new CustomEvent(TAB_NAVIGATE_EDIT, { detail: nextCellKey })
      );
    },
    [visibleColNames]
  );

  const handleCopyColumnName = useCallback(
    async (name: string) => {
      try {
        await copyTextWithBreadcrumb(name, "table-data-column-header", {
          column: name,
        });
        messageApi.success("已复制字段名");
      } catch {
        messageApi.error("复制失败");
      }
    },
    [messageApi]
  );

  const allTableColumns = useMemo<VirtualDataTableColumn[]>(
    () =>
      columns.map((colName) => {
        const colWidth = columnWidths[colName] ?? DEFAULT_COL_WIDTH;
        const columnMeta = columnMetadataByName.get(colName);
        const columnTooltipLines = buildColumnHeaderTooltipLines(
          columnMeta?.column_type,
          columnMeta?.comment
        );
        const columnTooltipTitle = columnTooltipLines.length ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            {columnTooltipLines.map((line) => (
              <div key={line}>{line}</div>
            ))}
          </div>
        ) : undefined;
        const sortIdx = sortFields.findIndex((f) => f.column === colName);
        const sortEntry = sortIdx >= 0 ? sortFields[sortIdx]! : undefined;
        const isSortActive = !!sortEntry;
        const sortPriority =
          sortFields.length > 1 && sortIdx >= 0 ? sortIdx + 1 : undefined;
        const colDef: VirtualDataTableColumn = {
          title: (
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                minWidth: 0,
              }}
            >
              <Tooltip title={columnTooltipTitle}>
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    minWidth: 0,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                  }}
                >
                  {primaryKeyColumns.includes(colName) && (
                    <span
                      style={{ color: "#faad14", fontSize: 10, flexShrink: 0 }}
                    >
                      PK
                    </span>
                  )}
                  <span
                    style={{
                      fontSize: 12,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {colName}
                  </span>
                </span>
              </Tooltip>
              <Tooltip title="复制字段名">
                <Button
                  type="text"
                  size="small"
                  icon={<CopyOutlined style={{ fontSize: 11 }} />}
                  aria-label={`复制字段名 ${colName}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    void handleCopyColumnName(colName);
                  }}
                  style={{
                    flexShrink: 0,
                    paddingInline: 2,
                    height: 22,
                    minWidth: 22,
                  }}
                />
              </Tooltip>
              <SortIndicator
                active={isSortActive}
                direction={sortEntry?.order}
                priority={sortPriority}
                ariaLabel={`${colName} 字段排序`}
                title={
                  sortFields.length > 1
                    ? "单击：主排序；Shift 或 ⌘+单击：对该列次要排序（或切换/移除）。可在工具栏调整优先级。"
                    : "单击：按该列排序；Shift 或 ⌘+单击：追加次要排序键。可在工具栏调整优先级。"
                }
                onClick={(e) => {
                  restoredFromCacheRef.current = false;
                  toggleSortColumn(colName, e.shiftKey || e.metaKey);
                }}
              />
            </span>
          ),
          key: colName,
          ellipsis: true,
          width: colWidth,
          onHeaderCell: () => ({
            width: colWidth,
            onResize: handleResize(colName),
          }),
          renderCell: (rowKey) => {
            const cellValue = rowSource.getCell(rowKey, colName);
            const pks = rowSource.getPrimaryKeys(rowKey);
            const pendingKey =
              Object.keys(pks).length > 0
                ? buildPendingChangeKey(pks, colName)
                : "";
            const pending = pendingKey
              ? pendingChangesRef.current.get(pendingKey)
              : undefined;
            const displayValue = pending ? pending.newValue : cellValue;
            const displayPreview =
              currentDatabaseType === "mysql" && isDeferredField(displayValue)
                ? displayValue.preview
                : displayValue;
            const renderedText =
              showInvisibleChars && typeof displayPreview === "string"
                ? visualizeInvisibleChars(displayPreview)
                : undefined;

            return (
              <MemoEditableCell
                key={`${rowSelectionScopeKey}:${pendingKey || `${rowKey}:${colName}`}`}
                value={cellValue}
                pendingValue={pending?.newValue}
                hasPending={!!pending}
                cellKey={`${rowKey}:${colName}`}
                fieldLabel={colName}
                readOnly={!rowOperationsAllowed}
                temporalKind={getTemporalKind(
                  columnTypesByName[colName] ?? "",
                  currentDatabaseType
                )}
                forceStringSemantics={isStringColumnType(
                  columnTypesByName[colName] ?? ""
                )}
                onTabNavigate={handleTabNavigate}
                displayText={renderedText}
                acquireEditLease={pinResult}
                loadFullValue={
                  currentDatabaseType === "mysql" && isDeferredField(cellValue)
                    ? async () => {
                        const result = await loadCompleteRowsForPage(
                          rowSource.materializeRows([rowKey], [colName]),
                          [colName]
                        );
                        return result.rows[0][colName];
                      }
                    : undefined
                }
                onEdit={(newValue, fullOriginalValue) => {
                  if (Object.keys(pks).length === 0) {
                    messageApiRef.current.warning(noPrimaryKeyDisabledReason);
                    return;
                  }

                  const originalValue = pending
                    ? pending.oldValue
                    : currentDatabaseType === "mysql" &&
                        isDeferredField(cellValue)
                      ? fullOriginalValue
                      : cellValue;
                  if (
                    currentDatabaseType === "mysql" &&
                    (isDeferredField(originalValue) ||
                      (isDeferredField(cellValue) &&
                        originalValue === undefined))
                  ) {
                    messageApiRef.current.error("完整值尚未加载，无法保存修改");
                    return;
                  }
                  handleCellEdit(rowKey, colName, originalValue, newValue, pks);
                }}
              />
            );
          },
        };
        return colDef;
      }),
    [
      columns,
      rowSource,
      columnWidths,
      columnMetadataByName,
      primaryKeyColumns,
      sortFields,
      handleResize,
      toggleSortColumn,
      handleTabNavigate,
      handleCopyColumnName,
      handleCellEdit,
      loadCompleteRowsForPage,
      pinResult,
      rowOperationsAllowed,
      noPrimaryKeyDisabledReason,
      showInvisibleChars,
      columnTypesByName,
      currentDatabaseType,
      rowSelectionScopeKey,
      pendingChangesRef,
      restoredFromCacheRef,
    ]
  );

  // 过滤隐藏列
  const tableColumns = useMemo(
    () => filterVisibleColumns(allTableColumns, hiddenColumns),
    [allTableColumns, hiddenColumns]
  );

  return tableColumns;
}
