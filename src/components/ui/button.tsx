import * as React from "react";
import { Slot } from "@radix-ui/react-slot";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md text-[length:var(--cs-font-size-base)] font-medium transition-colors ui-focus disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "bg-primary text-solid-foreground hover:bg-primary-hover",
        destructive:
          "bg-destructive text-solid-foreground hover:bg-destructive-hover",
        // 页面上的危险操作入口；弹窗里最终确认用 destructive。
        "destructive-outline":
          "border border-solid border-destructive-border bg-background text-destructive hover:bg-destructive-soft",
        outline:
          "border border-solid border-input bg-background hover:bg-accent hover:text-foreground",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-secondary/80",
        ghost: "hover:bg-accent hover:text-foreground",
        link: "text-primary underline-offset-4 hover:underline",
      },
      size: {
        default: "h-[var(--cs-control-md)] px-3",
        sm: "h-[var(--cs-control-sm)] px-2.5",
        lg: "h-[var(--cs-control-lg)] px-4",
        icon: "h-[var(--cs-control-md)] w-[var(--cs-control-md)]",
        // 紧凑档：供信息密度高的工作台使用，高度沿用同级档位、字号更小。
        compact: "h-[var(--cs-control-md)] shrink-0 gap-1.5 px-3 text-xs",
        "compact-sm":
          "h-[var(--cs-control-sm)] shrink-0 gap-1 px-2.5 text-xs [&_svg]:size-3.5",
        "compact-icon": "h-8 w-8 shrink-0",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
);

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, asChild = false, type, ...props }, ref) => {
    const Comp = asChild ? Slot : "button";
    return (
      <Comp
        className={cn(buttonVariants({ variant, size, className }))}
        ref={ref}
        // 默认不提交表单；asChild 时由子元素自行决定。
        type={asChild ? type : (type ?? "button")}
        {...props}
      />
    );
  }
);
Button.displayName = "Button";

export { Button, buttonVariants };
