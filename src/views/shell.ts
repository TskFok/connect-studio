import { setTheme as setTauriTheme } from "@tauri-apps/api/app";
import { createContext, useContext } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { commands, type BackupMode, type StartupFailure } from "../ipc/bindings";
import type { PaletteItem, WorkspaceId } from "../types";
import { createBackupCoordinator } from "./backup";
import { createDirectoryLoader } from "./directory";
import { WORKSPACES } from "./registry";
import type { EnvironmentSummary, Theme, WorkspaceDefinition, WorkspaceHost } from "./workspace";
import { createWorkspaceSlot, type SlotState, type WorkspaceSlot } from "./workspaceSlot";

const THEME_STORAGE_KEY = "cs.theme";
export const DEFAULT_WORKSPACE: WorkspaceId = "db";

export interface ShellState {
  current: WorkspaceDefinition;
  theme: Theme;
  slots: Record<WorkspaceId, SlotState>;
  /** 顶栏徽标的数量。 */
  counts: Partial<Record<WorkspaceId, number>>;
  /** 可从全局搜索打开的连接。 */
  connections: Partial<Record<WorkspaceId, PaletteItem[]>>;
  environments: Partial<Record<WorkspaceId, EnvironmentSummary | null>>;
  /** 全局搜索的关键字；未打开时为 null。 */
  search: string | null;
}

/**
 * 外壳的状态与操作，不依赖界面。工作台的操作要在切换之后立即排队，快捷键也要读取最新状态，
 * 因此放在 store 中而不是组件 state；界面按需订阅，切换工作台或更新徽标只重新渲染相关部分。
 */
export interface Shell {
  store: StoreApi<ShellState>;
  backup: ReturnType<typeof createBackupCoordinator>;
  host: (id: WorkspaceId) => WorkspaceHost;
  slot: (id: WorkspaceId) => WorkspaceSlot | undefined;
  /** 处理调试参数，加载当前工作台并查询其余工作台的目录。 */
  start: (params: URLSearchParams) => void;
  select: (workspace: WorkspaceDefinition) => void;
  setTheme: (theme: Theme) => void;
  /** 打开指定连接；不指定时打开连接管理。 */
  openConnection: (id: WorkspaceId, connectionId?: string) => void;
  openEnvironment: () => void;
  toggleSidebar: () => void;
  setSearch: (search: string | null) => void;
}

