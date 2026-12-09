import { create } from "zustand";

export interface ConnectionSummary {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: "password" | "key" | "key_password";
  groupId: string | null;
  /** 客户端 SSH keepalive 间隔（秒），0 表示关闭 */
  keepaliveIntervalSecs: number;
  /** 未收到对端数据时连续 keepalive 次数上限，达到后断开 */
  keepaliveMax: number;
  /** 是否为重点连接，用于连接列表高亮边框 */
  isImportant: boolean;
  createdAt: number;
  updatedAt: number;
  sortOrder: number;
}

export interface ConnectionInfo extends ConnectionSummary {
  password?: string | null;
  privateKey?: string | null;
  privateKeyPassphrase?: string | null;
}

/** 与后端 `SshClosePayload` 一致 */
export interface SshClosePayload {
  reason: string;
}

export interface ConnectionGroup {
  id: string;
  name: string;
  color: string;
  sortOrder: number;
}

export interface TerminalSession {
  id: string;
  connectionId: string;
  connectionName: string;
  active: boolean;
}

interface AppState {
  workspaceActive: boolean;
  setWorkspaceActive: (active: boolean) => void;

  sidebarCollapsed: boolean;
  toggleSidebar: () => void;

  theme: "light" | "dark";
  setTheme: (theme: "light" | "dark") => void;
  toggleTheme: () => void;

  connections: ConnectionSummary[];
  setConnections: (connections: ConnectionSummary[]) => void;
  groups: ConnectionGroup[];
  setGroups: (groups: ConnectionGroup[]) => void;

  sessions: TerminalSession[];
  activeSessionId: string | null;
  openTerminalCount: number;
  setOpenTerminalCount: (count: number) => void;
  addSession: (session: TerminalSession) => void;
  removeSession: (id: string) => void;
  setActiveSession: (id: string | null) => void;
}

function getInitialTheme(): "light" | "dark" {
  if (typeof document !== "undefined") {
    const hostTheme = document.documentElement.dataset.theme;
    if (hostTheme === "dark" || hostTheme === "light") return hostTheme;
  }
  if (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  ) {
    return "dark";
  }
  return "light";
}

export const useAppStore = create<AppState>((set) => ({
  workspaceActive: true,
  setWorkspaceActive: (workspaceActive) => set({ workspaceActive }),

  sidebarCollapsed: false,
  toggleSidebar: () =>
    set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed })),

  theme: getInitialTheme(),
  setTheme: (theme) => {
    if (typeof document !== "undefined") {
      document.documentElement.classList.toggle("dark", theme === "dark");
    }
    set({ theme });
  },
  toggleTheme: () =>
    set((state) => {
      const next = state.theme === "light" ? "dark" : "light";
      if (typeof document !== "undefined") {
        document.documentElement.classList.toggle("dark", next === "dark");
      }
      return { theme: next };
    }),

  connections: [],
  setConnections: (connections) => set({ connections }),
  groups: [],
  setGroups: (groups) => set({ groups }),

  sessions: [],
  activeSessionId: null,
  openTerminalCount: 0,
  setOpenTerminalCount: (openTerminalCount) => set({ openTerminalCount }),
  addSession: (session) =>
    set((state) => ({
      sessions: [...state.sessions, session],
      activeSessionId: session.id,
    })),
  removeSession: (id) =>
    set((state) => {
      const sessions = state.sessions.filter((s) => s.id !== id);
      return {
        sessions,
        activeSessionId:
          state.activeSessionId === id
            ? (sessions[sessions.length - 1]?.id ?? null)
            : state.activeSessionId,
      };
    }),
  setActiveSession: (id) => set({ activeSessionId: id }),
}));
