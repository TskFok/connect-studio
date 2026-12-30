import { createElement, type ReactNode } from "react";
import { createRoot, type RootOptions } from "react-dom/client";
import { ErrorScopeContext, ScopedErrorBoundary } from "./ScopedErrorBoundary";
import { WorkspaceErrorBoundary } from "./WorkspaceErrorBoundary";
import { sanitize } from "../../utils/logRedaction";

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

/** 不经过任何边界、因而无法确定来源的错误。 */
const UNKNOWN_SCOPE = "应用";

/** React 根的错误回调：被捕获的错误按捕获它的边界归属到工作台，已自行上报的边界跳过。 */
export const renderErrorHandlers: Required<
  Pick<RootOptions, "onCaughtError" | "onUncaughtError" | "onRecoverableError">
> = {
  onCaughtError(error, { errorBoundary, componentStack }) {
    const boundary = errorBoundary instanceof ScopedErrorBoundary ? errorBoundary : null;
    if (boundary?.reportsOwnErrors) return;
    reportWorkspaceError(boundary?.context ?? UNKNOWN_SCOPE, "caught", error, componentStack);
  },
  onUncaughtError(error, { componentStack }) {
    reportWorkspaceError(UNKNOWN_SCOPE, "uncaught", error, componentStack);
  },
  onRecoverableError(error, { componentStack }) {
    reportWorkspaceError(UNKNOWN_SCOPE, "recoverable", error, componentStack);
  },
};

export interface WorkspaceRoot {
  render: (node: ReactNode) => void;
  unmount: () => void;
}

/** 创建工作台 React 根：外层统一包一层错误边界，并把各类渲染错误接到同一个上报函数。 */
export function mountWorkspaceRoot(container: Element, workspace: string): WorkspaceRoot {
  const root = createRoot(container, renderErrorHandlers);
  return {
    render(node) {
      root.render(createElement(
        ErrorScopeContext.Provider,
        { value: workspace },
        createElement(WorkspaceErrorBoundary, { workspace, children: node }),
      ));
    },
    unmount() {
      root.unmount();
    },
  };
}
