import { useEffect, useRef, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Download, Upload } from "lucide-react";
import { SQL_EXPORT_CANCELLED, SQL_IMPORT_CANCELLED } from "../../../../ipc/bindings";
import { pickOpenFile, pickSavePath } from "../../../../services/localPaths";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type {
  ImportSqlFileResult,
  PreviewSqlFileImportResult,
} from "../../types";
import {
  buildImportFailureDetailsText,
  buildImportReadOnlyWarningText,
  isConnectionGloballyReadOnly,
} from "../../utils/sqlFileIoUi";
import {
  formatSqlIoBytes,
  sqlIoProgressPercent,
  type SqlIoProgressPayload,
} from "../../utils/sqlIoProgress";
import { toast } from "../../utils/toast";
import { IconButton } from "../common/IconButton";
import {
  DangerousImportDialog,
  DEFAULT_EXPORT_OPTIONS,
  ExportOptionsDialog,
  ImportConfirmDialog,
  parseMaxRows,
  SqlFileNoticeDialog,
  SqlTaskProgressDialog,
  type SqlFileNotice,
} from "./SqlFileDialogs";

const SQL_FILTERS = [{ name: "SQL", extensions: ["sql"] }];

function createSqlTaskId(): string {
  if (globalThis.crypto?.randomUUID) {
    return globalThis.crypto.randomUUID();
  }
  return `sql-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

/** 可取消的导入 / 导出任务及其进度。 */
function useSqlFileTask(
  kind: "import" | "export",
  notify: (notice: SqlFileNotice) => void
) {
  const [active, setActive] = useState<{
    id: string;
    table?: string;
    transactional?: boolean;
  } | null>(null);
  const [canceling, setCanceling] = useState(false);
  const [progress, setProgress] = useState<SqlIoProgressPayload | null>(null);
  const idRef = useRef<string | null>(null);
  const unlistenRef = useRef<UnlistenFn | null>(null);

  const stopListening = () => {
    unlistenRef.current?.();
    unlistenRef.current = null;
  };
  useEffect(() => stopListening, []);

  const start = async (options: {
    table?: string;
    transactional?: boolean;
  }) => {
    const id = createSqlTaskId();
    idRef.current = id;
    setActive({ id, ...options });
    try {
      unlistenRef.current = await listen<SqlIoProgressPayload>(
        `sql-${kind}-progress`,
        ({ payload }) => setProgress(payload)
      );
    } catch {
      // 监听失败时任务仍继续，只是没有进度
    }
    return id;
  };

  const finish = () => {
    idRef.current = null;
    setActive(null);
    setCanceling(false);
    setProgress(null);
    stopListening();
  };

  const cancel = async () => {
    if (!active || active.id !== idRef.current || canceling) return;
    setCanceling(true);
    try {
      const requestCancel =
        kind === "import" ? api.cancelSqlImport : api.cancelSqlExport;
      if (!(await requestCancel(active.id))) {
        throw new Error("未找到正在执行的任务，请稍后重试。");
      }
    } catch (e) {
      // 任务可能已结束，迟到的响应不能影响下一次操作。
      if (active.id !== idRef.current) return;
      setCanceling(false);
      notify({
        variant: "error",
        title: kind === "import" ? "中断导入失败" : "取消导出失败",
        content: String(e),
      });
    }
  };

  return { active, canceling, progress, start, finish, cancel };
}

function importResultNotice(r: ImportSqlFileResult): SqlFileNotice {
  const uncommitted = r.uncommitted_rolled_back ?? 0;
  const executed = r.statements_ok + r.statements_failed + uncommitted;
  const remaining = Math.max(0, r.statements_total - executed);
  const stoppedEarly = r.cancelled || r.rolled_back || r.rollback_error;
  const counts = `成功 ${r.statements_ok}，失败 ${r.statements_failed}${uncommitted > 0 ? `，未提交已回滚 ${uncommitted}` : ""}`;
  const summary = r.stopped_before_eof
    ? `已处理 ${executed} 条（文件未读完），${counts}，耗时 ${r.elapsed_ms}ms`
    : `共 ${r.statements_total} 条，${counts}${stoppedEarly ? `，未执行 ${remaining}` : ""}，耗时 ${r.elapsed_ms}ms`;
  if (!stoppedEarly && r.statements_failed === 0 && uncommitted === 0) {
    return { variant: "success", title: "导入完成", content: summary };
  }

  const rollbackNote = r.rollback_error
    ? `\n事务回滚失败：${r.rollback_error}`
    : r.rolled_back
      ? "\n已整体回滚本次事务，此前执行的语句未提交。"
      : uncommitted > 0
        ? "\n事务未提交，已自动回滚；请检查文件中的 BEGIN、SAVEPOINT 或 SET autocommit=0 之后是否有对应的 COMMIT 或 RELEASE，以及事务中是否有语句失败。"
        : "";
  const failures =
    r.statements_failed > 0 ? `\n\n${buildImportFailureDetailsText(r)}` : "";
  const content = `${summary}${rollbackNote}${failures}`;

  if (r.rollback_error) {
    return {
      variant: "error",
      title: r.cancelled ? "导入已中断（回滚失败）" : "导入失败（回滚失败）",
      content,
    };
  }
  if (r.rolled_back) {
    return r.cancelled
      ? { variant: "warning", title: "导入已中断（已整体回滚）", content }
      : { variant: "error", title: "导入失败（已整体回滚）", content };
  }
  if (r.cancelled) {
    return { variant: "warning", title: "导入已中断", content };
  }
  if (uncommitted > 0) {
    return r.statements_ok === 0
      ? { variant: "error", title: "导入未生效（事务未提交）", content }
      : { variant: "warning", title: "导入完成（部分未提交）", content };
  }
  return r.statements_ok === 0
    ? { variant: "error", title: "导入失败", content }
    : { variant: "warning", title: "导入完成（部分失败）", content };
}

/** 导入前依次出现的确认步骤；resolve 传回用户的选择，取消时为 null。 */
type ImportPrompt = { database: string } & (
  | {
      kind: "dangerous";
      preview: PreviewSqlFileImportResult;
      resolve: (confirmed: true | null) => void;
    }
  | {
      kind: "confirm";
      resolve: (options: { transactional: boolean } | null) => void;
    }
);

export interface DatabaseSqlFileActionsProps {
  connId: string;
  database: string;
  disabled?: boolean;
  exportTable?: string;
  onCloseTableExport?: () => void;
}

export function DatabaseSqlFileActions({
  connId,
  database,
  disabled = false,
  exportTable,
  onCloseTableExport,
}: DatabaseSqlFileActionsProps) {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const databaseType = activeConnection?.config.database_type;
  const blocked = disabled || !connId;

  const mountedRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [notice, setNotice] = useState<SqlFileNotice | null>(null);
  const notify = (next: SqlFileNotice) => {
    if (mountedRef.current) {
      setNotice(next);
    } else {
      // 任务结束前已离开概览页，改用消息提示，避免结果丢失。
      toast[next.variant](`${next.title}：${next.content}`, {
        duration: 8000,
      });
    }
  };

  const importTask = useSqlFileTask("import", notify);
  const exportTask = useSqlFileTask("export", notify);
  const importInFlightRef = useRef(false);
  const [prompt, setPrompt] = useState<ImportPrompt | null>(null);
  const [exportDialogOpen, setExportDialogOpen] = useState(false);
  const [exportOptions, setExportOptions] = useState({
    database: DEFAULT_EXPORT_OPTIONS,
    table: DEFAULT_EXPORT_OPTIONS,
  });
  const [choosingExportPath, setChoosingExportPath] = useState(false);
  const exportScope = exportTable === undefined ? "database" : "table";

  const prepareImport = async () => {
    let readOnly: boolean;
    try {
      readOnly = await isConnectionGloballyReadOnly(
        connId,
        database,
        databaseType
      );
    } catch (e) {
      notify({
        variant: "error",
        title: "无法导入",
        content: `检查连接只读状态失败：${String(e)}`,
      });
      return null;
    }
    if (readOnly) {
      notify({
        variant: "warning",
        title: "无法导入",
        content: buildImportReadOnlyWarningText(databaseType),
      });
      return null;
    }

    const filePath = await pickOpenFile({ filters: SQL_FILTERS });
    if (!filePath) return null;

    if (activeConnection?.config.skip_dangerous_sql_confirm !== true) {
      let preview: PreviewSqlFileImportResult;
      try {
        preview = await api.previewSqlFileImport(
          databaseType ?? "mysql",
          filePath
        );
      } catch (e) {
        notify({ variant: "error", title: "导入预检失败", content: String(e) });
        return null;
      }
      if (preview.dangerous_statements_total > 0) {
        const confirmed = await new Promise<true | null>((resolve) =>
          setPrompt({ kind: "dangerous", database, preview, resolve })
        );
        if (!confirmed) return null;
      }
    }

    const options = await new Promise<{ transactional: boolean } | null>(
      (resolve) => setPrompt({ kind: "confirm", database, resolve })
    );
    return options && { filePath, ...options };
  };

  const handleImport = async () => {
    if (blocked || importInFlightRef.current) return;
    importInFlightRef.current = true;
    try {
      const prepared = await prepareImport();
      if (!prepared) return;
      const { filePath, transactional } = prepared;
      const importId = await importTask.start({ transactional });
      notify(
        importResultNotice(
          await api.importSqlFile(
            connId,
            database,
            filePath,
            importId,
            transactional
          )
        )
      );
    } catch (e) {
      const cancelled = String(e).includes(SQL_IMPORT_CANCELLED);
      notify({
        variant: cancelled ? "warning" : "error",
        title: cancelled ? "导入已中断" : "导入失败",
        content: String(e),
      });
      return;
    } finally {
      importInFlightRef.current = false;
      importTask.finish();
    }

    const store = useDatabaseStore.getState();
    try {
      await store.loadTables(connId, database);
    } catch (err) {
      console.error("导入后刷新表列表失败:", err);
    }
    try {
      await store.refresh(connId);
    } catch (err) {
      console.error("导入后刷新连接视图失败:", err);
    }
  };

  const closeExportDialog = () => {
    if (exportTable === undefined) {
      setExportDialogOpen(false);
      return;
    }
    setExportOptions((options) => ({
      ...options,
      table: DEFAULT_EXPORT_OPTIONS,
    }));
    onCloseTableExport?.();
  };

  const handleExport = async () => {
    if (!connId || exportTask.active || choosingExportPath) return;
    if (exportTable === undefined && disabled) return;

    const { includeData, maxRows } = exportOptions[exportScope];
    let outPath: string | null;
    setChoosingExportPath(true);
    try {
      outPath = await pickSavePath({
        defaultName:
          exportTable === undefined
            ? `${database}_export.sql`
            : `${exportTable.replace(/[<>:"/\\|?*\p{Cc}]/gu, "_")}.sql`,
        filters: SQL_FILTERS,
      });
    } catch (e) {
      notify({
        variant: "error",
        title: "无法选择保存路径",
        content: String(e),
      });
      return;
    } finally {
      setChoosingExportPath(false);
    }
    if (!outPath) return;

    closeExportDialog();
    try {
      const exportId = await exportTask.start({ table: exportTable });
      const r = await api.exportDatabaseToFile(
        connId,
        database,
        outPath,
        includeData,
        parseMaxRows(maxRows),
        exportId,
        exportTable
      );
      notify({
        variant: "success",
        title: "导出完成",
        content:
          exportTable === undefined
            ? `已导出：表 ${r.tables_exported}、视图 ${r.views_exported}、例程 ${r.routines_exported}、触发器 ${r.triggers_exported}、事件 ${r.events_exported}，INSERT 行数约 ${r.insert_rows}，耗时 ${r.elapsed_ms}ms`
            : `已导出表「${exportTable}」${includeData ? `，共 ${r.insert_rows} 行数据` : "的结构"}。`,
      });
    } catch (e) {
      notify(
        String(e).includes(SQL_EXPORT_CANCELLED)
          ? {
              variant: "warning",
              title: "导出已取消",
              content: "已停止导出，未写入不完整的目标文件。",
            }
          : { variant: "error", title: "导出失败", content: String(e) }
      );
    } finally {
      exportTask.finish();
    }
  };

  const importProgress = importTask.progress;
  const importBytesTotal = importProgress?.bytes_total ?? 0;
  const exportProgress = exportTask.progress;

  return (
    <>
      <IconButton
        variant="outline"
        label="导入 SQL 文件"
        hint={
          blocked
            ? "未连接或当前为只读，无法导入"
            : "导入 .sql 文件并执行（当前库上下文）"
        }
        disabled={blocked || importTask.active !== null}
        onClick={() => void handleImport()}
      >
        <Upload />
      </IconButton>
      <IconButton
        variant="outline"
        label="导出数据库为 SQL"
        hint={
          blocked ? "未连接或当前为只读，无法导出" : "导出当前数据库为 .sql"
        }
        loading={exportTask.active !== null}
        disabled={blocked}
        onClick={() => setExportDialogOpen(true)}
      >
        <Download />
      </IconButton>

      {prompt?.kind === "dangerous" ? (
        <DangerousImportDialog
          database={prompt.database}
          preview={prompt.preview}
          onConfirm={() => {
            setPrompt(null);
            prompt.resolve(true);
          }}
          onCancel={() => {
            setPrompt(null);
            prompt.resolve(null);
          }}
        />
      ) : null}
      {prompt?.kind === "confirm" ? (
        <ImportConfirmDialog
          database={prompt.database}
          databaseType={databaseType}
          onConfirm={(transactional) => {
            setPrompt(null);
            prompt.resolve({ transactional });
          }}
          onCancel={() => {
            setPrompt(null);
            prompt.resolve(null);
          }}
        />
      ) : null}

      {importTask.active ? (
        <SqlTaskProgressDialog
          title="正在导入 SQL"
          description={
            importTask.canceling
              ? importTask.active.transactional
                ? "正在中断导入并回滚事务，等待当前语句停止…"
                : "正在中断导入，等待当前语句停止…"
              : importTask.active.transactional
                ? "当前已开启整体事务：失败或中断时将整体回滚，请勿关闭应用。"
                : "大文件解析与执行可能需较长时间，请勿关闭应用。"
          }
          // 收到进度但总量未知，说明仍在读取文件。
          percent={importProgress ? (sqlIoProgressPercent(importProgress) ?? 0) : undefined}
          detail={
            !importProgress
              ? undefined
              : importProgress.total > 0
                ? `已执行 ${importProgress.current} / ${importProgress.total} 条语句`
                : importBytesTotal > 0
                  ? `已执行 ${importProgress.current} 条语句（已读取 ${formatSqlIoBytes(importProgress.bytes_read ?? 0)} / ${formatSqlIoBytes(importBytesTotal)}）`
                  : "正在读取 SQL 文件…"
          }
          waitingText="连接并准备…"
          cancelLabel="中断导入"
          canceling={importTask.canceling}
          onCancel={() => void importTask.cancel()}
        />
      ) : null}

      {exportTask.active ? (
        <SqlTaskProgressDialog
          title="正在导出 SQL"
          description={
            exportTask.canceling
              ? "正在中断导出…"
              : exportTask.active.table === undefined
                ? "正在导出表 / 视图 / 数据 / 触发器等对象，请勿关闭应用。"
                : `正在导出表「${exportTask.active.table}」，请勿关闭应用。`
          }
          percent={sqlIoProgressPercent(exportProgress)}
          detail={
            exportProgress
              ? `进度 ${exportProgress.current} / ${exportProgress.total}（按表、视图和对象分步；大表写入较慢时数字会暂时停留）`
              : undefined
          }
          waitingText="准备导出…"
          cancelLabel="取消导出"
          canceling={exportTask.canceling}
          onCancel={() => void exportTask.cancel()}
        />
      ) : null}

      {exportDialogOpen || exportTable !== undefined ? (
        <ExportOptionsDialog
          database={database}
          table={exportTable}
          databaseType={databaseType}
          options={exportOptions[exportScope]}
          busy={choosingExportPath}
          onChange={(options) =>
            setExportOptions((current) => ({
              ...current,
              [exportScope]: options,
            }))
          }
          onConfirm={() => void handleExport()}
          onCancel={closeExportDialog}
        />
      ) : null}

      {notice ? (
        <SqlFileNoticeDialog notice={notice} onClose={() => setNotice(null)} />
      ) : null}
    </>
  );
}
