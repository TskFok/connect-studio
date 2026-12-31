import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex items-center rounded-full border border-solid border-border px-2.5 py-0.5 text-[length:var(--cs-font-size-xs)] font-semibold transition-colors ui-focus",
  {
    variants: {
      variant: {
        default:
          "border-transparent bg-primary text-solid-foreground hover:bg-primary-hover",
        secondary:
          "border-transparent bg-secondary text-secondary-foreground hover:bg-secondary/80",
        destructive:
          "border-destructive-border bg-destructive-soft text-foreground",
        success: "border-success-border bg-success-soft text-foreground",
        warning: "border-warning-border bg-warning-soft text-foreground",
        accent:
          "border-[var(--accent-border)] bg-accent text-accent-foreground",
        outline: "text-foreground",
      },
    },
    defaultVariants: {
      variant: "default",
    },
  }
);

export interface BadgeProps
  extends React.HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {}

function Badge({ className, variant, ...props }: BadgeProps) {
  return (
    <span className={cn(badgeVariants({ variant }), className)} {...props} />
  );
}

export { Badge, badgeVariants };
