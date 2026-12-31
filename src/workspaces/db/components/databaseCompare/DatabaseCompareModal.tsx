import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { ArrowLeftRight, Eye, Loader2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { executeDatabaseSync } from "../../services/databaseSync";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import type {
  DatabaseCompareResult,
  DatabaseSyncExecutionResult,
  DatabaseSyncPreview,
  DatabaseSyncProgress,
  DatabaseSyncRequest,
} from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { saveDatabaseCompareWorkbook } from "../../utils/databaseCompareExport";
import { normalizeSyncSelection } from "../../utils/databaseSync";
import { IconButton } from "../common/IconButton";
import { OptionSelect, type SelectOption } from "@/components/ui/option-select";
import { SearchableSelect } from "../common/SearchableSelect";
import { DatabaseCompareResults } from "./DatabaseCompareResults";
import { DatabaseSyncPreviewModal } from "./DatabaseSyncPreviewModal";
import { toast } from "../../utils/toast";

export interface DatabaseCompareModalProps {
  open: boolean;
  onClose: () => void;
}

type Side = "source" | "target";
type LoadingSide = Side | null;

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  if (
    error &&
    typeof error === "object" &&
    "message" in error &&
    typeof error.message === "string"
  ) {
    return error.message;
  }
  return "请求失败，请稍后重试";
}

function syncPlanIdentity(
  request: DatabaseSyncRequest,
  planFingerprint: string
): string {
  return JSON.stringify([request, planFingerprint]);
}

/** 一端的连接与数据库选择。重新选中当前值不算变更，不会清空已有的对比结果。 */
function EndpointSection({
  side,
  connectionId = "",
  connectionOptions,
  connectionPlaceholder,
  connectionDisabled,
  onConnectionChange,
  database,
  databases,
  databaseDisabled,
  loading,
  onDatabaseChange,
}: {
  side: Side;
  connectionId?: string;
  connectionOptions: SelectOption[];
  connectionPlaceholder: string;
  connectionDisabled: boolean;
  onConnectionChange: (connectionId: string) => void;
  database?: string;
  databases: string[];
  databaseDisabled: boolean;
  loading: boolean;
  onDatabaseChange: (database: string) => void;
}) {
  const name = side === "source" ? "源" : "目标";
  return (
    <section
      aria-label={`${name}端`}
      className="flex min-w-0 flex-col gap-3 rounded-md border border-solid border-border p-3"
    >
      <div className="font-semibold">{name}端</div>
      <FormField label={`${name}连接`}>
        {(control) => (
          <OptionSelect
            {...control}
            value={connectionId}
            options={connectionOptions}
            onChange={onConnectionChange}
            disabled={connectionDisabled}
            placeholder={connectionPlaceholder}
          />
        )}
      </FormField>
      <FormField label={`${name}数据库/schema`}>
        {(control) => (
          <SearchableSelect
            {...control}
            values={database ? [database] : []}
            options={databases}
            onSelect={(next) => {
              if (next !== database) onDatabaseChange(next);
            }}
            disabled={databaseDisabled}
            placeholder={loading ? "正在加载…" : "请选择数据库/schema"}
          />
        )}
      </FormField>
    </section>
  );
}

