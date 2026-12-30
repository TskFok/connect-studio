import { resultCacheController } from "../../utils/resultCacheBudget";
import {
  useEffect,
  useState,
  useCallback,
  useRef,
  useMemo,
  useLayoutEffect,
} from "react";
import {
  Braces,
  Calculator,
  Check,
  Clock,
  Code,
  FileOutput,
  FileSpreadsheet,
  Filter,
  Loader2,
  OctagonX,
  Plus,
  RotateCw,
  SquareTerminal,
  Trash2,
  Undo2,
} from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useShallow } from "zustand/react/shallow";
import { useTableDataStore } from "../../stores/tableDataStore";
import {
  useTableUiStore,
  type TableScrollPosition,
} from "../../stores/tableUiStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useConnectionStore } from "../../stores/connectionStore";
import { useClientReadOnly } from "../../hooks/useClientReadOnly";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";
import { type WhereFilterConfig } from "../../utils/whereFilterUtils";
import { IconButton } from "../common/IconButton";
import { VirtualDataTable } from "./VirtualDataTable";
import { createTableRowSource } from "./tableRowSource";
import { sameRowSelectionKeys } from "./tableDataRowKeys";
import { TABLE_HEIGHT_MIN } from "./tableDataUtils";
import { ColumnVisibilityPopover } from "./tableData/ColumnVisibilityPopover";
import { CountBadge } from "./tableData/CountBadge";
import { InsertRowModal } from "./tableData/InsertRowModal";
import { InsertStatementModal } from "./tableData/InsertStatementModal";
import { QuerySqlPreviewModal } from "./tableData/QuerySqlPreviewModal";
import { ReviewChangesModal } from "./tableData/ReviewChangesModal";
import { SortFieldsBar } from "./tableData/SortFieldsBar";
import { TableFilterModal } from "./tableData/TableFilterModal";
import { TablePaginationBar } from "./tableData/TablePaginationBar";
import { buildCurrentDataSql } from "./tableData/buildCurrentDataSql";
import { DEFAULT_COL_WIDTH } from "./tableData/constants";
import { useCompleteRowsLoader } from "./tableData/useCompleteRowsLoader";
import { useInsertStatementOutput } from "./tableData/useInsertStatementOutput";
import { usePendingEdits } from "./tableData/usePendingEdits";
import { useRowSelectionScope } from "./tableData/useRowSelectionScope";
import { useTableColumnSettings } from "./tableData/useTableColumnSettings";
import { useTableDataColumns } from "./tableData/useTableDataColumns";
import { useTableDataExport } from "./tableData/useTableDataExport";
import { useTableDataQuery } from "./tableData/useTableDataQuery";
import { useTableEditPermissions } from "./tableData/useTableEditPermissions";
import { useTablePagination } from "./tableData/useTablePagination";
import { useTableSlotHeight } from "./tableData/useTableSlotHeight";
import { toast } from "../../utils/toast";

// 主表的列宽调节由 VirtualDataTable 内部 ColumnResizer 实现，这里不再需要 ResizableTitle。
// 表格高度持久化、slot 测量稳定化等纯函数已抽离到 ./tableDataUtils。

