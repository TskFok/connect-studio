import { createElement, createRef } from "react";
import { $req } from "../utils/dom";
import { mountWorkspaceRoot } from "../components/workspace-error-boundary/workspaceRoot";
import {
  TerminalWorkspace,
  type TerminalWorkspaceHandle,
} from "../workspaces/terminal/TerminalWorkspace";

export interface TerminalController {
  setActive: (active: boolean) => void;
  setTheme: (theme: "light" | "dark") => void;
  toggleSidebar: () => void;
  openHostModal: () => void;
  closeHostModal: () => void;
  reload: () => Promise<void> | void;
  destroy: () => void;
}

export interface TerminalWorkspaceCallbacks {
  initialTheme: "light" | "dark";
  onBadgeCountChange?: (count: number) => void;
  onThemeChange?: (theme: "light" | "dark") => void;
}

export function initTerminalWorkspace(
  callbacks: TerminalWorkspaceCallbacks,
): TerminalController {
  const container = $req("#terminalWorkspaceRoot");
  const root = mountWorkspaceRoot(container, { workspace: "终端" });
  const workspaceRef = createRef<TerminalWorkspaceHandle>();

  let isActive = false;
  let currentTheme: "light" | "dark" = callbacks.initialTheme;

  const render = () => {
    root.render(
      createElement(TerminalWorkspace, {
        ref: workspaceRef,
        active: isActive,
        theme: currentTheme,
        onBadgeCountChange: callbacks.onBadgeCountChange,
        onThemeChange: callbacks.onThemeChange,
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
    toggleSidebar() {
      workspaceRef.current?.toggleSidebar();
    },
    openHostModal() {
      workspaceRef.current?.navigateToConnections();
    },
    closeHostModal() {
      // Radix Dialog 自行响应 Escape，不干预终端内 Esc
    },
    reload() {
      return workspaceRef.current?.reload();
    },
    destroy() {
      root.unmount();
    },
  };
}
