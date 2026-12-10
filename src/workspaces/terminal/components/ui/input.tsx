import * as React from "react";
import { cn } from "@terminal/lib/utils";

const Input = React.forwardRef<HTMLInputElement, React.ComponentProps<"input">>(
  ({ className, type, ...props }, ref) => {
    return (
      <input
        {...props}
        type={type}
        autoCapitalize="none"
        autoComplete="off"
        autoCorrect="off"
        spellCheck={false}
        data-form-type="other"
        className={cn(
          "flex h-[var(--cs-control-md)] w-full rounded-md border border-input bg-background px-3 text-[length:var(--cs-font-size-base)] file:border-0 file:bg-transparent file:text-[length:var(--cs-font-size-base)] file:font-medium file:text-foreground placeholder:text-muted-foreground terminal-focus disabled:cursor-not-allowed disabled:opacity-50",
          className
        )}
        ref={ref}
      />
    );
  }
);
Input.displayName = "Input";

export { Input };
