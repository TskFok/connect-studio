import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from "lucide-react";
import { cn } from "@/lib/utils";

const ALERT_ICONS = {
  info: Info,
  success: CircleCheck,
  destructive: CircleAlert,
  warning: TriangleAlert,
};

const alertVariants = cva(
  "flex items-start gap-2 rounded-md border border-solid px-3 py-2 text-[length:var(--cs-font-size-base)] leading-6 text-foreground",
  {
    variants: {
      variant: {
        info: "border-info-border bg-info-soft [&>svg]:text-info",
        destructive:
          "border-destructive-border bg-destructive-soft [&>svg]:text-destructive",
        success: "border-success-border bg-success-soft [&>svg]:text-success",
        warning: "border-warning-border bg-warning-soft [&>svg]:text-warning",
      },
    },
    defaultVariants: { variant: "info" },
  }
);

export interface AlertProps
  extends Omit<React.HTMLAttributes<HTMLDivElement>, "title">,
    VariantProps<typeof alertVariants> {
  title: React.ReactNode;
  /** 提供后显示关闭按钮。 */
  onClose?: () => void;
}

/** 内联提示条。错误提示带 `role="alert"`，出现时会被读屏播报。 */
function Alert({
  className,
  variant,
  title,
  onClose,
  children,
  ...props
}: AlertProps) {
  const Icon = ALERT_ICONS[variant ?? "info"];
  return (
    <div
      role={variant === "destructive" ? "alert" : undefined}
      className={cn(alertVariants({ variant }), className)}
      {...props}
    >
      <Icon className="mt-1 h-4 w-4 shrink-0" aria-hidden="true" />
      <div className="min-w-0 flex-1 break-words">
        <div>{title}</div>
        {children ? (
          <div className="text-muted-foreground">{children}</div>
        ) : null}
      </div>
      {onClose ? (
        <button
          type="button"
          aria-label="关闭提示"
          className="mt-1 inline-flex shrink-0 rounded-sm bg-transparent p-0 text-muted-foreground hover:text-foreground ui-focus"
          onClick={onClose}
        >
          <X className="h-4 w-4" aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}

export { Alert };
