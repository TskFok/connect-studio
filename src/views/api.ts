import { createElement, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { $req } from "../utils/dom";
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
  destroy: () => void;
}

export interface ApiWorkspaceCallbacks {
  onEndpointCountChange?: (count: number) => void;
  onEnvironmentSummaryChange?: (summary: ApiWorkspaceEnvironmentSummary) => void;
}

export function initApiWorkspace(callbacks: ApiWorkspaceCallbacks = {}): ApiWorkspaceController {
  const container = $req("#apiWorkspaceRoot");
  const root: Root = createRoot(container);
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
    destroy() {
      root.unmount();
    },
  };
}
