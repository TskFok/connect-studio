// AppState 的状态形状、上下文值与视图/动作字段划分。
import { createEmptyStorage } from "../../lib/storage";
import type { AiAnalysisSettings } from "../../types/ai-settings";
import type { AiAnalysisHistoryEntry } from "../../types/ai-analysis-history";
import type { RequestAnalysisResult } from "../../lib/request-analyzer";
import type {
  ErrorLogConnectionContext,
  ErrorLogEntry,
  ErrorLogRequestContext,
} from "../../types/logs";
import { type RequestImportMode } from "../../lib/request-import-export";
import type {
  ConnectionFormValues,
  ConnectionProfile,
  SshProfile,
  SshProfileFormValues,
} from "../../types/connections";
import type {
  ConnectionSearchMetadata,
  ConsoleDraft,
  ResponseSnapshot,
  SavedRequest,
} from "../../types/requests";
import type { OperationsStatusSnapshot } from "../../types/status";

export type AppStateShape = ReturnType<typeof createEmptyStorage>;

export type LegacyStoredDraft = ConsoleDraft & {
  targetModuleId?: string | null;
};

export type LegacyStoredRequest = Partial<SavedRequest> & {
  id: string;
  connectionId: string;
  name: string;
  method: string;
  path: string;
  body: string;
  updatedAt: string;
  moduleId?: string | null;
};

export type SaveRequestPayload = {
  connectionId: string;
  name: string;
  content: string;
  response: ResponseSnapshot | null;
  overwriteRequestId?: string | null;
};

export type AppStateContextValue = {
  ready: boolean;
  registerPendingDraftFlush: (flush: () => void) => () => void;
  flushAppState: (commit?: () => void) => Promise<void>;
  connections: ConnectionProfile[];
  sshProfiles: SshProfile[];
  /** 终端 SSH 主机列表读取失败的原因；为 null 时列表可信，空列表表示确实没有主机。 */
  terminalSshError: string | null;
  searchMetadataByConnection: Record<string, ConnectionSearchMetadata>;
  currentConnection: ConnectionProfile | null;
  currentDraft: ConsoleDraft | null;
  requestsForCurrentConnection: SavedRequest[];
  errorLoggingEnabled: boolean;
  responsePreviewBytes: number;
  aiSettings: AiAnalysisSettings;
  aiApiKeyConfigured: boolean;
  aiAnalysisHistory: AiAnalysisHistoryEntry[];
  errorLogs: ErrorLogEntry[];
  statusHistoryByConnection: Record<string, OperationsStatusSnapshot[]>;
  setCurrentConnection: (connectionId: string) => void;
  setErrorLoggingEnabled: (enabled: boolean) => void;
  setResponsePreviewBytes: (bytes: number) => void;
  updateAiSettings: (settings: AiAnalysisSettings) => Promise<void>;
  saveAiSettings: (payload: {
    settings: AiAnalysisSettings;
    apiKey: string | null;
    clearApiKey: boolean;
  }) => Promise<void>;
  getAiApiKey: (expectedScope?: string | null) => Promise<string | null>;
  recordAiAnalysisHistory: (payload: {
    connectionId: string | null;
    connectionName: string | null;
    requestContent: string;
    result: RequestAnalysisResult;
  }) => void;
  clearAiAnalysisHistory: () => void;
  clearErrorLogs: () => void;
  recordStatusSnapshot: (connectionId: string, snapshot: OperationsStatusSnapshot) => void;
  recordErrorLog: (payload: {
    scope: ErrorLogEntry["scope"];
    title: string;
    summary: string;
    diagnostics?: string[];
    status?: number | null;
    rawResponse?: string;
    connection?: ErrorLogConnectionContext;
    request?: ErrorLogRequestContext;
  }) => void;
  recordAuditLog: (payload: {
    scope: "request-audit";
    title: string;
    summary: string;
    diagnostics?: string[];
    status?: number | null;
    rawResponse?: string;
    connection?: ErrorLogConnectionContext;
    request?: ErrorLogRequestContext;
  }) => void;
  updateDraft: (connectionId: string, updater: (draft: ConsoleDraft) => ConsoleDraft) => void;
  createBlankDraft: (connectionId: string) => void;
  selectSavedRequest: (requestId: string) => void;
  saveRequestFromDraft: (payload: SaveRequestPayload) => SavedRequest;
  updateRequest: (requestId: string, payload: { name?: string; tags?: string[] }) => void;
  bulkUpdateRequestTags: (
    requestIds: string[],
    payload: { add?: string[]; remove?: string[] },
  ) => void;
  deleteRequest: (requestId: string) => void;
  duplicateRequest: (requestId: string, name: string) => SavedRequest;
  reorderConnectionRequests: (connectionId: string, orderedRequestIds: string[]) => void;
  importConnectionRequests: (
    connectionId: string,
    entries: Array<{
      name: string;
      method: string;
      path: string;
      body: string;
      tags: string[];
      sortOrder: number;
    }>,
    mode: RequestImportMode,
  ) => SavedRequest[];
  refreshSearchMetadata: (
    connection: ConnectionProfile,
    options?: { force?: boolean },
  ) => Promise<ConnectionSearchMetadata>;
  ensureTargetFields: (
    connection: ConnectionProfile,
    targets: string[],
    options?: { force?: boolean },
  ) => Promise<string[] | null>;
  ensureIndexFields: (
    connection: ConnectionProfile,
    indexOrAlias: string,
    options?: { force?: boolean },
  ) => Promise<string[] | null>;
  recordExecution: (
    connectionId: string,
    content: string,
    response: ResponseSnapshot,
  ) => void;
  upsertSshProfile: (
    formValues: SshProfileFormValues,
    existingProfileId?: string,
    trustedHostKeySha256?: string | null,
  ) => Promise<SshProfile>;
  upsertConnection: (
    formValues: ConnectionFormValues,
    existingConnectionId?: string,
  ) => Promise<ConnectionProfile>;
  deleteSshProfile: (profileId: string) => Promise<void>;
  deleteConnection: (connectionId: string) => Promise<void>;
  getPassword: (connection: ConnectionProfile) => Promise<string | null>;
  getSshSecret: (sshProfile: SshProfile | null) => Promise<string | null>;
  getSshProfileForConnection: (connection: ConnectionProfile) => SshProfile | null;
  /** 重新读取终端 SSH 主机列表，返回失败原因；成功时为 null。 */
  refreshTerminalSshHosts: () => Promise<string | null>;
  flushBackupState: () => Promise<() => void>;
  reloadBackupState: () => Promise<void>;
};

