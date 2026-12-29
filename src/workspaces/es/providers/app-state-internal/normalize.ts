// 持久化状态的读取归一化、本地日志与搜索元数据缓存等纯函数。
import { normalizeFieldCache } from "../../lib/search-metadata-cache";
import { createDefaultDraft } from "../../lib/storage";
import {
  createTextPreview,
  normalizeResponsePreviewBytes,
  normalizeResponseSnapshot,
} from "../../lib/response-snapshot";
import {
  normalizeConnectionProfileSecurity,
  normalizeSshProfileSecurity,
} from "../../lib/connection-security";
import type { AiAnalysisSettings } from "../../types/ai-settings";
import { DEFAULT_AI_ANALYSIS_SETTINGS } from "../../types/ai-settings";
import type { AiAnalysisHistoryEntry } from "../../types/ai-analysis-history";
import type {
  ErrorLogConnectionContext,
  ErrorLogEntry,
  ErrorLogRequestContext,
} from "../../types/logs";
import { type TerminalSshHostSummary } from "../../lib/tauri";
import { asString, isRecord } from "../../lib/utils";
import { removeConnectionsFromStorage } from "../../lib/connection-state";
import { assignMissingSortOrders } from "../../lib/request-list";
import { normalizeRequestTags } from "../../lib/request-tags";
import { normalizeErrorLogSettings } from "../../lib/error-log-settings";
import {
  redactSensitiveList,
  redactSensitiveText,
  redactSensitiveValue,
} from "../../../../utils/logRedaction";
import {
  normalizeClusterMetadata,
} from "../../lib/console-autocomplete/capabilities";
import type {
  ConnectionProfile,
  SshProfile,
  SshTunnelConfig,
} from "../../types/connections";
import type {
  ConnectionSearchMetadata,
  ConsoleDraft,
  SavedRequest,
} from "../../types/requests";
import { AppStateShape, LegacyStoredDraft, LegacyStoredRequest } from "./types";

export const MAX_ERROR_LOGS = 200;
export const SEARCH_METADATA_TTL_MS = 5 * 60 * 1000;

export type LogPayload = {
  scope: ErrorLogEntry["scope"];
  title: string;
  summary: string;
  diagnostics?: string[];
  status?: number | null;
  rawResponse?: string;
  connection?: ErrorLogConnectionContext;
  request?: ErrorLogRequestContext;
};

export function now() {
  return new Date().toISOString();
}

export function buildLocalLogEntry(payload: LogPayload, responsePreviewBytes: number) {
  payload = redactSensitiveValue(payload);
  return {
    id: crypto.randomUUID(),
    createdAt: now(),
    scope: payload.scope,
    title: payload.title,
    summary: payload.summary,
    diagnostics: redactSensitiveList(payload.diagnostics ?? []).map((item) =>
      createTextPreview(item, responsePreviewBytes).text
    ),
    status: payload.status ?? null,
    rawResponse: payload.rawResponse
      ? createTextPreview(redactSensitiveText(payload.rawResponse), responsePreviewBytes).text
      : undefined,
    connection: payload.connection,
    request: payload.request
      ? {
          ...payload.request,
          content: payload.request.content ? redactSensitiveText(payload.request.content) : undefined,
        }
      : undefined,
  } satisfies ErrorLogEntry;
}

export function appendLocalLogEntry(logs: ErrorLogEntry[], entry: ErrorLogEntry) {
  return [entry, ...logs].slice(0, MAX_ERROR_LOGS);
}

export const STORED_DATE_FALLBACK = new Date(0).toISOString();

export function normalizeStoredTunnel(value: SshTunnelConfig | null | undefined): SshTunnelConfig | null {
  if (!isRecord(value) || typeof value.host !== "string" || typeof value.username !== "string"
    || !Number.isInteger(value.port) || value.port < 1 || value.port > 65535
    || (value.authMethod !== "password" && value.authMethod !== "privateKey")) return null;

  return { ...value, privateKeyPath: asString(value.privateKeyPath) };
}

export function normalizeStoredConnection(connection: ConnectionProfile) {
  const sshTunnel = normalizeStoredTunnel(connection.sshTunnel);
  const sshProfileId = asString(connection.sshProfileId) || (connection.sshTunnel ? connection.id : null);
  const createdAt = asString(connection.createdAt, STORED_DATE_FALLBACK);
  const updatedAt = asString(connection.updatedAt, createdAt);
  return normalizeConnectionProfileSecurity({
    ...connection,
    name: asString(connection.name, connection.id),
    baseUrl: asString(connection.baseUrl),
    username: asString(connection.username),
    createdAt,
    updatedAt,
    lastUsedAt: asString(connection.lastUsedAt, updatedAt),
    sshProfileId,
    sshTunnel,
  } satisfies ConnectionProfile);
}

