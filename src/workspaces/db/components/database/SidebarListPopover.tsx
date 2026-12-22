import { useRef, useState, type ReactNode, type RefObject } from "react";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { SearchInput } from "../common/SearchInput";

/** 图标按钮 + 可搜索的列表面板，按钮角标显示条目数。 */
export function SidebarListPopover({
  label,
  title = label,
  icon,
  count,
  disabled,
  headerActions,
  searchPlaceholder,
  search,
  onSearchChange,
  open,
  onOpenChange,
  alignEdgeRef,
  children,
}: {
  /** 按钮名称，悬停时附带条目数。 */
  label: string;
  /** 面板标题。 */
  title?: string;
  icon: ReactNode;
  count: number;
  disabled?: boolean;
  headerActions?: ReactNode;
  searchPlaceholder: string;
  search: string;
  onSearchChange: (search: string) => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** 提供后，面板左边缘与该元素对齐，而不是与按钮对齐。 */
  alignEdgeRef?: RefObject<HTMLElement | null>;
  children: ReactNode;
}) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [alignOffset, setAlignOffset] = useState(0);

  const handleOpenChange = (next: boolean) => {
    if (next) {
      const edge = alignEdgeRef?.current?.getBoundingClientRect().left;
      const trigger = triggerRef.current?.getBoundingClientRect().left;
      setAlignOffset(
        edge === undefined || trigger === undefined
          ? 0
          : Math.round(edge - trigger)
      );
    } else {
      onSearchChange("");
    }
    onOpenChange(next);
  };

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <span
        className="relative inline-flex shrink-0"
        title={`${title} (${count})`}
      >
        <PopoverTrigger asChild>
          <Button
            ref={triggerRef}
            variant="outline"
            size="compact-icon"
            className="h-7 w-7 [&_svg]:size-3.5"
            aria-label={`${label} (${count})`}
            disabled={disabled}
          >
            {icon}
          </Button>
        </PopoverTrigger>
        {count > 0 ? (
          <span
            aria-hidden="true"
            className="pointer-events-none absolute -right-1.5 -top-1.5 min-w-4 rounded-full bg-primary px-1 text-center text-[10px] leading-4 text-solid-foreground"
          >
            {count > 99 ? "99+" : count}
          </span>
        ) : null}
      </span>
      <PopoverContent
        aria-label={title}
        alignOffset={alignOffset}
        collisionPadding={8}
        className="flex max-h-[360px] w-80 max-w-[calc(100vw-32px)] flex-col overflow-hidden"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          searchRef.current?.focus();
        }}
      >
        <div className="shrink-0 px-3 pt-2.5">
          <div className="mb-2 flex min-h-7 items-center justify-between gap-2">
            <span className="font-semibold">{title}</span>
            <span className="flex shrink-0">{headerActions}</span>
          </div>
          <SearchInput
            ref={searchRef}
            aria-label={searchPlaceholder}
            placeholder={searchPlaceholder}
            value={search}
            onChange={onSearchChange}
          />
        </div>
        <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto px-3 pb-3 pt-2">
          {children}
        </div>
      </PopoverContent>
    </Popover>
  );
}

/** 列表为空或没有匹配项时的占位说明。 */
export function SidebarListEmpty({
  icon,
  title,
  children,
}: {
  icon?: ReactNode;
  title: string;
  children?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center gap-2 px-2 py-6 text-center text-xs text-muted-foreground [&>svg]:h-7 [&>svg]:w-7">
      {icon}
      <div className="text-[length:var(--cs-font-size-base)]">{title}</div>
      {children}
    </div>
  );
}
