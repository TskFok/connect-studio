import { useState } from "react";
import { CalendarDays, Clock } from "lucide-react";
import type { FormFieldControl } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { readSafeInputValue } from "../../../../utils/safeInput";
import {
  formatTemporalValue,
  parseTemporalValue,
  TEMPORAL_FORMATS,
  type TemporalKind,
} from "../../utils/temporalValue";
import { INITIAL_FOCUS_SELECTOR, TemporalPanel } from "./TemporalPanel";

const KIND_NAMES: Record<TemporalKind, string> = {
  date: "日期",
  time: "时间",
  datetime: "日期时间",
  year: "年份",
};

interface TemporalInputProps extends Partial<FormFieldControl> {
  kind: TemporalKind;
  value: string;
  onChange: (value: string) => void;
  /** 字段名，用作输入框与选择按钮的读屏名称。 */
  label?: string;
  placeholder?: string;
  className?: string;
  autoFocus?: boolean;
}

/**
 * 日期时间字段：文本框始终保存并显示数据库字符串，选择面板只负责改写年月日时分秒。
 *
 * 小数秒、时区偏移以及 `0000-00-00`、`infinity` 等特殊值无法由面板表达，
 * 选择时沿用原有后缀，其余情况直接在文本框中编辑。不使用原生日期控件，
 * 它最多支持毫秒，且显示格式与弹出面板随系统 WebView 而异。
 */
export function TemporalInput({
  kind,
  value,
  onChange,
  label,
  placeholder = TEMPORAL_FORMATS[kind],
  className,
  autoFocus,
  ...control
}: TemporalInputProps) {
  const [open, setOpen] = useState(false);
  const Icon = kind === "time" ? Clock : CalendarDays;
  const pickerLabel = `选择${KIND_NAMES[kind]}`;
  const commit = (next: string) => {
    setOpen(false);
    onChange(next);
  };

  return (
    <div className="relative min-w-0">
      <Input
        {...control}
        aria-label={label}
        size="compact"
        className={cn("pr-8 tabular-nums", className)}
        placeholder={placeholder}
        autoFocus={autoFocus}
        value={value}
        onChange={(event) => onChange(readSafeInputValue(event.target))}
      />
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <button
            type="button"
            title={pickerLabel}
            aria-label={label ? `${label}：${pickerLabel}` : pickerLabel}
            className="absolute right-1.5 top-1/2 inline-flex -translate-y-1/2 rounded-sm bg-transparent p-1 text-muted-foreground hover:text-foreground ui-focus"
          >
            <Icon className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          aria-label={pickerLabel}
          collisionPadding={8}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            (event.currentTarget as HTMLElement)
              .querySelector<HTMLElement>(INITIAL_FOCUS_SELECTOR)
              ?.focus();
          }}
        >
          <TemporalPanel
            kind={kind}
            value={parseTemporalValue(value, kind)}
            clearable={value !== ""}
            onSelect={(date) => commit(formatTemporalValue(date, kind, value))}
            onClear={() => commit("")}
          />
        </PopoverContent>
      </Popover>
    </div>
  );
}
