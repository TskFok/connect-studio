import * as React from "react";
import { cn } from "@terminal/lib/utils";

const Textarea = React.forwardRef<
  HTMLTextAreaElement,
  React.ComponentProps<"textarea">
>(({ className, ...props }, ref) => {
  return (
    <textarea
      {...props}
      autoCapitalize="none"
      autoComplete="off"
      autoCorrect="off"
      spellCheck={false}
      data-form-type="other"
      className={cn(
        "flex min-h-[80px] w-full rounded-md border border-input bg-background px-3 py-2 font-sans text-[length:var(--cs-font-size-base)] placeholder:text-muted-foreground terminal-focus disabled:cursor-not-allowed disabled:opacity-50",
        className
      )}
      ref={ref}
    />
  );
});
Textarea.displayName = "Textarea";

export { Textarea };
