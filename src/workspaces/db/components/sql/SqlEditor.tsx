import {
  useState,
  useRef,
  useEffect,
  useLayoutEffect,
  useMemo,
  useCallback,
} from "react";
import { useShallow } from "zustand/react/shallow";
import {
  AlignLeft,
  Ban,
  CirclePlay,
  FileSearch,
  Loader2,
  Save,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { cn } from "@/lib/utils";
import Editor, { type OnMount } from "@monaco-editor/react";
import type { editor } from "monaco-editor";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { SqlStatementResult } from "../../stores/databaseStoreState";
import { useThemeStore } from "../../stores/themeStore";
import { useSavedSqlStore } from "../../stores/savedSqlStore";
import {
  filterSavedSqlByConnectionKey,
  savedSqlConnectionKey,
} from "../../utils/savedSqlConnection";
import { IconButton } from "../common/IconButton";
import { OptionSelect } from "@/components/ui/option-select";
import { SavedSqlDropdown } from "../database/SavedSqlDropdown";
import { SqlResultPanel } from "./SqlResultPanel";
import * as api from "../../services/tauriCommands";
import type { SqlExecuteResult } from "../../types";
import { splitSqlStatements } from "../../utils/sqlUtils";
import { setupMonacoEditor } from "../../utils/monacoSetup";
import { registerSqlEditorCompletion } from "../../utils/sqlCompletionEditor";
import { useSqlCompletionMetadata } from "../../hooks/useSqlCompletionMetadata";
import { invalidateSqlCompletion } from "../../utils/sqlCompletionInvalidation";
import { tokenizeSql } from "../../utils/sqlCompletionTokenizer";

setupMonacoEditor();
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import {
  assertCsvRowWithinLimit,
  exportExcelWithDialog,
} from "../../utils/excelExport";
import { listDangerousSqlStatements } from "../../utils/dangerousSql";
import { listUnqualifiedSqlServerNames } from "../../utils/sqlServerUnqualifiedNames";
import { supportsExplainAnalyze } from "../../utils/mysqlVersion";
import {
  resultCacheController,
  estimateResultBytes,
} from "../../utils/resultCacheBudget";
import { formatSql } from "../../utils/sqlFormat";
import { useDbWorkspaceActive } from "../../workspaceContext";
import { toast } from "../../utils/toast";

const EMPTY_STATEMENT_RESULTS: SqlStatementResult[] = [];
// EXPLAIN 只有前端归属标识，后端未登记可取消的查询令牌。
const EXPLAIN_REQUEST_PREFIX = "explain:";
let executionSequence = 0;

/** 执行前等待用户确认的事项。 */
type PendingConfirm =
  | { kind: "dangerous"; statements: string[] }
  | {
      kind: "defaultSchema";
      names: string[];
      schema: string;
      /** 账号的默认 schema；读取失败时为 null。 */
      defaultSchema: string | null;
    };

const defaultSchemaLabel = ({
  defaultSchema,
}: {
  defaultSchema: string | null;
}) => (defaultSchema ? `默认 schema「${defaultSchema}」` : "账号的默认 schema");

export interface SqlEditorProps {
  /** 独立 SQL 标签页 id，提供时从 store 读写内容 */
  tabId?: string;
}

export function SqlEditor({ tabId }: SqlEditorProps) {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const connId = activeConnection?.connId ?? "";
  const {
    databases,
    selectedDatabase,
    tabDatabase,
    contentFromStore,
    tabResult,
    tabExecuting,
    tabExplainExecuting,
    setSqlTabContent,
    setSqlTabDatabase,
    setSqlTabResult,
    setSqlTabActiveResult,
    setSqlTabExecution,
  } = useDatabaseStore(
    useShallow((s) => ({
      databases: s.databases,
      selectedDatabase: s.selectedDatabase,
      tabDatabase: tabId
        ? (s.connectionStates[connId]?.sqlTabDatabases?.[tabId] ?? null)
        : null,
      contentFromStore: tabId ? (s.sqlTabContents[tabId] ?? "") : undefined,
      tabResult: tabId ? s.sqlTabResults[tabId] : null,
      tabExecuting: tabId ? !!s.sqlTabExecutions[tabId] : false,
      tabExplainExecuting: tabId
        ? Boolean(
            s.sqlTabExecutions[tabId]?.executionId?.startsWith(
              EXPLAIN_REQUEST_PREFIX
            )
          )
        : false,
      setSqlTabContent: s.setSqlTabContent,
      setSqlTabDatabase: s.setSqlTabDatabase,
      setSqlTabResult: s.setSqlTabResult,
      setSqlTabActiveResult: s.setSqlTabActiveResult,
      setSqlTabExecution: s.setSqlTabExecution,
    }))
  );
  const themeMode = useThemeStore((s) => s.mode);
  const { add: addSavedSql, getAll: getSavedSqlList } = useSavedSqlStore();

  /** 表内嵌 SQL（无 tabId）的本地选择；独立 SQL 标签页的选择存于 store，切换标签不丢失 */
  const [localDatabase, setLocalDatabase] = useState(selectedDatabase);
  const currentDb = tabId ? tabDatabase : localDatabase;
  /** 标签所选的库已被删除：保留原选择并拒绝执行，不换用其他库。列表为空时视为未加载。 */
  const databaseMissing =
    !!tabId &&
    currentDb !== null &&
    databases.length > 0 &&
    !databases.includes(currentDb);
  /** 表内嵌 SQL（无 tabId）的本地执行中状态；独立 SQL 标签页从 store 读取，切换标签不丢失 */
  const [localExecuting, setLocalExecuting] = useState(false);
  const [saveModalOpen, setSaveModalOpen] = useState(false);
  const [saveModalName, setSaveModalName] = useState("");
  /** 连接或库切换时预取，用于禁用不兼容的 EXPLAIN ANALYZE */
  const [prefetchedVersion, setPrefetchedVersion] = useState<string | null>(
    null
  );
  /** 已完成版本探测的 connId+db key；不一致时视为仍在探测 */
  const [prefetchedVersionReadyKey, setPrefetchedVersionReadyKey] =
    useState("");
  const editorRef = useRef<editor.IStandaloneCodeEditor | null>(null);
  const [editorReady, setEditorReady] = useState(false);
  const workspaceActive = useDbWorkspaceActive();

  useEffect(() => {
    if (!workspaceActive || !editorReady) return;
    const frameId = requestAnimationFrame(() => {
      editorRef.current?.layout?.();
    });
    return () => cancelAnimationFrame(frameId);
  }, [workspaceActive, editorReady]);
  /** 当前执行归属标识；普通查询兼作取消令牌，EXPLAIN 前缀仅在前端使用。 */
  const currentExecutionIdRef = useRef<string | null>(null);

  const databaseType = normalizeDatabaseType(
    activeConnection?.config.database_type
  );
  const {
    databaseLabel,
    databaseObjectNoun,
    explainAnalyze,
    queryCancellation,
  } = getDatabaseCapabilities(databaseType);
  const databaseContextNoun =
    databaseObjectNoun === "schema" ? "schema" : "数据库";
  const versionProbeKey = `${connId}::${currentDb ?? ""}`;
  const prefetchedVersionLoading =
    !!connId && prefetchedVersionReadyKey !== versionProbeKey;

  // 独立 SQL 标签页：从 store 读取执行结果（切换 tab 时保留）；表内嵌 SQL：使用本地 state
  const [localResult, setLocalResult] = useState<SqlExecuteResult | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [localStatementResults, setLocalStatementResults] = useState<
    SqlStatementResult[]
  >([]);
  const [localActiveResultIndex, setLocalActiveResultIndex] = useState(0);

  const localExecutionCleanupRef = useRef<(() => void) | null>(null);
  const localOwnedResultsRef = useRef<SqlStatementResult[]>([]);
  const localVisibleReleaseRef = useRef<(() => void) | null>(null);
  const localMountedRef = useRef(true);
  const clearLocalResults = useCallback(() => {
    localExecutionCleanupRef.current?.();
    localExecutionCleanupRef.current = null;
    localOwnedResultsRef.current.forEach((entry) => {
      if (entry.cacheKey) resultCacheController.remove(entry.cacheKey);
      if (entry.result) entry.result.rows = [];
    });
    localOwnedResultsRef.current = [];
    localVisibleReleaseRef.current?.();
    localVisibleReleaseRef.current = null;
  }, []);
  useEffect(() => {
    localMountedRef.current = true;
    return () => {
      localMountedRef.current = false;
      if (!tabId) {
        currentExecutionIdRef.current = null;
        clearLocalResults();
      }
    };
  }, [tabId, connId, clearLocalResults]);

  const statementResults = tabId
    ? (tabResult?.statementResults ?? EMPTY_STATEMENT_RESULTS)
    : localStatementResults;
  const activeResultIndex = tabId
    ? (tabResult?.activeResultIndex ?? 0)
    : localActiveResultIndex;
  const activeStatement = statementResults[activeResultIndex];
  const result = activeStatement
    ? activeStatement.result
    : tabId
      ? (tabResult?.result ?? null)
      : localResult;
  const resultEvicted = activeStatement?.retention === "evicted";
  const error = activeStatement
    ? activeStatement.error
    : tabId
      ? (tabResult?.error ?? null)
      : localError;
  // 独立 SQL 标签页：执行中状态存于 store，切换标签（组件卸载重挂载）后仍能显示执行中并可停止
  const executing = tabId ? tabExecuting : localExecuting;
  const explainExecuting =
    executing &&
    (tabId
      ? tabExplainExecuting
      : Boolean(
          currentExecutionIdRef.current?.startsWith(EXPLAIN_REQUEST_PREFIX)
        ));

  const exportGenerationRef = useRef(0);
  const exportControllersRef = useRef(new Set<AbortController>());
  useLayoutEffect(() => {
    exportGenerationRef.current += 1;
  }, [
    result,
    activeStatement,
    activeResultIndex,
    connId,
    currentDb,
    tabId,
    executing,
  ]);
  useEffect(() => {
    const controllers = exportControllersRef.current;
    return () => {
      for (const controller of controllers) controller.abort();
      controllers.clear();
    };
  }, []);

  const handleResultTabChange = useCallback(
    (index: number) => {
      if (tabId && connId) {
        setSqlTabActiveResult(connId, tabId, index);
      } else {
        const selected = localOwnedResultsRef.current[index];
        const release =
          selected?.cacheKey && selected.retention !== "evicted"
            ? resultCacheController.pin(selected.cacheKey)
            : null;
        if (selected?.cacheKey) resultCacheController.touch(selected.cacheKey);
        localVisibleReleaseRef.current?.();
        localVisibleReleaseRef.current = release;
        setLocalActiveResultIndex(index);
      }
    },
    [tabId, connId, setSqlTabActiveResult]
  );

  /** 标记执行归属：tab 模式写入 store（跨卸载保留），表内嵌模式用本地 state。 */
  const markExecution = useCallback(
    (cid: string, execution: { executionId: string | null } | null) => {
      currentExecutionIdRef.current = execution?.executionId ?? null;
      if (tabId && cid) {
        setSqlTabExecution(cid, tabId, execution);
      } else {
        setLocalExecuting(execution !== null);
      }
    },
    [tabId, setSqlTabExecution]
  );

  const isCurrentExecution = useCallback(
    (cid: string, executionId: string | null) =>
      tabId
        ? useDatabaseStore.getState().connectionStates[cid]?.sqlTabExecutions[
            tabId
          ]?.executionId === executionId
        : currentExecutionIdRef.current === executionId,
    [tabId]
  );

  useEffect(() => {
    if (!connId) {
      setPrefetchedVersion(null);
      setPrefetchedVersionReadyKey("");
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const info = await api.getSessionInfoCached(connId, currentDb);
        if (!cancelled) {
          setPrefetchedVersion(info.version);
        }
      } catch {
        if (!cancelled) {
          setPrefetchedVersion(null);
        }
      } finally {
        if (!cancelled) {
          setPrefetchedVersionReadyKey(versionProbeKey);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [connId, currentDb, versionProbeKey]);

  const explainAnalyzeSupported = useMemo(
    () =>
      explainAnalyze === "byVersion"
        ? supportsExplainAnalyze(prefetchedVersion ?? "")
        : explainAnalyze === "always",
    [explainAnalyze, prefetchedVersion]
  );

  const handleContentChange = useCallback(
    (value: string | undefined) => {
      if (tabId && connId) {
        setSqlTabContent(connId, tabId, value ?? "");
      }
    },
    [tabId, connId, setSqlTabContent]
  );

  // 使用 ref 保存最新的执行参数，解决 Monaco addAction 闭包过期问题
  const execParamsRef = useRef({ connId, currentDb, databaseMissing });
  useEffect(() => {
    execParamsRef.current = { connId, currentDb, databaseMissing };
  }, [connId, currentDb, databaseMissing]);

  /** 所选库已不存在时提示并返回 true，调用方应放弃执行。 */
  const rejectMissingDatabase = useCallback(() => {
    const { currentDb: db, databaseMissing: missing } = execParamsRef.current;
    if (missing)
      toast.error(
        `${databaseContextNoun}「${db}」已不存在，请重新选择后再执行`
      );
    return missing;
  }, [databaseContextNoun]);

  // 无连接时保留最后已知方言；绑定在 render 时即切到当前 key。
  const completionDialectRef = useRef(databaseType);
  if (connId) completionDialectRef.current = databaseType;
  const completionMetadata = useSqlCompletionMetadata(
    connId,
    currentDb,
    completionDialectRef.current,
    tabId
  );
  const completionMetadataRef = useRef(completionMetadata);
  completionMetadataRef.current = completionMetadata;

  const savedList = getSavedSqlList();
  const currentSavedSqlKey = useMemo(
    () =>
      activeConnection ? savedSqlConnectionKey(activeConnection.config) : "",
    [activeConnection]
  );
  const savedListForCurrent = useMemo(
    () => filterSavedSqlByConnectionKey(savedList, currentSavedSqlKey),
    [savedList, currentSavedSqlKey]
  );

  const handleSaveSql = useCallback(() => {
    if (!connId || !activeConnection) {
      toast.warning("请先建立数据库连接后再保存 SQL");
      return;
    }
    const sql = editorRef.current?.getValue()?.trim() ?? "";
    if (!sql) return;
    setSaveModalName("");
    setSaveModalOpen(true);
  }, [connId, activeConnection]);

  const handleSaveModalOk = useCallback(() => {
    if (!activeConnection) return;
    const sql = editorRef.current?.getValue()?.trim() ?? "";
    if (!sql) return;
    addSavedSql(
      saveModalName.trim() || `SQL ${savedListForCurrent.length + 1}`,
      sql,
      activeConnection.config
    );
    setSaveModalOpen(false);
    setSaveModalName("");
  }, [
    addSavedSql,
    saveModalName,
    savedListForCurrent.length,
    activeConnection,
  ]);

  /** 取编辑器选中内容，否则全文（与执行逻辑一致） */
  const getEditorSqlSnippet = useCallback((): string => {
    const ed = editorRef.current;
    if (!ed) return "";
    const selection = ed.getSelection();
    const sql =
      selection && !selection.isEmpty()
        ? (ed.getModel()?.getValueInRange(selection) ?? "")
        : ed.getValue();
    return sql.trim();
  }, []);

  const handleFormatSql = useCallback(() => {
    const ed = editorRef.current;
    const model = ed?.getModel();
    if (!ed || !model) return;

    const selection = ed.getSelection();
    const hasSelection = !!selection && !selection.isEmpty();
    const sql = hasSelection
      ? (model.getValueInRange(selection) ?? "")
      : model.getValue();

    if (!sql.trim()) {
      toast.warning("请先输入或选中要美化的 SQL");
      return;
    }

    try {
      const formatted = formatSql(sql, {
        dialect: completionDialectRef.current,
      });
      const range = hasSelection ? selection! : model.getFullModelRange();
      ed.executeEdits("format-sql", [{ range, text: formatted }]);
      ed.focus();
    } catch (e) {
      toast.error(`SQL 格式化失败: ${String(e)}`);
    }
  }, []);

  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm | null>(
    null
  );
  const settleConfirmRef = useRef<((confirmed: boolean) => void) | null>(null);
  const settleConfirm = useCallback((confirmed: boolean) => {
    settleConfirmRef.current?.(confirmed);
    settleConfirmRef.current = null;
    setPendingConfirm(null);
  }, []);
  const requestConfirm = useCallback(
    (pending: PendingConfirm) => {
      // 再次触发执行时，以新的确认为准。
      settleConfirm(false);
      return new Promise<boolean>((resolve) => {
        settleConfirmRef.current = resolve;
        setPendingConfirm(pending);
      });
    },
    [settleConfirm]
  );
  // 命令面板可在弹窗打开时切换连接或标签，此时视为取消，避免在离开后执行。
  useEffect(() => {
    return () => {
      settleConfirm(false);
      setSaveModalOpen(false);
    };
  }, [connId, settleConfirm]);

  const schemaCheckRef = useRef(0);
  /**
   * SQL Server 不能按会话切换 schema：没有写 schema 的名称会按账号的默认 schema 解析，
   * 与所选 schema 不同时先让用户确认，确认结果为 false 时调用方应放弃执行。
   * 无需检查时返回 null，调用方不必等待，执行状态得以立即登记。
   */
  const confirmDefaultSchema = useCallback(
    (statements: string[]): Promise<boolean> | null => {
      const { connId: cid, currentDb: schema } = execParamsRef.current;
      const check = ++schemaCheckRef.current;
      if (completionDialectRef.current !== "sqlserver" || !schema) return null;
      const names = listUnqualifiedSqlServerNames(statements);
      if (names.length === 0) return null;
      const confirm = async () => {
        const defaultSchema = await api
          .getSessionInfoCached(cid, schema)
          .then((info) => info.default_schema ?? null)
          .catch(() => null);
        // 等待期间已再次触发执行，或切换了连接、schema。
        if (
          check !== schemaCheckRef.current ||
          execParamsRef.current.connId !== cid ||
          execParamsRef.current.currentDb !== schema
        )
          return false;
        if (defaultSchema === schema) return true;
        return requestConfirm({
          kind: "defaultSchema",
          names,
          schema,
          defaultSchema,
        });
      };
      return confirm();
    },
    [requestConfirm]
  );

  const doExplain = useCallback(
    async (analyze: boolean) => {
      const { connId: cid, currentDb: db } = execParamsRef.current;
      if (!cid) return;
      const sql = getEditorSqlSnippet();
      if (!sql) {
        toast.warning("请先输入或选中要解释的 SQL");
        return;
      }
      if (rejectMissingDatabase()) return;
      const schemaConfirm = confirmDefaultSchema([sql]);
      if (schemaConfirm && !(await schemaConfirm)) return;
      const requestId = `${EXPLAIN_REQUEST_PREFIX}${cid}:${tabId ?? "local"}:${++executionSequence}`;
      markExecution(cid, { executionId: requestId });
      if (tabId && cid) {
        setSqlTabResult(cid, tabId, null, null, []);
      } else {
        clearLocalResults();
        setLocalError(null);
        setLocalResult(null);
        setLocalStatementResults([]);
        setLocalActiveResultIndex(0);
      }
      try {
        const res = await api.explainSql(cid, db, sql, analyze);
        if (!isCurrentExecution(cid, requestId)) return;
        if (tabId && cid) {
          setSqlTabResult(cid, tabId, res, null, []);
        } else if (
          localMountedRef.current &&
          execParamsRef.current.connId === cid
        ) {
          const statement: SqlStatementResult = {
            sql: `${analyze ? "EXPLAIN ANALYZE" : "EXPLAIN"} ${sql}`,
            result: res,
            error: null,
            retention: "resident",
            retainedRowCount: res.rows?.length ?? 0,
          };
          const owned = [statement];
          localOwnedResultsRef.current = owned;
          if (res.rows?.length) {
            const key = `${cid}:explain:${++executionSequence}`;
            statement.cacheKey = key;
            localVisibleReleaseRef.current = resultCacheController.pin(key);
            resultCacheController.track({
              key,
              estimatedBytes: estimateResultBytes(res.columns ?? [], res.rows),
              evict: () => {
                res.rows = [];
                statement.retention = "evicted";
                if (
                  localMountedRef.current &&
                  localOwnedResultsRef.current === owned
                )
                  setLocalStatementResults([...owned]);
              },
            });
          }
          setLocalResult(res);
          setLocalStatementResults(owned);
        }
      } catch (e) {
        if (!isCurrentExecution(cid, requestId)) return;
        const err = String(e);
        if (tabId && cid) {
          setSqlTabResult(cid, tabId, null, err, []);
        } else {
          setLocalError(err);
        }
      } finally {
        if (isCurrentExecution(cid, requestId)) markExecution(cid, null);
      }
    },
    [
      getEditorSqlSnippet,
      rejectMissingDatabase,
      confirmDefaultSchema,
      tabId,
      setSqlTabResult,
      markExecution,
      isCurrentExecution,
      clearLocalResults,
    ]
  );

  const doExecute = useCallback(
    async () => {
      const ed = editorRef.current;
      const { connId: cid, currentDb: db } = execParamsRef.current;
      if (!ed || !cid) return;

      const selection = ed.getSelection();
      const rawSql =
        selection && !selection.isEmpty()
          ? (ed.getModel()?.getValueInRange(selection) ?? "")
          : ed.getValue();

      const sql = rawSql.trim();
      if (!sql) return;
      if (rejectMissingDatabase()) return;

      const dialect = completionDialectRef.current;
      const statements = splitSqlStatements(sql, dialect);
      if (statements.length === 0) {
        toast.warning("没有可执行的 SQL 语句");
        return;
      }
      const schemaConfirm = confirmDefaultSchema(statements);
      if (schemaConfirm && !(await schemaConfirm)) return;
      const skipDangerConfirm =
        activeConnection?.config.skip_dangerous_sql_confirm === true;
      const dangerousStmts = listDangerousSqlStatements(statements, dialect);
      if (dangerousStmts.length > 0 && !skipDangerConfirm) {
        const confirmed = await requestConfirm({
          kind: "dangerous",
          statements: dangerousStmts,
        });
        if (!confirmed) return;
      }

      const executionId = `${tabId ?? "local"}-${Date.now()}-${++executionSequence}`;
      markExecution(cid, { executionId });
      if (tabId && cid) {
        setSqlTabResult(cid, tabId, null, null, []);
      } else {
        clearLocalResults();
        setLocalError(null);
        setLocalResult(null);
        setLocalStatementResults([]);
        setLocalActiveResultIndex(0);
      }
      const successfulSql: string[] = [];
      const executionResults: SqlStatementResult[] = [];
      let successfulModification = false;
      let lastResult: SqlExecuteResult | null = null;
      let execError: string | null = null;
      let releaseLatest = null as (() => void) | null;
      let transferred = false;
      let running = true;
      let abandoned = false;
      const discardExecution = () => {
        // 标签页关闭或已开始另一轮执行：后端不得继续执行旧脚本的后续语句。
        if (running && !abandoned) {
          abandoned = true;
          void api.stopSqlScript(cid, executionId).catch(() => {});
        }
        executionResults.forEach((entry) => {
          if (entry.cacheKey) resultCacheController.remove(entry.cacheKey);
          if (entry.result) entry.result.rows = [];
          entry.retention = "evicted";
        });
        releaseLatest?.();
        releaseLatest = null;
      };
      const unsubscribe = tabId
        ? useDatabaseStore.subscribe((state) => {
            const owner = state.connectionStates[cid];
            if (
              !owner?.openTabs.some(
                (tab) => tab.type === "sql" && tab.id === tabId
              ) ||
              owner.sqlTabExecutions[tabId]?.executionId !== executionId
            )
              discardExecution();
          })
        : () => {};
      if (!tabId) localExecutionCleanupRef.current = discardExecution;

      try {
        const summary = await api.executeSqlScript(
          cid,
          db,
          statements,
          executionId,
          (res) => {
            const stmt = statements[successfulSql.length];
            if (!res.has_more) successfulSql.push(stmt);
            successfulModification ||= res.result_type === "modify";
            // 快捷键或重挂载可能已开始另一轮执行，旧脚本不得继续或覆盖新结果。
            if (!isCurrentExecution(cid, executionId)) {
              discardExecution();
              return;
            }
            lastResult = res;
            const statement: SqlStatementResult = {
              sql: stmt,
              result: res,
              error: null,
            };
            executionResults.push(statement);
            if (res.rows?.length) {
              const cacheKey = `${cid}:sql:${executionId}:${executionResults.length}`;
              statement.cacheKey = cacheKey;
              statement.retention = "resident";
              statement.retainedRowCount = res.rows.length;
              const release = resultCacheController.pin(cacheKey);
              resultCacheController.track({
                key: cacheKey,
                estimatedBytes: estimateResultBytes(
                  res.columns ?? [],
                  res.rows
                ),
                evict: () => {
                  // 同时清除兼容字段和执行局部变量所引用的结果行。
                  res.rows = [];
                  statement.retention = "evicted";
                  if (
                    !tabId &&
                    localMountedRef.current &&
                    localOwnedResultsRef.current === executionResults
                  ) {
                    setLocalStatementResults([...executionResults]);
                  }
                },
              });
              releaseLatest?.();
              releaseLatest = release;
            }
          }
        );
        if (summary.notice) {
          toast.warning(summary.notice, { duration: 10_000 });
        }
        if (summary.error) throw summary.error;
      } catch (e) {
        execError = String(e);
        executionResults.push({
          sql: statements[successfulSql.length],
          result: null,
          error: execError,
        });
      } finally {
        running = false;
        unsubscribe();
        if (localExecutionCleanupRef.current === discardExecution)
          localExecutionCleanupRef.current = null;
        try {
          // 后端已失效分页缓存；成功的修改结果保守失效连接目录请求，覆盖任意 DDL/DML。
          if (
            successfulModification ||
            successfulSql.some((sql) => {
              const first = tokenizeSql(sql, completionDialectRef.current).find(
                (token) => token.kind !== "comment"
              );
              return (
                !!first &&
                !first.quoted &&
                ["CREATE", "ALTER", "DROP", "RENAME"].includes(
                  first.text.toUpperCase()
                )
              );
            })
          ) {
            invalidateSqlCompletion({ connId: cid, reason: "schema-change" });
          }
          if (isCurrentExecution(cid, executionId)) {
            markExecution(cid, null);
            if (tabId && cid) {
              setSqlTabResult(
                cid,
                tabId,
                lastResult,
                execError,
                successfulSql,
                executionResults
              );
              transferred = true;
              if (execError) {
                setSqlTabActiveResult(cid, tabId, executionResults.length - 1);
              }
            } else {
              localOwnedResultsRef.current = executionResults;
              const selected =
                executionResults[execError ? executionResults.length - 1 : 0];
              localVisibleReleaseRef.current =
                selected?.cacheKey && selected.retention !== "evicted"
                  ? resultCacheController.pin(selected.cacheKey)
                  : null;
              transferred = true;
              setLocalError(execError);
              setLocalResult(lastResult);
              setLocalStatementResults(executionResults);
              setLocalActiveResultIndex(
                execError ? executionResults.length - 1 : 0
              );
            }
          }
        } finally {
          if (!transferred) discardExecution();
          releaseLatest?.();
        }
      }
    },
    [
      rejectMissingDatabase,
      confirmDefaultSchema,
      requestConfirm,
      clearLocalResults,
      tabId,
      setSqlTabResult,
      setSqlTabActiveResult,
      markExecution,
      isCurrentExecution,
      activeConnection?.config.skip_dangerous_sql_confirm,
    ]
  );

  /** 停止：取消当前正在执行的语句（tab 模式从 store 读取令牌，跨卸载仍可停止） */
  const handleStop = useCallback(async () => {
    const { connId: cid } = execParamsRef.current;
    const execId = tabId
      ? (useDatabaseStore.getState().sqlTabExecutions[tabId]?.executionId ??
        null)
      : currentExecutionIdRef.current;
    if (!cid || !execId || execId.startsWith(EXPLAIN_REQUEST_PREFIX)) return;
    if (!queryCancellation) {
      toast.warning(`${databaseLabel} 暂不支持主动取消查询`);
      return;
    }
    try {
      const canceled = await api.cancelQuery(cid, execId);
      if (!isCurrentExecution(cid, execId)) return;
      if (canceled) {
        toast.info("已请求取消当前查询");
      } else {
        toast.warning("查询可能已结束，无需取消");
      }
    } catch (e) {
      if (!isCurrentExecution(cid, execId)) return;
      toast.error(`取消查询失败: ${String(e)}`);
    }
  }, [databaseLabel, queryCancellation, tabId, isCurrentExecution]);

  const tabExecuteNonce = useDatabaseStore((s) =>
    tabId ? ((s.sqlTabExecuteNonce ?? {})[tabId] ?? 0) : 0
  );
  useEffect(() => {
    if (!tabId || !connId || !editorReady || tabExecuting || !tabExecuteNonce) {
      return;
    }
    // 请求可早于 Monaco 挂载；消费后再运行，切换标签不会重复执行。
    const consumed = useDatabaseStore
      .getState()
      .consumeSqlTabExecute(connId, tabId, tabExecuteNonce);
    if (consumed) void doExecute();
  }, [tabExecuteNonce, tabId, connId, editorReady, tabExecuting, doExecute]);

  const completionDisposableRef = useRef<ReturnType<
    typeof registerSqlEditorCompletion
  > | null>(null);
  useLayoutEffect(() => {
    completionDisposableRef.current?.updateBinding();
  }, [completionMetadata]);
  const doExecuteRef = useRef<() => void>(() => {});

  useEffect(() => {
    doExecuteRef.current = () => {
      void doExecute();
    };
  }, [doExecute]);

  const handleEditorMount: OnMount = useCallback(
    (ed: editor.IStandaloneCodeEditor, monaco) => {
      editorRef.current = ed;
      setEditorReady(true);

      ed.addAction({
        id: "execute-sql",
        label: "执行 SQL",
        keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter],
        run: () => {
          doExecuteRef.current();
        },
      });

      completionDisposableRef.current?.dispose();
      completionDisposableRef.current = registerSqlEditorCompletion(
        monaco,
        ed,
        () => completionMetadataRef.current
      );
    },
    []
  );

  useEffect(() => {
    return () => {
      completionDisposableRef.current?.dispose();
      completionDisposableRef.current = null;
    };
  }, []);

  const handleExportSqlExcel = useCallback(async () => {
    if (resultEvicted || !result?.columns?.length || !result.rows?.length) {
      toast.warning("没有可导出的查询结果");
      return;
    }
    const generation = exportGenerationRef.current;
    const controller = new AbortController();
    exportControllersRef.current.add(controller);
    const sourceExecution = tabId
      ? useDatabaseStore.getState().sqlTabExecutions[tabId]
      : undefined;
    let sourceChanged = false;
    const isCurrentSource = (
      state: ReturnType<typeof useDatabaseStore.getState>
    ) =>
      !tabId ||
      (state.activeConnId === connId &&
        state.sqlTabResults[tabId] === tabResult &&
        state.sqlTabExecutions[tabId] === sourceExecution);
    // 订阅同步变更，避免保存返回与 React 提交之间的窗口漏掉切换后又切回。
    const unsubscribe = useDatabaseStore.subscribe((state) => {
      if (!isCurrentSource(state)) sourceChanged = true;
    });
    try {
      const ok = await exportExcelWithDialog(
        "query_result.xlsx",
        async () => {
          if (
            controller.signal.aborted ||
            sourceChanged ||
            !isCurrentSource(useDatabaseStore.getState()) ||
            generation !== exportGenerationRef.current ||
            activeStatement?.retention === "evicted" ||
            !result.rows?.length
          ) {
            throw new Error("查询结果已变化，请重新发起导出");
          }
          unsubscribe();
          assertCsvRowWithinLimit(result.rows.length);
          const release = activeStatement?.cacheKey
            ? resultCacheController.pin(activeStatement.cacheKey)
            : () => {};
          try {
            // 固定整个已保留结果，不受结果表分页及后续缓存行引用替换影响。
            return {
              sheets: [
                {
                  sheet: "query_result",
                  data: [result.columns!, ...result.rows],
                },
              ],
              release,
            };
          } catch (error) {
            release();
            throw error;
          }
        },
        controller.signal
      );
      if (ok && !controller.signal.aborted)
        toast.success("已导出结果为 Excel");
    } catch (e) {
      if (!controller.signal.aborted) toast.error(String(e));
    } finally {
      unsubscribe();
      exportControllersRef.current.delete(controller);
    }
  }, [result, resultEvicted, activeStatement, tabId, connId, tabResult]);

  const analyzeHint = prefetchedVersionLoading
    ? "正在检测数据库版本，请稍候"
    : explainAnalyzeSupported
      ? explainAnalyze === "always"
        ? `EXPLAIN ANALYZE（${databaseLabel}）`
        : "EXPLAIN ANALYZE（MySQL 8.0.18+ / MariaDB 10.7+ 等）"
      : explainAnalyze === "never"
        ? `${databaseLabel} 暂不支持 EXPLAIN ANALYZE，请使用左侧 EXPLAIN`
        : `当前版本「${prefetchedVersion ?? "未知"}」可能不支持 EXPLAIN ANALYZE，请使用左侧 EXPLAIN 或升级实例`;
  const stopHint = explainExecuting
    ? "EXPLAIN 暂不支持取消，请等待执行结束"
    : queryCancellation
      ? `停止当前查询（${queryCancellation}）`
      : `停止当前查询（${databaseLabel} 暂不支持主动取消）`;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="mb-2 flex shrink-0 flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Button
            size="compact-sm"
            disabled={executing}
            onClick={() => void doExecute()}
          >
            {executing ? <Loader2 className="animate-spin" /> : <CirclePlay />}
            执行
          </Button>
          {executing ? (
            <span className="inline-flex" title={stopHint}>
              <Button
                variant="outline"
                size="compact-sm"
                className="border-destructive text-destructive hover:text-destructive"
                disabled={explainExecuting}
                onClick={() => void handleStop()}
              >
                <Ban />
                停止
              </Button>
            </span>
          ) : null}
          <span className="text-[11px] text-muted-foreground">
            Cmd/Ctrl + Enter
          </span>
          <IconButton
            variant="outline"
            label="保存当前 SQL"
            hint={
              !connId || !activeConnection
                ? "请先建立数据库连接"
                : "保存当前 SQL"
            }
            onClick={handleSaveSql}
            disabled={!connId || !activeConnection}
          >
            <Save />
          </IconButton>
          <IconButton
            variant="outline"
            label="美化当前语句或选中内容"
            onClick={handleFormatSql}
          >
            <AlignLeft />
          </IconButton>
          {!tabId && (
            <SavedSqlDropdown
              variant="embedded"
              setEditorSql={(sql) => editorRef.current?.setValue(sql)}
              requestExecute={() => void doExecute()}
            />
          )}
          <IconButton
            variant="outline"
            label="EXPLAIN 当前语句或选中内容"
            onClick={() => void doExplain(false)}
            disabled={!connId || executing}
          >
            <FileSearch />
          </IconButton>
          <span className="inline-flex" title={analyzeHint}>
            <Button
              variant="outline"
              size="compact-sm"
              onClick={() => void doExplain(true)}
              disabled={
                !connId ||
                executing ||
                prefetchedVersionLoading ||
                !explainAnalyzeSupported
              }
            >
              ANALYZE
            </Button>
          </span>
        </div>

        <div className="flex items-center gap-2">
          {databaseMissing ? (
            <span role="alert" className="text-xs text-destructive">
              所选{databaseContextNoun}已不存在
            </span>
          ) : null}
          <span className="text-xs text-muted-foreground">
            {databaseContextNoun}:
          </span>
          <OptionSelect
            aria-label={`执行 SQL 的${databaseContextNoun}`}
            aria-invalid={databaseMissing || undefined}
            className={cn(
              "h-[var(--cs-control-sm)] w-[180px]",
              databaseMissing && "border-destructive"
            )}
            value={currentDb ?? ""}
            onChange={(value) => {
              if (tabId) setSqlTabDatabase(connId, tabId, value || null);
              else setLocalDatabase(value || null);
            }}
            placeholder={`选择${databaseContextNoun}`}
            clearLabel={`不指定${databaseContextNoun}`}
            options={databases.map((db) => ({ value: db, label: db }))}
          />
        </div>
      </div>

      <div className="mb-2 h-[242px] shrink-0 overflow-hidden rounded-md border border-solid border-border">
        <Editor
          height="240px"
          language="sql"
          theme={themeMode === "dark" ? "vs-dark" : "light"}
          value={tabId ? contentFromStore : undefined}
          defaultValue={tabId ? undefined : ""}
          onChange={tabId ? handleContentChange : undefined}
          onMount={handleEditorMount}
          options={{
            fontSize: 13,
            minimap: { enabled: false },
            lineNumbers: "on",
            scrollBeyondLastLine: false,
            wordWrap: "on",
            automaticLayout: true,
            tabSize: 2,
            suggestOnTriggerCharacters: true,
            wordBasedSuggestions: "off",
            quickSuggestions: { other: true, comments: false, strings: false },
            contextmenu: false,
          }}
        />
      </div>

      <SqlResultPanel
        executing={executing}
        statements={statementResults}
        activeIndex={activeResultIndex}
        onActiveIndexChange={handleResultTabChange}
        result={result}
        error={error}
        evicted={resultEvicted}
        onExport={() => void handleExportSqlExcel()}
      />

      {saveModalOpen ? (
        <WorkspaceDialog
          open
          title="保存 SQL"
          panelClassName="max-w-[520px]"
          onClose={() => setSaveModalOpen(false)}
          onConfirm={handleSaveModalOk}
          footer={
            <>
              <Button variant="outline" onClick={() => setSaveModalOpen(false)}>
                取消
              </Button>
              <Button onClick={handleSaveModalOk}>保存</Button>
            </>
          }
        >
          <FormField
            label="名称"
            hint="将绑定到当前连接，避免在其他连接下误加载。"
          >
            {(control) => (
              <Input
                {...control}
                autoFocus
                size="compact"
                placeholder="例如：查询用户列表"
                value={saveModalName}
                onChange={(event) => setSaveModalName(event.target.value)}
              />
            )}
          </FormField>
        </WorkspaceDialog>
      ) : null}

      <ConfirmDialog
        open={pendingConfirm?.kind === "dangerous"}
        title="确认执行高危语句"
        confirmLabel="仍要执行"
        destructive
        onConfirm={() => settleConfirm(true)}
        onCancel={() => settleConfirm(false)}
      >
        <p className="m-0">
          以下语句可能造成数据或整库不可恢复地丢失，是否仍要执行？
        </p>
        <ul className="m-0 max-h-[220px] overflow-auto pl-5 font-mono text-xs [overflow-wrap:anywhere]">
          {pendingConfirm?.kind === "dangerous" &&
            pendingConfirm.statements.map((sql, index) => (
              <li key={index}>
                {sql.length > 500 ? `${sql.slice(0, 500)}…` : sql}
              </li>
            ))}
        </ul>
      </ConfirmDialog>
      {pendingConfirm?.kind === "defaultSchema" ? (
        <ConfirmDialog
          open
          title="所选 schema 不会生效"
          confirmLabel={`仍在${defaultSchemaLabel(pendingConfirm)}中执行`}
          onConfirm={() => settleConfirm(true)}
          onCancel={() => settleConfirm(false)}
        >
          <p className="m-0">
            SQL Server 不能临时切换 schema。以下名称没有写 schema，会在
            {defaultSchemaLabel(pendingConfirm)}中查找或创建，而不是所选的「
            {pendingConfirm.schema}」。如需使用所选 schema，请取消后写成「
            {pendingConfirm.schema}.名称」。
          </p>
          <ul className="m-0 max-h-[220px] overflow-auto pl-5 font-mono text-xs [overflow-wrap:anywhere]">
            {pendingConfirm.names.map((name) => (
              <li key={name}>{name}</li>
            ))}
          </ul>
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
