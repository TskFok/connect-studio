import { normalizeResponsePreviewBytes } from "../../lib/response-snapshot";
import { getAiCredentialScope } from "../../types/ai-settings";
import {
  createAiAnalysisHistoryEntry,
  prependAiAnalysisHistory,
} from "../../types/ai-analysis-history";
import { deleteAiApiKey, getAiApiKey, saveAiApiKey } from "../../lib/tauri";
import { isErrorLoggingEnabled } from "../../lib/error-log-settings";
import { appendStatusHistorySnapshot } from "../../lib/status-diagnostics";
import { normalizeBaseUrl } from "../../lib/http-client";
import { AppStateContextValue } from "./types";
import {
  now,
  buildLocalLogEntry,
  appendLocalLogEntry,
  normalizeAiSettings,
  normalizeState,
} from "./normalize";
import type { AppStateActionContext } from "./action-context";

type SettingsActionsKeys =
  | "setCurrentConnection"
  | "setErrorLoggingEnabled"
  | "setResponsePreviewBytes"
  | "updateAiSettings"
  | "saveAiSettings"
  | "getAiApiKey"
  | "recordAiAnalysisHistory"
  | "clearAiAnalysisHistory"
  | "clearErrorLogs"
  | "recordStatusSnapshot"
  | "recordErrorLog"
  | "recordAuditLog";

/** 设置、AI 配置/历史与错误/审计日志相关动作。 */
export function createSettingsActions({
  state,
  setState,
  setAiApiKeyConfigured,
  aiKeyScope,
  aiSettingsSaveQueue,
}: AppStateActionContext): Pick<AppStateContextValue, SettingsActionsKeys> {
  function persistAiSettings(payload: Parameters<AppStateContextValue["saveAiSettings"]>[0]) {
    const task = aiSettingsSaveQueue.current.catch(() => undefined).then(async () => {
      const nextSettings = normalizeAiSettings({ ...payload.settings, baseUrl: normalizeBaseUrl(payload.settings.baseUrl) });
      const nextScope = getAiCredentialScope(nextSettings);
      if (!nextScope) throw new Error("AI 服务地址无效，不能保存凭据。");
      const replacement = payload.apiKey?.trim();
      const shouldClear = payload.clearApiKey || (!replacement && nextScope !== aiKeyScope.current);
      if (shouldClear || replacement) {
        // 解绑发生在钥匙串写入之前，避免旧回调读到另一个服务的密钥。
        aiKeyScope.current = null;
        setAiApiKeyConfigured(false);
        if (shouldClear) {
          await deleteAiApiKey();
        } else {
          await saveAiApiKey(replacement!, nextScope);
          aiKeyScope.current = nextScope;
          setAiApiKeyConfigured(true);
        }
      }
      setState((current) => normalizeState({ ...current, aiSettings: nextSettings }));
    });
    aiSettingsSaveQueue.current = task;
    return task;
  }

  return {
  setCurrentConnection(connectionId) {
    setState((current) =>
      normalizeState({
        ...current,
        currentConnectionId: connectionId,
        connections: current.connections.map((connection) =>
          connection.id === connectionId ? { ...connection, lastUsedAt: now() } : connection,
        ),
      }),
    );
  },
  setErrorLoggingEnabled(enabled) {
    setState((current) => ({
      ...current,
      settings: {
        ...current.settings,
        enabled,
      },
    }));
  },
  setResponsePreviewBytes(bytes) {
    setState((current) =>
      normalizeState({
        ...current,
        settings: {
          ...current.settings,
          responsePreviewBytes: normalizeResponsePreviewBytes(bytes),
        },
      }),
    );
  },
  async updateAiSettings(settings) {
    await persistAiSettings({ settings, apiKey: null, clearApiKey: false });
  },
  async saveAiSettings(payload) {
    await persistAiSettings(payload);
  },
  async getAiApiKey(expectedScope) {
    const scope = getAiCredentialScope(state.aiSettings);
    if (!scope || scope !== aiKeyScope.current || (expectedScope !== undefined && expectedScope !== scope)) return null;
    const key = await getAiApiKey(scope);
    return scope === aiKeyScope.current ? key : null;
  },
  recordAiAnalysisHistory(payload) {
    setState((current) =>
      normalizeState({
        ...current,
        aiAnalysisHistory: prependAiAnalysisHistory(
          current.aiAnalysisHistory,
          createAiAnalysisHistoryEntry({
            connectionId: payload.connectionId,
            connectionName: payload.connectionName,
            requestContent: payload.requestContent,
            result: payload.result,
            model: current.aiSettings.model,
            providerId: current.aiSettings.providerId,
          }),
        ),
      }),
    );
  },
  clearAiAnalysisHistory() {
    setState((current) => ({
      ...current,
      aiAnalysisHistory: [],
    }));
  },
  clearErrorLogs() {
    setState((current) => ({
      ...current,
      errorLogs: [],
    }));
  },
  recordStatusSnapshot(connectionId, snapshot) {
    setState((current) => ({
      ...current,
      statusHistory: {
        ...current.statusHistory,
        [connectionId]: appendStatusHistorySnapshot(current.statusHistory[connectionId] ?? [], snapshot),
      },
    }));
  },
  recordErrorLog(payload) {
    setState((current) => {
      if (!isErrorLoggingEnabled(current.settings)) {
        return current;
      }

      return {
        ...current,
        errorLogs: appendLocalLogEntry(
          current.errorLogs,
          buildLocalLogEntry(payload, current.settings.responsePreviewBytes),
        ),
      };
    });
  },
  recordAuditLog(payload) {
    setState((current) => {
      return {
        ...current,
        errorLogs: appendLocalLogEntry(
          current.errorLogs,
          buildLocalLogEntry(payload, current.settings.responsePreviewBytes),
        ),
      };
    });
  },
  };
}
