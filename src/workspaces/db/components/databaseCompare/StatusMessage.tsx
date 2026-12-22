import {
  CircleAlert,
  CircleCheck,
  CircleX,
  type LucideIcon,
} from "lucide-react";
import { cn } from "@/lib/utils";

export type StatusTone = "success" | "warning" | "error";

const TONES: Record<StatusTone, { icon: LucideIcon; className: string }> = {
  success: { icon: CircleCheck, className: "text-success" },
  warning: { icon: CircleAlert, className: "text-warning" },
  error: { icon: CircleX, className: "text-destructive" },
};

/** 居中显示的结果状态：图标、标题与可选说明。 */
export function StatusMessage({
  tone,
  title,
  description,
}: {
  tone: StatusTone;
  title: string;
  description?: string;
}) {
  const { icon: Icon, className } = TONES[tone];
  return (
    <div className="flex flex-col items-center gap-1 px-4 py-6 text-center">
      <Icon className={cn("mb-2 h-12 w-12", className)} aria-hidden="true" />
      <div className="text-lg font-semibold">{title}</div>
      {description ? (
        <div className="text-muted-foreground">{description}</div>
      ) : null}
    </div>
  );
}
