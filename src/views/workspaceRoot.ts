import { createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { WorkspaceErrorBoundary } from "../components/workspace-error-boundary/WorkspaceErrorBoundary";
import { sanitize } from "../workspaces/es/components/page-load-boundary";

export type WorkspaceErrorKind = "caught" | "uncaught" | "recoverable";

export interface WorkspaceErrorReport {
  workspace: string;
  kind: WorkspaceErrorKind;
  message: string;
  stack?: string;
  componentStack?: string;
}

/** 所有工作台共用的渲染错误上报：脱敏后写入控制台。 */
export function reportWorkspaceError(
  workspace: string,
  kind: WorkspaceErrorKind,
  error: unknown,
  componentStack?: string | null,
): WorkspaceErrorReport {
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  const report: WorkspaceErrorReport = {
    workspace,
    kind,
    message: sanitize(message || "未知渲染错误", 512),
    stack: error instanceof Error && typeof error.stack === "string" ? sanitize(error.stack, 2400) : undefined,
    componentStack: componentStack ? sanitize(componentStack, 1600) : undefined,
  };
  const log = kind === "recoverable" ? console.warn : console.error;
  log(`[${workspace} 渲染错误]`, report);
  return report;
}

export interface WorkspaceRootOptions {
  /** 日志与回退界面中使用的工作台名称。 */
  workspace: string;
  /** 返回 true 表示该边界已自行上报，统一上报时跳过以免重复。 */
  isSelfReportingBoundary?: (boundary: unknown) => boolean;
}

export interface WorkspaceRoot {
  render: (node: ReactNode) => void;
  unmount: () => void;
}

/** 创建工作台 React 根：外层统一包一层错误边界，并把各类渲染错误接到同一个上报函数。 */
export function mountWorkspaceRoot(container: Element, options: WorkspaceRootOptions): WorkspaceRoot {
  const { workspace, isSelfReportingBoundary } = options;
  const root = createRoot(container, {
    onCaughtError(error, info) {
      if (isSelfReportingBoundary?.(info.errorBoundary)) return;
      reportWorkspaceError(workspace, "caught", error, info.componentStack);
    },
    onUncaughtError(error, info) {
      reportWorkspaceError(workspace, "uncaught", error, info.componentStack);
    },
    onRecoverableError(error, info) {
      reportWorkspaceError(workspace, "recoverable", error, info.componentStack);
    },
  });

  return {
    render(node) {
      root.render(createElement(WorkspaceErrorBoundary, { workspace, children: node }));
    },
    unmount() {
      root.unmount();
    },
  };
}
