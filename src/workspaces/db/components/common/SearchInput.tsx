import { forwardRef, useImperativeHandle, useRef } from "react";
import { Search, X } from "lucide-react";
import { Input, type InputProps } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { readSafeInputValue } from "../../../../utils/safeInput";

export interface SearchInputProps
  extends Omit<InputProps, "value" | "onChange" | "size"> {
  value: string;
  onChange: (value: string) => void;
}

/** 紧凑的搜索框：左侧图标，有内容时可一键清空。 */
export const SearchInput = forwardRef<HTMLInputElement, SearchInputProps>(
  function SearchInput({ value, onChange, className, ...props }, ref) {
    const inputRef = useRef<HTMLInputElement>(null);
    useImperativeHandle(ref, () => inputRef.current!, []);
    return (
      <div className={cn("relative min-w-0 flex-1", className)}>
        <Search
          className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
          aria-hidden="true"
        />
        <Input
          {...props}
          ref={inputRef}
          size="compact"
          className="h-[var(--cs-control-sm)] px-7"
          value={value}
          onChange={(event) => onChange(readSafeInputValue(event.target))}
        />
        {value ? (
          <button
            type="button"
            aria-label="清空搜索内容"
            className="absolute right-1.5 top-1/2 inline-flex -translate-y-1/2 rounded-sm bg-transparent p-0.5 text-muted-foreground hover:text-foreground ui-focus"
            onClick={() => {
              onChange("");
              inputRef.current?.focus();
            }}
          >
            <X className="h-3 w-3" aria-hidden="true" />
          </button>
        ) : null}
      </div>
    );
  }
);
