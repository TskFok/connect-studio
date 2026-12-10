import { ChevronRight } from "lucide-react";
import type { ConsoleContextBreadcrumbSegment } from "../../lib/console-sidebar";

type ConsoleContextBreadcrumbProps = {
  segments: ConsoleContextBreadcrumbSegment[];
  onSegmentClick: (segment: ConsoleContextBreadcrumbSegment) => void;
};

export function ConsoleContextBreadcrumb({ segments, onSegmentClick }: ConsoleContextBreadcrumbProps) {
  return (
    <nav aria-label="当前上下文" className="flex min-w-0 flex-wrap items-center gap-1 text-xs text-muted-foreground">
      {segments.map((segment, index) => {
        const isLast = index === segments.length - 1;

        return (
          <span key={`${segment.kind}-${segment.label}-${index}`} className="flex min-w-0 items-center gap-1">
            {index > 0 ? <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden /> : null}
            <button
              type="button"
              className={`truncate rounded-md px-1.5 py-1 transition hover:bg-surface-muted hover:text-foreground ${
                isLast ? "font-semibold text-foreground" : "text-muted-foreground"
              }`}
              title={`定位到${segment.label}`}
              onClick={() => onSegmentClick(segment)}
            >
              {segment.label}
            </button>
          </span>
        );
      })}
    </nav>
  );
}
