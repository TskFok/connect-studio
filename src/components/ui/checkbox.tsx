import type { InputHTMLAttributes } from "react";
import { cn } from "@/lib/utils";

interface CheckboxProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "type"> {
  /** 半选：只影响显示，点击后仍按 checked 切换。 */
  indeterminate?: boolean;
}

/** 原生复选框；提供 children 时整行文字可点击。 */
export function Checkbox({
  className,
  children,
  indeterminate = false,
  ...props
}: CheckboxProps) {
  const input = (
    <input
      type="checkbox"
      // 半选没有对应的 HTML 属性，且点击后会被浏览器清除，每次渲染都要重设。
      ref={(node) => {
        if (node) node.indeterminate = indeterminate;
      }}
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