export function normalizeStoredDraft(draft: LegacyStoredDraft): ConsoleDraft {
  return {
    connectionId: draft.connectionId,
    name: asString(draft.name),
    content: asString(draft.content, createDefaultDraft(draft.connectionId).content),
    activeSavedRequestId: draft.activeSavedRequestId ?? null,
    response: draft.response ?? null,
  };
}

export function normalizeStoredErrorLog(log: ErrorLogEntry, responsePreviewBytes: number) {
  log = redactSensitiveValue(log);
  return {
    ...log,
    createdAt: asString(log.createdAt, STORED_DATE_FALLBACK),
    title: asString(log.title),
    summary: asString(log.summary),
    diagnostics: Array.isArray(log.diagnostics)
      ? log.diagnostics.filter((item) => typeof item === "string").map((item) => createTextPreview(item, responsePreviewBytes).text)
      : [],
    rawResponse: typeof log.rawResponse === "string" ? createTextPreview(log.rawResponse, responsePreviewBytes).text : undefined,
  } satisfies ErrorLogEntry;
}

export function normalizeSearchNames(value: unknown) {
  if (!Array.isArray(value)) return [];
  return [...new Set(value.filter((item): item is string => typeof item === "string").map((item) => item.trim()).filter(Boolean))]
    .sort((left, right) => left.localeCompare(right, "zh-CN"));
}

export function normalizeStringRecordOfLists(value: unknown): Record<string, string[]> {
  if (!isRecord(value)) return {};
  return Object.fromEntries(Object.entries(value)
    .map(([key, list]) => [key.trim(), normalizeSearchNames(list)] as const)
    .filter(([key, list]) => key && list.length > 0));
}

export function normalizeStoredSearchMetadata(
  cache: ConnectionSearchMetadata,
  connectionIds: Set<string>,
  connectionUpdatedAt?: string,
) {
  if (!isRecord(cache) || !connectionIds.has(cache.connectionId)
    || (cache.connectionUpdatedAt && cache.connectionUpdatedAt !== connectionUpdatedAt)) {
    return null;
  }

  return normalizeFieldCache({
    connectionId: cache.connectionId,
    indices: normalizeSearchNames(cache.indices),
    aliases: normalizeSearchNames(cache.aliases),
    fields: normalizeSearchNames(cache.fields),
    fieldsByIndex: normalizeStringRecordOfLists(cache.fieldsByIndex),
    fieldsFetchedAtByIndex: cache.fieldsFetchedAtByIndex,
    fieldsTruncatedByIndex: cache.fieldsTruncatedByIndex,
    fieldsCacheTruncated: cache.fieldsCacheTruncated,
    connectionUpdatedAt: cache.connectionUpdatedAt,
    aliasToIndices: normalizeStringRecordOfLists(cache.aliasToIndices),
    cluster: normalizeClusterMetadata(cache.cluster),
    fetchedAt: asString(cache.fetchedAt, STORED_DATE_FALLBACK),
    expiresAt: asString(cache.expiresAt, STORED_DATE_FALLBACK),
  } satisfies ConnectionSearchMetadata);
}

export function normalizeStoredSshProfile(profile: SshProfile) {
  const tunnel = normalizeStoredTunnel(profile.tunnel);
  if (!tunnel) return null;
  const createdAt = asString(profile.createdAt, STORED_DATE_FALLBACK);
  const updatedAt = asString(profile.updatedAt, createdAt);
  return normalizeSshProfileSecurity({
    ...profile,
    tunnel,
    name: asString(profile.name).trim() || `${tunnel.username}@${tunnel.host}`,
    createdAt,
    updatedAt,
    lastVerifiedAt: asString(profile.lastVerifiedAt, updatedAt),
  } satisfies SshProfile);
}

export function buildLegacySshProfile(connection: ConnectionProfile) {
  if (!connection.sshTunnel) {
    return null;
  }

  return {
    id: connection.id,
    name: `${connection.name} SSH`,
    tunnel: connection.sshTunnel,
    createdAt: connection.createdAt,
    updatedAt: connection.updatedAt,
    lastVerifiedAt: connection.updatedAt,
    hostKeyPolicy: "trustOnFirstUse",
    trustedHostKeySha256: null,
  } satisfies SshProfile;
}

export function removeConnectionsFromState(current: AppStateShape, connectionIds: Set<string>) {
  const next = removeConnectionsFromStorage(current, connectionIds);
  return next ? normalizeState(next) : current;
}

