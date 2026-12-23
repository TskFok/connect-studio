// ES 工作台全局状态 Provider：状态与持久化在此，动作按功能拆分到 ./app-state-internal。
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type PropsWithChildren,
} from "react";
import { flushSync } from "react-dom";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { toast } from "sonner";
import { createPersistQueue } from "../lib/persist-queue";
import {
  createDefaultDraft,
  createEmptyStorage,
  readAppStorage,
  writeAppStorage,
  type StoragePartition,
} from "../lib/storage";
import { normalizeResponsePreviewBytes } from "../lib/response-snapshot";
import { getAiCredentialScope } from "../types/ai-settings";
import { terminalSshHostsErrorMessage } from "../../../services/terminalSshHosts";
import { finishWindowClose, listTerminalSshHosts, loadSecretsVault } from "../lib/tauri";
import { useEsHost } from "./workspace-context";
import { getConnectionRequests } from "../lib/request-list";
import { isErrorLoggingEnabled } from "../lib/error-log-settings";
import { buildSecretsMigrationHint } from "../lib/secrets-vault";
import type { SshProfile } from "../types/connections";
import type { ConnectionSearchMetadata } from "../types/requests";
import {
  AppStateShape,
  AppStateContextValue,
  AppStateView,
  AppStateActions,
} from "./app-state-internal/types";
import { AppStateStore, createAppStateStore } from "./app-state-internal/store";
import { normalizeState, terminalHostToSshProfile } from "./app-state-internal/normalize";
import type { AppStateActionContext } from "./app-state-internal/action-context";
import { createSettingsActions } from "./app-state-internal/settings-actions";
import { createRequestActions } from "./app-state-internal/request-actions";
import { createSearchMetadataActions } from "./app-state-internal/search-metadata-actions";
import { createConnectionActions } from "./app-state-internal/connection-actions";

export type { AppStateActions, AppStateView } from "./app-state-internal/types";

const AppStateContext = createContext<AppStateStore | null>(null);

