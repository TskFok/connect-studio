import type { ReactNode } from "react";
import { Plus, RotateCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { IconButton } from "./IconButton";

/** 对象列表上方的工具栏：刷新、新建与总数。 */
export function ObjectListToolbar({
  noun,
  loading,
  createHint,
  createDisabled,
  summary,
  onRefresh,
  onCreate,
}: {
  noun: string;
  loading: boolean;
  /** 新建按钮的悬停说明，用于解释被禁用的原因。 */
  createHint?: string;
  createDisabled: boolean;
  summary: ReactNode;
  onRefresh: () => void;
  onCreate: () => void;
}) {
  return (
    <div className="mb-3 flex shrink-0 items-center justify-between">
      <div className="flex items-center gap-2">
        <IconButton
          variant="outline"
          label={`刷新${noun}列表`}
          loading={loading}
          onClick={onRefresh}
        >
          <RotateCw />
        </IconButton>
        <span className="inline-flex" title={createHint}>
          <Button size="compact-sm" disabled={createDisabled} onClick={onCreate}>
            <Plus />
            新建{noun}
          </Button>
        </span>
      </div>
      <span className="text-xs text-muted-foreground">{summary}</span>
    </div>
  );
}
