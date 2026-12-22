import type { InputHTMLAttributes } from "react";
import { cn } from "@/lib/utils";

type CheckboxProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type">;

/** 原生复选框；提供 children 时整行文字可点击。 */
export function Checkbox({ className, children, ...props }: CheckboxProps) {
  const input = (
    <input
      type="checkbox"
      className={cn(
        "m-0 h-4 w-4 shrink-0 cursor-pointer accent-primary ui-focus disabled:cursor-not-allowed",
        !children && className
      )}
      {...props}
    />
  );
  if (!children) return input;
  return (
    <label
      className={cn(
        "flex cursor-pointer items-center gap-2 has-[:disabled]:cursor-not-allowed has-[:disabled]:opacity-60",
        className
      )}
    >
      {input}
      <span>{children}</span>
    </label>
  );
}
