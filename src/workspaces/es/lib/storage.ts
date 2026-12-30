import { LazyStore } from "@tauri-apps/plugin-store";
import type { AiAnalysisSettings } from "../types/ai-settings";
import { DEFAULT_AI_ANALYSIS_SETTINGS } from "../types/ai-settings";
import type { AiAnalysisHistoryEntry } from "../types/ai-analysis-history";
import type { ConnectionProfile, SshProfile } from "../types/connections";
import type { ErrorLogEntry, ErrorLogSettings } from "../types/logs";
import type { OperationsStatusSnapshot } from "../types/status";
import type { ConnectionSearchMetadata, ConsoleDraft, SavedRequest } from "../types/requests";
import { DEFAULT_ERROR_LOG_SETTINGS } from "./error-log-settings";
import { sanitizeStoredConnectionUrl } from "./connection-url";
import { redactSensitiveText, redactSensitiveValue } from "../../../utils/logRedaction";
import { applyPersistedPreviewBudget } from "./response-retention";
import { isRecord, stableStringify } from "./utils";

export type AppStorageState = {
  connections: ConnectionProfile[];
  sshProfiles: SshProfile[];
  requests: SavedRequest[];
  searchMetadata: Record<string, ConnectionSearchMetadata>;
  drafts: Record<string, ConsoleDraft>;
  currentConnectionId: string | null;
  settings: ErrorLogSettings;
  aiSettings: AiAnalysisSettings;
  aiAnalysisHistory: AiAnalysisHistoryEntry[];
  errorLogs: ErrorLogEntry[];
  statusHistory: Record<string, OperationsStatusSnapshot[]>;
};

export type StoragePartition = "hot" | "cold";
type HotState = Pick<AppStorageState, "drafts" | "currentConnectionId">;
/** 由 Rust 保存的连接与 SSH 通道。 */
export type SavedConnections = Pick<AppStorageState, "connections" | "sshProfiles">;
/**
 * 其中的连接只是 Rust 所存内容的副本，供降级后的旧版本读取；旧版本会丢弃找不到连接的请求。
 * 旧版本保存时会去掉 `connectionStore`，Rust 据此合并降级期间修改的连接。
 */
type ColdState = Omit<AppStorageState, keyof HotState> & { version: 2; connectionStore: 1 };

const LEGACY_KEY = "app-state";
const COLD_KEY = "app-state-v2";
const HOT_KEY = "app-state-hot-v2";
const coldStore = new LazyStore("cs-es-store.json", { autoSave: false, defaults: {} });
const hotStore = new LazyStore("cs-es-hot.json", { autoSave: false, defaults: {} });
let saveQueue: Promise<void> = Promise.resolve();
let ignoreUncommittedV2 = false;
const pendingPartitions = new Set<StoragePartition>();
let pendingLegacySanitization = false;

function isBrowserPreviewFallback(): boolean {
  if (typeof window === "undefined") return false;
  if (import.meta.env.MODE === "test") return false;
  return !("__TAURI_INTERNALS__" in window);
}

function enqueueSave(work: () => Promise<void>) {
  const result = saveQueue.then(work);
  saveQueue = result.catch(() => {});
  return result;
}

export function createDefaultDraft(connectionId: string): ConsoleDraft {
  return { connectionId, name: "", content: "GET /_cluster/health", activeSavedRequestId: null, response: null };
}

export function createEmptyStorage(): AppStorageState {
  return {
    connections: [], sshProfiles: [], requests: [], searchMetadata: {}, drafts: {}, currentConnectionId: null,
    settings: { ...DEFAULT_ERROR_LOG_SETTINGS }, aiSettings: { ...DEFAULT_AI_ANALYSIS_SETTINGS },
    aiAnalysisHistory: [], errorLogs: [], statusHistory: {},
  };
}

