import type { ReactNode } from "react";
import type { FormFieldControl } from "./form-field";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "./select";
import { cn } from "@/lib/utils";

export interface SelectOption {
  value: string;
  label: ReactNode;
  disabled?: boolean;
}

export interface SelectOptionGroup {
  label: string;
  options: SelectOption[];
}

export interface OptionSelectProps extends Partial<FormFieldControl> {
  /** 空字符串表示未选择。 */
  value: string;
  onChange: (value: string) => void;
  options: readonly (SelectOption | SelectOptionGroup)[];
  placeholder?: string;
  /** 提供后在列表顶部增加一项用于清除选择。 */
  clearLabel?: string;
  disabled?: boolean;
  className?: string;
  title?: string;
  "aria-label"?: string;
  "aria-busy"?: boolean;
}

// Radix Select 不允许选项值为空字符串。
const CLEAR_VALUE = "__clear__";

function renderOption({ value, label, disabled }: SelectOption) {
  return (
    <SelectItem key={value} value={value} disabled={disabled}>
      {label}
    </SelectItem>
  );
}

/** 由选项数组驱动的单选下拉，可清除，支持分组。当前值不在选项中时仍会显示并保留。 */
export function OptionSelect({
  value,
  onChange,
  options,
  placeholder,
  clearLabel,
  disabled,
  className,
  ...control
}: OptionSelectProps) {
  const known = options.some((option) =>
    "options" in option
      ? option.options.some((item) => item.value === value)
      : option.value === value
  );
  return (
    <Select
      value={value}
      onValueChange={(next) => onChange(next === CLEAR_VALUE ? "" : next)}
      disabled={disabled}
    >
      <SelectTrigger className={cn("gap-1 text-xs", className)} {...control}>
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {clearLabel ? (
          <SelectItem value={CLEAR_VALUE}>{clearLabel}</SelectItem>
        ) : null}
        {value && !known ? renderOption({ value, label: value }) : null}
        {options.map((option) =>
          "options" in option ? (
            <SelectGroup key={option.label}>
              <SelectLabel>{option.label}</SelectLabel>
              {option.options.map(renderOption)}
            </SelectGroup>
          ) : (
            renderOption(option)
          )
        )}
      </SelectContent>
    </Select>
  );
}