export function DatabaseCompareModal({
  open,
  onClose,
}: DatabaseCompareModalProps) {
  const savedConnections = useConnectionStore(
    (state) => state.savedConnections
  );
  const [sourceConnectionId, setSourceConnectionId] = useState<string>();
  const [targetConnectionId, setTargetConnectionId] = useState<string>();
  const [sourceDatabase, setSourceDatabase] = useState<string>();
  const [targetDatabase, setTargetDatabase] = useState<string>();
  const [sourceDatabases, setSourceDatabases] = useState<string[]>([]);
  const [targetDatabases, setTargetDatabases] = useState<string[]>([]);
  const [loadingSide, setLoadingSide] = useState<LoadingSide>(null);
  const [comparing, setComparing] = useState(false);
  const [comparePending, setComparePending] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [executionLocked, setExecutionLocked] = useState(false);
  const [result, setResult] = useState<DatabaseCompareResult | null>(null);
  const [selectedTableNames, setSelectedTableNames] = useState<string[]>([]);
  const [includeDrops, setIncludeDrops] = useState(false);
  const [syncPreview, setSyncPreview] = useState<DatabaseSyncPreview | null>(
    null
  );
  const [syncRequest, setSyncRequest] = useState<DatabaseSyncRequest | null>(
    null
  );
  const [previewOpen, setPreviewOpen] = useState(false);
  const [executionResult, setExecutionResult] =
    useState<DatabaseSyncExecutionResult | null>(null);
  const [syncProgress, setSyncProgress] = useState<DatabaseSyncProgress | null>(
    null
  );
  const [loadErrors, setLoadErrors] = useState<
    Record<Side, string | null>
  >({ source: null, target: null });
  const [compareError, setCompareError] = useState<string | null>(null);

  const sourceLoadId = useRef(0);
  const targetLoadId = useRef(0);
  const compareId = useRef(0);
  const comparePendingRef = useRef(false);
  const activeCompareRequestId = useRef<number | null>(null);
  const exportId = useRef(0);
  const exportControllersRef = useRef(new Set<AbortController>());
  const previewRequestId = useRef(0);
  const executionRequestId = useRef(0);
  const activeSyncPlanIdentity = useRef<string | null>(null);
  const syncProgressUnlistenRef = useRef<UnlistenFn | null>(null);
  const isMountedRef = useRef(true);
  const executingRef = useRef(false);
  const executionInFlightRef = useRef(false);

  const stopSyncProgressListener = useCallback(() => {
    const unlisten = syncProgressUnlistenRef.current;
    syncProgressUnlistenRef.current = null;
    unlisten?.();
  }, []);

  const clearSyncProgress = useCallback(() => {
    stopSyncProgressListener();
    setSyncProgress(null);
  }, [stopSyncProgressListener]);

  useEffect(() => {
    isMountedRef.current = true;
    const controllers = exportControllersRef.current;
    return () => {
      isMountedRef.current = false;
      for (const controller of controllers) controller.abort();
      controllers.clear();
      stopSyncProgressListener();
    };
  }, [stopSyncProgressListener]);

  const clearSyncPreview = useCallback(() => {
    clearSyncProgress();
    previewRequestId.current += 1;
    executionRequestId.current += 1;
    activeSyncPlanIdentity.current = null;
    executingRef.current = false;
    setPreviewing(false);
    setExecuting(false);
    setSyncPreview(null);
    setSyncRequest(null);
    setExecutionResult(null);
    setPreviewOpen(false);
  }, [clearSyncProgress]);

  const resetSyncState = useCallback(() => {
    clearSyncPreview();
    setSelectedTableNames([]);
    setIncludeDrops(false);
  }, [clearSyncPreview]);

  const resetResult = useCallback(() => {
    compareId.current += 1;
    exportId.current += 1;
    setComparing(false);
    setExporting(false);
    setResult(null);
    setCompareError(null);
    resetSyncState();
  }, [resetSyncState]);

  const resetState = useCallback(() => {
    for (const controller of exportControllersRef.current) controller.abort();
    sourceLoadId.current += 1;
    targetLoadId.current += 1;
    compareId.current += 1;
    activeCompareRequestId.current = null;
    comparePendingRef.current = false;
    exportId.current += 1;
    setSourceConnectionId(undefined);
    setTargetConnectionId(undefined);
    setSourceDatabase(undefined);
    setTargetDatabase(undefined);
    setSourceDatabases([]);
    setTargetDatabases([]);
    setLoadingSide(null);
    setComparing(false);
    setComparePending(false);
    setExporting(false);
    setResult(null);
    setLoadErrors({ source: null, target: null });
    setCompareError(null);
    resetSyncState();
  }, [resetSyncState]);

  useEffect(() => {
    if (!open) resetState();
  }, [open, resetState]);

  const sourceConnection = useMemo(
    () =>
      savedConnections.find(
        (connection) => connection.id === sourceConnectionId
      ),
    [savedConnections, sourceConnectionId]
  );

  const targetConnectionOptions = useMemo(() => {
    if (!sourceConnectionId || !sourceConnection) return [];
    const sourceType = normalizeDatabaseType(sourceConnection.database_type);
    return savedConnections
      .filter(
        (connection) =>
          connection.id &&
          connection.id !== sourceConnectionId &&
          normalizeDatabaseType(connection.database_type) === sourceType
      )
      .map((connection) => ({
        label: connection.name,
        value: connection.id as string,
      }));
  }, [savedConnections, sourceConnection, sourceConnectionId]);

  const sourceConnectionOptions = useMemo(
    () =>
      savedConnections
        .filter((connection) => Boolean(connection.id))
        .map((connection) => ({
          label: connection.name,
          value: connection.id as string,
        })),
    [savedConnections]
  );

  const loadDatabases = useCallback(
    async (side: Side, connectionId: string) => {
      const requestRef = side === "source" ? sourceLoadId : targetLoadId;
      const requestId = ++requestRef.current;
      setLoadingSide(side);
      setLoadErrors((current) => ({ ...current, [side]: null }));
      try {
        const databases = await api.listCompareDatabases(connectionId);
        if (requestRef.current !== requestId) return;
        if (side === "source") setSourceDatabases(databases);
        else setTargetDatabases(databases);
      } catch (requestError) {
        if (requestRef.current !== requestId) return;
        if (side === "source") setSourceDatabases([]);
        else setTargetDatabases([]);
        setLoadErrors((current) => ({
          ...current,
          [side]: `加载${side === "source" ? "源端" : "目标端"}数据库/schema 失败：${errorMessage(requestError)}`,
        }));
      } finally {
        if (requestRef.current === requestId) setLoadingSide(null);
      }
    },
    []
  );

  const handleSourceConnectionChange = useCallback(
    (connectionId: string) => {
      sourceLoadId.current += 1;
      targetLoadId.current += 1;
      setSourceConnectionId(connectionId);
      setSourceDatabase(undefined);
      setSourceDatabases([]);
      setTargetConnectionId(undefined);
      setTargetDatabase(undefined);
      setTargetDatabases([]);
      setLoadErrors({ source: null, target: null });
      resetResult();
      void loadDatabases("source", connectionId);
    },
    [loadDatabases, resetResult]
  );

  const handleTargetConnectionChange = useCallback(
    (connectionId: string) => {
      targetLoadId.current += 1;
      setTargetConnectionId(connectionId);
      setTargetDatabase(undefined);
      setTargetDatabases([]);
      resetResult();
      void loadDatabases("target", connectionId);
    },
    [loadDatabases, resetResult]
  );

  const handleCompare = useCallback(async () => {
    if (
      !sourceConnectionId ||
      !sourceDatabase ||
      !targetConnectionId ||
      !targetDatabase ||
      executingRef.current ||
      comparePendingRef.current
    ) {
      return;
    }
    const requestId = ++compareId.current;
    resetSyncState();
    activeCompareRequestId.current = requestId;
    comparePendingRef.current = true;
    setComparePending(true);
    setComparing(true);
    setCompareError(null);
    setResult(null);
    try {
      const comparison = await api.compareDatabases(
        {
          saved_connection_id: sourceConnectionId,
          database: sourceDatabase,
        },
        {
          saved_connection_id: targetConnectionId,
          database: targetDatabase,
        }
      );
      if (compareId.current === requestId) setResult(comparison);
    } catch (compareError) {
      if (compareId.current === requestId) {
        setCompareError(`数据库对比失败：${errorMessage(compareError)}`);
      }
    } finally {
      if (activeCompareRequestId.current === requestId) {
        activeCompareRequestId.current = null;
        comparePendingRef.current = false;
        setComparePending(false);
      }
      if (compareId.current === requestId) setComparing(false);
    }
  }, [
    resetSyncState,
    sourceConnectionId,
    sourceDatabase,
    targetConnectionId,
    targetDatabase,
  ]);

  const handleExport = useCallback(async () => {
    if (!result) return;
    const requestId = ++exportId.current;
    const resultGeneration = compareId.current;
    const controller = new AbortController();
    exportControllersRef.current.add(controller);
    const isCurrent = () =>
      isMountedRef.current &&
      !controller.signal.aborted &&
      exportId.current === requestId &&
      compareId.current === resultGeneration;
    setExporting(true);
    try {
      const saved = await saveDatabaseCompareWorkbook(result, {
        signal: controller.signal,
        isCurrent,
      });
      if (isCurrent() && saved) {
        toast.success("数据库对比结果已导出");
      }
    } catch (exportError) {
      if (isMountedRef.current && !controller.signal.aborted) {
        toast.error(`导出 Excel 失败：${errorMessage(exportError)}`);
      }
    } finally {
      exportControllersRef.current.delete(controller);
      if (isMountedRef.current && exportId.current === requestId)
        setExporting(false);
    }
  }, [result]);

  const handleSwap = useCallback(() => {
    if (
      !sourceConnectionId ||
      !targetConnectionId ||
      loadingSide !== null ||
      loadErrors.source !== null ||
      loadErrors.target !== null ||
      comparePendingRef.current ||
      exporting ||
      previewing ||
      executingRef.current
    ) {
      return;
    }
    sourceLoadId.current += 1;
    targetLoadId.current += 1;
    setSourceConnectionId(targetConnectionId);
    setTargetConnectionId(sourceConnectionId);
    setSourceDatabase(targetDatabase);
    setTargetDatabase(sourceDatabase);
    setSourceDatabases(targetDatabases);
    setTargetDatabases(sourceDatabases);
    resetResult();
  }, [
    resetResult,
    exporting,
    loadErrors.source,
    loadErrors.target,
    loadingSide,
    previewing,
    sourceConnectionId,
    sourceDatabase,
    sourceDatabases,
    targetConnectionId,
    targetDatabase,
    targetDatabases,
  ]);

  const handleClose = useCallback(() => {
    if (executingRef.current) return;
    resetState();
    onClose();
  }, [onClose, resetState]);

  const validSelectedTableNames = useMemo(
    () =>
      result
        ? normalizeSyncSelection(
            selectedTableNames,
            result.tables,
            includeDrops
          )
        : [],
    [includeDrops, result, selectedTableNames]
  );

  const handleSelectionChange = useCallback(
    (tableNames: string[]) => {
      clearSyncPreview();
      setSelectedTableNames(tableNames);
    },
    [clearSyncPreview]
  );

  const handleIncludeDropsChange = useCallback(
    (checked: boolean) => {
      clearSyncPreview();
      setIncludeDrops(checked);
    },
    [clearSyncPreview]
  );

  const handlePreviewSync = useCallback(async () => {
    if (
      !result ||
      !sourceConnectionId ||
      !sourceDatabase ||
      !targetConnectionId ||
      !targetDatabase ||
      previewing ||
      executingRef.current
    ) {
      return;
    }
    const normalizedSelection = normalizeSyncSelection(
      selectedTableNames,
      result.tables,
      includeDrops
    );
    if (normalizedSelection.length === 0) {
      toast.warning("请至少选择一张可同步的差异表");
      return;
    }
    if (normalizedSelection.length !== new Set(selectedTableNames).size) {
      setSelectedTableNames(normalizedSelection);
      toast.warning("选择中包含不可同步的表，请重新确认");
      return;
    }

    const request: DatabaseSyncRequest = {
      source: {
        saved_connection_id: sourceConnectionId,
        database: sourceDatabase,
      },
      target: {
        saved_connection_id: targetConnectionId,
        database: targetDatabase,
      },
      selected_tables: normalizedSelection,
      include_drops: includeDrops,
    };
    const requestId = ++previewRequestId.current;
    executionRequestId.current += 1;
    activeSyncPlanIdentity.current = null;
    setSyncPreview(null);
    setSyncRequest(null);
    setExecutionResult(null);
    setPreviewOpen(false);
    setPreviewing(true);
    try {
      const preview = await api.previewDatabaseSync(request);
      if (previewRequestId.current === requestId) {
        setSyncRequest(request);
        setSyncPreview(preview);
        activeSyncPlanIdentity.current = syncPlanIdentity(
          request,
          preview.plan_fingerprint
        );
        setPreviewOpen(true);
        toast.success("同步预览已生成；执行前仍需检查并确认 SQL");
      }
    } catch (previewError) {
      if (previewRequestId.current === requestId) {
        toast.error(`生成同步预览失败：${errorMessage(previewError)}`);
      }
    } finally {
      if (previewRequestId.current === requestId) setPreviewing(false);
    }
  }, [
    includeDrops,
    previewing,
    result,
    selectedTableNames,
    sourceConnectionId,
    sourceDatabase,
    targetConnectionId,
    targetDatabase,
  ]);

  const handleExecuteSync = useCallback(async () => {
    if (!syncPreview || !syncRequest || executionInFlightRef.current) return;
    const planFingerprint = syncPreview.plan_fingerprint;
    const identity = syncPlanIdentity(syncRequest, planFingerprint);
    if (activeSyncPlanIdentity.current !== identity) return;

    const requestId = ++executionRequestId.current;
    executingRef.current = true;
    executionInFlightRef.current = true;
    setExecuting(true);
    setExecutionLocked(true);
    setExecutionResult(null);
    clearSyncProgress();
    const isCurrentExecution = () =>
      isMountedRef.current &&
      executionRequestId.current === requestId &&
      activeSyncPlanIdentity.current === identity;
    try {
      let unlisten: UnlistenFn | null = null;
      try {
        unlisten = await listen<DatabaseSyncProgress>(
          "database-sync-progress",
          (event) => {
            if (
              isMountedRef.current &&
              executionRequestId.current === requestId &&
              activeSyncPlanIdentity.current === identity &&
              event.payload.plan_fingerprint === planFingerprint
            ) {
              setSyncProgress(event.payload);
            }
          }
        );
      } catch {
        if (!isCurrentExecution()) return;
        setSyncProgress(null);
      }

      if (!isCurrentExecution()) {
        unlisten?.();
        return;
      }
      if (unlisten) syncProgressUnlistenRef.current = unlisten;

      const execution = await executeDatabaseSync({
        request: syncRequest,
        plan_fingerprint: planFingerprint,
      });
      if (!isCurrentExecution()) return;

      setExecutionResult(execution);
      setSelectedTableNames([]);
      setIncludeDrops(false);
      setSyncRequest(null);
      activeSyncPlanIdentity.current = null;
      if (execution.latest_compare_result) {
        setResult(execution.latest_compare_result);
      }
      if (execution.status === "succeeded") {
        toast.success("数据库结构已同步");
      }
    } catch (executionError) {
      if (!isCurrentExecution()) return;
      activeSyncPlanIdentity.current = null;
      setSyncPreview(null);
      setSyncRequest(null);
      setExecutionResult(null);
      setPreviewOpen(false);
      toast.error(errorMessage(executionError));
    } finally {
      if (!isMountedRef.current) {
        stopSyncProgressListener();
        executionInFlightRef.current = false;
      } else {
        clearSyncProgress();
        executionInFlightRef.current = false;
        setExecutionLocked(false);
        if (executionRequestId.current === requestId) {
          executingRef.current = false;
          setExecuting(false);
        }
      }
    }
  }, [clearSyncProgress, stopSyncProgressListener, syncPreview, syncRequest]);

  const handlePreviewBack = useCallback(() => {
    if (executingRef.current) return;
    clearSyncPreview();
  }, [clearSyncPreview]);

  const handleRecompare = useCallback(() => {
    if (executingRef.current) return;
    const latestCompareResult = executionResult?.latest_compare_result ?? null;
    resetSyncState();
    if (latestCompareResult) {
      setResult(latestCompareResult);
      setCompareError(null);
      return;
    }
    void handleCompare();
  }, [executionResult, handleCompare, resetSyncState]);

  const startDisabled =
    !sourceConnectionId ||
    !sourceDatabase ||
    !targetConnectionId ||
    !targetDatabase ||
    loadingSide !== null ||
    comparePending ||
    exporting ||
    previewing ||
    executing;
  const exportDisabled =
    !result || comparePending || exporting || previewing || executing;
  const previewDisabled =
    !result ||
    validSelectedTableNames.length === 0 ||
    comparePending ||
    exporting ||
    previewing ||
    executing;
  const syncEndpointLocked = previewing || previewOpen || executing;

  const hasDifferences = Boolean(result && result.tables.length > 0);
  const previewLabel = previewing
    ? "正在生成同步预览"
    : `预览同步（${validSelectedTableNames.length}）`;

  return (
    <>
      <WorkspaceDialog
        open={open}
        title="数据库结构对比"
        onClose={handleClose}
        dismissible={!executing}
        panelClassName="max-w-[1120px]"
        footer={
          <>
            <Button
              variant="outline"
              onClick={handleClose}
              disabled={executing}
            >
              关闭
            </Button>
            <Button
              variant="outline"
              onClick={() => void handleExport()}
              disabled={exportDisabled}
              aria-busy={exporting}
            >
              {exporting ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : null}
              导出 Excel
            </Button>
            {hasDifferences ? (
              <Button
                className="min-w-[168px]"
                onClick={() => void handlePreviewSync()}
                disabled={previewDisabled}
                aria-busy={previewing}
              >
                {previewing ? (
                  <Loader2
                    className="animate-spin"
                    data-testid="database-sync-preview-loading-icon"
                    aria-hidden="true"
                  />
                ) : (
                  <Eye aria-hidden="true" />
                )}
                {previewLabel}
              </Button>
            ) : null}
            <Button
              variant={hasDifferences ? "outline" : "default"}
              onClick={() => void handleCompare()}
              disabled={startDisabled}
              aria-busy={comparing}
            >
              {comparing ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : null}
              开始对比
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-4 text-[length:var(--cs-font-size-base)] leading-6">
          <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-3">
            <EndpointSection
              side="source"
              connectionId={sourceConnectionId}
              connectionOptions={sourceConnectionOptions}
              connectionPlaceholder="请选择已保存连接"
              connectionDisabled={syncEndpointLocked}
              onConnectionChange={handleSourceConnectionChange}
              database={sourceDatabase}
              databases={sourceDatabases}
              databaseDisabled={!sourceConnectionId || syncEndpointLocked}
              loading={loadingSide === "source"}
              onDatabaseChange={(database) => {
                setSourceDatabase(database);
                resetResult();
              }}
            />
            <IconButton
              label="交换源端和目标端"
              disabled={
                !sourceConnectionId ||
                !targetConnectionId ||
                loadingSide !== null ||
                loadErrors.source !== null ||
                loadErrors.target !== null ||
                comparePending ||
                exporting ||
                previewing ||
                previewOpen ||
                executing
              }
              onClick={handleSwap}
            >
              <ArrowLeftRight />
            </IconButton>
            <EndpointSection
              side="target"
              connectionId={targetConnectionId}
              connectionOptions={targetConnectionOptions}
              connectionPlaceholder="请选择同类型连接"
              connectionDisabled={
                !sourceConnectionId ||
                loadingSide === "source" ||
                syncEndpointLocked
              }
              onConnectionChange={handleTargetConnectionChange}
              database={targetDatabase}
              databases={targetDatabases}
              databaseDisabled={!targetConnectionId || syncEndpointLocked}
              loading={loadingSide === "target"}
              onDatabaseChange={(database) => {
                setTargetDatabase(database);
                resetResult();
              }}
            />
          </div>

          {(["source", "target"] as const).map((side) => {
            const loadError = loadErrors[side];
            const connectionId =
              side === "source" ? sourceConnectionId : targetConnectionId;
            if (!loadError || !connectionId) return null;
            const sideLabel = side === "source" ? "源端" : "目标端";
            return (
              <Alert key={side} variant="destructive" title={loadError}>
                <Button
                  variant="outline"
                  size="compact-sm"
                  className="mt-1"
                  aria-label={`重试${sideLabel}列表`}
                  onClick={() => void loadDatabases(side, connectionId)}
                  disabled={loadingSide !== null || executing}
                >
                  重试
                </Button>
              </Alert>
            );
          })}

          {compareError ? (
            <Alert variant="destructive" title={compareError}>
              {sourceConnectionId &&
              sourceDatabase &&
              targetConnectionId &&
              targetDatabase ? (
                <Button
                  variant="outline"
                  size="compact-sm"
                  className="mt-1"
                  onClick={() => void handleCompare()}
                  disabled={comparing || executing}
                >
                  重试
                </Button>
              ) : null}
            </Alert>
          ) : null}

          {result ? (
            <DatabaseCompareResults
              result={result}
              disabled={comparePending || exporting || previewing || executing}
              selectedTableNames={selectedTableNames}
              includeDrops={includeDrops}
              onSelectionChange={handleSelectionChange}
              onIncludeDropsChange={handleIncludeDropsChange}
            />
          ) : null}
        </div>
      </WorkspaceDialog>

      {/* 与对比弹窗并列且写在其后，叠放在上层；Escape 只关闭后打开的这一层。 */}
      {result ? (
        <DatabaseSyncPreviewModal
          open={open && previewOpen}
          source={result.source}
          target={result.target}
          preview={syncPreview}
          executionResult={executionResult}
          executing={executing}
          progress={syncProgress}
          executionLocked={executionLocked}
          onBack={handlePreviewBack}
          onConfirm={() => void handleExecuteSync()}
          onRecompare={handleRecompare}
        />
      ) : null}
    </>
  );
}