function sanitizeStorage(state: AppStorageState): AppStorageState {
  return {
    ...state,
    connections: Array.isArray(state.connections) ? state.connections.map((connection) => isRecord(connection) ? {
      ...connection,
      baseUrl: typeof connection.baseUrl === "string" ? sanitizeStoredConnectionUrl(connection.baseUrl) : connection.baseUrl,
      name: typeof connection.name === "string" ? redactSensitiveText(connection.name) : connection.name,
    } : connection) : state.connections,
    aiSettings: typeof state.aiSettings?.baseUrl === "string"
      ? { ...state.aiSettings, baseUrl: sanitizeStoredConnectionUrl(state.aiSettings.baseUrl) }
      : state.aiSettings,
    errorLogs: redactSensitiveValue(state.errorLogs),
  };
}

function partition(state: AppStorageState): { hot: HotState; cold: ColdState } {
  const { drafts, currentConnectionId, ...cold } = state;
  return {
    hot: { drafts, currentConnectionId },
    cold: {
      ...cold,
      connections: cold.connections.map(({ secret: _secret, ...connection }) => connection),
      sshProfiles: cold.sshProfiles.map(({ secret: _secret, ...profile }) => profile),
      version: 2,
      connectionStore: 1,
    },
  };
}

function reconcileHot(state: AppStorageState): AppStorageState {
  const connectionIds = new Set(state.connections.map((connection) => connection.id));
  const requestConnections = new Map(state.requests.map((request) => [request.id, request.connectionId]));
  const drafts = Object.fromEntries(Object.entries(state.drafts ?? {})
    .filter(([connectionId]) => connectionIds.has(connectionId))
    .map(([connectionId, draft]) => [connectionId, {
      ...draft,
      connectionId,
      activeSavedRequestId: draft.activeSavedRequestId && requestConnections.get(draft.activeSavedRequestId) === connectionId
        ? draft.activeSavedRequestId : null,
    }]));
  return {
    ...state,
    drafts,
    currentConnectionId: state.currentConnectionId && connectionIds.has(state.currentConnectionId)
      ? state.currentConnectionId : null,
  };
}

function storedRecords<T extends { id: string }>(items: T[]): T[] {
  return Array.isArray(items) ? items.filter((item) => isRecord(item) && typeof item.id === "string" && item.id !== "") : [];
}

function prepareReadState(state: AppStorageState, saved: SavedConnections) {
  // 先整理磁盘数据结构，再计算预览占用及恢复活动请求。
  return reconcileHot(applyPersistedPreviewBudget(sanitizeStorage({
    ...state,
    ...saved,
    requests: storedRecords(state.requests),
    drafts: Object.fromEntries(Object.entries(isRecord(state.drafts) ? state.drafts : {})
      .filter(([, draft]) => isRecord(draft))),
  })));
}

async function sanitizeLegacyAfterCommit() {
  const legacy = await coldStore.get<AppStorageState>(LEGACY_KEY);
  if (!legacy) return;
  const sanitized = sanitizeStorage(legacy);
  if (!pendingLegacySanitization && JSON.stringify(legacy) === JSON.stringify(sanitized)) return;
  pendingLegacySanitization = true;
  await coldStore.set(LEGACY_KEY, sanitized);
  await coldStore.save();
  pendingLegacySanitization = false;
}

async function commitInitial(state: AppStorageState) {
  const { hot, cold } = partition(state);
  pendingPartitions.add("hot");
  await hotStore.set(HOT_KEY, hot);
  await hotStore.save();
  pendingPartitions.delete("hot");
  pendingPartitions.add("cold");
  await coldStore.set(COLD_KEY, cold);
  try {
    await coldStore.save();
    ignoreUncommittedV2 = false;
    pendingPartitions.delete("cold");
  } catch (error) {
    ignoreUncommittedV2 = true;
    throw error;
  }
  try { await sanitizeLegacyAfterCommit(); }
  catch { console.warn("旧版存储脱敏暂未保存，将在后续读取时重试。"); }
}

