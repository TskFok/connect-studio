// ES 工作台的状态 store：每个 Provider 一份，业务状态整体放在 data 中以便按分区持久化。
import { createStore } from "zustand/vanilla";
import { createDefaultDraft, createEmptyStorage } from "../../lib/storage";
import { isErrorLoggingEnabled } from "../../lib/error-log-settings";
import { getConnectionRequests } from "../../lib/request-list";
import { normalizeResponsePreviewBytes } from "../../lib/response-snapshot";
import type { SshProfile } from "../../types/connections";
import type { AppStateShape, AppStateView } from "./types";

export type AppStoreState = {
  /** 首次读取已结束，无论成功与否。 */
  ready: boolean;
  /** 首次读取成功；为 false 时不能写盘，否则会用空白状态覆盖磁盘数据。 */
  storageLoaded: boolean;
  /** 需要持久化的全部业务状态。 */
  data: AppStateShape;
  terminalSshProfiles: SshProfile[];
  terminalSshError: string | null;
  aiApiKeyConfigured: boolean;
};

export type AppStore = ReturnType<typeof createAppStore>;

export function createAppStore() {
  return createStore<AppStoreState>(() => ({
    ready: false,
    storageLoaded: false,
    data: createEmptyStorage(),
    terminalSshProfiles: [],
    terminalSshError: null,
    aiApiKeyConfigured: false,
  }));
}

type Selectors = { [K in keyof AppStateView]: (state: AppStoreState) => AppStateView[K] };

/** 参数未变时返回上次的结果，使派生出的对象和数组保持稳定引用。 */
function memoizeLast<Args extends unknown[], Result>(compute: (...args: Args) => Result) {
  let last: { args: Args; result: Result } | null = null;
  return (...args: Args): Result => {
    if (!last || args.some((arg, index) => !Object.is(arg, last!.args[index]))) {
      last = { args, result: compute(...args) };
    }
    return last.result;
  };
}

/** 界面字段的选择器。带有记忆，因此与 store 一样每个 Provider 一份。 */
export function createViewSelectors(): Selectors {
  const mergeSshProfiles = memoizeLast((terminalProfiles: SshProfile[], legacyProfiles: SshProfile[]) => {
    const terminalIds = new Set(terminalProfiles.map((profile) => profile.id));
    return [...terminalProfiles, ...legacyProfiles.filter((profile) => !terminalIds.has(profile.id))];
  });
  const selectDraft = memoizeLast((connectionId: string | null, drafts: AppStateShape["drafts"]) =>
    connectionId !== null ? drafts[connectionId] ?? createDefaultDraft(connectionId) : null);
  const selectRequests = memoizeLast((connectionId: string | null, requests: AppStateShape["requests"]) =>
    connectionId !== null ? getConnectionRequests(connectionId, requests) : []);
  const currentConnection = ({ data }: AppStoreState) =>
    data.connections.find((item) => item.id === data.currentConnectionId) ?? null;

  return {
    ready: (state) => state.ready,
    connections: ({ data }) => data.connections,
    sshProfiles: (state) => mergeSshProfiles(state.terminalSshProfiles, state.data.sshProfiles),
    terminalSshError: (state) => state.terminalSshError,
    searchMetadataByConnection: ({ data }) => data.searchMetadata,
    currentConnection,
    currentDraft: (state) => selectDraft(currentConnection(state)?.id ?? null, state.data.drafts),
    requestsForCurrentConnection: (state) =>
      selectRequests(currentConnection(state)?.id ?? null, state.data.requests),
    errorLoggingEnabled: ({ data }) => isErrorLoggingEnabled(data.settings),
    responsePreviewBytes: ({ data }) => normalizeResponsePreviewBytes(data.settings.responsePreviewBytes),
    aiSettings: ({ data }) => data.aiSettings,
    aiApiKeyConfigured: (state) => state.aiApiKeyConfigured,
    aiAnalysisHistory: ({ data }) => data.aiAnalysisHistory,
    errorLogs: ({ data }) => data.errorLogs,
    statusHistoryByConnection: ({ data }) => data.statusHistory,
  };
}

export function selectView(selectors: Selectors, state: AppStoreState): AppStateView {
  return Object.fromEntries(
    Object.entries(selectors).map(([key, select]) => [key, select(state)]),
  ) as AppStateView;
}
