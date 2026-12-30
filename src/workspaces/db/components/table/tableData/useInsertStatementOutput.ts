import { useEffect, useState, useCallback, useRef, useMemo } from "react";
import { pickSavePath } from "../../../../../services/localPaths";
import {
  queryTableCount,
  writeTextFile,
} from "../../../services/tauriCommands";
import {
  useTableUiStore,
  type PendingChange,
} from "../../../stores/tableUiStore";
import {
  columnsMissingInsertValues,
  generateInsertStatements,
  mysqlBinaryKeyColumns,
  escapeIdentifierForDialect,
  orderedSelectedColumns,
} from "../../../utils/sqlUtils";
import { copyTextWithBreadcrumb } from "../../../utils/crashBreadcrumbs";
import {
  buildPendingChangeKey,
  getRecordPrimaryKeys,
} from "../tableDataRowKeys";
import { isComputedTableColumn } from "../../../utils/tableSqlExamples";
import type { ColumnInfo, DatabaseType } from "../../../types";
import type { MutableRefObject } from "react";
import type { TableRowSource } from "../tableRowSource";
import { type InsertOutput } from "./constants";
import type { LoadCompleteRowsForPage } from "./useCompleteRowsLoader";
import { toast } from "../../../utils/toast";

/** 只能保存文本的 MySQL、SQL Server 列类型，其中的值都是真实内容。 */
const TEXT_ONLY_TYPE =
  /^(?:n?(?:var)?char|(?:tiny|medium|long|n)?text|enum|set|json|xml|sysname)\b/i;

/**
 * 找出只有二进制预览的列。后端把 MySQL、SQL Server 和 SQLite 的二进制值显示为 `[binary N bytes]`，
 * 写进语句会存入这段文字而不是原值；文本列的真实内容也可能恰好如此，不能只看值。
 */
async function binaryPreviewColumns(
  { connId, database, table }: Record<"connId" | "database" | "table", string>,
  columns: string[],
  rows: Record<string, unknown>[],
  dialect: DatabaseType,
  columnType: (column: string) => string | undefined
): Promise<string[]> {
  if (dialect === "postgres" || dialect === "clickhouse") return [];
  const found: string[] = [];
  for (const column of columns) {
    const lengths = new Set<string>();
    for (const row of rows) {
      const value = row[column];
      const length =
        typeof value === "string" && /^\[binary (\d+) bytes\]$/.exec(value);
      if (length) lengths.add(length[1]!);
    }
    if (lengths.size === 0) continue;
    if (dialect === "sqlite") {
      // SQLite 的任何列都能存 BLOB，只能查询实际存储的类型。
      const name = escapeIdentifierForDialect(column, dialect);
      const blobs = await queryTableCount(
        connId,
        database,
        table,
        `typeof(${name}) = 'blob' AND length(${name}) IN (${[...lengths].join(", ")})`
      );
      if (blobs > 0) found.push(column);
    } else if (!TEXT_ONLY_TYPE.test(columnType(column)?.trim() ?? "")) {
      found.push(column);
    }
  }
  return found;
}

/**
 * 将勾选行生成 INSERT 语句：复制到剪贴板或保存为 SQL 文件（含列选择弹窗状态）。
 */
