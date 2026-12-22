import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const textareaVariants = cva(
  "flex w-full min-w-0 rounded-md border border-solid border-input bg-background px-3 py-2 text-foreground placeholder:text-muted-foreground ui-focus disabled:cursor-not-allowed disabled:opacity-50",
  {
    variants: {
      size: {
        default:
          "min-h-[80px] font-sans text-[length:var(--cs-font-size-base)]",
        compact: "min-h-[120px] text-xs leading-6",
      },
    },
    defaultVariants: { size: "default" },
  }
);

export interface TextareaProps
  extends React.ComponentProps<"textarea">,
    VariantProps<typeof textareaVariants> {}

const Textarea = React.forwardRef<HTMLTextAreaElement, TextareaProps>(
  ({ className, size, ...props }, ref) => (
    <textarea
      autoCapitalize="none"
      autoComplete="off"
      autoCorrect="off"
      spellCheck={false}
      data-form-type="other"
      {...props}
      className={cn(textareaVariants({ size }), className)}
      ref={ref}
    />
  )
);
Textarea.displayName = "Textarea";

export { Textarea, textareaVariants };
