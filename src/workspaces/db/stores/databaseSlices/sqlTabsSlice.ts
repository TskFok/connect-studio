// databaseStore 切片：SQL 标签页的内容、结果与执行状态。
import {
  estimateResultBytes,
  resultCacheController,
} from "../../utils/resultCacheBudget";
import type { SqlExecuteResult } from "../../types";
import {
  emptyConnState,
  type ConnectionDatabaseState,
  type OpenTabEntry,
  type SqlStatementResult,
} from "../databaseStoreState";
import { syncCurrentView } from "../databaseStoreView";
import type { DatabaseSlice, DatabaseState } from "./types";
import { beginSelection } from "./requests";
import { useDatabaseStore } from "../databaseStore";

let sqlResultGeneration = 0;

/** 回调只捕获身份，行从当前拥有方读取；同时释放兼容字段和执行上下文的数组别名。 */
function evictSqlResult(connId: string, tabId: string, cacheKey: string) {
  useDatabaseStore.setState((state) => {
    const conn = state.connectionStates[connId];
    const tab = conn?.sqlTabResults[tabId];
    if (!tab) return {};
    let changed = false;
    const statements = tab.statementResults?.map((statement) => {
      if (statement.cacheKey !== cacheKey || statement.retention === "evicted")
        return statement;
      changed = true;
      if (statement.result?.rows) statement.result.rows.length = 0;
      statement.retention = "evicted";
      return {
        ...statement,
        result: statement.result ? { ...statement.result, rows: [] } : null,
      };
    });
    if (!changed) return {};
    const sqlTabResults = {
      ...conn.sqlTabResults,
      [tabId]: {
        ...tab,
        statementResults: statements,
        result: tab.result ? { ...tab.result, rows: tab.result.rows } : null,
      },
    };
    return {
      connectionStates: {
        ...state.connectionStates,
        [connId]: { ...conn, sqlTabResults },
      },
      ...(state.activeConnId === connId ? { sqlTabResults } : {}),
    };
  });
}

type SqlTabsSliceKeys =
  | "openSqlTab"
  | "setSqlTabContent"
  | "setSqlTabDatabase"
  | "setSqlTabResult"
  | "setSqlTabActiveResult"
  | "requestSqlTabExecute"
  | "consumeSqlTabExecute"
  | "setSqlTabExecution";

