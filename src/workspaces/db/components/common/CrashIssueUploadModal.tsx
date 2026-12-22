import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { PasswordInput } from "@/components/ui/password-input";
import { Textarea } from "@/components/ui/textarea";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { commands } from "../../../../ipc/bindings";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";

function isLikelyTauri(): boolean {
  return (
    typeof window !== "undefined" &&
    // Tauri 2 注入；测试环境可为 undefined
    "__TAURI_INTERNALS__" in window
  );
}

async function invokeCreateGithubIssue(
  owner: string,
  repo: string,
  token: string,
  title: string,
  body: string
): Promise<string> {
  return commands.createGithubIssue(owner, repo, token, title, body);
}

function openGithubNewIssuePage(
  owner: string,
  repo: string,
  title: string,
  body: string
): void {
  const base = `https://github.com/${owner}/${repo}/issues/new`;
  const params = new URLSearchParams({ title });
  const combined = title.length + body.length;
  if (body.length < 6000 && combined < 7500) {
    params.set("body", body);
  }
  window.open(`${base}?${params}`, "_blank", "noopener,noreferrer");
}

export interface CrashIssueUploadModalProps {
  open: boolean;
  onClose: () => void;
  owner: string;
  repo: string;
  issueTitle: string;
  issueBody: string;
  onSubmitted?: (issueUrl: string) => void;
}

/**
 * 将崩溃报告提交到 GitHub Issue（桌面端走 API，否则打开浏览器预填页面）
 */
export function CrashIssueUploadModal({
  open,
  onClose,
  owner,
  repo,
  issueTitle,
  issueBody,
  onSubmitted,
}: CrashIssueUploadModalProps) {
  const [token, setToken] = useState("");
  const [title, setTitle] = useState(issueTitle);
  const [body, setBody] = useState(issueBody);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const tauri = isLikelyTauri();

  useEffect(() => {
    setToken("");
    setTitle(issueTitle);
    setBody(issueBody);
    setError(null);
  }, [open, issueTitle, issueBody]);

  const handleOk = async () => {
    if (busy) return;
    setError(null);
    if (tauri) {
      const t = token.trim();
      if (!t) {
        setError("请输入具备 repo issues 权限的 GitHub 个人访问令牌。");
        return;
      }
      setBusy(true);
      try {
        const url = await invokeCreateGithubIssue(owner, repo, t, title, body);
        onSubmitted?.(url);
        setToken("");
        onClose();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusy(false);
      }
      return;
    }

    setBusy(true);
    try {
      await copyTextWithBreadcrumb(body, "crash-report-open-issue", {
        owner,
        repo,
      });
      openGithubNewIssuePage(owner, repo, title, body);
      onClose();
    } catch {
      openGithubNewIssuePage(owner, repo, title, body);
      onClose();
    } finally {
      setBusy(false);
    }
  };

  const handleClose = () => {
    if (busy) return;
    setError(null);
    setToken("");
    onClose();
  };

  return (
    <WorkspaceDialog
      title="上传崩溃报告到 GitHub"
      open={open}
      onClose={handleClose}
      dismissible={!busy}
      panelClassName="max-w-[520px]"
      footer={
        <>
          <Button variant="outline" onClick={handleClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void handleOk()} disabled={busy}>
            {busy ? <Loader2 className="animate-spin" /> : null}
            {tauri ? "提交 Issue" : "复制正文并打开 Issue 页面"}
          </Button>
        </>
      }
    >
      <div className="space-y-3">
        <Alert title="请检查下方实际将发送的标题和正文。">
          仓库：
          <code className="font-mono text-foreground">
            {owner}/{repo}
          </code>
          。确认其中不含密码、连接串或其他不希望公开的信息后再提交。
        </Alert>
        <div className="space-y-1.5">
          <Label htmlFor="crash-issue-title">Issue 标题</Label>
          <Input
            id="crash-issue-title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            disabled={busy}
          />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="crash-issue-body">Issue 正文</Label>
          <Textarea
            id="crash-issue-body"
            className="resize-y font-mono"
            rows={10}
            value={body}
            onChange={(e) => setBody(e.target.value)}
            disabled={busy}
          />
        </div>
        {tauri ? (
          <>
            <p className="leading-6 text-muted-foreground">
              需使用具备该仓库 <strong>issues: write</strong> 权限的
              <a
                className="text-primary hover:underline"
                href="https://github.com/settings/tokens"
                target="_blank"
                rel="noreferrer"
              >
                个人访问令牌
              </a>
              。令牌仅用于本次请求，不会写入应用设置文件。
            </p>
            <PasswordInput
              aria-label="GitHub 个人访问令牌"
              placeholder="请输入 GitHub 个人访问令牌"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              disabled={busy}
              autoComplete="new-password"
            />
          </>
        ) : (
          <p className="leading-6 text-muted-foreground">
            当前为浏览器预览模式：将复制完整报告到剪贴板，并打开 GitHub 新建
            Issue 页面（若 URL 过长则仅预填标题，请粘贴正文）。
          </p>
        )}
        {error && <Alert variant="destructive" title={error} />}
      </div>
    </WorkspaceDialog>
  );
}
