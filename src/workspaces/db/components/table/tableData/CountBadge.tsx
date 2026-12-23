import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** 在按钮右上角叠加数量，不影响按钮的点击与读屏名称。 */
export function CountBadge({
  count,
  className,
  children,
}: {
  count: number;
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className="relative inline-flex shrink-0">
      {children}
      {count > 0 ? (
        <span
          aria-hidden="true"
          className={cn(
            "pointer-events-none absolute -right-1.5 -top-1.5 min-w-4 rounded-full bg-primary px-1 text-center text-[10px] leading-4 text-solid-foreground",
            className
          )}
        >
          {count > 99 ? "99+" : count}
        </span>
      ) : null}
    </span>
  );
}
