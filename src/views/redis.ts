import type { BackupMode } from "../ipc/bindings";
import { createElement, createRef } from "react";
import { $req } from "../utils/dom";
import { mountWorkspaceRoot } from "../components/workspace-error-boundary/workspaceRoot";
import {
  RedisWorkspace,
  type RedisWorkspaceHandle,
} from "../workspaces/redis/RedisWorkspace";
import type { ConnectionProfile } from "../workspaces/redis/lib/types";

export interface RedisController {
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

export interface RedisWorkspaceCallbacks {
  initialTheme: "light" | "dark";
  onThemeChange?: (theme: "light" | "dark") => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (profiles: ConnectionProfile[]) => void;
}

export function initRedisWorkspace(
  callbacks: RedisWorkspaceCallbacks,
): RedisController {
  const container = $req("#redisWorkspaceRoot");
  const root = mountWorkspaceRoot(container, { workspace: "Redis" });
  const workspaceRef = createRef<RedisWorkspaceHandle>();

  let isActive = false;
  let currentTheme: "light" | "dark" = callbacks.initialTheme;

  const render = () => {
    root.render(
      createElement(RedisWorkspace, {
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
