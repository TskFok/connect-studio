import { ArrowDown, ArrowUp, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { TableSortField as SortField } from "../../../stores/tableDataStore";

const TAG_BUTTON =
  "inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-sm bg-transparent p-0 text-muted-foreground hover:bg-accent hover:text-foreground ui-focus disabled:pointer-events-none disabled:opacity-40 [&_svg]:size-3";

/** 工具栏中的多列排序条：展示优先级，可调整顺序、移除单列或全部清空。 */
export function SortFieldsBar({
  sortFields,
  onRemove,
  onShiftPriority,
  onClear,
}: {
  sortFields: SortField[];
  onRemove: (column: string) => void;
  onShiftPriority: (index: number, delta: -1 | 1) => void;
  onClear: () => void;
}) {
  return (
    <span
      title="列头：单击主排序；Shift 或 ⌘+单击追加次要键。此处可调整优先级 (↑↓)、移除单列或全部清空。"
      className="inline-flex max-w-[480px] flex-wrap items-center gap-1.5 text-xs"
    >
      <span className="shrink-0 text-muted-foreground">排序</span>
      {sortFields.map((f, idx) => (
        <span
          key={`${f.column}:${idx}`}
          className="inline-flex min-w-0 max-w-full items-center gap-0.5 rounded-md border border-solid border-border bg-surface-subtle py-0.5 pl-2 pr-0.5"
        >
          <span className="text-muted-foreground">{idx + 1}.</span>
          <span className="min-w-0 truncate">{f.column}</span>
          <span>{f.order === "ASC" ? "↑" : "↓"}</span>
          {sortFields.length > 1 ? (
            <>
              <button
                type="button"
                className={TAG_BUTTON}
                title="提高优先级"
                disabled={idx === 0}
                aria-label={`将「${f.column}」在排序中提前`}
                onClick={() => onShiftPriority(idx, -1)}
              >
                <ArrowUp />
              </button>
              <button
                type="button"
                className={TAG_BUTTON}
                title="降低优先级"
                disabled={idx === sortFields.length - 1}
                aria-label={`将「${f.column}」在排序中后移`}
                onClick={() => onShiftPriority(idx, 1)}
              >
                <ArrowDown />
              </button>
            </>
          ) : null}
          <button
            type="button"
            className={TAG_BUTTON}
            title="移除此列排序"
            aria-label={`移除「${f.column}」排序`}
            onClick={() => onRemove(f.column)}
          >
            <X />
          </button>
        </span>
      ))}
      <Button
        variant="link"
        size="compact-sm"
        className="px-1"
        onClick={onClear}
      >
        清空排序
      </Button>
    </span>
  );
}
