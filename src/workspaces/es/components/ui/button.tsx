import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "../../lib/utils";

const buttonVariants = cva(
  "inline-flex shrink-0 items-center justify-center whitespace-nowrap rounded-md border border-transparent text-xs font-medium transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface disabled:pointer-events-none disabled:opacity-50",
  {
    variants: {
      variant: {
        default:
          "border-primary bg-primary text-solid-foreground hover:bg-primary-hover",
        secondary: "bg-secondary text-secondary-foreground hover:bg-surface-muted",
        outline: "border-border bg-surface text-foreground hover:bg-surface-muted",
        ghost: "text-muted-foreground hover:bg-surface-muted hover:text-foreground",
        destructive: "bg-destructive text-solid-foreground hover:bg-destructive-hover",
      },
      size: {
        default: "h-[var(--cs-control-md)] px-3",
        sm: "h-7 px-2.5",
        lg: "h-[var(--cs-control-lg)] px-4 text-sm",
        icon: "h-8 w-8 p-0",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, type = "button", ...props }, ref) => (
    <button className={cn(buttonVariants({ variant, size }), className)} ref={ref} type={type} {...props} />
  ),
);

Button.displayName = "Button";

export { Button, buttonVariants };
