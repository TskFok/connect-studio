import type { BackupMode } from "../ipc/bindings";
import { createElement, createRef } from "react";
import { $req } from "../utils/dom";
import { mountWorkspaceRoot } from "../components/workspace-error-boundary/workspaceRoot";
import {
  DbWorkspace,
  type DbWorkspaceHandle,
} from "../workspaces/db/DbWorkspace";
import { getRuntimeInfo } from "../workspaces/db/services/tauriCommands";
import type { ConnectionConfig } from "../workspaces/db/types";
import {
  logStoredCrashBreadcrumbs,
  setRuntimeInfoBreadcrumb,
} from "../workspaces/db/utils/crashBreadcrumbs";

export interface DbController {
  setActive: (active: boolean) => void;
  setTheme: (theme: "light" | "dark") => void;
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
  reload: (mode?: BackupMode) => Promise<void> | void;
  destroy: () => void;
}

export interface DbWorkspaceCallbacks {
  initialTheme: "light" | "dark";
  initialActive?: boolean;
  onThemeChange?: (theme: "light" | "dark") => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (connections: ConnectionConfig[]) => void;
}

export function initDbWorkspace(
  callbacks: DbWorkspaceCallbacks,
): DbController {
  logStoredCrashBreadcrumbs();
  void getRuntimeInfo()
    .then((runtimeInfo) => {
      setRuntimeInfoBreadcrumb(runtimeInfo);
    })
    .catch(() => undefined);

  const container = $req("#dbWorkspaceRoot");
  const root = mountWorkspaceRoot(container, { workspace: "数据库" });
  const workspaceRef = createRef<DbWorkspaceHandle>();

  let isActive = callbacks.initialActive ?? true;
  let currentTheme: "light" | "dark" = callbacks.initialTheme;

  const render = () => {
    root.render(
      createElement(DbWorkspace, {
        ref: workspaceRef,
        active: isActive,
        theme: currentTheme,
        onThemeChange: callbacks.onThemeChange,
        onOpenTerminalSsh: callbacks.onOpenTerminalSsh,
        onConnectionsChange: callbacks.onConnectionsChange,
      }),
    );
  };

  render();

  return {
    setActive(active: boolean) {
      if (isActive === active) return;
      isActive = active;
      render();
    },
    setTheme(theme: "light" | "dark") {
      if (currentTheme === theme) return;
      currentTheme = theme;
      render();
    },
    openConnections() {
      workspaceRef.current?.openConnections();
    },
    openNewConnection() {
      workspaceRef.current?.openNewConnection();
    },
    openConnection(connectionId: string) {
      workspaceRef.current?.openConnection(connectionId);
    },
    toggleSidebar() {
      workspaceRef.current?.toggleSidebar();
    },
    refreshTerminalSshHosts() {
      workspaceRef.current?.refreshTerminalSshHosts();
    },
    reload(mode: BackupMode = "merge") {
      return workspaceRef.current?.reload(mode);
    },
    destroy() {
      root.unmount();
    },
  };
}
