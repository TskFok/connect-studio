import type { BackupMode } from "../ipc/bindings";
import { createElement, createRef } from "react";
import { $req } from "../utils/dom";
import { mountWorkspaceRoot } from "../components/workspace-error-boundary/workspaceRoot";
import {
  ApiWorkspace,
  type ApiWorkspaceEnvironmentSummary,
  type ApiWorkspaceHandle,
} from "../workspaces/api/ApiWorkspace";

export interface ApiWorkspaceController {
  setActive: (active: boolean) => void;
  toggleSidebar: () => void;
  openEnvironmentQuickEdit: () => boolean;
  closeModals: () => void;
  reload: (mode?: BackupMode) => Promise<void> | void;
  flushBackupState: () => Promise<() => void>;
  destroy: () => void;
}

export interface ApiWorkspaceCallbacks {
  onEndpointCountChange?: (count: number) => void;
  onEnvironmentSummaryChange?: (summary: ApiWorkspaceEnvironmentSummary) => void;
}

export function initApiWorkspace(callbacks: ApiWorkspaceCallbacks = {}): ApiWorkspaceController {
  const container = $req("#apiWorkspaceRoot");
  const root = mountWorkspaceRoot(container, { workspace: "接口" });
  const workspaceRef = createRef<ApiWorkspaceHandle>();
  let isActive = false;

  const render = () => {
    root.render(
      createElement(ApiWorkspace, {
        ref: workspaceRef,
        active: isActive,
        onEndpointCountChange: callbacks.onEndpointCountChange,
        onEnvironmentSummaryChange: callbacks.onEnvironmentSummaryChange,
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
    toggleSidebar() {
      workspaceRef.current?.toggleSidebar();
    },
    openEnvironmentQuickEdit() {
      return workspaceRef.current?.openEnvironmentQuickEdit() ?? false;
    },
    closeModals() {
      workspaceRef.current?.closeModals();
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