export type AppStateView = Pick<AppStateContextValue,
  | "ready" | "connections" | "sshProfiles" | "terminalSshError" | "searchMetadataByConnection"
  | "currentConnection" | "currentDraft" | "requestsForCurrentConnection"
  | "errorLoggingEnabled" | "responsePreviewBytes" | "aiSettings"
  | "aiApiKeyConfigured" | "aiAnalysisHistory" | "errorLogs"
  | "statusHistoryByConnection"
>;
export type AppStateActions = Omit<AppStateContextValue, keyof AppStateView>;

export const viewKeys = [
  "ready", "connections", "sshProfiles", "terminalSshError", "searchMetadataByConnection", "currentConnection",
  "currentDraft", "requestsForCurrentConnection", "errorLoggingEnabled", "responsePreviewBytes",
  "aiSettings", "aiApiKeyConfigured", "aiAnalysisHistory", "errorLogs", "statusHistoryByConnection",
] as const satisfies readonly (keyof AppStateView)[];

export const actionKeys = [
  "registerPendingDraftFlush", "flushAppState", "setCurrentConnection", "setErrorLoggingEnabled",
  "setResponsePreviewBytes", "updateAiSettings", "saveAiSettings", "getAiApiKey",
  "recordAiAnalysisHistory", "clearAiAnalysisHistory", "clearErrorLogs", "recordStatusSnapshot",
  "recordErrorLog", "recordAuditLog", "updateDraft", "createBlankDraft", "selectSavedRequest",
  "saveRequestFromDraft", "updateRequest", "bulkUpdateRequestTags", "deleteRequest", "duplicateRequest",
  "reorderConnectionRequests", "importConnectionRequests", "refreshSearchMetadata", "ensureTargetFields",
  "ensureIndexFields", "recordExecution", "upsertSshProfile", "upsertConnection", "deleteSshProfile",
  "deleteConnection", "getPassword", "getSshSecret", "getSshProfileForConnection",
  "refreshTerminalSshHosts", "flushBackupState", "reloadBackupState",
] as const satisfies readonly (keyof AppStateActions)[];

