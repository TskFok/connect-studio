import type { BackupMode } from "./backup";
import { createElement, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { $req } from "../utils/dom";
import { describeLoadFailure, PageLoadBoundary } from "../workspaces/es/components/page-load-boundary";
import {
  EsWorkspace,
  type EsWorkspaceHandle,
} from "../workspaces/es/EsWorkspace";
import type { ConnectionProfile, SshProfile } from "../workspaces/es/types/connections";

export interface EsController {
  setActive: (active: boolean) => void;
  setTheme: (theme: "light" | "dark") => void;
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
  reload: (mode?: BackupMode) => Promise<void> | void;
  flushBackupState: () => Promise<() => void>;
  destroy: () => void;
}

export interface EsWorkspaceCallbacks {
  initialTheme: "light" | "dark";
  onBackToDataHome?: () => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (connections: ConnectionProfile[], sshProfiles: SshProfile[]) => void;
}

export function initEsWorkspace(callbacks: EsWorkspaceCallbacks): EsController {
  const container = $req("#esWorkspaceRoot");
  const root: Root = createRoot(container, {
    onCaughtError(error, info) {
      // PageLoadBoundary 已记录包含路由的脱敏错误。
      if (!(info.errorBoundary instanceof PageLoadBoundary)) {
        console.error("[ES 渲染错误]", describeLoadFailure(error, "", info.componentStack));
      }
    },
  });
  const workspaceRef = createRef<EsWorkspaceHandle>();

  let isActive = false;
  let currentTheme: "light" | "dark" = callbacks.initialTheme;

  const render = () => {
    root.render(
      createElement(EsWorkspace, {
        ref: workspaceRef,
        active: isActive,
        theme: currentTheme,
        onBackToDataHome: callbacks.onBackToDataHome,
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
    async flushBackupState() {
      if (!workspaceRef.current) throw new Error("工作台正在初始化，请稍后重试。");
      return workspaceRef.current.flushBackupState();
    },
    destroy() {
      root.unmount();
    },
  };
}
