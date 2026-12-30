import type { ReactNode } from "react";
import { ScopedErrorBoundary } from "./ScopedErrorBoundary";

interface Props {
  children: ReactNode;
}

interface State {
  error: unknown;
  hasError: boolean;
}

/** 回退界面自身出错会波及外层，因此不能假定抛出的值可以转为文字。 */
function describeError(error: unknown): string {
  try {
    return error instanceof Error ? error.message : String(error);
  } catch {
    return "";
  }
}

/**
 * 工作台根级错误边界：兜住整个工作台的渲染错误，避免白屏。
 * 名称取自 ErrorScopeContext；不在此处记录日志，统一由 React 根上报（见 renderErrors）。
 */
export class WorkspaceErrorBoundary extends ScopedErrorBoundary<Props, State> {
  state: State = { error: null, hasError: false };

  static getDerivedStateFromError(error: unknown): State {
    return { error, hasError: true };
  }

  private retry = () => {
    this.setState({ error: null, hasError: false });
  };

  render() {
    if (!this.state.hasError) return this.props.children;

    const { error } = this.state;
    const message = describeError(error);

    return (
      <div role="alert" className="ws-error-boundary">
        <h2>{this.context}工作台遇到了错误</h2>
        <p>界面渲染时发生意外错误，可尝试重试；若反复出现，请刷新页面。</p>
        <div className="ws-error-boundary-actions">
          <button type="button" className="btn primary" onClick={this.retry}>
            重试
          </button>
          <button type="button" className="btn" onClick={() => window.location.reload()}>
            刷新页面
          </button>
        </div>
        {message ? (
          <details>
            <summary>错误详情</summary>
            <pre>{message}</pre>
          </details>
        ) : null}
      </div>
    );
  }
}
