import { useId, useRef, useState, type KeyboardEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Check, ChevronDown } from "lucide-react";
import type { FormFieldControl } from "@/components/ui/form-field";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { SearchInput } from "./SearchInput";

const ROW_HEIGHT = 30;

interface SearchableListProps {
  options: string[];
  values: string[];
  /** 选中一项；多选时再次选中表示取消，由调用方处理。 */
  onSelect: (option: string) => void;
  multiple?: boolean;
  /** 已达数量上限：未选中的项不可再选。 */
  full?: boolean;
}

export interface SearchableSelectProps
  extends SearchableListProps,
    Partial<FormFieldControl> {
  placeholder?: string;
  disabled?: boolean;
  className?: string;
  "aria-label"?: string;
}

/** 可搜索的下拉，用于数据库、表等可能很多的选项；单选选中后关闭，多选保持展开。 */
export function SearchableSelect({
  options,
  values,
  onSelect,
  multiple = false,
  full,
  placeholder,
  className,
  ...control
}: SearchableSelectProps) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          role="combobox"
          aria-haspopup="listbox"
          className={cn(
            "flex min-h-[var(--cs-control-md)] w-full min-w-0 items-center justify-between gap-1 rounded-md border border-solid border-input bg-background px-3 py-1 text-left text-xs text-foreground ui-focus disabled:cursor-not-allowed disabled:opacity-50",
            className
          )}
          {...control}
        >
          <span
            className={cn(
              "line-clamp-2 min-w-0 [overflow-wrap:anywhere]",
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
      </PopoverTrigger>
      <PopoverContent
        aria-label="选择选项"
        collisionPadding={8}
        className="w-[var(--radix-popover-trigger-width)] min-w-60 p-1"
      >
        <SearchableList
          options={options}
          values={values}
          multiple={multiple}
          full={full}
          onSelect={(option) => {
            onSelect(option);
            if (!multiple) setOpen(false);
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

/** 焦点始终留在搜索框，用方向键移动当前项。 */
function SearchableList({
  options,
  values,
  onSelect,
  multiple,
  full = false,
}: SearchableListProps) {
  const listId = useId();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [search, setSearch] = useState("");
  const [requestedIndex, setActiveIndex] = useState(() =>
    Math.max(0, options.indexOf(values[0] ?? ""))
  );

  const keyword = search.trim().toLowerCase();
  const matches = keyword
    ? options.filter((option) => option.toLowerCase().includes(keyword))
    : options;
  // 选项可能在展开期间重新加载而变少。
  const activeIndex = Math.max(0, Math.min(requestedIndex, matches.length - 1));
  const virtualizer = useVirtualizer({
    count: matches.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    initialOffset: activeIndex * ROW_HEIGHT,
    overscan: 8,
  });

  const select = (option: string | undefined) => {
    if (option === undefined) return;
    if (full && !values.includes(option)) return;
    onSelect(option);
  };
  const moveTo = (index: number) => {
    const next = Math.min(matches.length - 1, Math.max(0, index));
    setActiveIndex(next);
    virtualizer.scrollToIndex(next);
  };
  const handleKeyDown = (event: KeyboardEvent) => {
    // WebKit 用 Enter 上屏候选词时 isComposing 已为 false，只能靠 229 识别。
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "ArrowDown") moveTo(activeIndex + 1);
    else if (event.key === "ArrowUp") moveTo(activeIndex - 1);
    else if (event.key === "Enter") select(matches[activeIndex]);
    else return;
    event.preventDefault();
  };

  const optionId = (index: number) => `${listId}-${index}`;
  return (
    <>
      <SearchInput
        aria-label="搜索选项"
        placeholder="搜索"
        aria-controls={listId}
        aria-activedescendant={
          matches.length > 0 ? optionId(activeIndex) : undefined
        }
        className="mb-1"
        value={search}
        onChange={(next) => {
          setSearch(next);
          setActiveIndex(0);
          virtualizer.scrollToOffset(0);
        }}
        onKeyDown={handleKeyDown}
      />
      <div ref={scrollRef} className="max-h-60 overflow-y-auto">
        {matches.length === 0 ? (
          <div className="px-2 py-3 text-center text-xs text-muted-foreground">
            {options.length === 0 ? "暂无可选项" : "没有匹配项"}
          </div>
        ) : null}
        <div
          id={listId}
          role="listbox"
          aria-label="选项"
          aria-multiselectable={multiple || undefined}
          className="relative"
          style={{ height: virtualizer.getTotalSize() }}
        >
          {virtualizer.getVirtualItems().map(({ index, start }) => {
            const option = matches[index]!;
            const selected = values.includes(option);
            const disabled = full && !selected;
            return (
              <div
                key={option}
                id={optionId(index)}
                role="option"
                aria-selected={selected}
                aria-disabled={disabled || undefined}
                aria-setsize={matches.length}
                aria-posinset={index + 1}
                title={option}
                className={cn(
                  "absolute inset-x-0 top-0 flex cursor-default select-none items-center gap-2 rounded-sm px-2 text-xs",
                  index === activeIndex && "bg-accent",
                  disabled && "opacity-50"
                )}
                style={{
                  height: ROW_HEIGHT,
                  transform: `translateY(${start}px)`,
                }}
                onMouseMove={() => setActiveIndex(index)}
                // 不让点击移走搜索框的焦点。
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => select(option)}
              >
                <Check
                  className={cn(
                    "h-3.5 w-3.5 shrink-0",
                    !selected && "invisible"
                  )}
                  aria-hidden="true"
                />
                <span className="min-w-0 truncate">{option}</span>
              </div>
            );
          })}
        </div>
      </div>
    </>
  );
}
