import type { InputHTMLAttributes, Ref } from "react";
import { Button } from "@/components/ui/button";

interface FileButtonProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "className"> {
  ref?: Ref<HTMLInputElement>;
}

/** 外观与次要按钮一致的文件选择入口：透明的原生文件输入铺满按钮。 */
export default function FileButton({ children, ...inputProps }: FileButtonProps) {
  return (
    <Button
      asChild
      variant="outline"
      size="compact"
      className="relative overflow-hidden has-[:disabled]:opacity-50 has-[:focus-visible]:border-ring"
    >
      <label>
        {children}
        <input
          {...inputProps}
          type="file"
          className="absolute inset-0 h-full w-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
        />
      </label>
    </Button>
  );
}
