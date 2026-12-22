import { useEffect, useState } from "react";
import type { RequestImportMode } from "../../lib/request-import-export";
import type { RequestExportPayload } from "../../lib/request-import-export";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { Input } from "@/components/ui/input";

export type ConsoleImportDialogProps = {
  open: boolean;
  fileName: string;
  encrypted: boolean;
  payload: RequestExportPayload | null;
  connections: Array<{ id: string; name: string }>;
  defaultConnectionId: string;
  errorMessage: string | null;
  importing: boolean;
  onClose: () => void;
  onConfirm: (payload: {
    connectionId: string;
    mode: RequestImportMode;
    password: string;
  }) => void;
};

export function ConsoleImportDialog({
  open,
  fileName,
  encrypted,
  payload,
  connections,
  defaultConnectionId,
  errorMessage,
  importing,
  onClose,
  onConfirm,
}: ConsoleImportDialogProps) {
  const [connectionId, setConnectionId] = useState(defaultConnectionId);
  const [mode, setMode] = useState<RequestImportMode>("merge");
  const [password, setPassword] = useState("");

  useEffect(() => {
    if (!open) {
      return;
    }

    setConnectionId(defaultConnectionId);
    setMode("merge");
    setPassword("");
  }, [defaultConnectionId, open]);

  const canConfirm = Boolean(connectionId) && (!encrypted || password.trim()) && !importing;

  return (
    <WorkspaceDialog
      open={open}
      title="导入请求"
      description={`文件：${fileName}`}
      onClose={onClose}
      panelClassName="max-w-xl"
      footer={
        <>
          <Button variant="outline" size="compact" onClick={onClose} disabled={importing}>
            取消
          </Button>
          <Button
            size="compact"
            onClick={() => onConfirm({ connectionId, mode, password })}
            disabled={!canConfirm}
          >
            {importing ? "导入中..." : "开始导入"}
          </Button>
        </>
      }
    >
      <div className="grid gap-5 text-sm leading-6 text-muted-foreground">
        {encrypted ? (
          <label className="block">
            <span className="mb-2 block font-semibold text-foreground">导出密码</span>
            <Input
              size="compact"
              type="password"
              autoFocus
              placeholder="输入加密导出时设置的密码"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </label>
        ) : null}

        {payload ? (
          <div className="rounded-md border border-border bg-surface-subtle px-4 py-3">
            <p>
              来源连接：<span className="font-semibold text-foreground">{payload.connectionName}</span>
            </p>
            <p className="mt-1">
              请求数量：<span className="font-semibold text-foreground">{payload.requests.length}</span>
            </p>
          </div>
        ) : encrypted ? (
          <p className="rounded-md border border-border bg-surface-subtle px-4 py-3 text-muted-foreground">
            输入密码后将预览导入内容。
          </p>
        ) : null}

        <label className="block">
          <span className="mb-2 block font-semibold text-foreground">导入到连接</span>
          <select
            className="w-full text-sm"
            value={connectionId}
            onChange={(event) => setConnectionId(event.target.value)}
          >
            {connections.map((connection) => (
              <option key={connection.id} value={connection.id}>
                {connection.name}
              </option>
            ))}
          </select>
        </label>

        <fieldset className="space-y-2">
          <legend className="mb-2 font-semibold text-foreground">导入方式</legend>
          <label className="flex cursor-pointer items-start gap-2 rounded-md border border-border px-4 py-3">
            <input
              type="radio"
              name="import-mode"
              checked={mode === "merge"}
              onChange={() => setMode("merge")}
              className="mt-1"
            />
            <span>
              <span className="block font-semibold text-foreground">合并导入</span>
              <span className="text-muted-foreground">保留目标连接现有请求，在末尾追加导入内容。</span>
            </span>
          </label>
          <label className="flex cursor-pointer items-start gap-2 rounded-md border border-destructive-border bg-destructive-soft px-4 py-3">
            <input
              type="radio"
              name="import-mode"
              checked={mode === "replace"}
              onChange={() => setMode("replace")}
              className="mt-1"
            />
            <span>
              <span className="block font-semibold text-foreground">替换导入</span>
              <span className="text-muted-foreground">删除目标连接下的全部请求，再写入导入内容。此操作不可恢复。</span>
            </span>
          </label>
        </fieldset>

        {errorMessage ? <p className="text-sm text-destructive">{errorMessage}</p> : null}
      </div>
    </WorkspaceDialog>
  );
}