/** 读取前端管理的数据；连接与 SSH 通道使用 Rust 提供的 `saved`。 */
export async function readAppStorage(saved: SavedConnections): Promise<AppStorageState> {
  if (isBrowserPreviewFallback()) {
    return createEmptyStorage();
  }
  await saveQueue;
  const cold = ignoreUncommittedV2 ? null : await coldStore.get<ColdState>(COLD_KEY);
  if (cold) {
    if (cold.version !== 2) throw new Error("本地冷数据版本无效，需要恢复数据。");
    const hot = await hotStore.get<HotState>(HOT_KEY);
    if (!isRecord(hot)) throw new Error("本地热数据缺失或无效，无法安全读取 V2 数据，请恢复热数据文件。");
    try { await sanitizeLegacyAfterCommit(); }
    catch { console.warn("旧版存储脱敏暂未保存，将在后续读取时重试。"); }
    const { version: _version, connectionStore: _connectionStore, ...coldState } = cold;
    const stored: AppStorageState = { ...coldState, drafts: hot.drafts, currentConnectionId: hot.currentConnectionId };
    const prepared = prepareReadState(stored, saved);
    const parts = partition(prepared);
    const dirty = new Set<StoragePartition>();
    // Rust 返回的对象键顺序不同，比较时不能依赖键顺序。
    if (stableStringify(cold) !== stableStringify(parts.cold)) dirty.add("cold");
    if (stableStringify(hot) !== stableStringify(parts.hot)) dirty.add("hot");
    if (dirty.size) {
      try { await writeAppStorage(prepared, dirty); }
      catch { console.warn("本地数据规范化暂未保存，将在后续存储更新时重试。"); }
    }
    return prepared;
  }

  const legacy = await coldStore.get<AppStorageState>(LEGACY_KEY);
  if (!legacy) return { ...createEmptyStorage(), ...saved };
  const prepared = prepareReadState(legacy, saved);
  try { await enqueueSave(() => commitInitial(prepared)); }
  catch { console.warn("本地数据迁移暂未保存，将在后续存储更新时重试。"); }
  return prepared;
}

export function writeAppStorage(state: AppStorageState, dirty?: ReadonlySet<StoragePartition>): Promise<void> {
  if (isBrowserPreviewFallback()) {
    return Promise.resolve();
  }
  const sanitized = sanitizeStorage(state);
  const prepared = applyPersistedPreviewBudget(sanitized);
  const evictedColdPreview = prepared.requests !== sanitized.requests;
  const evictedHotPreview = prepared.drafts !== sanitized.drafts;
  return enqueueSave(async () => {
    // get 会把整份数据经 IPC 读回前端；存在性判断只用 has，淘汰预览后需要比较时才读全文。
    if (ignoreUncommittedV2 || !await coldStore.has(COLD_KEY)) {
      await commitInitial(prepared);
      return;
    }
    const parts = partition(prepared);
    if (!await hotStore.has(HOT_KEY)) throw new Error("本地热数据缺失，无法安全写入 V2 数据，请恢复热数据文件。");
    // Rust 端返回的对象键已重新排序，比较时不能依赖键顺序。
    const saveCold = !dirty || dirty.has("cold") || pendingPartitions.has("cold") || (evictedColdPreview &&
      stableStringify((await coldStore.get<ColdState>(COLD_KEY))?.requests) !== stableStringify(parts.cold.requests));
    const saveHot = !dirty || dirty.has("hot") || pendingPartitions.has("hot") || (evictedHotPreview &&
      stableStringify((await hotStore.get<HotState>(HOT_KEY))?.drafts) !== stableStringify(parts.hot.drafts));
    if (saveCold) {
      pendingPartitions.add("cold");
      await coldStore.set(COLD_KEY, parts.cold);
      await coldStore.save();
      pendingPartitions.delete("cold");
    }
    if (saveHot) {
      pendingPartitions.add("hot");
      await hotStore.set(HOT_KEY, parts.hot);
      await hotStore.save();
      pendingPartitions.delete("hot");
    }
  });
}
