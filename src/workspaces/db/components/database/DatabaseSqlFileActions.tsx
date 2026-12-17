import { useState, useCallback, useRef, useEffect } from "react";
import {
  Button,
  Modal,
  type ModalFuncProps,
  Space,
  Tooltip,
  Checkbox,
  InputNumber,
  Typography,
  Progress,
  Spin,
} from "antd";
import { ImportOutlined, ExportOutlined } from "@ant-design/icons";
import { open, save } from "@tauri-apps/plugin-dialog";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import * as api from "../../services/tauriCommands";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useConnectionStore } from "../../stores/connectionStore";
import {
  buildExportSqlDescription,
  buildImportFailureDetailsText,
  buildImportReadOnlyWarningText,
  buildImportSqlConfirmText,
  buildImportTransactionalOptionHint,
  isConnectionGloballyReadOnly,
  supportsTransactionalSqlImport,
} from "../../utils/sqlFileIoUi";
import type {
  ImportSqlFileResult,
  PreviewSqlFileImportResult,
} from "../../types";
import {
  formatSqlIoBytes,
  type SqlIoProgressPayload,
  sqlIoProgressPercent,
} from "../../utils/sqlIoProgress";

const { Text } = Typography;
const DEFAULT_EXPORT_OPTIONS = { includeData: false, maxRows: 100_000 };

