import { ChevronDown } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { FormFieldControl } from "@/components/ui/form-field";
import { cn } from "@/lib/utils";

/** 多选下拉，保留勾选的先后顺序（列顺序有意义，如外键列、排序键）。 */
export function OrderedMultiSelect({
  values,
  onChange,
  options,
  placeholder,
  ...control
}: Partial<FormFieldControl> & {
  values: string[];
  onChange: (values: string[]) => void;
  options: string[];
  placeholder: string;
}) {
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className="flex min-h-[var(--cs-control-md)] w-full items-center justify-between gap-2 rounded-md border border-solid border-input bg-background px-3 py-1 text-left text-xs ui-focus"
          {...control}
        >
          <span
            className={cn(
              "min-w-0 break-words",
              values.length === 0 && "text-muted-foreground"
            )}
          >
            {values.length > 0 ? values.join(", ") : placeholder}
          </span>
          <ChevronDown
            className="h-4 w-4 shrink-0 opacity-50"
            aria-hidden="true"
          />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="max-h-72 min-w-[var(--radix-dropdown-menu-trigger-width)] overflow-y-auto"
      >
        {options.length === 0 ? (
          <div className="px-2 py-1.5 text-xs text-muted-foreground">
            暂无可选列
          </div>
        ) : (
          options.map((option) => (
            <DropdownMenuCheckboxItem
              key={option}
              checked={values.includes(option)}
              onCheckedChange={(checked) =>
                onChange(
                  checked
                    ? [...values, option]
                    : values.filter((value) => value !== option)
                )
              }
              // 勾选后保持展开，便于连续选择。
              onSelect={(event) => event.preventDefault()}
            >
              {option}
            </DropdownMenuCheckboxItem>
          ))
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
