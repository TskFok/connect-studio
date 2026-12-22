import { useId, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** 展开到控件上的属性，使标签、错误与说明都能被读屏关联到。 */
export interface FormFieldControl {
  id: string;
  "aria-required"?: true;
  "aria-invalid"?: true;
  "aria-describedby"?: string;
}

export interface FormFieldProps {
  label: ReactNode;
  required?: boolean;
  hint?: ReactNode;
  error?: string;
  className?: string;
  children: (control: FormFieldControl) => ReactNode;
}

/** 生成表单项各部分的 id 与控件属性；外观由调用方决定。 */
export function useFormField({
  required,
  hint,
  error,
}: Pick<FormFieldProps, "required" | "hint" | "error">) {
  const id = useId();
  const hintId = `${id}-hint`;
  const errorId = `${id}-error`;
  const describedBy = [error && errorId, hint && hintId]
    .filter(Boolean)
    .join(" ");
  const control: FormFieldControl = {
    id,
    ...(required ? { "aria-required": true } : {}),
    ...(error ? { "aria-invalid": true } : {}),
    ...(describedBy ? { "aria-describedby": describedBy } : {}),
  };
  return { control, hintId, errorId };
}

/** 单个表单项：标签 + 控件 + 错误 + 说明。 */
export function FormField({
  label,
  required = false,
  hint,
  error,
  className,
  children,
}: FormFieldProps) {
  const { control, hintId, errorId } = useFormField({ required, hint, error });
  return (
    <div
      className={cn(
        "flex min-w-0 flex-col gap-1.5 [&_[aria-invalid=true]]:border-destructive",
        className
      )}
    >
      <label
        htmlFor={control.id}
        className={cn(
          "text-xs font-medium text-muted-foreground",
          required &&
            "after:ml-0.5 after:text-destructive after:content-['*']"
        )}
      >
        {label}
      </label>
      {children(control)}
      {error ? (
        <p id={errorId} role="alert" className="m-0 text-xs text-destructive">
          {error}
        </p>
      ) : null}
      {hint ? (
        <div id={hintId} className="text-xs text-muted-foreground">
          {hint}
        </div>
      ) : null}
    </div>
  );
}