function createSqlTaskId(): string {
  if (globalThis.crypto?.randomUUID) {
    return globalThis.crypto.randomUUID();
  }
  return `sql-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

function useSqlFileTask(kind: "import" | "export") {
  const [active, setActive] = useState<{
    id: string;
    table?: string;
    transactional?: boolean;
  } | null>(null);
  const [canceling, setCanceling] = useState(false);
  const idRef = useRef<string | null>(null);

  const start = (options?: { table?: string; transactional?: boolean }) => {
    const id = createSqlTaskId();
    idRef.current = id;
    setActive({
      id,
      table: options?.table,
      transactional: options?.transactional,
    });
    return id;
  };

  const finish = () => {
    idRef.current = null;
    setActive(null);
    setCanceling(false);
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
      Modal.error({
        title: kind === "import" ? "中断导入失败" : "取消导出失败",
        content: String(e),
      });
    }
  };

  return { active, canceling, start, finish, cancel };
}

function showImportResult(r: ImportSqlFileResult) {
  const executed = r.statements_ok + r.statements_failed;
  const remaining = Math.max(0, r.statements_total - executed);
  const hasStoppedEarly = Boolean(
    r.cancelled || r.rolled_back || r.rollback_error
  );
  const summary = r.stopped_before_eof
    ? `已处理 ${executed} 条（文件未读完），成功 ${r.statements_ok}，失败 ${r.statements_failed}，耗时 ${r.elapsed_ms}ms`
    : `共 ${r.statements_total} 条，成功 ${r.statements_ok}，失败 ${r.statements_failed}${hasStoppedEarly ? `，未执行 ${remaining}` : ""}，耗时 ${r.elapsed_ms}ms`;
  if (
    !r.cancelled &&
    !r.rolled_back &&
    !r.rollback_error &&
    r.statements_failed === 0
  ) {
    Modal.success({ content: `导入完成：${summary}` });
    return;
  }
  const rollbackNote = r.rollback_error
    ? `\n事务回滚失败：${r.rollback_error}`
    : r.rolled_back
      ? "\n已整体回滚本次事务，此前执行的语句未提交。"
      : "";
  const content = (
    <div style={{ whiteSpace: "pre-wrap", maxHeight: 360, overflow: "auto" }}>
      {summary}
      {rollbackNote}
      {r.statements_failed > 0 && `\n\n${buildImportFailureDetailsText(r)}`}
    </div>
  );
  if (r.rollback_error) {
    Modal.error({
      title: r.cancelled ? "导入已中断（回滚失败）" : "导入失败（回滚失败）",
      width: 560,
      content,
    });
  } else if (r.rolled_back) {
    if (r.cancelled) {
      Modal.warning({
        title: "导入已中断（已整体回滚）",
        width: 560,
        content,
      });
    } else {
      Modal.error({
        title: "导入失败（已整体回滚）",
        width: 560,
        content,
      });
    }
  } else if (r.cancelled) {
    Modal.warning({ title: "导入已中断", width: 560, content });
  } else if (r.statements_ok === 0) {
    Modal.error({ title: "导入失败", content });
  } else {
    Modal.warning({ title: "导入完成（部分失败）", width: 560, content });
  }
}

function ImportSqlConfirmContent({
  databaseType,
  onTransactionalChange,
}: {
  databaseType?: string;
  onTransactionalChange: (checked: boolean) => void;
}) {
  const supportsTx = supportsTransactionalSqlImport(databaseType);
  const [transactional, setTransactional] = useState(false);

  return (
    <Space direction="vertical" size={12} style={{ width: "100%" }}>
      <div style={{ whiteSpace: "pre-wrap" }}>
        {buildImportSqlConfirmText(databaseType, supportsTx && transactional)}
      </div>
      <div>
        <Checkbox
          checked={supportsTx && transactional}
          disabled={!supportsTx}
          onChange={(e) => {
            const checked = e.target.checked;
            setTransactional(checked);
            onTransactionalChange(checked);
          }}
        >
          失败或中断时整体回滚
        </Checkbox>
        <Text
          type="secondary"
          style={{ fontSize: 12, display: "block", marginTop: 4 }}
        >
          {buildImportTransactionalOptionHint(
            databaseType,
            supportsTx && transactional
          )}
        </Text>
      </div>
    </Space>
  );
}

function confirmImportStep(options: ModalFuncProps): Promise<boolean> {
  return new Promise((resolve) => {
    let confirmed = false;
    Modal.confirm({
      ...options,
      // 同步结束 onOk，等静态弹窗及其高层级遮罩退出后再进入下一步。
      onOk: () => {
        confirmed = true;
      },
      afterClose: () => resolve(confirmed),
    });
  });
}

function confirmDangerousSqlFileImport(
  preview: PreviewSqlFileImportResult
): Promise<boolean> {
  const hiddenCount =
    preview.dangerous_statements_total - preview.dangerous_statements.length;
  return confirmImportStep({
    title: "确认执行高危语句",
    width: 560,
    content: (
      <div>
        <p style={{ marginBottom: 8 }}>
          SQL 文件中包含可能造成数据或整库不可恢复丢失的语句，是否仍要导入？
        </p>
        <ul
          style={{
            paddingLeft: 20,
            margin: 0,
            maxHeight: 220,
            overflow: "auto",
          }}
        >
          {preview.dangerous_statements.map((stmt) => (
            <li
              key={stmt.statement_index}
              style={{
                fontFamily: "monospace",
                fontSize: 12,
                wordBreak: "break-all",
              }}
            >
              第 {stmt.statement_index} 条/批：{stmt.statement_preview}
            </li>
          ))}
        </ul>
        {hiddenCount > 0 ? (
          <Text type="secondary" style={{ fontSize: 12 }}>
            另有 {hiddenCount} 条高危语句未展开显示。
          </Text>
        ) : null}
      </div>
    ),
    okText: "仍要导入",
    okType: "danger",
    cancelText: "取消",
  });
}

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
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [exportOptions, setExportOptions] = useState({
    database: DEFAULT_EXPORT_OPTIONS,
    table: DEFAULT_EXPORT_OPTIONS,
  });
  const exportScope = exportTable === undefined ? "database" : "table";
  const { includeData, maxRows } = exportOptions[exportScope];
  const exportRowLimitLabel =
    exportScope === "database" ? "每表最多行数" : "最多导出行数";
  const importTask = useSqlFileTask("import");
  const exportTask = useSqlFileTask("export");
  const importing = importTask.active !== null;
  const activeExport = exportTask.active;
  const importInFlightRef = useRef(false);
  const [choosingExportPath, setChoosingExportPath] = useState(false);
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const databaseType = activeConnection?.config.database_type;
  const isClickHouse = databaseType === "clickhouse";
  const [importProgress, setImportProgress] =
    useState<SqlIoProgressPayload | null>(null);
  const [exportProgress, setExportProgress] =
    useState<SqlIoProgressPayload | null>(null);
  const importUnlistenRef = useRef<UnlistenFn | null>(null);
  const exportUnlistenRef = useRef<UnlistenFn | null>(null);

  const cleanupImportListener = useCallback(() => {
    importUnlistenRef.current?.();
    importUnlistenRef.current = null;
  }, []);

  const cleanupExportListener = useCallback(() => {
    exportUnlistenRef.current?.();
    exportUnlistenRef.current = null;
  }, []);

  useEffect(
    () => () => {
      cleanupImportListener();
      cleanupExportListener();
    },
    [cleanupImportListener, cleanupExportListener]
  );

  const prepareSqlFileImport = async () => {
    let readOnly: boolean;
    try {
      readOnly = await isConnectionGloballyReadOnly(
        connId,
        database,
        databaseType
      );
    } catch (e) {
      Modal.error({
        title: "无法导入",
        content: `检查连接只读状态失败：${String(e)}`,
      });
      return;
    }

    if (readOnly) {
      Modal.warning({
        title: "无法导入",
        content: buildImportReadOnlyWarningText(databaseType),
      });
      return;
    }

    const chosen = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "SQL", extensions: ["sql"] }],
    });
    const filePath = Array.isArray(chosen) ? chosen[0] : chosen;
    if (!filePath || typeof filePath !== "string") return;

    const skipDangerConfirm =
      activeConnection?.config.skip_dangerous_sql_confirm === true;
    if (!skipDangerConfirm) {
      let preview: PreviewSqlFileImportResult;
      try {
        preview = await api.previewSqlFileImport(
          databaseType ?? "mysql",
          filePath
        );
      } catch (e) {
        Modal.error({
          title: "导入预检失败",
          content: String(e),
        });
        return;
      }

      if (preview.dangerous_statements_total > 0) {
        const confirmed = await confirmDangerousSqlFileImport(preview);
        if (!confirmed) return;
      }
    }

    let transactional = false;
    const confirmed = await confirmImportStep({
      title: "确认导入 SQL 文件",
      content: (
        <ImportSqlConfirmContent
          databaseType={databaseType}
          onTransactionalChange={(checked) => {
            transactional = checked;
          }}
        />
      ),
      okText: "开始导入",
      okType: "danger",
      width: 520,
    });
    return confirmed ? { filePath, transactional } : undefined;
  };

  const handleImportSqlFile = async () => {
    if (disabled || !connId || importInFlightRef.current) return;
    importInFlightRef.current = true;
    try {
      const prepared = await prepareSqlFileImport();
      if (!prepared) return;
      const { filePath, transactional } = prepared;

      const importId = importTask.start({ transactional });
      try {
        importUnlistenRef.current = await listen<SqlIoProgressPayload>(
          "sql-import-progress",
          (e) => {
            setImportProgress({
              current: e.payload.current,
              total: e.payload.total,
              bytes_read: e.payload.bytes_read,
              bytes_total: e.payload.bytes_total,
            });
          }
        );
      } catch {
        // 监听失败时仍继续导入
      }

      const r = await api.importSqlFile(
        connId,
        database,
        filePath,
        importId,
        transactional
      );
      showImportResult(r);
    } catch (e) {
      if (String(e).includes("导入已中断")) {
        Modal.warning({ title: "导入已中断", content: String(e) });
      } else {
        Modal.error({ content: String(e) });
      }
      return;
    } finally {
      importInFlightRef.current = false;
      importTask.finish();
      setImportProgress(null);
      cleanupImportListener();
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

  const handleOpenExportModal = useCallback(() => {
    if (disabled || !connId) return;
    setExportModalOpen(true);
  }, [connId, disabled]);

  const closeExportModal = () => {
    if (exportTable !== undefined) {
      setExportOptions((options) => ({
        ...options,
        table: DEFAULT_EXPORT_OPTIONS,
      }));
      onCloseTableExport?.();
    } else {
      setExportModalOpen(false);
    }
  };

  const handleExportConfirm = async () => {
    if (!connId || activeExport || choosingExportPath) return;
    if (exportTable === undefined && disabled) return;

    const tableFileName = exportTable?.replace(/[<>:"/\\|?*\p{Cc}]/gu, "_");
    const defaultPath =
      tableFileName === undefined
        ? `${database}_export.sql`
        : `${tableFileName}.sql`;
    let outPath: string | null;
    setChoosingExportPath(true);
    try {
      outPath = await save({
        defaultPath,
        filters: [{ name: "SQL", extensions: ["sql"] }],
      });
    } catch (e) {
      Modal.error({ title: "无法选择保存路径", content: String(e) });
      return;
    } finally {
      setChoosingExportPath(false);
    }
    if (!outPath || typeof outPath !== "string") return;

    closeExportModal();
    const exportId = exportTask.start({ table: exportTable });
    cleanupExportListener();
    setExportProgress(null);
    try {
      exportUnlistenRef.current = await listen<SqlIoProgressPayload>(
        "sql-export-progress",
        (e) => {
          setExportProgress({
            current: e.payload.current,
            total: e.payload.total,
          });
        }
      );
    } catch {
      // 无进度时仍可导出
    }

    try {
      const r = await api.exportDatabaseToFile(
        connId,
        database,
        outPath,
        includeData,
        maxRows,
        exportId,
        exportTable
      );
      Modal.success({
        content:
          exportTable === undefined
            ? `已导出：表 ${r.tables_exported}、视图 ${r.views_exported}、触发器 ${r.triggers_exported}、事件 ${r.events_exported}，INSERT 行数约 ${r.insert_rows}，耗时 ${r.elapsed_ms}ms`
            : `已导出表「${exportTable}」${includeData ? `，共 ${r.insert_rows} 行数据` : "的结构"}。`,
      });
    } catch (e) {
      if (String(e).includes("导出已取消")) {
        Modal.warning({
          title: "导出已取消",
          content: "已停止导出，未写入不完整的目标文件。",
        });
        return;
      }
      Modal.error({
        title: "导出失败",
        content: String(e),
      });
    } finally {
      exportTask.finish();
      setExportProgress(null);
      cleanupExportListener();
    }
  };

  const importBlocked = disabled || !connId;
  const importPct = sqlIoProgressPercent(importProgress);
  const importStreaming =
    importing &&
    importProgress !== null &&
    importProgress.total === 0 &&
    importProgress.bytes_total !== undefined &&
    importProgress.bytes_total > 0;
  const importParsing =
    importing &&
    importProgress !== null &&
    importProgress.total === 0 &&
    !importStreaming;
  const importExecuting =
    importing && importProgress !== null && importProgress.total > 0;

  const exportPct = sqlIoProgressPercent(exportProgress);

  return (
    <>
      <Space size={4}>
        <Tooltip
          title={
            importBlocked
              ? "请先连接数据库"
              : "导入 .sql 文件并执行（当前库上下文）"
          }
        >
          <Button
            type="default"
            size="small"
            icon={<ImportOutlined />}
            aria-label="导入 SQL 文件"
            disabled={importBlocked || importing}
            onClick={() => void handleImportSqlFile()}
          />
        </Tooltip>
        <Tooltip
          title={importBlocked ? "请先连接数据库" : "导出当前数据库为 .sql"}
        >
          <Button
            type="default"
            size="small"
            icon={<ExportOutlined />}
            loading={activeExport !== null}
            disabled={importBlocked}
            onClick={handleOpenExportModal}
          />
        </Tooltip>
      </Space>

      <Modal
        title="正在导入 SQL"
        open={importing}
        footer={
          <Button
            danger
            loading={importTask.canceling}
            onClick={() => void importTask.cancel()}
          >
            中断导入
          </Button>
        }
        closable={false}
        maskClosable={false}
        destroyOnHidden
      >
        <Text type="secondary" style={{ display: "block", marginBottom: 12 }}>
          {importTask.canceling
            ? importTask.active?.transactional
              ? "正在中断导入并回滚事务，等待当前语句停止…"
              : "正在中断导入，等待当前语句停止…"
            : importTask.active?.transactional
              ? "当前已开启整体事务：失败或中断时将整体回滚，请勿关闭应用。"
              : "大文件解析与执行可能需较长时间，请勿关闭应用。"}
        </Text>
        {importParsing ? (
          <>
            <Progress percent={0} status="active" showInfo={false} />
            <Text
              type="secondary"
              style={{ fontSize: 12, marginTop: 8, display: "block" }}
            >
              正在读取 SQL 文件…
            </Text>
          </>
        ) : importStreaming && importPct !== undefined ? (
          <>
            <Progress percent={importPct} status="active" />
            <Text
              type="secondary"
              style={{ fontSize: 12, marginTop: 8, display: "block" }}
            >
              已执行 {importProgress!.current} 条语句（已读取{" "}
              {formatSqlIoBytes(importProgress!.bytes_read ?? 0)} /{" "}
              {formatSqlIoBytes(importProgress!.bytes_total!)}）
            </Text>
          </>
        ) : importExecuting && importPct !== undefined ? (
          <>
            <Progress percent={importPct} status="active" />
            <Text
              type="secondary"
              style={{ fontSize: 12, marginTop: 8, display: "block" }}
            >
              已执行 {importProgress!.current} / {importProgress!.total} 条语句
            </Text>
          </>
        ) : (
          <div style={{ textAlign: "center", padding: 16 }}>
            <Spin />
            {!importTask.canceling && <div>连接并准备…</div>}
          </div>
        )}
      </Modal>

      <Modal
        title="正在导出 SQL"
        open={activeExport !== null}
        footer={
          <Button
            danger
            loading={exportTask.canceling}
            onClick={() => void exportTask.cancel()}
          >
            取消导出
          </Button>
        }
        closable={false}
        maskClosable={false}
        destroyOnHidden
      >
        <Text type="secondary" style={{ display: "block", marginBottom: 12 }}>
          {exportTask.canceling
            ? "正在中断导出…"
            : activeExport?.table === undefined
              ? "正在导出表 / 视图 / 数据 / 触发器等对象，请勿关闭应用。"
              : `正在导出表「${activeExport.table}」，请勿关闭应用。`}
        </Text>
        {exportPct !== undefined ? (
          <>
            <Progress percent={exportPct} status="active" />
            {exportProgress && exportProgress.total > 0 ? (
              <Text
                type="secondary"
                style={{ fontSize: 12, marginTop: 8, display: "block" }}
              >
                进度 {exportProgress.current} / {exportProgress.total}
                （按表、视图和对象分步； 大表写入较慢时数字会暂时停留）
              </Text>
            ) : null}
          </>
        ) : (
          <div style={{ textAlign: "center", padding: 16 }}>
            <Spin />
            {!exportTask.canceling && <div>准备导出…</div>}
          </div>
        )}
      </Modal>

      <Modal
        title={
          exportTable === undefined
            ? `导出数据库「${database}」`
            : `导出表「${exportTable}」`
        }
        open={exportModalOpen || exportTable !== undefined}
        okText="选择保存路径"
        confirmLoading={choosingExportPath}
        cancelButtonProps={{ disabled: choosingExportPath }}
        closable={!choosingExportPath}
        keyboard={!choosingExportPath}
        maskClosable={!choosingExportPath}
        onOk={() => void handleExportConfirm()}
        onCancel={closeExportModal}
        destroyOnHidden
      >
        <Space direction="vertical" style={{ width: "100%" }}>
          <Text type="secondary" style={{ fontSize: 12 }}>
            {exportTable === undefined
              ? buildExportSqlDescription(databaseType)
              : "将表结构保存为 SQL 文件，可同时导出数据。"}
          </Text>
          <Checkbox
            checked={includeData}
            onChange={(e) => {
              const checked = e.target.checked;
              setExportOptions((options) => ({
                ...options,
                [exportScope]: {
                  ...options[exportScope],
                  includeData: checked,
                },
              }));
            }}
          >
            {isClickHouse
              ? "同时导出表数据（INSERT ... FORMAT Values）"
              : "同时导出表数据（INSERT）"}
          </Checkbox>
          <div>
            <Text style={{ marginRight: 8 }}>{exportRowLimitLabel}</Text>
            <InputNumber
              aria-label={exportRowLimitLabel}
              min={1}
              max={1_000_000}
              precision={0}
              value={maxRows}
              onChange={(value) =>
                setExportOptions((options) => ({
                  ...options,
                  [exportScope]: {
                    ...options[exportScope],
                    maxRows: value ?? DEFAULT_EXPORT_OPTIONS.maxRows,
                  },
                }))
              }
              disabled={!includeData}
            />
          </div>
        </Space>
      </Modal>
    </>
  );
}
