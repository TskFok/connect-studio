// ES 工作台全局状态 Provider：业务状态在 zustand store 中，Context 只传递 store 与动作的稳定引用。
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type PropsWithChildren } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { toast } from "sonner";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { finishWindowClose } from "../lib/tauri";
import { createAppState, type AppState } from "./app-state-internal/create-app-state";
import { selectView } from "./app-state-internal/store";
import type { AppStateActions, AppStateContextValue, AppStateView } from "./app-state-internal/types";
import { useEsHost } from "./workspace-context";

export type { AppStateActions, AppStateView } from "./app-state-internal/types";

const AppStateContext = createContext<AppState | null>(null);

export function AppStateProvider({ children }: PropsWithChildren) {
  const [appState] = useState(createAppState);
  useLayoutEffect(() => appState.startPersistence(), [appState]);
  useEffect(() => appState.load(), [appState]);
  useFlushOnWindowClose(appState.actions.flushAppState);

  return (
    <AppStateContext.Provider value={appState}>
      <HostSync />
      {children}
    </AppStateContext.Provider>
  );
}

/** 与宿主交换数据：显示时刷新终端 SSH 主机，读到本地数据后上报连接。 */
function HostSync() {
  const host = useEsHost();
  const { refreshTerminalSshHosts } = useAppActions();
  const ready = useAppStateField("ready");
  const connections = useAppStateField("connections");
  const sshProfiles = useAppStateField("sshProfiles");

  useEffect(() => {
    void refreshTerminalSshHosts();
  }, [refreshTerminalSshHosts]);

  useEffect(() => {
    if (host.active) void refreshTerminalSshHosts();
  }, [host.active, refreshTerminalSshHosts]);

  useEffect(() => {
    if (ready) host.onConnectionsChange?.(connections, sshProfiles);
  }, [ready, connections, sshProfiles, host]);

  return null;
}

function useFlushOnWindowClose(flushAppState: AppStateActions["flushAppState"]) {
  const closing = useRef(false);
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
}

function useAppStateContext() {
  const appState = useContext(AppStateContext);
  if (!appState) {
    throw new Error("useAppState must be used within AppStateProvider");
  }
  return appState;
}

export function useAppStateField<K extends keyof AppStateView>(key: K): AppStateView[K] {
  const { store, selectors } = useAppStateContext();
  return useStore(store, selectors[key]);
}

export function useAppActions(): AppStateActions {
  return useAppStateContext().actions;
}

/** 订阅全部界面字段；只需要个别字段时用 useAppStateField。 */
export function useAppState(): AppStateContextValue {
  const { store, selectors, actions } = useAppStateContext();
  const view = useStore(store, useShallow((state) => selectView(selectors, state)));
  return { ...view, ...actions };
}
