import { Suspense } from "react";
import { WorkspaceVisibleContext } from "../components/ui/workspace-visible";
import { ErrorScopeContext } from "../components/workspace-error-boundary/ScopedErrorBoundary";
import { WorkspaceErrorBoundary } from "../components/workspace-error-boundary/WorkspaceErrorBoundary";
import { useShell, useShellState } from "./shell";
import type { WorkspaceDefinition } from "./workspace";
import { WorkspaceLoadFailure, WorkspaceLoading, WorkspaceUnavailable } from "./WorkspacePanel";

/**
 * 一个工作台的位置。首次打开后保持挂载，用 CSS 切换显示。
 * 五个工作台在同一个 React root 中，渲染错误必须止于各自的边界，否则会卸载整个应用。
 * 不能用 <Activity> 隐藏：它会清理 effect，使终端会话、快捷键和自动保存停止。
 */
export function WorkspacePane({ workspace }: { workspace: WorkspaceDefinition }) {
  const active = useShellState((state) => state.current === workspace);
  return (
    <section className={active ? "view is-on" : "view"} data-ws={workspace.id}>
      <div className="workspace-mount">
        <WorkspaceVisibleContext.Provider value={active}>
          <ErrorScopeContext.Provider value={workspace.label}>
            <WorkspaceErrorBoundary>
              <PaneContent workspace={workspace} active={active} />
            </WorkspaceErrorBoundary>
          </ErrorScopeContext.Provider>
        </WorkspaceVisibleContext.Provider>
      </div>
    </section>
  );
}

function PaneContent({ workspace, active }: { workspace: WorkspaceDefinition; active: boolean }) {
  const { id, label } = workspace;
  const shell = useShell();
  const state = useShellState(({ slots }) => slots[id]);
  const theme = useShellState((shellState) => shellState.theme);
  const slot = shell.slot(id);
  switch (state.status) {
    case "idle":
      return null;
    case "loading":
      return <WorkspaceLoading label={label} />;
    case "unavailable":
      return <WorkspaceUnavailable label={label} reason={state.reason} />;
    case "failed":
      return <WorkspaceLoadFailure label={label} error={state.error} onRetry={() => slot?.open()} />;
    case "mounted":
      // 工作台内未处理的挂起止于此处，不会让其他工作台显示占位内容。
      return (
        <Suspense fallback={<WorkspaceLoading label={label} />}>
          <state.View active={active} theme={theme} host={shell.host(id)} ref={slot!.attach} />
        </Suspense>
      );
  }
}