export function useInsertStatementOutput({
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
}: {
  pinResult: () => () => void;
  connId: string;
  database: string;
  table: string;
  columns: string[];
  tableStructure: ColumnInfo[] | null;
  currentDatabaseType: DatabaseType;
  columnMetadataByName: Map<string, ColumnInfo>;
  primaryKeyColumns: string[];
  rowSource: TableRowSource;
  rowSelectionScopeKey: string;
  selectedRowKeys: string[];
  pendingChanges: Map<string, PendingChange>;
  getSelectedIndices: () => number[];
  loadCompleteRowsForPage: LoadCompleteRowsForPage;
  fullValueMountedRef: MutableRefObject<boolean>;
  exportGenerationRef: MutableRefObject<number>;
}) {
  // 生成 INSERT 时优先使用表结构，结构尚未加载时使用当前页的列。
  const tableInsertColumnNames = useMemo(
    () => tableStructure?.map((c) => c.name) ?? columns,
    [tableStructure, columns]
  );
  const exportSqlColumnNames = useMemo(
    () =>
      tableStructure
        ?.filter(
          (column) => !isComputedTableColumn(column, currentDatabaseType)
        )
        .map((column) => column.name) ?? columns,
    [tableStructure, currentDatabaseType, columns]
  );

  const [insertOutput, setInsertOutput] = useState<InsertOutput | null>(null);
  const insertColumnNames =
    insertOutput === "file" ? exportSqlColumnNames : tableInsertColumnNames;
  const [insertSelectedColumns, setInsertSelectedColumns] = useState<string[]>(
    []
  );
  const [insertColumnSearch, setInsertColumnSearch] = useState("");
  const [insertOutputLoading, setInsertOutputLoading] = useState(false);
  const savingSql = insertOutput === "file" && insertOutputLoading;
  const insertRequestRef = useRef(0);
  const dismissInsertModal = useCallback(() => {
    insertRequestRef.current += 1;
    setInsertOutputLoading(false);
    setInsertOutput(null);
  }, []);

  useEffect(() => {
    dismissInsertModal();
  }, [connId, database, table, dismissInsertModal]);

  const openInsertModal = useCallback(
    (output: InsertOutput) => {
      if (getSelectedIndices().length === 0) {
        toast.warning("请先勾选数据行");
        return;
      }
      setInsertSelectedColumns(
        output === "file" ? exportSqlColumnNames : tableInsertColumnNames
      );
      setInsertColumnSearch("");
      setInsertOutput(output);
    },
    [
      tableInsertColumnNames,
      exportSqlColumnNames,
      getSelectedIndices,
    ]
  );

  const confirmInsertOutput = async () => {
    if (!insertOutput || insertOutputLoading) return;
    const selectedCols = orderedSelectedColumns(
      insertColumnNames,
      new Set(insertSelectedColumns)
    );
    const indices = getSelectedIndices();
    if (indices.length === 0) {
      toast.warning("请先勾选数据行");
      return;
    }
    if (selectedCols.length === 0) {
      toast.warning("请至少选择一列");
      return;
    }

    const requestId = ++insertRequestRef.current;
    setInsertOutputLoading(true);
    const stillCurrent = () =>
      fullValueMountedRef.current && insertRequestRef.current === requestId;
    const generation = exportGenerationRef.current;
    const checkExportSelection = () => {
      const { rowSelectionCache } = useTableUiStore.getState();
      if (
        generation !== exportGenerationRef.current ||
        rowSelectionCache[rowSelectionScopeKey] !== selectedRowKeys
      ) {
        throw new Error("页面或所选行已变化，请重新发起导出");
      }
    };
    const columnType = (col: string) =>
      columnMetadataByName.get(col)?.column_type;
    let release: (() => void) | undefined;

    try {
      let path: string | null = null;
      if (insertOutput === "file") {
        const safeTable = table.replace(/[<>:"/\\|?*\p{Cc}]/gu, "_");
        path = await pickSavePath({
          defaultName: `${safeTable}_selected.sql`,
          filters: [{ name: "SQL", extensions: ["sql"] }],
        });
        if (!path || !stillCurrent()) return;
        checkExportSelection();
      }
      release = pinResult();
      const selectedRows = rowSource.materializeRows(indices, selectedCols);
      const absentColumns =
        primaryKeyColumns.length > 0
          ? columnsMissingInsertValues(selectedCols, selectedRows)
          : [];
      const complete = await loadCompleteRowsForPage(
        selectedRows,
        selectedCols,
        absentColumns
      );
      if (!stillCurrent()) return;
      if (path) checkExportSelection();
      const insertRows = complete.rows.map((row) => {
        const merged = { ...row };
        const pks = getRecordPrimaryKeys(row, primaryKeyColumns);
        for (const col of selectedCols) {
          const pending = pendingChanges.get(buildPendingChangeKey(pks, col));
          if (pending) merged[col] = pending.newValue;
        }
        return merged;
      });
      const missingColumns = columnsMissingInsertValues(
        selectedCols,
        insertRows
      );
      if (missingColumns.length > 0) {
        toast.error(
          `字段 ${missingColumns.join("、")} 未加载，无法生成 INSERT 语句，可取消勾选这些列`
        );
        return;
      }
      // SQLite 后端对无法按 UTF-8 解码的文本返回占位内容，生成语句会写入占位内容而不是原文。
      const undecodedColumns =
        currentDatabaseType === "sqlite"
          ? selectedCols.filter((col) =>
              insertRows.some((row) => {
                const value = row[col];
                return (
                  typeof value === "string" &&
                  /^\[非 UTF-8 文本 \d+ 字节\]$/.test(value)
                );
              })
            )
          : [];
      if (undecodedColumns.length > 0) {
        toast.error(
          `字段 ${undecodedColumns.join("、")} 含非 UTF-8 文本，仅有占位内容，无法生成 INSERT 语句，可取消勾选这些列`
        );
        return;
      }
      const previewColumns = await binaryPreviewColumns(
        { connId, database, table },
        selectedCols,
        insertRows,
        currentDatabaseType,
        columnType
      );
      if (!stillCurrent()) return;
      if (path) checkExportSelection();
      if (previewColumns.length > 0) {
        toast.error(
          `字段 ${previewColumns.join("、")} 仅有二进制预览，无法生成 INSERT 语句，可取消勾选这些列`
        );
        return;
      }

      const sql = generateInsertStatements(
        table,
        selectedCols,
        insertRows,
        [],
        currentDatabaseType,
        path
          ? {
              schema:
                currentDatabaseType === "sqlserver" ? database : undefined,
              preserveIdentity: selectedCols.some((col) =>
                /\bidentity\b/i.test(columnMetadataByName.get(col)?.extra ?? "")
              ),
            }
          : undefined,
        mysqlBinaryKeyColumns(
          primaryKeyColumns,
          columnType,
          currentDatabaseType
        ),
        columnType
      );
      if (!sql) {
        toast.warning("无法生成 INSERT 语句");
        return;
      }
      if (!stillCurrent()) return;

      try {
        if (path) {
          await writeTextFile(path, `${sql}\n`);
        } else {
          await copyTextWithBreadcrumb(sql, "table-data-copy-insert", {
            database,
            table,
            row_count: insertRows.length,
            column_count: selectedCols.length,
          });
        }
      } catch (e) {
        if (!stillCurrent()) return;
        toast.error(path ? `保存 SQL 文件失败：${e}` : "复制到剪贴板失败");
        return;
      }
      if (!stillCurrent()) return;
      toast.success(
        path ? `已导出 ${insertRows.length} 行为 SQL` : "已复制 INSERT 语句"
      );
      setInsertOutput(null);
    } catch (e) {
      if (!stillCurrent()) return;
      toast.error(
        insertOutput === "file"
          ? `导出 SQL 失败：${e}`
          : `获取完整行数据失败: ${e}`
      );
    } finally {
      release?.();
      if (stillCurrent()) setInsertOutputLoading(false);
    }
  };

  return {
    insertOutput,
    insertColumnNames,
    insertSelectedColumns,
    setInsertSelectedColumns,
    insertColumnSearch,
    setInsertColumnSearch,
    insertOutputLoading,
    savingSql,
    dismissInsertModal,
    openInsertModal,
    confirmInsertOutput,
  };
}