export function TableData() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const clientReadOnly = useClientReadOnly();
  const {
    selectedDatabase,
    selectedTable,
    tableStructure,
    tableContentActiveTab,
  } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      tableStructure: s.tableStructure,
      tableContentActiveTab: s.tableContentActiveTab,
    }))
  );
  const {
    columns,
    rows,
    cacheKey,
    retention,
    total,
    page,
    pageSize,
    sortFields,
    whereClause,
    filterRows,
    dataLoading,
    canCancelLoad,
    totalCountLoading,
    totalCountStale,
    totalCountUnknown,
    dataError,
    executionTime,
    executedSql,
    activeTableKey,
    _filterTrigger,
  } = useTableDataStore(
    useShallow((s) => ({
      cacheKey: s.cacheKey,
      retention: s.retention,
      columns: s.columns,
      rows: s.rows,
      total: s.total,
      page: s.page,
      pageSize: s.pageSize,
      sortFields: s.sortFields,
      whereClause: s.whereClause,
      filterRows: s.filterRows,
      dataLoading: s.dataLoading,
      canCancelLoad: s.canCancelLoad,
      totalCountLoading: s.totalCountLoading,
      totalCountStale: s.totalCountStale,
      totalCountUnknown: s.totalCountUnknown,
      dataError: s.dataError,
      executionTime: s.executionTime,
      executedSql: s.executedSql,
      activeTableKey: s.activeTableKey,
      _filterTrigger: s._filterTrigger,
    }))
  );
  const {
    loadData,
    cancelLoad,
    refreshPagination,
    setPage,
    setPageSize,
    toggleSortColumn,
    setSort,
    removeSortField,
    shiftSortFieldPriority,
    setWhereClause,
    batchUpdateCells,
    insertRow,
    deleteRows,
    switchToTable,
  } = useTableDataStore(
    useShallow((s) => ({
      loadData: s.loadData,
      cancelLoad: s.cancelLoad,
      refreshPagination: s.refreshPagination,
      setPage: s.setPage,
      setPageSize: s.setPageSize,
      toggleSortColumn: s.toggleSortColumn,
      setSort: s.setSort,
      removeSortField: s.removeSortField,
      shiftSortFieldPriority: s.shiftSortFieldPriority,
      setWhereClause: s.setWhereClause,
      batchUpdateCells: s.batchUpdateCells,
      insertRow: s.insertRow,
      deleteRows: s.deleteRows,
      switchToTable: s.switchToTable,
    }))
  );
  const {
    pendingChangesCache,
    rowSelectionCache,
    setPendingChange,
    removePendingChange,
    clearPendingChanges,
    setRowSelection,
    clearRowSelection,
  } = useTableUiStore(
    useShallow((s) => ({
      pendingChangesCache: s.pendingChangesCache,
      rowSelectionCache: s.rowSelectionCache,
      setPendingChange: s.setPendingChange,
      removePendingChange: s.removePendingChange,
      clearPendingChanges: s.clearPendingChanges,
      setRowSelection: s.setRowSelection,
      clearRowSelection: s.clearRowSelection,
    }))
  );

  const [insertModalOpen, setInsertModalOpen] = useState(false);
  const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const connId = activeConnection?.connId ?? "";
  const stableConnId = activeConnection?.config.id ?? connId;
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";
  useLayoutEffect(() => {
    const store = useTableDataStore.getState();
    if (connId && database && table && tableContentActiveTab === "data") {
      store.setVisibleTable(`${connId}|${database}|${table}`);
      return () => store.setVisibleTable(null);
    }
  }, [connId, database, table, tableContentActiveTab]);
  const resultEvicted = retention === "evicted";
  const pinResult = useCallback(
    () => (cacheKey ? resultCacheController.pin(cacheKey) : () => {}),
    [cacheKey]
  );
  const {
    capabilities,
    currentDatabaseType,
    rowLocatorColumnsForEdits,
    insertAllowed,
    noPrimaryKeyDisabledReason,
    rowEditDisabledReason,
    insertDisabledReason,
    rowOperationsAllowed,
  } = useTableEditPermissions({
    databaseType: activeConnection?.config.database_type,
    tableStructure,
    clientReadOnly,
    resultEvicted,
  });
  const rowSelectionScopeKey =
    connId && database && table ? `${connId}|${database}|${table}` : "";
  // 只在切表时读取初始位置，不订阅滚动更新，避免每次滚动重渲染整个数据面板。
  const initialScrollPosition = useMemo(
    () =>
      useTableUiStore.getState().scrollPositionCache[rowSelectionScopeKey],
    [rowSelectionScopeKey]
  );
  const handleScrollPositionChange = useCallback(
    (position: TableScrollPosition) => {
      if (!connId || !database || !table) return;
      useTableUiStore
        .getState()
        .setScrollPosition(connId, database, table, position);
    },
    [connId, database, table]
  );
  const { selectedRowKeys, setSelectedRowKeysForCurrentScope, vdtRowSelection } =
    useRowSelectionScope({
      connId,
      database,
      table,
      rowSelectionScopeKey,
      rowSelectionCache,
      setRowSelection,
      clearRowSelection,
    });

  const {
    columnWidths,
    allColumnNames,
    hiddenColumns,
    selectColumns,
    visibleColNames,
    columnSearchText,
    setColumnSearchText,
    setStoreHiddenColumns,
    handleResize,
    toggleColumnVisibility,
  } = useTableColumnSettings({
    stableConnId,
    connId,
    database,
    table,
    columns,
    tableStructure,
    loadData,
  });

  const [showInvisibleChars, setShowInvisibleChars] = useState(false);

  const {
    tableSlotRef,
    tableContainerRef,
    userTableHeight,
    isResizing,
    effectiveTableHeight,
    handleResizeStart,
    handleResizeReset,
  } = useTableSlotHeight({ tableContentActiveTab, connId, database, table });

  // 获取主键列（memoized）
  const primaryKeyColumns = rowLocatorColumnsForEdits;
  const primaryKeyColumn = primaryKeyColumns[0] ?? "";

  /** 列名 → MySQL column_type（用于 varchar 等大整数字符串列不因 Number/JSON 丢精度） */
  const columnTypesByName = useMemo(
    () =>
      tableStructure
        ? Object.fromEntries(tableStructure.map((c) => [c.name, c.column_type]))
        : ({} as Record<string, string>),
    [tableStructure]
  );
  const columnMetadataByName = useMemo(
    () => new Map(tableStructure?.map((c) => [c.name, c]) ?? []),
    [tableStructure]
  );

  const {
    pendingChanges,
    pendingCount,
    reviewModalOpen,
    setReviewModalOpen,
    submitLoading,
    handleCellEdit,
    handleDiscardAll,
    handleRemovePending,
    handleUpdatePendingValue,
    handleDropUnchanged,
    handleCloseReview,
    handleSubmitAll,
  } = usePendingEdits({
    connId,
    database,
    table,
    pendingChangesCache,
    setPendingChange,
    removePendingChange,
    clearPendingChanges,
    batchUpdateCells,
  });
  const enabledFilterCount = useMemo(() => {
    const rows = filterRows ?? [];
    const n = rows.filter((r) => r.enabled !== false).length;
    // whereClause 存在但 rows 为空时（历史数据/兼容路径），至少展示 1，避免“已筛选但无徽标”
    if (n === 0 && whereClause.trim()) return 1;
    return n;
  }, [filterRows, whereClause]);
  const hasActiveFilter =
    enabledFilterCount > 0 && whereClause.trim().length > 0;

  // 筛选弹窗（点击工具栏筛选图标打开；保存后应用筛选）
  const [filterModalOpen, setFilterModalOpen] = useState(false);
  /** 查看当前筛选对应查询 SQL（弹窗） */
  const [filterSqlPreviewOpen, setFilterSqlPreviewOpen] = useState(false);

  const {
    restoredFromCacheRef,
    handleRefresh,
    handleCancelLoad,
    handleRefreshPagination,
  } = useTableDataQuery({
    connId,
    database,
    table,
    tableContentActiveTab,
    selectColumns,
    sortFields,
    page,
    pageSize,
    whereClause,
    _filterTrigger,
    activeTableKey,
    canCancelLoad,
    loadData,
    cancelLoad,
    refreshPagination,
    switchToTable,
    clearPendingChanges,
  });

  // 使用 ref 保存频繁变化的数据，避免 tableColumns 的 useMemo 因 pendingChanges 变化频繁重建
  const pendingChangesRef = useRef(pendingChanges);
  pendingChangesRef.current = pendingChanges;

  const { loadCompleteRowsForPage, fullValueMountedRef } = useCompleteRowsLoader({
    pinResult,
    connId,
    database,
    table,
    primaryKeyColumns,
    currentDatabaseType,
    rowSelectionScopeKey,
    rows,
    page,
    pageSize,
    sortFields,
    whereClause,
    _filterTrigger,
  });

  const rowSource = useMemo(
    () =>
      createTableRowSource({
        rows,
        columns,
        primaryKeyColumns,
        scopeKey: rowSelectionScopeKey,
        page,
      }),
    [rows, columns, primaryKeyColumns, rowSelectionScopeKey, page]
  );

  // 选择扫描仅创建行索引；在实际复制时才读取所需业务列。
  const getSelectedIndices = useCallback((): number[] => {
    if (selectedRowKeys.length === 0) return [];
    const keys = new Set(selectedRowKeys);
    const indices: number[] = [];
    for (let index = 0; index < rowSource.rowCount; index++) {
      if (keys.has(rowSource.getRowKey(index))) indices.push(index);
    }
    return indices;
  }, [selectedRowKeys, rowSource]);

  const { exportGenerationRef, handleCopyAsJson, handleExportPageExcel } =
    useTableDataExport({
      pinResult,
      connId,
      database,
      table,
      rows,
      rowSource,
      rowSelectionScopeKey,
      visibleColNames,
      primaryKeyColumns,
      currentDatabaseType,
      page,
      pageSize,
      sortFields,
      whereClause,
      _filterTrigger,
      activeTableKey,
      dataLoading,
      dataError,
      tableContentActiveTab,
      pendingChanges,
      pendingChangesRef,
      getSelectedIndices,
      loadCompleteRowsForPage,
    });

  const tableColumns = useTableDataColumns({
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
    submitLoading,
    noPrimaryKeyDisabledReason,
    showInvisibleChars,
    currentDatabaseType,
    rowSelectionScopeKey,
    restoredFromCacheRef,
    pendingChangesRef,
  });

  useEffect(() => {
    if (activeTableKey !== rowSelectionScopeKey) {
      return;
    }
    if (selectedRowKeys.length === 0) return;
    const validSelectionKeys = new Set(
      Array.from({ length: rowSource.rowCount }, (_, index) =>
        rowSource.getRowKey(index)
      )
    );
    setSelectedRowKeysForCurrentScope((prev) => {
      const next = prev.filter((key) => validSelectionKeys.has(key));
      return sameRowSelectionKeys(prev, next) ? prev : next;
    });
  }, [
    activeTableKey,
    selectedRowKeys,
    rowSource,
    rowSelectionScopeKey,
    setSelectedRowKeysForCurrentScope,
  ]);

  const { handlePageChange, handlePageSizeChange } = useTablePagination({
    page,
    pageSize,
    dataLoading,
    setPage,
    setPageSize,
    restoredFromCacheRef,
  });

  // 处理筛选（由 WhereFilterBuilder 构建 WHERE 子句后调用）
  const handleFilter = useCallback(
    (clause: string, rows?: WhereFilterConfig[]) => {
      restoredFromCacheRef.current = false;
      setWhereClause(clause, rows);
    },
    [restoredFromCacheRef, setWhereClause]
  );

  // 构建当前数据查询的完整 SQL（用于展示，反映实际执行的查询）
  const currentDataSql = buildCurrentDataSql({
    executedSql,
    database,
    table,
    currentDatabaseType,
    selectColumns,
    whereClause,
    sortFields,
    page,
    pageSize,
  });

  const handleCopyFilterSql = useCallback(async () => {
    if (!currentDataSql.trim()) {
      toast.warning("没有可复制的 SQL");
      return;
    }
    try {
      await copyTextWithBreadcrumb(currentDataSql, "table-data-filter-sql", {
        database: database ?? undefined,
        table: table ?? undefined,
      });
      toast.success("已复制 SQL");
    } catch {
      toast.error("复制到剪贴板失败");
    }
  }, [currentDataSql, database, table]);

  // 插入新行
  const handleInsert = async (values: Record<string, string>) => {
    if (!insertAllowed) {
      toast.warning(insertDisabledReason || "当前不允许新增行");
      return;
    }
    try {
      await insertRow(connId, database, table, values);
      toast.success("插入成功");
      setInsertModalOpen(false);
    } catch (error) {
      // 弹窗保持打开，已填写的内容可修改后重试
      toast.error(`插入失败：${String(error)}`);
    }
  };

  // 批量删除（按钮已在无主键时禁用，此处仍兜底校验，避免外部触发未授权写）
  const handleDelete = async () => {
    if (!primaryKeyColumn) {
      toast.warning(noPrimaryKeyDisabledReason);
      return;
    }
    const selectedKeySet = new Set(selectedRowKeys);
    const primaryKeyRows: Record<string, unknown>[] = [];
    for (
      let index = 0;
      index < rowSource.rowCount && selectedKeySet.size > 0;
      index++
    ) {
      if (!selectedKeySet.has(rowSource.getRowKey(index))) continue;
      const primaryKeys = rowSource.getPrimaryKeys(index);
      if (
        primaryKeyColumns.every((column) => primaryKeys[column] !== undefined)
      )
        primaryKeyRows.push(primaryKeys);
    }

    if (primaryKeyRows.length === 0) return;

    let deleted: number;
    try {
      deleted = await deleteRows(connId, database, table, primaryKeyRows);
    } catch (error) {
      // 保留勾选，便于重试
      toast.error(`删除失败：${String(error)}`);
      return;
    }
    setSelectedRowKeysForCurrentScope([]);
    const missing = primaryKeyRows.length - deleted;
    if (missing > 0) {
      toast.warning(
        `已删除 ${deleted} 行，另有 ${missing} 行未删除：可能已被删除或主键已变更，请核对数据`
      );
    } else {
      toast.success(`删除 ${primaryKeyRows.length} 行成功`);
    }
  };

  const handleConfirmDelete = async () => {
    setDeleting(true);
    try {
      await handleDelete();
    } finally {
      setDeleting(false);
      setDeleteConfirmOpen(false);
    }
  };

  const insertStatement = useInsertStatementOutput({
    pinResult,
    connId,
    database,
    table,
    columns,
    tableStructure,
    currentDatabaseType,
    columnMetadataByName,
    primaryKeyColumns,
    rowSource,
    rowSelectionScopeKey,
    selectedRowKeys,
    pendingChanges,
    getSelectedIndices,
    loadCompleteRowsForPage,
    fullValueMountedRef,
    exportGenerationRef,
  });
  const { openInsertModal } = insertStatement;

  return (
    <div className="flex h-full flex-col" data-cell-dialog-host="">
      {/* 工具栏 */}
      <div className="mb-3 flex flex-wrap items-center gap-2 pt-1.5">
        <IconButton
          variant="outline"
          label="刷新数据"
          loading={dataLoading}
          onClick={handleRefresh}
        >
          <RotateCw />
        </IconButton>
        <IconButton
          variant="outline"
          label="刷新分页"
          hint="刷新分页（重新统计总行数，不重新加载当前页数据，Cmd/Ctrl+Shift+R）"
          loading={totalCountLoading && !dataLoading}
          onClick={() => void handleRefreshPagination()}
        >
          <Calculator />
        </IconButton>
        <IconButton
          label="导出本页为 Excel"
          hint="将当前页可见列导出为 Excel（含未提交的单元格编辑）"
          disabled={resultEvicted}
          onClick={() => void handleExportPageExcel()}
        >
          <FileSpreadsheet />
        </IconButton>
        <ColumnVisibilityPopover
          allColumnNames={allColumnNames}
          hiddenColumns={hiddenColumns}
          searchText={columnSearchText}
          onSearchTextChange={setColumnSearchText}
          onToggleColumn={toggleColumnVisibility}
          onShowAll={() => {
            const hadHidden = hiddenColumns.size > 0;
            setStoreHiddenColumns(stableConnId, database, table, []);
            if (hadHidden && connId && database && table) {
              void loadData(connId, database, table, undefined);
            }
          }}
          onHideAll={() =>
            setStoreHiddenColumns(stableConnId, database, table, allColumnNames)
          }
        />
        <CountBadge count={hasActiveFilter ? enabledFilterCount : 0}>
          <IconButton
            label="筛选"
            hint={
              hasActiveFilter
                ? `筛选（已启用 ${enabledFilterCount} 条条件）`
                : "筛选"
            }
            onClick={() => setFilterModalOpen(true)}
          >
            <Filter />
          </IconButton>
        </CountBadge>
        {/* 只在加载时出现，放在列显示设置之后：否则会推动其触发按钮，已打开的浮层随之移位。 */}
        {canCancelLoad && (
          <Button
            variant="outline"
            size="compact-sm"
            className="text-destructive hover:text-destructive"
            onClick={() => void handleCancelLoad()}
          >
            <OctagonX />
            中断加载
          </Button>
        )}
        {(whereClause?.trim() || executedSql) && currentDataSql ? (
          <IconButton
            label={
              whereClause?.trim() ? "查看筛选后的查询 SQL" : "查看当前查询 SQL"
            }
            onClick={() => setFilterSqlPreviewOpen(true)}
          >
            <Code />
          </IconButton>
        ) : null}
        {sortFields.length > 0 ? (
          <SortFieldsBar
            sortFields={sortFields}
            onRemove={(column) => {
              restoredFromCacheRef.current = false;
              removeSortField(column);
            }}
            onShiftPriority={(index, delta) => {
              restoredFromCacheRef.current = false;
              shiftSortFieldPriority(index, delta);
            }}
            onClear={() => {
              restoredFromCacheRef.current = false;
              setSort(undefined, undefined);
            }}
          />
        ) : null}
        <Checkbox
          className="text-xs"
          checked={showInvisibleChars}
          onChange={(e) => setShowInvisibleChars(e.target.checked)}
        >
          显示不可见字符
        </Checkbox>
        <IconButton
          variant="default"
          label="新增行"
          hint={insertAllowed ? "新增行" : insertDisabledReason}
          disabled={!insertAllowed}
          onClick={() => setInsertModalOpen(true)}
        >
          <Plus />
        </IconButton>
        {selectedRowKeys.length > 0 && (
          <>
            <IconButton
              label="复制为 INSERT 语句"
              hint="将勾选的行复制为 INSERT 语句"
              onClick={() => openInsertModal("clipboard")}
            >
              <SquareTerminal />
            </IconButton>
            <IconButton
              label="导出选中行为 SQL"
              hint="将勾选的行保存为 SQL 文件"
              onClick={() => openInsertModal("file")}
            >
              <FileOutput />
            </IconButton>
            <IconButton
              label="复制为 JSON 数组"
              hint="将勾选的行按当前可见列导出为 JSON 数组并复制"
              onClick={() => void handleCopyAsJson()}
            >
              <Braces />
            </IconButton>
          </>
        )}
        {pendingCount > 0 && (
          <>
            <CountBadge count={pendingCount} className="bg-destructive">
              <span
                title={
                  submitLoading
                    ? "正在提交修改"
                    : rowEditDisabledReason || undefined
                }
              >
                <Button
                  size="compact-sm"
                  className="bg-success hover:bg-success hover:opacity-90"
                  aria-busy={submitLoading}
                  disabled={!rowOperationsAllowed || submitLoading}
                  onClick={() => setReviewModalOpen(true)}
                >
                  {submitLoading ? (
                    <Loader2 className="animate-spin" />
                  ) : (
                    <Check />
                  )}
                  提交修改
                </Button>
              </span>
            </CountBadge>
            <Button
              variant="outline"
              size="compact-sm"
              title="撤销全部待提交修改"
              disabled={submitLoading}
              onClick={handleDiscardAll}
            >
              <Undo2 />
              撤销全部
            </Button>
          </>
        )}
        {!clientReadOnly &&
          capabilities.tableDataEditing &&
          selectedRowKeys.length > 0 && (
            <span
              title={
                rowOperationsAllowed
                  ? "删除选中的行"
                  : rowEditDisabledReason || noPrimaryKeyDisabledReason
              }
            >
              <Button
                variant="outline"
                size="compact-sm"
                className="text-destructive hover:text-destructive"
                disabled={!rowOperationsAllowed}
                aria-label={`删除选中的 ${selectedRowKeys.length} 行${
                  rowOperationsAllowed ? "" : "（禁用）"
                }`}
                onClick={() => setDeleteConfirmOpen(true)}
              >
                <Trash2 />
                {selectedRowKeys.length}
              </Button>
            </span>
          )}
      </div>

      <ConfirmDialog
        open={deleteConfirmOpen}
        title="删除行"
        confirmLabel="删除"
        destructive
        busy={deleting}
        onConfirm={() => void handleConfirmDelete()}
        onCancel={() => setDeleteConfirmOpen(false)}
      >
        确定删除选中的 {selectedRowKeys.length} 行？
      </ConfirmDialog>

      <TableFilterModal
        open={filterModalOpen}
        onClose={() => setFilterModalOpen(false)}
        connId={connId}
        database={database}
        table={table}
        columns={columns}
        tableStructure={tableStructure}
        currentDatabaseType={currentDatabaseType}
        filterRows={filterRows}
        onFilter={handleFilter}
        onClear={() => setWhereClause("", [])}
      />

      <InsertStatementModal
        output={insertStatement}
        primaryKeyColumns={primaryKeyColumns}
      />

      <QuerySqlPreviewModal
        open={filterSqlPreviewOpen}
        filtered={!!whereClause?.trim()}
        sql={currentDataSql}
        onClose={() => setFilterSqlPreviewOpen(false)}
        onCopy={() => void handleCopyFilterSql()}
      />

      {/* 错误提示 */}
      {resultEvicted && (
        <Alert className="mb-3" title="结果已释放，请刷新以查看数据" />
      )}
      {dataError ? <DataErrorAlert message={dataError} /> : null}

      {/* 数据表格 slot：垂直 flex 容器，把"表格区 + resize bar"包成一个可调节高度的整体。
          - 自动模式（userTableHeight === null）：表格 flex:1 撑满 slot 剩余空间。
          - 手动模式：表格固定高度 = userTableHeight，多余空间作为 resize bar 之下的留白。 */}
      <div
        className="table-data-slot"
        style={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
          overflow: "hidden",
        }}
        ref={tableSlotRef}
      >
        {/* 表格容器：基于 @tanstack/react-virtual 的行+列双向虚拟化实现，
            通过原生 scrollLeft 驱动列窗口更新。 */}
        <div
          ref={tableContainerRef}
          className="table-data-container"
          style={
            userTableHeight == null
              ? { flex: 1, overflow: "hidden", minHeight: TABLE_HEIGHT_MIN }
              : {
                  flex: "0 0 auto",
                  height: effectiveTableHeight,
                  overflow: "hidden",
                  minHeight: TABLE_HEIGHT_MIN,
                }
          }
        >
          <VirtualDataTable
            key={rowSelectionScopeKey || "no-table"}
            columns={tableColumns}
            rowSource={rowSource}
            loading={dataLoading}
            height={effectiveTableHeight}
            defaultColWidth={DEFAULT_COL_WIDTH}
            testId={
              database && table ? `table-vdt-${database}-${table}` : "table-vdt"
            }
            rowSelection={vdtRowSelection}
            renderRevision={pendingChanges}
            initialScrollPosition={initialScrollPosition}
            scrollRestoreReady={
              activeTableKey === rowSelectionScopeKey && !dataLoading
            }
            onScrollPositionChange={handleScrollPositionChange}
          />
        </div>
        {/* 高度调节条：拖拽改变表格高度，双击重置为自动撑满模式 */}
        <div
          className={`table-data-resize-bar${isResizing ? " is-active" : ""}`}
          role="separator"
          aria-orientation="horizontal"
          aria-label="拖动调整表格高度，双击重置"
          title={
            userTableHeight == null
              ? "拖动调整表格高度（双击重置为自动撑满）"
              : `当前高度 ${userTableHeight}px - 拖动调整，双击重置为自动撑满`
          }
          onMouseDown={handleResizeStart}
          onDoubleClick={handleResizeReset}
        />
        {/* 用户手动缩小表格后剩余的留白由这个 spacer 吃掉，避免分页栏被吸到表格底部 */}
        {userTableHeight != null && <div style={{ flex: 1, minHeight: 0 }} />}
      </div>

      <TablePaginationBar
        page={page}
        pageSize={pageSize}
        total={total}
        rowCount={rows.length}
        dataLoading={dataLoading}
        totalCountLoading={totalCountLoading}
        totalCountStale={totalCountStale}
        totalCountUnknown={totalCountUnknown}
        onPageSizeChange={handlePageSizeChange}
        onPageChange={handlePageChange}
      />

      {/* 状态栏 */}
      {executionTime !== null && (
        <div className="flex gap-4 py-1 text-[11px] text-muted-foreground">
          <span className="inline-flex items-center gap-1">
            <Clock className="h-3 w-3" aria-hidden="true" />
            {executionTime}ms
          </span>
          <span>
            第 {page} 页
            {!totalCountLoading &&
              !totalCountUnknown &&
              ` / 共 ${Math.ceil(total / pageSize)} 页`}
          </span>
        </div>
      )}

      {insertModalOpen ? (
        <InsertRowModal
          tableStructure={tableStructure}
          currentDatabaseType={currentDatabaseType}
          onSubmit={handleInsert}
          onCancel={() => setInsertModalOpen(false)}
        />
      ) : null}

      {/* 提交修改确认 Modal */}
      <ReviewChangesModal
        open={reviewModalOpen}
        pendingChanges={pendingChanges}
        pendingCount={pendingCount}
        submitLoading={submitLoading}
        showInvisibleChars={showInvisibleChars}
        columnTypesByName={columnTypesByName}
        currentDatabaseType={currentDatabaseType}
        database={database}
        table={table}
        onSubmit={handleSubmitAll}
        onCancel={handleCloseReview}
        onUpdateValue={handleUpdatePendingValue}
        onFinishEdit={handleDropUnchanged}
        onRemove={handleRemovePending}
      />
    </div>
  );
}

/** 关闭后不再显示，直到错误清除后再次出现。 */
function DataErrorAlert({ message }: { message: string }) {
  const [closed, setClosed] = useState(false);
  if (closed) return null;
  return (
    <Alert
      variant="destructive"
      className="mb-3"
      title="操作失败"
      onClose={() => setClosed(true)}
    >
      {message}
    </Alert>
  );
}