export function AppStateProvider({ children }: PropsWithChildren) {
  const host = useEsHost();
  const [ready, setReady] = useState(false);
  const [storageLoaded, setStorageLoaded] = useState(false);
  const [state, setState] = useState<AppStateShape>(createEmptyStorage());
  const [terminalSshProfiles, setTerminalSshProfiles] = useState<SshProfile[]>([]);
  const [terminalSshError, setTerminalSshError] = useState<string | null>(null);
  const [aiApiKeyConfigured, setAiApiKeyConfigured] = useState(false);
  const aiKeyScope = useRef<string | null>(null);
  const aiSettingsSaveQueue = useRef<Promise<void>>(Promise.resolve());
  const indexFieldFetchInFlight = useRef(new Map<string, Promise<string[] | null>>());
  const metadataFetchInFlight = useRef(new Map<string, Promise<ConnectionSearchMetadata>>());
  const metadataGeneration = useRef(new Map<string, number>());
  const committedState = useRef(state);
  useLayoutEffect(() => { committedState.current = state; }, [state]);
  const pendingDraftFlushes = useRef(new Set<() => void>());
  const closing = useRef(false);
  const initialLoad = useRef<Promise<void> | null>(null);
  const backupReady = useRef(false);
  const backupPersistencePaused = useRef(false);
  const lastScheduledState = useRef<AppStateShape | null>(null);
  const persistQueue = useRef(createPersistQueue<{ state: AppStateShape; dirty: ReadonlySet<StoragePartition> }>({
    write: async (value) => {
      try {
        await writeAppStorage(value.state, value.dirty);
      } catch (error) {
        console.error(error);
        toast.error("本地数据保存失败。");
        throw error;
      }
    },
    merge: (pending, newer) => ({ state: newer.state, dirty: new Set([...pending.dirty, ...newer.dirty]) }),
  }));

  const registerPendingDraftFlush = useCallback((flush: () => void) => {
    pendingDraftFlushes.current.add(flush);
    return () => { pendingDraftFlushes.current.delete(flush); };
  }, []);

  const flushAppState = useCallback(async (commit?: () => void) => {
    flushSync(() => {
      for (const flush of pendingDraftFlushes.current) flush();
      commit?.();
    });
    await persistQueue.current.flush();
  }, []);

  const mergedSshProfiles = useMemo(() => {
    const terminalIds = new Set(terminalSshProfiles.map((profile) => profile.id));
    const legacyProfiles = state.sshProfiles.filter((profile) => !terminalIds.has(profile.id));
    return [...terminalSshProfiles, ...legacyProfiles];
  }, [terminalSshProfiles, state.sshProfiles]);

  const mergedSshProfilesRef = useRef(mergedSshProfiles);
  useLayoutEffect(() => { mergedSshProfilesRef.current = mergedSshProfiles; }, [mergedSshProfiles]);

  const refreshTerminalSshHosts = useCallback(async () => {
    if (!isTauri()) return null;
    try {
      const summaries = await listTerminalSshHosts();
      setTerminalSshProfiles(summaries.map(terminalHostToSshProfile));
      setTerminalSshError(null);
      return null;
    } catch (error) {
      console.warn("无法读取终端工作台 SSH 主机列表：", error);
      const message = terminalSshHostsErrorMessage(error);
      setTerminalSshError(message);
      return message;
    }
  }, []);

  useEffect(() => {
    void refreshTerminalSshHosts();
  }, [refreshTerminalSshHosts]);

  useEffect(() => {
    if (host.active) {
      void refreshTerminalSshHosts();
    }
  }, [host.active, refreshTerminalSshHosts]);

  useEffect(() => {
    if (!ready) return;
    host.onConnectionsChange?.(state.connections, mergedSshProfiles);
  }, [ready, state.connections, mergedSshProfiles, host]);

  useEffect(() => {
    let cancelled = false;

    initialLoad.current = readAppStorage()
      .then(async (loaded) => {
        if (cancelled) {
          return;
        }

        const normalized = normalizeState(loaded);
        setState(normalized);
        setStorageLoaded(true);
        const browserPreview = typeof window !== "undefined" && import.meta.env.MODE !== "test" && !isTauri();
        if (!browserPreview) {
          try {
            const vaultStatus = await loadSecretsVault(
              buildSecretsMigrationHint({
                connections: normalized.connections,
                sshProfiles: normalized.sshProfiles,
                aiBaseUrl: normalized.aiSettings.baseUrl,
              }),
            );
            if (cancelled) return;
            aiKeyScope.current = vaultStatus.aiApiKeyConfigured ? getAiCredentialScope(normalized.aiSettings) : null;
            setAiApiKeyConfigured(vaultStatus.aiApiKeyConfigured);
          } catch {
            if (cancelled) return;
            aiKeyScope.current = null;
            setAiApiKeyConfigured(false);
            toast.error("系统钥匙串暂不可用，已保留本地数据，请解锁后重新启动。");
            setReady(true);
            return;
          }
        }
        backupReady.current = true;
        setReady(true);
      })
      .catch((error) => {
        console.error(error);
        if (!cancelled) {
          setReady(true);
          toast.error(`本地数据读取失败，已保留磁盘数据：${error instanceof Error ? error.message : "请恢复本地数据后重新启动。"}`);
        }
      });

    return () => {
      cancelled = true;
    };
  }, []);

  const reloadBackupState = useCallback(async () => {
    const normalized = normalizeState(await readAppStorage());
    for (const id of metadataFetchInFlight.current.keys()) {
      metadataGeneration.current.set(id, (metadataGeneration.current.get(id) ?? 0) + 1);
    }
    metadataFetchInFlight.current.clear();
    indexFieldFetchInFlight.current.clear();
    const vault = await loadSecretsVault(buildSecretsMigrationHint({
      connections: normalized.connections,
      sshProfiles: normalized.sshProfiles,
      aiBaseUrl: normalized.aiSettings.baseUrl,
    }));
    aiKeyScope.current = vault.aiApiKeyConfigured ? getAiCredentialScope(normalized.aiSettings) : null;
    lastScheduledState.current = normalized;
    flushSync(() => {
      setState(normalized);
      setAiApiKeyConfigured(vault.aiApiKeyConfigured);
    });
    await refreshTerminalSshHosts();
  }, [refreshTerminalSshHosts]);

  const schedulePersistence = useCallback((state: AppStateShape) => {
    const previous = lastScheduledState.current;
    const dirty = new Set<StoragePartition>();
    if (!previous || previous.drafts !== state.drafts || previous.currentConnectionId !== state.currentConnectionId) {
      dirty.add("hot");
    }
    if (!previous || (Object.keys(state) as Array<keyof AppStateShape>).some((key) =>
      key !== "drafts" && key !== "currentConnectionId" && previous[key] !== state[key])) {
      dirty.add("cold");
    }
    lastScheduledState.current = state;
    if (dirty.size) persistQueue.current.schedule({ state, dirty });
  }, []);

  useLayoutEffect(() => {
    if (storageLoaded && !backupPersistencePaused.current) schedulePersistence(state);
  }, [schedulePersistence, storageLoaded, state]);

  const flushBackupState = useCallback(async () => {
    await initialLoad.current;
    if (!backupReady.current) throw new Error("Elasticsearch 本地数据尚未就绪。");
    await aiSettingsSaveQueue.current;
    await flushAppState();
    backupPersistencePaused.current = true;
    return () => {
      backupPersistencePaused.current = false;
      schedulePersistence(committedState.current);
    };
  }, [flushAppState, schedulePersistence]);

  useEffect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let active = true;
    void getCurrentWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (closing.current) return;
      closing.current = true;
      try {
        await flushAppState();
        // 数据任务未结束时窗口会保留，需允许之后再次关闭。
        if (!await finishWindowClose()) closing.current = false;
      } catch (error) {
        console.error(error);
        toast.error("关闭前保存失败，请重试关闭窗口。");
        closing.current = false;
      }
    }).then((stop) => {
      if (active) unlisten = stop;
      else stop();
    }).catch((error) => console.error(error));
    return () => { active = false; unlisten?.(); };
  }, [flushAppState]);

  const currentConnection = useMemo(
    () => state.connections.find((item) => item.id === state.currentConnectionId) ?? null,
    [state.connections, state.currentConnectionId],
  );

  const currentConnectionId = currentConnection?.id ?? null;
  const currentDraft = useMemo(
    () => currentConnectionId !== null
      ? state.drafts[currentConnectionId] ?? createDefaultDraft(currentConnectionId)
      : null,
    [currentConnectionId, state.drafts],
  );

  const requestsForCurrentConnection = useMemo(
    () => (currentConnectionId !== null ? getConnectionRequests(currentConnectionId, state.requests) : []),
    [currentConnectionId, state.requests],
  );
  const responsePreviewBytes = normalizeResponsePreviewBytes(state.settings.responsePreviewBytes);


  const value = useMemo<AppStateContextValue>(
    () => {
      const ctx: AppStateActionContext = {
        state,
        setState,
        setAiApiKeyConfigured,
        aiKeyScope,
        aiSettingsSaveQueue,
        indexFieldFetchInFlight,
        metadataFetchInFlight,
        metadataGeneration,
        committedState,
        mergedSshProfilesRef,
      };
      return {
        ready,
        registerPendingDraftFlush,
        flushAppState,
        flushBackupState,
        reloadBackupState,
        connections: state.connections,
        sshProfiles: mergedSshProfiles,
        terminalSshError,
        searchMetadataByConnection: state.searchMetadata,
        currentConnection,
        currentDraft,
        requestsForCurrentConnection,
        errorLoggingEnabled: isErrorLoggingEnabled(state.settings),
        responsePreviewBytes,
        aiSettings: state.aiSettings,
        aiApiKeyConfigured,
        aiAnalysisHistory: state.aiAnalysisHistory,
        errorLogs: state.errorLogs,
        statusHistoryByConnection: state.statusHistory,
        ...createSettingsActions(ctx),
        getSshProfileForConnection(connection) {
          if (!connection.sshProfileId) {
            return null;
          }
          return mergedSshProfiles.find((profile) => profile.id === connection.sshProfileId) ?? null;
        },
        refreshTerminalSshHosts,
        ...createRequestActions(ctx),
        ...createSearchMetadataActions(ctx),
        ...createConnectionActions(ctx),
      };
    },
    [aiApiKeyConfigured, currentConnection, currentDraft, flushAppState, flushBackupState, reloadBackupState, mergedSshProfiles, ready, refreshTerminalSshHosts, registerPendingDraftFlush, requestsForCurrentConnection, responsePreviewBytes, state, terminalSshError],
  );

  const storeRef = useRef<AppStateStore | null>(null);
  if (!storeRef.current) storeRef.current = createAppStateStore(value);
  useLayoutEffect(() => { storeRef.current!.publish(value); }, [value]);

  return <AppStateContext.Provider value={storeRef.current}>{children}</AppStateContext.Provider>;
}

function useAppStateStore() {
  const store = useContext(AppStateContext);
  if (!store) {
    throw new Error("useAppState must be used within AppStateProvider");
  }
  return store;
}

export function useAppStateField<K extends keyof AppStateView>(key: K): AppStateView[K] {
  const store = useAppStateStore();
  const subscribe = useCallback((listener: () => void) => store.subscribeField(key, listener), [store, key]);
  const getSnapshot = useCallback(() => store.getFieldSnapshot(key), [store, key]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

export function useAppActions(): AppStateActions {
  return useAppStateStore().getActions();
}

export function useAppState() {
  const store = useAppStateStore();
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
