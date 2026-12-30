import React from "react";
import { Bug, CloudUpload, Copy, RotateCw } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ScopedErrorBoundary } from "@/components/workspace-error-boundary/ScopedErrorBoundary";
import { getAppVersion } from "../../../../utils/appVersion";
import { getCrashBreadcrumbs } from "../../utils/crashBreadcrumbs";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";
import {
  buildCrashIssueTitle,
  buildCrashReportBody,
  getConfiguredGithubRepoFull,
  parseGithubOwnerRepo,
} from "../../utils/crashReport";
import { CrashIssueUploadModal } from "./CrashIssueUploadModal";
import { toast } from "../../utils/toast";

function CrashSection({
  title,
  defaultOpen = false,
  children,
}: {
  title: string;
  defaultOpen?: boolean;
  children: React.ReactNode;
}) {
  return (
    <details
      open={defaultOpen}
      className="rounded-md border border-solid border-border bg-card"
    >
      <summary className="cursor-pointer select-none px-3 py-2 text-foreground">
        {title}
      </summary>
      <div className="border-0 border-t border-solid border-border p-3">
        {children}
      </div>
    </details>
  );
}

interface Props {
  children: React.ReactNode;
}

interface State {
  hasError: boolean;
  error: Error | null;
  errorInfo: React.ErrorInfo | null;
  uploadOpen: boolean;
  invalidRepo: string | null;
}

/**
 * React 错误边界组件
 * 捕获子组件树中的 JS 错误，显示回退 UI 而非白屏
 */
export class ErrorBoundary extends ScopedErrorBoundary<Props, State> {
  constructor(props: Props) {
    super(props);
    this.state = {
      hasError: false,
      error: null,
      errorInfo: null,
      uploadOpen: false,
      invalidRepo: null,
    };
  }

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { hasError: true, error };
  }

  componentDidCatch(_error: Error, errorInfo: React.ErrorInfo) {
    // 日志由工作台挂载根的 onCaughtError 统一上报（见 components/workspace-error-boundary/workspaceRoot）。
    this.setState({ errorInfo });
  }

  handleReload = () => {
    window.location.reload();
  };

  handleRetry = () => {
    this.setState({
      hasError: false,
      error: null,
      errorInfo: null,
      uploadOpen: false,
      invalidRepo: null,
    });
  };

  private getReportParts() {
    const err = this.state.error;
    if (!err) return null;
    const appVersion = getAppVersion();
    const breadcrumbs = getCrashBreadcrumbs();
    const title = buildCrashIssueTitle(
      err.name || "Error",
      err.message || String(err),
      appVersion,
      breadcrumbs
    );
    const body = buildCrashReportBody({
      appVersion,
      errorName: err.name || "Error",
      errorMessage: err.message || String(err),
      stack: err.stack ?? null,
      componentStack: this.state.errorInfo?.componentStack ?? null,
      breadcrumbs: breadcrumbs ?? undefined,
    });
    return { title, body };
  }

  handleCopyReport = async () => {
    const parts = this.getReportParts();
    if (!parts) return;
    const text = `标题建议：\n${parts.title}\n\n---\n\n${parts.body}`;
    try {
      await copyTextWithBreadcrumb(text, "error-boundary-copy-report", {});
      toast.success("崩溃详情已复制到剪贴板");
    } catch {
      toast.error("复制失败，请手动选择下方文本复制");
    }
  };

  handleCopyMessage = async () => {
    const err = this.state.error;
    if (!err) return;
    try {
      await copyTextWithBreadcrumb(
        err.message || String(err),
        "error-boundary-copy-message",
        {}
      );
      toast.success("错误消息已复制");
    } catch {
      toast.error("复制失败，请手动选择文本复制");
    }
  };

  handleOpenUpload = () => {
    const repo = getConfiguredGithubRepoFull();
    if (!parseGithubOwnerRepo(repo)) {
      this.setState({ invalidRepo: repo });
      return;
    }
    this.setState({ uploadOpen: true, invalidRepo: null });
  };

  render() {
    if (this.state.hasError) {
      const err = this.state.error;
      const parts = this.getReportParts();
      const repoFull = getConfiguredGithubRepoFull();
      const parsed = parseGithubOwnerRepo(repoFull);

      return (
        <div className="h-full w-full overflow-auto bg-card p-10 text-foreground">
          <div className="flex min-h-full flex-col items-center justify-center text-center">
            <Bug
              className="mb-4 h-12 w-12 shrink-0 text-destructive"
              aria-hidden="true"
            />
            <h2 className="m-0 mb-4 text-2xl font-medium">应用遇到了错误</h2>
            <p className="m-0 mb-4 text-muted-foreground">
              发生了意外渲染错误。您可复制详细日志，或选择将诊断信息上传到 GitHub
              Issue（需确认并自行提供令牌）。
            </p>
            <div className="mb-5 flex flex-wrap justify-center gap-2">
              <Button onClick={this.handleRetry}>
                <RotateCw />
                重试
              </Button>
              <Button variant="outline" onClick={this.handleReload}>
                刷新页面
              </Button>
              <Button
                variant="outline"
                onClick={() => void this.handleCopyReport()}
              >
                <Copy />
                复制崩溃详情
              </Button>
              <Button variant="outline" onClick={this.handleOpenUpload}>
                <CloudUpload />
                上传到 GitHub…
              </Button>
            </div>
            {this.state.invalidRepo !== null && (
              <Alert
                variant="destructive"
                title="未配置 GitHub 仓库"
                className="mb-5 max-w-[640px] text-left"
              >
                当前仓库字符串无效：{this.state.invalidRepo}。请在构建环境中设置
                VITE_GITHUB_ISSUE_REPO（格式 owner/repo）。
              </Alert>
            )}
            {err && (
              <div className="w-full max-w-[640px] space-y-2 text-left">
                <CrashSection title="错误消息" defaultOpen>
                  <div className="flex items-start gap-2">
                    <code className="min-w-0 flex-1 break-words font-mono text-foreground">
                      {err.message || String(err)}
                    </code>
                    <Button
                      variant="ghost"
                      size="compact-icon"
                      aria-label="复制错误消息"
                      onClick={() => void this.handleCopyMessage()}
                    >
                      <Copy />
                    </Button>
                  </div>
                </CrashSection>
                {err.stack ? (
                  <CrashSection title="堆栈" defaultOpen>
                    <pre className="m-0 max-h-60 overflow-auto font-mono text-xs">{err.stack}</pre>
                  </CrashSection>
                ) : null}
                {this.state.errorInfo?.componentStack ? (
                  <CrashSection title="React 组件栈">
                    <pre className="m-0 max-h-60 overflow-auto font-mono text-xs">
                      {this.state.errorInfo.componentStack}
                    </pre>
                  </CrashSection>
                ) : null}
              </div>
            )}
            {parts && parsed && (
              <CrashIssueUploadModal
                open={this.state.uploadOpen}
                onClose={() => this.setState({ uploadOpen: false })}
                owner={parsed.owner}
                repo={parsed.repo}
                issueTitle={parts.title}
                issueBody={parts.body}
                onSubmitted={(url) => {
                  toast.success(
                    <span>
                      已创建 Issue：
                      <a href={url} target="_blank" rel="noreferrer">
                        {url}
                      </a>
                    </span>,
                    { duration: 6000 }
                  );
                }}
              />
            )}
          </div>
        </div>
      );
    }

    return this.props.children;
  }
}
