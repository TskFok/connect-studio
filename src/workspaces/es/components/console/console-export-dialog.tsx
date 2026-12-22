import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";

export type ConsoleExportDialogProps = {
  open: boolean;
  connectionName: string;
  requestCount: number;
  exporting: boolean;
  onClose: () => void;
  onConfirm: (payload: { encrypt: boolean; password: string }) => void;
};

export function ConsoleExportDialog({
  open,
  connectionName,
  requestCount,
  exporting,
  onClose,
  onConfirm,
}: ConsoleExportDialogProps) {
  const [encrypt, setEncrypt] = useState(false);
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");

  useEffect(() => {
    if (!open) {
      setEncrypt(false);
      setPassword("");
      setConfirmPassword("");
    }
  }, [open]);

  const passwordsMatch = !encrypt || (password.trim() && password === confirmPassword);
  const canConfirm = requestCount > 0 && passwordsMatch && !exporting;

  return (
    <WorkspaceDialog
      open={open}
      title="导出请求"
      description={`将连接“${connectionName}”下的 ${requestCount} 条请求导出为 JSON 文件。`}
      onClose={onClose}
      panelClassName="max-w-xl"
      footer={
        <>
          <Button variant="outline" size="compact" onClick={onClose} disabled={exporting}>
            取消
          </Button>
          <Button
            size="compact"
            onClick={() => onConfirm({ encrypt, password: password.trim() })}
            disabled={!canConfirm}
          >
            {exporting ? "导出中..." : "导出"}
          </Button>
        </>
      }
    >
      <div className="grid gap-5 text-sm leading-6 text-muted-foreground">
        <div className="flex items-center justify-between rounded-md border border-border px-4 py-3">
          <div>
            <p className="font-semibold text-foreground">加密导出</p>
            <p className="mt-1 text-muted-foreground">使用 AES-GCM 加密文件内容，适合包含敏感请求体的环境。</p>
          </div>
          <Switch checked={encrypt} onChange={(event) => setEncrypt(event.target.checked)} />
        </div>

        {encrypt ? (
          <>
            <label className="block">
              <span className="mb-2 block font-semibold text-foreground">导出密码</span>
              <Input
                size="compact"
                type="password"
                autoFocus
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
            </label>
            <label className="block">
              <span className="mb-2 block font-semibold text-foreground">确认密码</span>
              <Input
                size="compact"
                type="password"
                value={confirmPassword}
                onChange={(event) => setConfirmPassword(event.target.value)}
              />
            </label>
            {password && confirmPassword && password !== confirmPassword ? (
              <p className="text-sm text-destructive">两次输入的密码不一致。</p>
            ) : null}
          </>
        ) : null}
      </div>
    </WorkspaceDialog>
  );
}