export function normalizeAiSettings(settings: AiAnalysisSettings | null | undefined): AiAnalysisSettings {
  return {
    enabled: settings?.enabled ?? DEFAULT_AI_ANALYSIS_SETTINGS.enabled,
    baseUrl: asString(settings?.baseUrl).trim() || DEFAULT_AI_ANALYSIS_SETTINGS.baseUrl,
    model: asString(settings?.model).trim() || DEFAULT_AI_ANALYSIS_SETTINGS.model,
    providerId: settings?.providerId ?? DEFAULT_AI_ANALYSIS_SETTINGS.providerId,
    apiKeyRequired: settings?.apiKeyRequired ?? DEFAULT_AI_ANALYSIS_SETTINGS.apiKeyRequired,
    thinkingModeEnabled: settings?.thinkingModeEnabled ?? DEFAULT_AI_ANALYSIS_SETTINGS.thinkingModeEnabled,
  };
}

export function normalizeAiAnalysisHistory(history: AiAnalysisHistoryEntry[] | null | undefined) {
  return (Array.isArray(history) ? history : [])
    .filter((item) => isRecord(item) && typeof item.id === "string" && typeof item.createdAt === "string")
    .map((item) => ({
      ...item,
      connectionName: item.connectionName ?? null,
    }))
    .sort((left, right) => right.createdAt.localeCompare(left.createdAt));
}

export function normalizeState(state: AppStateShape): AppStateShape {
  const responsePreviewBytes = normalizeResponsePreviewBytes(state.settings?.responsePreviewBytes);

  const normalizedConnections = [...(state.connections ?? [])]
    .map(normalizeStoredConnection)
    .sort((left, right) => right.lastUsedAt.localeCompare(left.lastUsedAt));

  const connectionIds = new Set(normalizedConnections.map((connection) => connection.id));
  const connectionVersions = new Map(normalizedConnections.map((connection) => [connection.id, connection.updatedAt]));
  const normalizedSearchMetadata = Object.fromEntries(
    Object.entries(state.searchMetadata ?? {})
      .map(([connectionId, cache]) => [connectionId, normalizeStoredSearchMetadata(cache, connectionIds, connectionVersions.get(connectionId))] as const)
      .filter((entry): entry is readonly [string, ConnectionSearchMetadata] => Boolean(entry[1])),
  );

  const normalizedSshProfiles = [...(state.sshProfiles ?? [])].map(normalizeStoredSshProfile)
    .filter((profile): profile is SshProfile => profile !== null);
  const sshProfilesById = new Map(normalizedSshProfiles.map((profile) => [profile.id, profile]));

  normalizedConnections.forEach((connection) => {
    const legacyProfile = buildLegacySshProfile(connection);
    if (legacyProfile && !sshProfilesById.has(legacyProfile.id)) {
      sshProfilesById.set(legacyProfile.id, legacyProfile);
    }
  });

  const nextRequests = assignMissingSortOrders(
    (state.requests ?? [])
      .filter((request) => connectionIds.has(request.connectionId))
      .map((request) => {
        const legacyRequest = request as LegacyStoredRequest;
        const lastResponse = normalizeResponseSnapshot(legacyRequest.lastResponse ?? null, responsePreviewBytes);
        return {
          id: legacyRequest.id,
          connectionId: legacyRequest.connectionId,
          name: asString(legacyRequest.name, "未命名请求"),
          method: asString(legacyRequest.method, "GET"),
          path: asString(legacyRequest.path, "/"),
          body: asString(legacyRequest.body),
          headers: isRecord(legacyRequest.headers) ? Object.fromEntries(
            Object.entries(legacyRequest.headers).filter(([, value]) => typeof value === "string"),
          ) : undefined,
          tags: normalizeRequestTags(legacyRequest.tags),
          sortOrder: legacyRequest.sortOrder ?? Number.NaN,
          lastResponse,
          lastStatus: lastResponse?.status ?? (typeof legacyRequest.lastStatus === "number" ? legacyRequest.lastStatus : null),
          lastDurationMs: lastResponse?.durationMs ?? (typeof legacyRequest.lastDurationMs === "number" ? legacyRequest.lastDurationMs : null),
          updatedAt: asString(legacyRequest.updatedAt, STORED_DATE_FALLBACK),
        } satisfies SavedRequest;
      }),
  );

  const requestsById = new Map(nextRequests.map((request) => [request.id, request]));
  const nextDrafts = Object.fromEntries(
    Object.entries(state.drafts ?? {}).filter(([connectionId]) => connectionIds.has(connectionId)),
  );

  normalizedConnections.forEach((connection) => {
    const currentDraftState = nextDrafts[connection.id] as LegacyStoredDraft | undefined;
    const activeRequest =
      currentDraftState?.activeSavedRequestId ? requestsById.get(currentDraftState.activeSavedRequestId) ?? null : null;
    const matchingActiveRequest = activeRequest?.connectionId === connection.id ? activeRequest : null;

    nextDrafts[connection.id] = currentDraftState
      ? normalizeStoredDraft({
          ...currentDraftState,
          connectionId: connection.id,
          activeSavedRequestId: matchingActiveRequest?.id ?? null,
          response: matchingActiveRequest?.lastResponse ?? normalizeResponseSnapshot(currentDraftState.response, responsePreviewBytes),
        })
      : createDefaultDraft(connection.id);
  });

  return {
    connections: normalizedConnections,
    sshProfiles: [...sshProfilesById.values()].sort((left, right) => right.updatedAt.localeCompare(left.updatedAt)),
    requests: nextRequests,
    searchMetadata: normalizedSearchMetadata,
    drafts: nextDrafts,
    currentConnectionId:
      state.currentConnectionId && normalizedConnections.some((item) => item.id === state.currentConnectionId)
        ? state.currentConnectionId
        : normalizedConnections[0]?.id ?? null,
    settings: normalizeErrorLogSettings({
      ...state.settings,
      responsePreviewBytes,
    }),
    aiSettings: normalizeAiSettings(state.aiSettings),
    aiAnalysisHistory: normalizeAiAnalysisHistory(state.aiAnalysisHistory),
    errorLogs: (Array.isArray(state.errorLogs) ? state.errorLogs : [])
      .filter((log) => isRecord(log) && typeof log.id === "string")
      .map((log) => normalizeStoredErrorLog(log, responsePreviewBytes))
      .sort((left, right) => right.createdAt.localeCompare(left.createdAt)),
    statusHistory: Object.fromEntries(
      Object.entries(state.statusHistory ?? {})
        .filter(([connectionId]) => connectionIds.has(connectionId))
        .map(([connectionId, history]) => [
          connectionId,
          (Array.isArray(history) ? history : [])
            .filter((item) => item && typeof item.fetchedAt === "string")
            .sort((left, right) => right.fetchedAt.localeCompare(left.fetchedAt))
            .slice(0, 200),
        ]),
    ),
  };
}

