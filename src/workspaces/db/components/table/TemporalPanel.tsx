import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import type { Dayjs } from "dayjs";
import {
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import {
  TEMPORAL_FORMATS,
  wallClockNow,
  type TemporalKind,
} from "../../utils/temporalValue";
import { IconButton } from "../common/IconButton";

const WEEKDAYS = ["日", "一", "二", "三", "四", "五", "六"];
const YEARS_PER_PAGE = 12;
const TIME_ROW_HEIGHT = 28;
const TIME_UNITS = [
  { unit: "hour", label: "时", count: 24 },
  { unit: "minute", label: "分", count: 60 },
  { unit: "second", label: "秒", count: 60 },
] as const;

const CELL =
  "inline-flex h-7 items-center justify-center rounded-sm bg-transparent p-0 text-xs text-foreground hover:bg-accent ui-focus";
const CELL_SELECTED = "bg-primary text-solid-foreground hover:bg-primary-hover";

/** 焦点移到面板时首先落在的元素。 */
export const INITIAL_FOCUS_SELECTOR = "[data-initial-focus]";

/**
 * 日期/时间选择面板。日期和年份点选即生效；含时间的类型先保留为草稿，
 * 点“确定”才生效，避免中间状态被当作一次修改。
 */
export function TemporalPanel({
  kind,
  value,
  clearable,
  onSelect,
  onClear,
}: {
  kind: TemporalKind;
  value: Dayjs | null;
  clearable: boolean;
  onSelect: (value: Dayjs) => void;
  onClear: () => void;
}) {
  const [now] = useState(wallClockNow);
  const [draft, setDraft] = useState(value);
  /** 键盘焦点所在的日期，同时决定面板显示的年月。 */
  const [active, setActive] = useState(value ?? now);
  const [pickingYear, setPickingYear] = useState(kind === "year");
  const hasTime = kind === "time" || kind === "datetime";

  const selectDate = (date: Dayjs) => {
    setActive(date);
    if (!hasTime) return onSelect(date);
    const time = draft ?? now.startOf("day");
    setDraft(
      date.hour(time.hour()).minute(time.minute()).second(time.second())
    );
  };

  return (
    <div className="p-2">
      <div className="flex gap-2">
        {kind === "time" ? null : pickingYear ? (
          <YearGrid
            active={active}
            selected={value}
            onPageChange={setActive}
            onSelect={(date) => {
              if (kind === "year") return onSelect(date);
              setActive(date);
              setPickingYear(false);
            }}
          />
        ) : (
          <MonthGrid
            active={active}
            selected={draft}
            today={now}
            onActiveChange={setActive}
            onSelect={selectDate}
            onPickYear={() => setPickingYear(true)}
          />
        )}
        {hasTime ? (
          <div className="flex">
            {TIME_UNITS.map(({ unit, label, count }, index) => (
              <TimeColumn
                key={unit}
                label={label}
                count={count}
                value={draft?.get(unit)}
                initialFocus={kind === "time" && index === 0}
                onChange={(next) =>
                  setDraft((draft ?? now.startOf("day")).set(unit, next))
                }
              />
            ))}
          </div>
        ) : null}
      </div>
      <div className="mt-2 flex items-center gap-1 border-0 border-t border-solid border-border pt-2">
        {kind === "year" ? null : (
          <Button
            variant="ghost"
            size="compact-sm"
            onClick={() => onSelect(now)}
          >
            {kind === "date" ? "今天" : "此刻"}
          </Button>
        )}
        {clearable ? (
          <Button variant="ghost" size="compact-sm" onClick={onClear}>
            清除
          </Button>
        ) : null}
        {hasTime ? (
          <Button
            size="compact-sm"
            className="ml-auto"
            disabled={!draft}
            onClick={() => draft && onSelect(draft)}
          >
            确定
          </Button>
        ) : null}
      </div>
    </div>
  );
}

function MonthGrid({
  active,
  selected,
  today,
  onActiveChange,
  onSelect,
  onPickYear,
}: {
  active: Dayjs;
  selected: Dayjs | null;
  today: Dayjs;
  onActiveChange: (date: Dayjs) => void;
  onSelect: (date: Dayjs) => void;
  onPickYear: () => void;
}) {
  const gridRef = useRef<HTMLDivElement>(null);
  const activeKey = active.format(TEMPORAL_FORMATS.date);
  // 方向键移动后让焦点跟随；用按钮翻月时焦点留在按钮上。
  useLayoutEffect(() => {
    const grid = gridRef.current;
    if (grid?.contains(document.activeElement)) {
      grid.querySelector<HTMLElement>(INITIAL_FOCUS_SELECTOR)?.focus();
    }
  }, [activeKey]);

  const handleKeyDown = (event: KeyboardEvent) => {
    const next = {
      ArrowLeft: () => active.subtract(1, "day"),
      ArrowRight: () => active.add(1, "day"),
      ArrowUp: () => active.subtract(7, "day"),
      ArrowDown: () => active.add(7, "day"),
      PageUp: () => active.subtract(1, "month"),
      PageDown: () => active.add(1, "month"),
    }[event.key];
    if (!next) return;
    event.preventDefault();
    onActiveChange(next());
  };

  const monthStart = active.startOf("month");
  const gridStart = monthStart.subtract(monthStart.day(), "day");
  return (
    <div className="w-56">
      <div className="mb-1 flex items-center">
        <IconButton
          label="上一年"
          onClick={() => onActiveChange(active.subtract(1, "year"))}
        >
          <ChevronsLeft />
        </IconButton>
        <IconButton
          label="上个月"
          onClick={() => onActiveChange(active.subtract(1, "month"))}
        >
          <ChevronLeft />
        </IconButton>
        <div className="flex flex-1 items-center justify-center text-xs font-medium">
          <button
            type="button"
            title="选择年份"
            className="rounded-sm bg-transparent p-1 font-[inherit] text-inherit hover:text-primary ui-focus"
            onClick={onPickYear}
          >
            {active.year()}年
          </button>
          <span aria-live="polite">{active.month() + 1}月</span>
        </div>
        <IconButton
          label="下个月"
          onClick={() => onActiveChange(active.add(1, "month"))}
        >
          <ChevronRight />
        </IconButton>
        <IconButton
          label="下一年"
          onClick={() => onActiveChange(active.add(1, "year"))}
        >
          <ChevronsRight />
        </IconButton>
      </div>
      <div
        className="grid grid-cols-7 text-center text-xs leading-7 text-muted-foreground"
        aria-hidden="true"
      >
        {WEEKDAYS.map((day) => (
          <span key={day}>{day}</span>
        ))}
      </div>
      <div
        ref={gridRef}
        role="group"
        aria-label="日期"
        className="grid grid-cols-7"
        onKeyDown={handleKeyDown}
      >
        {Array.from({ length: 42 }, (_, index) => {
          const date = gridStart.add(index, "day");
          const key = date.format(TEMPORAL_FORMATS.date);
          const isActive = key === activeKey;
          const isSelected = selected?.isSame(date, "day") ?? false;
          const isToday = today.isSame(date, "day");
          return (
            <button
              key={index}
              type="button"
              aria-label={key}
              aria-pressed={isSelected}
              aria-current={isToday ? "date" : undefined}
              tabIndex={isActive ? 0 : -1}
              data-initial-focus={isActive || undefined}
              className={cn(
                CELL,
                date.month() !== active.month() && "text-muted-foreground",
                isToday && "font-semibold text-primary",
                isSelected && CELL_SELECTED
              )}
              onClick={() => onSelect(date)}
            >
              {date.date()}
            </button>
          );
        })}
      </div>
    </div>
  );
}

function YearGrid({
  active,
  selected,
  onPageChange,
  onSelect,
}: {
  active: Dayjs;
  selected: Dayjs | null;
  onPageChange: (date: Dayjs) => void;
  onSelect: (date: Dayjs) => void;
}) {
  const first = Math.floor(active.year() / YEARS_PER_PAGE) * YEARS_PER_PAGE;
  return (
    <div className="w-56">
      <div className="mb-1 flex items-center justify-between text-xs font-medium">
        <IconButton
          label={`前 ${YEARS_PER_PAGE} 年`}
          onClick={() => onPageChange(active.subtract(YEARS_PER_PAGE, "year"))}
        >
          <ChevronLeft />
        </IconButton>
        <span aria-live="polite">
          {first} – {first + YEARS_PER_PAGE - 1}
        </span>
        <IconButton
          label={`后 ${YEARS_PER_PAGE} 年`}
          onClick={() => onPageChange(active.add(YEARS_PER_PAGE, "year"))}
        >
          <ChevronRight />
        </IconButton>
      </div>
      <div role="group" aria-label="年份" className="grid grid-cols-3 gap-1">
        {Array.from({ length: YEARS_PER_PAGE }, (_, index) => {
          const year = first + index;
          const isSelected = selected?.year() === year;
          return (
            <button
              key={year}
              type="button"
              aria-pressed={isSelected}
              data-initial-focus={year === active.year() || undefined}
              className={cn(CELL, "h-10", isSelected && CELL_SELECTED)}
              onClick={() => onSelect(active.year(year))}
            >
              {year}
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** 时、分、秒中的一列：可点选，也可用上下键调整。 */
function TimeColumn({
  label,
  count,
  value,
  initialFocus,
  onChange,
}: {
  label: string;
  count: number;
  value: number | undefined;
  initialFocus: boolean;
  onChange: (value: number) => void;
}) {
  const id = useId();
  const listRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || value === undefined) return;
    const top = value * TIME_ROW_HEIGHT;
    const hidden =
      top < list.scrollTop ||
      top + TIME_ROW_HEIGHT > list.scrollTop + list.clientHeight;
    if (hidden) list.scrollTop = top - (list.clientHeight - TIME_ROW_HEIGHT) / 2;
  }, [value]);

  return (
    <div className="flex w-12 flex-col border-0 border-l border-solid border-border first:border-l-0">
      <div
        className="text-center text-xs leading-7 text-muted-foreground"
        aria-hidden="true"
      >
        {label}
      </div>
      <div
        ref={listRef}
        role="listbox"
        aria-label={label}
        aria-activedescendant={
          value === undefined ? undefined : `${id}-${value}`
        }
        tabIndex={0}
        data-initial-focus={initialFocus || undefined}
        className="h-[196px] overflow-y-auto px-1 ui-focus"
        onKeyDown={(event) => {
          const step = { ArrowUp: -1, ArrowDown: 1 }[event.key];
          if (!step) return;
          event.preventDefault();
          onChange(
            value === undefined ? 0 : (value + step + count) % count
          );
        }}
      >
        {Array.from({ length: count }, (_, option) => (
          <div
            key={option}
            id={`${id}-${option}`}
            role="option"
            aria-selected={option === value}
            className={cn(
              CELL,
              "flex cursor-default select-none",
              option === value && CELL_SELECTED
            )}
            onClick={() => onChange(option)}
          >
            {String(option).padStart(2, "0")}
          </div>
        ))}
      </div>
    </div>
  );
}
