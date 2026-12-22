import { CONSOLE_SHORTCUTS, formatConsoleShortcutKeys } from "../../lib/console-shortcuts";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";

type ConsoleShortcutsDialogProps = {
  open: boolean;
  onClose: () => void;
};

export function ConsoleShortcutsDialog({ open, onClose }: ConsoleShortcutsDialogProps) {
  return (
    <WorkspaceDialog open={open} title="Console 快捷键" description="在 Console 页可用的键盘操作。" onClose={onClose}>
      <div className="space-y-3">
        {CONSOLE_SHORTCUTS.map((shortcut) => (
          <div
            key={shortcut.id}
            className="flex flex-col gap-2 rounded-lg border border-border bg-surface-subtle px-4 py-3 sm:flex-row sm:items-center sm:justify-between"
          >
            <div className="min-w-0">
              <p className="text-sm font-bold text-foreground">{shortcut.label}</p>
              <p className="mt-1 text-sm leading-6 text-muted-foreground">{shortcut.description}</p>
            </div>
            <kbd className="shrink-0 rounded-md border border-border bg-card px-3 py-1.5 text-xs font-semibold text-foreground shadow-sm">
              {formatConsoleShortcutKeys(shortcut)}
            </kbd>
          </div>
        ))}
      </div>
    </WorkspaceDialog>
  );
}