export const createSqlTabsSlice: DatabaseSlice<SqlTabsSliceKeys> = (
  set,
  get
) => ({
  openSqlTab: (connId: string, initialContent?: string) => {
    beginSelection(connId);
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId] ?? emptyConnState();
    const tabId = `sql-${Date.now()}`;
    const newEntry: OpenTabEntry = { type: "sql", id: tabId };
    const newOpenTabs = [...(state.openTabs ?? []), newEntry];
    const newIdx = newOpenTabs.length - 1;
    const newSqlTabContents = {
      ...(state.sqlTabContents ?? {}),
      [tabId]: initialContent ?? "",
    };
    const updated: ConnectionDatabaseState = {
      ...state,
      openTabs: newOpenTabs,
      activeTabIndex: newIdx,
      sqlTabContents: newSqlTabContents,
      sqlTabDatabases: {
        ...state.sqlTabDatabases,
        [tabId]: state.selectedDatabase,
      },
      viewMode: "tab",
    };
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
      openTabs: newOpenTabs,
      activeTabIndex: newIdx,
      sqlTabContents: newSqlTabContents,
      viewMode: "tab",
    };
    if (activeConnId === connId) {
      Object.assign(res, syncCurrentView(updated));
    }
    set(res);
  },

  setSqlTabContent: (connId: string, tabId: string, content: string) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId] ?? emptyConnState();
    if (state.sqlTabContents[tabId] === content) return;
    const newSqlTabContents = {
      ...(state.sqlTabContents ?? {}),
      [tabId]: content,
    };
    const updated: ConnectionDatabaseState = {
      ...state,
      sqlTabContents: newSqlTabContents,
    };
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
    };
    if (activeConnId === connId) {
      // 编辑草稿不改变选中表或标签；仅同步当前连接的内容，避免重建视图派生状态。
      res.sqlTabContents = newSqlTabContents;
    }
    set(res);
  },

  setSqlTabDatabase: (connId, tabId, database) => {
    set((current) => {
      const state = current.connectionStates[connId];
      if (!state?.openTabs.some((tab) => tab.type === "sql" && tab.id === tabId))
        return current;
      return {
        connectionStates: {
          ...current.connectionStates,
          [connId]: {
            ...state,
            sqlTabDatabases: { ...state.sqlTabDatabases, [tabId]: database },
          },
        },
      };
    });
  },

  setSqlTabResult: (
    connId: string,
    tabId: string,
    result: SqlExecuteResult | null,
    error: string | null,
    executedSqlList: string[],
    statementResults: SqlStatementResult[] = []
  ) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    if (
      !state ||
      !state.openTabs.some((tab) => tab.type === "sql" && tab.id === tabId)
    ) {
      return;
    }
    const generation = ++sqlResultGeneration;
    statementResults = (
      statementResults.length
        ? statementResults
        : result
          ? [{ sql: executedSqlList[0] ?? "", result, error }]
          : []
    ).map((statement, index) => ({
      ...statement,
      cacheKey:
        statement.cacheKey ?? `sql:${connId}:${tabId}:${generation}:${index}`,
      retention: statement.retention ?? "resident",
      retainedRowCount:
        statement.retainedRowCount ?? statement.result?.rows?.length ?? 0,
    }));
    const newSqlTabResults = {
      ...(state.sqlTabResults ?? {}),
      [tabId]: {
        result,
        error,
        executedSqlList,
        statementResults,
        activeResultIndex: 0,
      },
    };
    const updated: ConnectionDatabaseState = {
      ...state,
      sqlTabResults: newSqlTabResults,
    };
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
    };
    if (activeConnId === connId) {
      res.sqlTabResults = newSqlTabResults;
    }
    set(res);
    for (const statement of statementResults) {
      if (
        !statement.result?.rows ||
        !statement.result.columns ||
        statement.retention === "evicted" ||
        !statement.cacheKey
      )
        continue;
      const key = statement.cacheKey;
      if (
        resultCacheController.transfer(key, () =>
          evictSqlResult(connId, tabId, key)
        )
      )
        continue;
      resultCacheController.track({
        key,
        estimatedBytes: estimateResultBytes(
          statement.result.columns,
          statement.result.rows
        ),
        evict: () => evictSqlResult(connId, tabId, key),
      });
    }
  },

  setSqlTabActiveResult: (connId, tabId, index) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    const current = state?.sqlTabResults[tabId];
    if (
      !state ||
      !current ||
      !state.openTabs.some((tab) => tab.type === "sql" && tab.id === tabId) ||
      !Number.isInteger(index) ||
      index < 0 ||
      index >= (current.statementResults?.length ?? 0) ||
      current.activeResultIndex === index
    ) {
      return;
    }
    const sqlTabResults = {
      ...state.sqlTabResults,
      [tabId]: { ...current, activeResultIndex: index },
    };
    const res: Partial<DatabaseState> = {
      connectionStates: {
        ...connectionStates,
        [connId]: { ...state, sqlTabResults },
      },
    };
    if (activeConnId === connId) {
      res.sqlTabResults = sqlTabResults;
    }
    set(res);
  },

  requestSqlTabExecute: (connId: string, tabId: string) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    const openTabs = state?.openTabs ?? [];
    if (
      !state ||
      !tabId ||
      !openTabs.some((t) => t.type === "sql" && t.id === tabId)
    ) {
      return;
    }
    const prev = state.sqlTabExecuteNonce ?? {};
    const newSqlTabExecuteNonce = { ...prev, [tabId]: (prev[tabId] ?? 0) + 1 };
    const updated: ConnectionDatabaseState = {
      ...state,
      sqlTabExecuteNonce: newSqlTabExecuteNonce,
    };
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
    };
    if (activeConnId === connId) {
      Object.assign(res, syncCurrentView(updated));
    }
    set(res);
  },

  consumeSqlTabExecute: (connId, tabId, nonce) => {
    let consumed = false;
    set((current) => {
      const state = current.connectionStates[connId];
      if (
        !state ||
        nonce <= 0 ||
        state.sqlTabExecuteNonce[tabId] !== nonce ||
        !state.openTabs.some((tab) => tab.type === "sql" && tab.id === tabId)
      ) {
        return current;
      }
      consumed = true;
      const sqlTabExecuteNonce = { ...state.sqlTabExecuteNonce, [tabId]: 0 };
      return {
        connectionStates: {
          ...current.connectionStates,
          [connId]: { ...state, sqlTabExecuteNonce },
        },
        ...(current.activeConnId === connId ? { sqlTabExecuteNonce } : {}),
      };
    });
    return consumed;
  },

  setSqlTabExecution: (
    connId: string,
    tabId: string,
    execution: { executionId: string | null } | null
  ) => {
    const { connectionStates, activeConnId } = get();
    const state = connectionStates[connId];
    if (!state || !tabId) return;
    const prev = state.sqlTabExecutions ?? {};
    const newSqlTabExecutions = { ...prev };
    if (execution) {
      // 仅为仍打开的 SQL 标签登记执行中状态，避免标签关闭后残留
      const openTabs = state.openTabs ?? [];
      if (!openTabs.some((t) => t.type === "sql" && t.id === tabId)) return;
      newSqlTabExecutions[tabId] = execution;
    } else {
      delete newSqlTabExecutions[tabId];
    }
    const updated: ConnectionDatabaseState = {
      ...state,
      sqlTabExecutions: newSqlTabExecutions,
    };
    const newStates = { ...connectionStates, [connId]: updated };
    const res: Partial<DatabaseState> = {
      connectionStates: newStates,
    };
    if (activeConnId === connId) {
      res.sqlTabExecutions = newSqlTabExecutions;
    }
    set(res);
  },
});
