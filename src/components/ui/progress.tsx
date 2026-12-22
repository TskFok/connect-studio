import { cn } from "@/lib/utils";

/** 横向进度条，右侧显示百分比；进度未知时显示循环动画，不显示百分比。 */
export function Progress({
  label,
  percent,
  className,
}: {
  label: string;
  /** 0–100；不提供表示进度未知。 */
  percent?: number;
  className?: string;
}) {
  return (
    <div className={cn("flex items-center gap-3", className)}>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        className="h-2 flex-1 overflow-hidden rounded-full bg-surface-muted"
      >
        {percent === undefined ? (
          <div className="h-full w-[35%] animate-progress-indeterminate rounded-full bg-primary motion-reduce:animate-none motion-reduce:opacity-45" />
        ) : (
          <div
            className="h-full rounded-full bg-primary transition-[width] motion-reduce:transition-none"
            style={{ width: `${percent}%` }}
          />
        )}
      </div>
      {percent === undefined ? null : (
        <span className="w-10 text-right text-xs tabular-nums">{percent}%</span>
      )}
    </div>
  );
}
