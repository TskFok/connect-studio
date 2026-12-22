import type { ReactNode } from "react";
import { Button } from "./button";
import { WorkspaceDialog } from "./workspace-dialog";

export interface ConfirmDialogProps {
  open: boolean;
  title: string;
  confirmLabel: string;
  destructive?: boolean;
  /** 确认操作执行中：锁定按钮，且不允许关闭。 */
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  children: ReactNode;
}

/** 二次确认弹窗。不绑定 Enter 确认，避免长按 Enter 打开弹窗时连带确认。 */
export function ConfirmDialog({
  open,
  title,
  confirmLabel,
  destructive = false,
  busy = false,
  onConfirm,
  onCancel,
  children,
}: ConfirmDialogProps) {
  return (
    <WorkspaceDialog
      open={open}
      title={title}
      panelClassName="max-w-md"
      dismissible={!busy}
      onClose={onCancel}
      footer={
        <>
          <Button variant="outline" disabled={busy} onClick={onCancel}>
            取消
          </Button>
          <Button
            variant={destructive ? "destructive" : "default"}
            disabled={busy}
            onClick={onConfirm}
          >
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 break-words text-[length:var(--cs-font-size-base)] leading-6">
        {children}
      </div>
    </WorkspaceDialog>
  );
}