function initialTheme(): Theme {
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function findWorkspace(id: string | null): WorkspaceDefinition | undefined {
  // `data` 是数据库工作台的旧名称。
  return WORKSPACES.find((workspace) => workspace.id === (id === "data" ? "db" : id));
}

/** 主题变量和 Tailwind 的 dark 变体都以 <html> 为准，它在 React 树之外；写入后再通知界面，工作台才能读到新的变量。 */
function applyTheme(theme: Theme): void {
  document.documentElement.dataset.theme = theme;
  document.documentElement.classList.toggle("dark", theme === "dark");
  localStorage.setItem(THEME_STORAGE_KEY, theme);
  if ("__TAURI_INTERNALS__" in window) {
    void setTauriTheme(theme).catch(() => undefined);
  }
}

export function createShell(startupFailures: readonly StartupFailure[]): Shell {
  const failures = new Map(startupFailures.map(({ workspace, message }) => [workspace, message]));
  const theme = initialTheme();
  applyTheme(theme);

  const store = createStore<ShellState>(() => ({
    current: findWorkspace(DEFAULT_WORKSPACE)!,
    theme,
    slots: Object.fromEntries(WORKSPACES.map(({ id }): [WorkspaceId, SlotState] => {
      const reason = failures.get(id);
      return [id, reason === undefined ? { status: "idle" } : { status: "unavailable", reason }];
    })) as ShellState["slots"],
    counts: {},
    connections: {},
    environments: {},
    search: null,
  }));

  function setEntry<K extends "slots" | "counts" | "connections" | "environments">(
    key: K, id: WorkspaceId, value: ShellState[K][WorkspaceId],
  ): void {
    store.setState((state) => ({ [key]: { ...state[key], [id]: value } }) as Pick<ShellState, K>);
  }

  const directory = createDirectoryLoader((id, { count, connections }) => {
    setEntry("counts", id, count);
    if (connections) setEntry("connections", id, connections);
  });

  /** 整体备份读写数据期间不挂载新的工作台，否则它可能读到旧数据，或在备份期间写入。 */
  let backupInProgress: Promise<void> | null = null;

  /** 可用的工作台；启动失败的不在其中。 */
  const slots = new Map(WORKSPACES.filter(({ id }) => !failures.has(id)).map((workspace) => [
    workspace.id,
    createWorkspaceSlot(workspace, {
      onStateChange: (state) => setEntry("slots", workspace.id, state),
      async whenMountable() {
        while (backupInProgress) await backupInProgress;
      },
    }),
  ]));
  const currentSlot = () => slots.get(store.getState().current.id);

  function setTheme(next: Theme): void {
    applyTheme(next);
    store.setState({ theme: next });
  }

  function select(workspace: WorkspaceDefinition): void {
    store.setState({ current: workspace });
    currentSlot()?.open();
  }

  function openConnection(id: WorkspaceId, connectionId?: string): void {
    const workspace = findWorkspace(id);
    if (!workspace) return;
    select(workspace);
    currentSlot()?.run((handle) => {
      if (connectionId) handle.openConnection?.(connectionId);
      else handle.openConnections?.();
    });
  }

  function openSshHosts(): void {
    const workspace = WORKSPACES.find(({ providesSshHosts }) => providesSshHosts);
    if (!workspace) return;
    select(workspace);
    currentSlot()?.run((handle) => handle.openSshHosts?.());
  }

  function refreshSshHosts(): void {
    for (const workspace of WORKSPACES) {
      const slot = slots.get(workspace.id);
      if (!slot) continue;
      if (slot.mounted()) slot.handle()?.refreshTerminalSshHosts?.();
      // 搜索结果中的隧道名称来自 SSH 主机。
      else if (workspace.hasConnections) void directory.refresh(workspace);
    }
  }

  const hosts = new Map(WORKSPACES.map(({ id }): [WorkspaceId, WorkspaceHost] => [id, {
    onThemeChange: setTheme,
    onCountChange(count) {
      directory.stop(id);
      setEntry("counts", id, count);
    },
    onConnectionsChange(items) {
      directory.stop(id);
      setEntry("connections", id, items);
    },
    onSshHostsChange: refreshSshHosts,
    onOpenSshHosts: openSshHosts,
    onEnvironmentChange: (summary) => setEntry("environments", id, summary),
  }]));

  async function flushWorkspaces(): Promise<void | (() => void)> {
    // 有工作台停用时后端会拒绝整体备份并说明原因，无需先落盘。
    if (failures.size) return;
    // 先阻止挂载再落盘：未挂载的工作台没有未保存的数据。
    let allowMounting = () => {};
    backupInProgress = new Promise((resolve) => { allowMounting = resolve; });
    const results = await Promise.allSettled(WORKSPACES.map(async ({ id, label, flushesBeforeBackup }) => {
      const slot = slots.get(id);
      if (!slot?.mounted()) return;
      const handle = slot.handle();
      if (!handle && flushesBeforeBackup) throw new Error(`${label}工作台正在初始化，请稍后重试。`);
      return handle?.flushBackupState?.();
    }));
    const resume = () => {
      for (const result of results) {
        if (result.status !== "fulfilled") continue;
        try {
          result.value?.();
        } catch (error) {
          console.error("恢复工作台写入失败：", error);
        }
      }
      backupInProgress = null;
      allowMounting();
    };
    const failure = results.find((result) => result.status === "rejected");
    if (!failure) return resume;
    resume();
    throw failure.reason;
  }

  async function reloadWorkspaces(mode: BackupMode, providesSshHosts: boolean): Promise<void> {
    const results = await Promise.allSettled(
      WORKSPACES
        .filter((workspace) => slots.has(workspace.id) && Boolean(workspace.providesSshHosts) === providesSshHosts)
        // 未挂载的工作台在挂载时读取导入后的数据，这里只更新它的目录。
        .map(async (workspace) => slots.get(workspace.id)?.handle()?.reload(mode) ?? directory.refresh(workspace)),
    );
    const errors = results.flatMap((result) => result.status === "rejected" ? [String(result.reason)] : []);
    if (errors.length) throw new Error(errors.join("；"));
  }

  return {
    store,
    backup: createBackupCoordinator({
      ipc: commands,
      flush: flushWorkspaces,
      reloadTerminal: (mode) => reloadWorkspaces(mode, true),
      reloadWorkspaces: (mode) => reloadWorkspaces(mode, false),
    }),
    host: (id) => hosts.get(id)!,
    slot: (id) => slots.get(id),
    select,
    setTheme,
    openConnection,
    openEnvironment: () => currentSlot()?.run((handle) => handle.openEnvironment?.()),
    toggleSidebar: () => currentSlot()?.run((handle) => handle.toggleSidebar()),
    setSearch: (search) => store.setState({ search }),
    start(params) {
      const requested = findWorkspace(params.get("ws"));
      if (requested) select(requested);
      const connectionsOf = findWorkspace(params.get("p"));
      if (connectionsOf?.hasConnections) openConnection(connectionsOf.id);
      if (params.get("new")) {
        if (!store.getState().current.hasConnections) select(findWorkspace(DEFAULT_WORKSPACE)!);
        currentSlot()?.run((handle) => handle.openNewConnection?.());
      }
      if (params.get("pal")) store.setState({ search: "" });
      if (params.get("host")) openSshHosts();
      const requestedTheme = params.get("theme");
      if (requestedTheme === "dark" || requestedTheme === "light") setTheme(requestedTheme);

      // 只加载当前工作台；目录查询包含它，加载失败时仍能显示数量和搜索结果。
      currentSlot()?.open();
      for (const workspace of WORKSPACES) {
        if (slots.has(workspace.id)) void directory.refresh(workspace);
      }
    },
  };
}

const ShellContext = createContext<Shell | null>(null);
export const ShellProvider = ShellContext.Provider;

export function useShell(): Shell {
  const shell = useContext(ShellContext);
  if (!shell) throw new Error("外壳组件必须在 ShellProvider 内使用");
  return shell;
}

/** 订阅外壳状态的一部分；只有选取的值变化时才重新渲染。 */
export function useShellState<T>(selector: (state: ShellState) => T): T {
  return useStore(useShell().store, selector);
}
