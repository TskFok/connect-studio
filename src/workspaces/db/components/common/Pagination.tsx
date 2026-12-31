import { ChevronLeft, ChevronRight, Ellipsis } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { IconButton } from "./IconButton";
import { OptionSelect } from "@/components/ui/option-select";

/** 当前页两侧各显示的页数。 */
const SIBLINGS = 2;
const JUMP = 5;

export interface PaginationProps {
  /** 从 1 开始，须在有效范围内。 */
  page: number;
  pageSize: number;
  total: number;
  /** 不提供则每页数量固定，不显示选择框。 */
  pageSizeOptions?: number[];
  /** 仅“上一页/下一页”带 direction，用于区分顺序翻页与跳页。 */
  onChange: (
    page: number,
    pageSize: number,
    direction?: "next" | "previous"
  ) => void;
  disabled?: boolean;
  className?: string;
  /** 导航区的读屏名称；同一界面有多个分页时用于区分。 */
  label?: string;
  /** 总数的单位。 */
  unit?: string;
  /** 替换默认的总数说明，如正在统计。 */
  summary?: string;
}

/** 分页条：总数、页码、省略处跳 5 页，以及可选的每页行数。 */
export function Pagination({
  page,
  pageSize,
  total,
  pageSizeOptions,
  onChange,
  className,
  label = "分页",
  unit = "行",
  summary = `共 ${total} ${unit}`,
  disabled = false,
}: PaginationProps) {
  const pageCount = Math.max(1, Math.ceil(total / pageSize));
  const goTo = (next: number) =>
    onChange(Math.min(Math.max(1, next), pageCount), pageSize);

  const start = Math.max(1, page - SIBLINGS);
  const end = Math.min(pageCount, page + SIBLINGS);
  const nearby = Array.from({ length: end - start + 1 }, (_, i) => start + i);

  const pageButton = (value: number) => (
    <Button
      key={value}
      variant={value === page ? "outline" : "ghost"}
      size="compact-sm"
      className={cn(
        "h-7 min-w-7 px-1.5 font-normal",
        value === page && "border-primary text-primary hover:text-primary"
      )}
      aria-label={`第 ${value} 页`}
      aria-current={value === page ? "page" : undefined}
      disabled={disabled}
      onClick={() => goTo(value)}
    >
      {value}
    </Button>
  );
  const jumpButton = (label: string, target: number) => (
    <IconButton
      label={label}
      disabled={disabled}
      onClick={() => goTo(target)}
    >
      <Ellipsis />
    </IconButton>
  );

  return (
    <nav
      aria-label={label}
      className={cn("flex flex-wrap items-center gap-0.5 text-xs", className)}
    >
      <span className="mr-2 text-muted-foreground">
        {summary}
      </span>
      <IconButton
        label="上一页"
        disabled={disabled || page <= 1}
        onClick={() => onChange(page - 1, pageSize, "previous")}
      >
        <ChevronLeft />
      </IconButton>
      {start > 1 ? pageButton(1) : null}
      {start > 2 ? jumpButton(`向前 ${JUMP} 页`, page - JUMP) : null}
      {nearby.map(pageButton)}
      {end < pageCount - 1
        ? jumpButton(`向后 ${JUMP} 页`, page + JUMP)
        : null}
      {end < pageCount ? pageButton(pageCount) : null}
      <IconButton
        label="下一页"
        disabled={disabled || page >= pageCount}
        onClick={() => onChange(page + 1, pageSize, "next")}
      >
        <ChevronRight />
      </IconButton>
      {pageSizeOptions ? (
        <OptionSelect
          aria-label="每页行数"
          className="ml-1 h-7 w-auto px-2"
          value={String(pageSize)}
          disabled={disabled}
          onChange={(value) => onChange(page, Number(value))}
          options={pageSizeOptions.map((size) => ({
            value: String(size),
            label: `${size} 行/页`,
          }))}
        />
      ) : null}
    </nav>
  );
}
