import type { ReactNode } from "react";
import { ErrorScopeContext, ScopedErrorBoundary } from "../components/workspace-error-boundary/ScopedErrorBoundary";

/** 外壳的一个部件。它出错时只移除自身并给出提示，不影响工作台和其他部件。 */
export function ShellPart({ name, children }: { name: string; children: ReactNode }) {
  return (
    <ErrorScopeContext.Provider value={name}>
      <ShellPartBoundary>{children}</ShellPartBoundary>
    </ErrorScopeContext.Provider>
  );
}

class ShellPartBoundary extends ScopedErrorBoundary<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="shell-part-error" role="alert">
        {this.context}遇到了错误
        <button type="button" className="btn sm" onClick={() => this.setState({ failed: false })}>重试</button>
      </div>
    );
  }
}
