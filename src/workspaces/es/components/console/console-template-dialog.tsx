import type { RequestTemplate } from "../../lib/request-templates";
import { REQUEST_TEMPLATES } from "../../lib/request-templates";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";

export type ConsoleTemplateDialogProps = {
  open: boolean;
  onClose: () => void;
  onApply: (template: RequestTemplate) => void;
};

export function ConsoleTemplateDialog({ open, onClose, onApply }: ConsoleTemplateDialogProps) {
  return (
    <WorkspaceDialog
      open={open}
      title="请求模板"
      description="选择内置 Elasticsearch 常用请求模板，一键插入到编辑器。"
      onClose={onClose}
      panelClassName="max-w-2xl"
      footer={
        <Button variant="outline" size="compact" onClick={onClose}>
          关闭
        </Button>
      }
    >
      <div className="grid gap-3">
        {REQUEST_TEMPLATES.map((template) => (
          <button
            key={template.id}
            type="button"
            className="rounded-md border border-border bg-card px-4 py-3 text-left transition hover:border-primary/40 hover:bg-secondary"
            onClick={() => onApply(template)}
          >
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-semibold text-foreground">{template.name}</span>
              {template.tags.map((tag) => (
                <span key={tag} className="rounded-full bg-surface-muted px-2 py-0.5 text-[10px] font-semibold text-muted-foreground">
                  {tag}
                </span>
              ))}
            </div>
            <p className="mt-1 text-sm text-muted-foreground">{template.description}</p>
            <pre className="mt-2 overflow-x-auto rounded-lg bg-surface-muted px-3 py-2 text-[11px] leading-5 text-foreground">
              {template.content}
            </pre>
          </button>
        ))}
      </div>
    </WorkspaceDialog>
  );
}
