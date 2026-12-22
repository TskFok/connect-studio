// 控制台按需加载的面板/对话框，以及首次打开后才挂载的辅助 hook。
import { useEffect, useState } from "react";
import { createRetryableLazy } from "../../lib/retryable-lazy";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";

export const ErrorLogsPanel = createRetryableLazy(async () => ({
  default: (await import("../../components/console/error-logs-panel")).ErrorLogsPanel,
}));
export const StatusPanel = createRetryableLazy(async () => ({
  default: (await import("../../components/console/status-panel")).StatusPanel,
}));
export const AdminPanel = createRetryableLazy(async () => ({
  default: (await import("../../components/console/admin-panel")).AdminPanel,
}));
export const AiAnalysisDialog = createRetryableLazy(async () => ({
  default: (await import("../../components/console/ai-analysis-dialog")).AiAnalysisDialog,
}));
export const AiGenerateDialog = createRetryableLazy(async () => ({
  default: (await import("../../components/console/ai-generate-dialog")).AiGenerateDialog,
}));
export const AiSettingsDialog = createRetryableLazy(async () => ({
  default: (await import("../../components/console/ai-settings-dialog")).AiSettingsDialog,
}));

export function useHasOpened(open: boolean) {
  const [hasOpened, setHasOpened] = useState(open);
  useEffect(() => {
    if (open) setHasOpened(true);
  }, [open]);
  return open || hasOpened;
}

export function LazyDialogFallback({ open, title, onClose }: { open: boolean; title: string; onClose: () => void }) {
  return (
    <WorkspaceDialog open={open} title={title} onClose={onClose}>
      <p role="status" aria-label={title} className="text-sm text-muted-foreground">请稍候…</p>
      <Button variant="outline" size="compact" className="mt-4" onClick={onClose}>取消加载</Button>
    </WorkspaceDialog>
  );
}

