import { useState, type ReactNode } from "react";
import { Input } from "@/components/ui/input";
import { Pagination, type PaginationProps } from "../../common/Pagination";
import { TABLE_PAGE_SIZE_MAX } from "./constants";

/** 底部分页条：总数未知或过期提示、自定义每页行数、页码切换与快速跳页。 */
export function TablePaginationBar({
  page,
  pageSize,
  total,
  rowCount,
  dataLoading,
  totalCountLoading,
  totalCountStale,
  totalCountUnknown,
  onPageSizeChange,
  onPageChange,
}: {
  page: number;
  pageSize: number;
  total: number;
  /** 当前页已加载的行数。 */
  rowCount: number;
  dataLoading: boolean;
  totalCountLoading: boolean;
  totalCountStale: boolean;
  totalCountUnknown: boolean;
  onPageSizeChange: (value: number) => void;
  onPageChange: PaginationProps["onChange"];
}) {
  // 总数未知时按已加载的行推算下限：至少到当前页，本页已满则允许再翻一页。
  const navigableTotal = totalCountUnknown
    ? (page - 1) * pageSize +
      Math.max(1, rowCount) +
      (rowCount >= pageSize ? 1 : 0)
    : total;
  const pageCount = Math.max(1, Math.ceil(navigableTotal / pageSize));
  // 总数尚未统计出来时，实际页码可能超出按总数算出的范围。
  const currentPage = Math.min(page, pageCount);
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 pt-2 text-xs">
      <div className="min-w-0 flex-1 text-warning">
        {totalCountLoading
          ? null
          : totalCountUnknown
            ? "总行数未知，点击刷新分页重新统计"
            : totalCountStale
              ? "总数可能已变化，点击刷新分页更新"
              : null}
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <PageSizeInput value={pageSize} onChange={onPageSizeChange} />
        <Pagination
          label="表数据分页"
          page={currentPage}
          pageSize={pageSize}
          total={navigableTotal}
          disabled={dataLoading}
          summary={
            totalCountLoading
              ? "正在统计行数…"
              : totalCountUnknown
                ? "总数未知"
                : `共 ${total.toLocaleString()} 行`
          }
          onChange={onPageChange}
        />
        <PageJumper
          pageCount={pageCount}
          disabled={dataLoading}
          onJump={(target) => onPageChange(target, pageSize)}
        />
      </div>
    </div>
  );
}

function InlineField({
  before,
  after,
  children,
}: {
  before: string;
  after: string;
  children: ReactNode;
}) {
  return (
    <span className="inline-flex shrink-0 items-center gap-1 text-muted-foreground">
      {before}
      {children}
      {after}
    </span>
  );
}

function PageSizeInput({
  value,
  onChange,
}: {
  value: number;
  onChange: (value: number) => void;
}) {
  /** 输入过程中的文本；为空或超出范围时暂不生效。 */
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <InlineField before="每页" after="条">
      <Input
        type="number"
        size="compact"
        min={1}
        max={TABLE_PAGE_SIZE_MAX}
        step={1}
        aria-label="每页行数"
        className="h-7 w-20 px-2"
        value={draft ?? String(value)}
        onChange={(event) => {
          setDraft(event.target.value);
          const next = event.target.valueAsNumber;
          if (next >= 1 && next <= TABLE_PAGE_SIZE_MAX) onChange(next);
        }}
        onBlur={(event) => {
          // 超出范围的输入在离开时收敛到边界。
          onChange(event.target.valueAsNumber);
          setDraft(null);
        }}
      />
    </InlineField>
  );
}

function PageJumper({
  pageCount,
  disabled,
  onJump,
}: {
  pageCount: number;
  disabled: boolean;
  onJump: (page: number) => void;
}) {
  const [draft, setDraft] = useState("");
  return (
    <InlineField before="跳至" after="页">
      <Input
        inputMode="numeric"
        size="compact"
        aria-label="跳至页码"
        className="h-7 w-14 px-2"
        disabled={disabled}
        value={draft}
        onChange={(event) =>
          setDraft(event.target.value.replace(/\D/g, ""))
        }
        onKeyDown={(event) => {
          if (event.key !== "Enter" || !draft) return;
          setDraft("");
          onJump(Math.min(Math.max(1, Number(draft)), pageCount));
        }}
      />
    </InlineField>
  );
}
