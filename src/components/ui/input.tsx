import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const inputVariants = cva(
  "flex h-[var(--cs-control-md)] w-full min-w-0 rounded-md border border-solid border-input bg-background px-3 text-foreground file:border-0 file:bg-transparent file:font-medium file:text-foreground placeholder:text-muted-foreground ui-focus disabled:cursor-not-allowed disabled:opacity-50",
  {
    variants: {
      size: {
        default:
          "text-[length:var(--cs-font-size-base)] file:text-[length:var(--cs-font-size-base)]",
        compact: "text-xs file:text-xs",
      },
    },
    defaultVariants: { size: "default" },
  }
);

export interface InputProps
  extends Omit<React.ComponentProps<"input">, "size">,
    VariantProps<typeof inputVariants> {}

const Input = React.forwardRef<HTMLInputElement, InputProps>(
  ({ className, size, ...props }, ref) => (
    <input
      autoCapitalize="none"
      autoComplete="off"
      autoCorrect="off"
      spellCheck={false}
      data-form-type="other"
      {...props}
      className={cn(inputVariants({ size }), className)}
      ref={ref}
    />
  )
);
Input.displayName = "Input";

export { Input, inputVariants };
