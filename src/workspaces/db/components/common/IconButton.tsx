import { Loader2 } from "lucide-react";
import { Button, type ButtonProps } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export interface IconButtonProps extends Omit<ButtonProps, "size" | "title"> {
  /** 读屏名称；未提供 hint 时也作为悬停说明。 */
  label: string;
  /** 悬停说明，例如被禁用的原因。 */
  hint?: string;
  loading?: boolean;
  danger?: boolean;
}

/** 只有图标的紧凑按钮。说明挂在外层元素上，按钮禁用时仍能悬停看到。 */
export function IconButton({
  label,
  hint = label,
  loading = false,
  danger = false,
  disabled,
  variant = "ghost",
  className,
  children,
  ...props
}: IconButtonProps) {
  return (
    <span className="inline-flex shrink-0" title={hint}>
      <Button
        {...props}
        variant={variant}
        size="compact-icon"
        aria-label={label}
        disabled={disabled || loading}
        className={cn(
          "h-7 w-7 [&_svg]:size-3.5",
          danger && "text-destructive hover:text-destructive",
          className
        )}
      >
        {loading ? <Loader2 className="animate-spin" /> : children}
      </Button>
    </span>
  );
}