export function buildSearchMetadataCache(
  connectionId: string,
  metadata: {
    indices: string[];
    aliases: string[];
    fields: string[];
    fieldsByIndex?: Record<string, string[]>;
    aliasToIndices?: Record<string, string[]>;
    cluster?: ConnectionSearchMetadata["cluster"];
  },
  timestamp = now(),
) {
  return {
    connectionId,
    indices: metadata.indices,
    aliases: metadata.aliases,
    fields: metadata.fields,
    fieldsByIndex: metadata.fieldsByIndex ?? {},
    aliasToIndices: metadata.aliasToIndices ?? {},
    cluster: normalizeClusterMetadata(metadata.cluster),
    fetchedAt: timestamp,
    expiresAt: new Date(new Date(timestamp).getTime() + SEARCH_METADATA_TTL_MS).toISOString(),
  } satisfies ConnectionSearchMetadata;
}

export function isSearchMetadataExpired(cache: ConnectionSearchMetadata | null | undefined) {
  if (!cache) {
    return true;
  }

  return !(Date.parse(cache.expiresAt) > Date.now());
}

export function terminalHostToSshProfile(host: TerminalSshHostSummary): SshProfile {
  const timestamp = (seconds: number, fallback: string) => {
    const date = new Date(seconds * 1000);
    return typeof seconds === "number" && seconds > 0 && Number.isFinite(date.getTime()) ? date.toISOString() : fallback;
  };
  const createdAt = timestamp(host.createdAt, STORED_DATE_FALLBACK);
  const updatedAt = timestamp(host.updatedAt, createdAt);
  const authMethod = host.authType === "password" ? "password" : "privateKey";
  return {
    id: host.id,
    name: host.name,
    tunnel: {
      host: host.host,
      port: host.port,
      username: host.username,
      authMethod,
      privateKeyPath: "",
      hostKeyPolicy: "strict",
      trustedHostKeySha256: null,
      terminalSshConnectionId: host.id,
    },
    createdAt,
    updatedAt,
    lastVerifiedAt: updatedAt,
    hostKeyPolicy: "strict",
    trustedHostKeySha256: null,
    source: "terminal",
    terminalAuthType: host.authType,
  };
}

