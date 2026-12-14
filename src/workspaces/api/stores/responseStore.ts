import { create } from 'zustand';
import type { StreamMessage } from '../types';

export interface HttpResponseState {
  status?: number;
  statusText?: string;
  headers: Record<string, string>;
  body: string;
  timeMs?: number;
  truncated?: boolean;
  sizeBytes?: number;
  /** 仅保留在当前响应中，不写入历史和项目。 */
  bodyBase64?: string;
  loading: boolean;
  error?: string;
}

export interface StreamState {
  connected: boolean;
  messages: StreamMessage[];
  droppedCount: number;
  loading: boolean;
  error?: string;
}

const MAX_STREAM_MESSAGES = 2000;

function boundedMessages(messages: StreamMessage[], droppedCount = 0) {
  const excess = Math.max(0, messages.length - MAX_STREAM_MESSAGES);
  return { messages: excess ? messages.slice(excess) : messages, droppedCount: droppedCount + excess };
}

/** 项目树在下次同步树数据后应展开的项目/模块（由面板消费后清除） */
export type PendingTreeExpand = { projectId: number; moduleId?: number };

// 即使协议不变，切换请求也要终止之前的流并丢弃迟到的回调。
let responseView = new AbortController();
export const currentResponseSignal = () => responseView.signal;

export const useResponseStore = create<{
  mode: 'http' | 'stream';
  http: HttpResponseState;
  stream: StreamState;
  historyRefreshTrigger: number;
  favoritesRefreshTrigger: number;
  projectsRefreshTrigger: number;
  pendingTreeExpand: PendingTreeExpand | null;
  setPendingTreeExpand: (p: PendingTreeExpand | null) => void;
  setHttpResponse: (r: Partial<HttpResponseState>) => void;
  setStreamState: (s: Partial<StreamState>) => void;
  addStreamMessage: (m: Omit<StreamMessage, 'id'>) => void;
  clearStreamMessages: () => void;
  setMode: (m: 'http' | 'stream') => void;
  reset: (mode?: 'http' | 'stream') => void;
  refreshHistory: () => void;
  refreshFavorites: () => void;
  refreshProjects: () => void;
}>((set) => ({
  mode: 'http',
  historyRefreshTrigger: 0,
  favoritesRefreshTrigger: 0,
  projectsRefreshTrigger: 0,
  pendingTreeExpand: null,
  http: {
    headers: {},
    body: '',
    loading: false,
  },
  stream: {
    connected: false,
    messages: [],
    droppedCount: 0,
    loading: false,
  },

  setHttpResponse: (r) =>
    set((s) => ({
      http: {
        ...s.http,
        ...('body' in r && { bodyBase64: undefined, sizeBytes: undefined, truncated: undefined }),
        ...r,
      },
    })),
  setStreamState: (s) =>
    set((state) => ({
      stream: { ...state.stream, ...s, ...(s.messages && boundedMessages(s.messages)) },
    })),
  addStreamMessage: (m) =>
    set((s) => ({
      stream: {
        ...s.stream,
        ...boundedMessages([
          ...s.stream.messages,
          { ...m, id: `${Date.now()}-${Math.random().toString(36).slice(2)}` },
        ], s.stream.droppedCount),
      },
    })),
  clearStreamMessages: () =>
    set((s) => ({
      stream: { ...s.stream, messages: [], droppedCount: 0 },
    })),
  setMode: (mode) => set({ mode }),
  refreshHistory: () =>
    set((s) => ({ historyRefreshTrigger: s.historyRefreshTrigger + 1 })),
  refreshFavorites: () =>
    set((s) => ({ favoritesRefreshTrigger: s.favoritesRefreshTrigger + 1 })),
  refreshProjects: () =>
    set((s) => ({ projectsRefreshTrigger: s.projectsRefreshTrigger + 1 })),
  setPendingTreeExpand: (pendingTreeExpand) => set({ pendingTreeExpand }),
  reset: (mode) => {
    responseView.abort();
    responseView = new AbortController();
    set({
      ...(mode && { mode }),
      http: { headers: {}, body: '', loading: false },
      stream: { connected: false, messages: [], droppedCount: 0, loading: false },
      pendingTreeExpand: null,
    });
  },
}));
