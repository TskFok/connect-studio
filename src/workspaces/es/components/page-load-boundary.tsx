import { isTauri } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Component, type ErrorInfo, type ReactNode } from "react";
import { redactSensitiveText } from "../lib/log-redaction";
import { LazyLoadError } from "../lib/retryable-lazy";

type LoadDiagnostic = {
  pathname: string;
  message: string;
  stack?: string;
  componentStack?: string;
};

export function sanitize(text: string, limit: number) {
  return redactSensitiveText(text)
    .replace(/(\b(?:Authorization|Proxy-Authorization|Cookie|Set-Cookie)\s*:\s*)[^\r\n]+/gi, "$1[REDACTED]")
    .replace(/\b(?:Basic|Bearer|ApiKey)\s+[\w.~+/=-]+/gi, "[REDACTED]")
    .replace(/\b(?:https?|wss?|tauri|file):\/\/[^\s<>]+/gi, (url) => url
      .replace(/(:\/\/)[^/\s]*@/, "$1")
      .replace(/[?#].*$/, ""))
    .replace(/(?:\/Users\/|\/home\/|[A-Z]:\\Users\\)[^/\\\s]+/gi, "[主目录]")
    .slice(0, limit);
}

export function describeLoadFailure(error: unknown, pathname: string, componentStack?: string | null): LoadDiagnostic {
  const original = error instanceof LazyLoadError ? error.original : error;
  const message = original instanceof Error ? original.message : typeof original === "string" ? original : "";
  return {
    pathname: sanitize(pathname, 256),
    message: sanitize(message || "未知加载错误", 512),
    stack: original instanceof Error && typeof original.stack === "string" ? sanitize(original.stack, 2400) : undefined,
    componentStack: componentStack ? sanitize(componentStack, 1600) : undefined,
  };
}

export function logPreloadFailure(event: Event, pathname: string) {
  const error = (event as Event & { payload?: unknown }).payload;
  // 让 Vite 继续拒绝导入，交给对应的错误边界处理。
  console.warn("[ES vite:preloadError]", describeLoadFailure(error, pathname));
}

type Props = {
  children: ReactNode;
  pathname: string;
  editorHeight?: string;
  backLink?: ReactNode;
};

type State = {
  failure: { error: unknown } | null;
  diagnostic: LoadDiagnostic | null;
  copyStatus: string;
};

export class PageLoadBoundary extends Component<Props, State> {
  state: State = { failure: null, diagnostic: null, copyStatus: "" };

  static getDerivedStateFromError(error: unknown): Partial<State> {
    return { failure: { error } };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    const diagnostic = describeLoadFailure(error, this.props.pathname, info.componentStack);
    console.error(this.props.editorHeight ? "[ES 编辑器加载失败]" : "[ES 页面加载失败]", diagnostic);
    this.setState({ diagnostic });
  }

  componentWillUnmount() {
    this.resetLazy();
  }

  private resetLazy() {
    const error = this.state.failure?.error;
    if (error instanceof LazyLoadError) error.reset();
  }

  private retry = () => {
    this.resetLazy();
    this.setState({ failure: null, diagnostic: null, copyStatus: "" });
  };

  private async copyDiagnostic(summary: string) {
    try {
      if (isTauri()) await writeText(summary);
      else await navigator.clipboard.writeText(summary);
      this.setState({ copyStatus: "已复制" });
    } catch {
      this.setState({ copyStatus: "复制失败，可手动选择摘要。" });
    }
  }

  render() {
    if (!this.state.failure) return this.props.children;

    const { backLink, editorHeight } = this.props;
    const { diagnostic, copyStatus } = this.state;
    const summary = diagnostic && [
      `路由 ${diagnostic.pathname}`,
      diagnostic.message,
      diagnostic.stack,
      diagnostic.componentStack,
    ].filter(Boolean).join("\n");

    return (
      <div role="alert" className="flex h-full min-h-0 flex-col items-center justify-center gap-3 overflow-auto p-4 text-sm text-foreground"
        style={editorHeight ? { height: editorHeight } : undefined}>
        <p>{editorHeight ? "编辑器加载失败。" : "页面加载失败，请重新打开页面。"}</p>
        <div className="flex gap-4">
          {backLink}
          <button type="button" className="underline" onClick={this.retry}>重试加载</button>
        </div>
        {summary ? (
          <details className="w-full max-w-xl text-xs">
            <summary className="cursor-pointer">错误详情</summary>
            <pre className="mt-2 max-h-40 select-text overflow-auto whitespace-pre-wrap break-all">{summary}</pre>
            <button type="button" className="mt-2 underline" onClick={() => void this.copyDiagnostic(summary)}>
              复制错误摘要
            </button>
            <span role="status" className="ml-2">{copyStatus}</span>
          </details>
        ) : null}
      </div>
    );
  }
}
