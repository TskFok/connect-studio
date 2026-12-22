import type { InputHTMLAttributes } from "react";
import { cn } from "@/lib/utils";

type SwitchProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type">;

export function Switch({ className, checked, ...props }: SwitchProps) {
  return (
    <label className={cn("relative inline-flex cursor-pointer items-center", className)}>
      <input className="peer sr-only" type="checkbox" checked={checked} {...props} />
      <span className="h-5 w-9 rounded-full border border-solid border-input bg-surface-muted transition-colors peer-checked:border-primary peer-checked:bg-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-focus-visible:ring-offset-2 peer-focus-visible:ring-offset-surface peer-disabled:opacity-50" />
      <span className="absolute left-0.5 h-4 w-4 rounded-full border border-solid border-input bg-surface shadow-sm transition-transform peer-checked:translate-x-4 peer-checked:border-transparent peer-checked:bg-solid-foreground peer-disabled:opacity-50" />
    </label>
  );
}
