import type { ReactNode } from "react";
import { cn } from "@/lib/utils";
import { SpinnerIcon } from "../../../../components/connection-editor/ConnectionEditor";

/** 加载时淡化内容并拦截点击，同时在顶部显示加载图标。 */
export function BusyOverlay({
  busy,
  children,
}: {
  busy: boolean;
  children: ReactNode;
}) {
  return (
    <div className="relative" aria-busy={busy}>
      <div
        className={cn(
          "transition-opacity",
          busy && "pointer-events-none select-none opacity-50"
        )}
      >
        {children}
      </div>
      {busy ? (
        <div className="pointer-events-none absolute inset-x-0 top-0 flex justify-center pt-8 text-primary">
          <SpinnerIcon size={20} />
        </div>
      ) : null}
    </div>
  );
}
