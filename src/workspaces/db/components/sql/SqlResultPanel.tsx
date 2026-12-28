import { useEffect, useMemo, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  CircleCheck,
  Clock,
  FileSpreadsheet,
  Loader2,
} from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsTrigger } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";
import type { SqlStatementResult } from "../../stores/databaseStoreState";
import type { SqlExecuteResult } from "../../types";
import { cellText } from "../../utils/cellText";
import { DataTable, type DataColumn } from "../common/DataTable";
import { IconButton } from "../common/IconButton";
import { Pagination } from "../common/Pagination";
import { ScrollTabsList } from "../common/ScrollTabsList";
import { SqlBlock } from "../common/SqlBlock";

const DEFAULT_PAGE_SIZE = 100;
const PAGE_SIZE_OPTIONS = [50, 100, 200, 500];
const RESULT_TABS_PAGE_SIZE = 50;
const ROW_HEIGHT = 30;

interface ResultRow {
  rowKey: number;
  values: unknown[];
}

function ExecutionError({ message }: { message: string }) {
  const [closed, setClosed] = useState(false);
  return closed ? null : (
    <Alert
      variant="destructive"
      title="执行失败"
      className="mb-2 shrink-0"
      onClose={() => setClosed(true)}
    >
      {message}
    </Alert>
  );
}

export interface SqlResultPanelProps {
  executing: boolean;
  /** 各语句的结果；EXPLAIN 与旧格式结果没有逐条记录，此时为空。 */
  statements: SqlStatementResult[];
  activeIndex: number;
  onActiveIndexChange: (index: number) => void;
  /** 当前语句的结果与错误。 */
  result: SqlExecuteResult | null;
  error: string | null;
  /** 结果行已被缓存预算回收，只剩摘要。 */
  evicted: boolean;
  onExport: () => void;
}

/** SQL 执行结果：每条语句一个标签，查询结果分页展示。 */
export function SqlResultPanel({
  executing,
  statements,
  activeIndex,
  onActiveIndexChange,
  result,
  error,
  evicted,
  onExport,
}: SqlResultPanelProps) {
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(DEFAULT_PAGE_SIZE);
  const rowCount = result?.rows?.length ?? 0;
  const currentPage = Math.min(
    page,
    Math.max(1, Math.ceil(rowCount / pageSize))
  );
  useEffect(() => setPage(1), [result, activeIndex]);

  const activeStatement = statements[activeIndex];
  const hasColumns =
    result?.result_type === "select" && !!result.columns?.length;
  const showTable = hasColumns && !evicted;

  // 按列下标取值，避免重复的列名相互覆盖。
  const columns = useMemo<DataColumn<ResultRow>[]>(
    () =>
      result?.columns?.map((title, index) => ({
        key: `${index}:${title}`,
        title,
        width: 160,
        ellipsis: true,
        render: ({ values }) =>
          values[index] === null ? (
            <span className="italic text-muted-foreground">NULL</span>
          ) : (
            cellText(values[index])
          ),
      })) ?? [],
    [result?.columns]
  );

  // 先截取当前页，再转换为表格记录，避免为不可见页面创建大量对象。
  const rows = useMemo<ResultRow[]>(() => {
    const start = (currentPage - 1) * pageSize;
    return (result?.rows ?? [])
      .slice(start, start + pageSize)
      .map((values, index) => ({ rowKey: start + index, values }));
  }, [result?.rows, currentPage, pageSize]);

  const content = (
    <>
      {activeStatement ? (
        <div
          role="region"
          aria-label="已执行 SQL"
          className="mb-2 max-h-[120px] shrink-0 overflow-auto rounded-md bg-muted"
        >
          <SqlBlock sql={activeStatement.sql} className="px-3 py-2" />
        </div>
      ) : null}
      {error ? <ExecutionError key={error} message={error} /> : null}
      {evicted ? (
        <Alert
          title="结果已释放，请重新执行以查看数据"
          className="mb-2 shrink-0"
        />
      ) : null}
      {result ? (
        <>
          <div className="mb-1 flex min-h-7 shrink-0 items-center gap-4 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              <CircleCheck
                className="h-3.5 w-3.5 shrink-0 text-success"
                aria-hidden="true"
              />
              <span>{result.message}</span>
            </span>
            <span className="inline-flex shrink-0 items-center gap-1">
              <Clock className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{result.execution_time_ms}ms</span>
            </span>
            {hasColumns ? (
              <Button
                variant="ghost"
                size="compact-sm"
                className="ml-auto text-primary hover:text-primary"
                disabled={evicted}
                onClick={onExport}
              >
                <FileSpreadsheet />
                导出 Excel
              </Button>
            ) : null}
          </div>

          {showTable ? (
            <>
              <DataTable
                label="查询结果"
                className="overflow-hidden rounded-md border border-solid border-border"
                columns={columns}
                rows={rows}
                rowKey={(row) => String(row.rowKey)}
                virtualRowHeight={ROW_HEIGHT}
                scrollResetKey={currentPage}
              />
              {rowCount > 0 ? (
                <Pagination
                  className="shrink-0 justify-end pt-2"
                  page={currentPage}
                  pageSize={pageSize}
                  total={rowCount}
                  pageSizeOptions={PAGE_SIZE_OPTIONS}
                  onChange={(nextPage, nextPageSize) => {
                    setPageSize(nextPageSize);
                    setPage(
                      Math.min(
                        nextPage,
                        Math.max(1, Math.ceil(rowCount / nextPageSize))
                      )
                    );
                  }}
                />
              ) : null}
            </>
          ) : null}
          {!evicted && result.result_type === "select" && !hasColumns ? (
            <div className="p-8 text-center text-muted-foreground">
              查询成功，返回 0 行数据
            </div>
          ) : null}
          {result.result_type === "modify" ? (
            <div className="p-4 text-center text-success">
              影响 {result.affected_rows ?? 0} 行
            </div>
          ) : null}
        </>
      ) : null}
    </>
  );

  const groupStart =
    Math.floor(activeIndex / RESULT_TABS_PAGE_SIZE) * RESULT_TABS_PAGE_SIZE;
  const groupEnd = Math.min(
    groupStart + RESULT_TABS_PAGE_SIZE,
    statements.length
  );
  // 表格自行滚动，需要确定的高度；窗口很矮时保留最小高度，由外层滚动。
  const fillClass = cn(
    "flex flex-1 flex-col",
    showTable && (activeStatement ? "min-h-[380px]" : "min-h-[240px]")
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-auto">
      {executing ? (
        <div
          role="status"
          className="flex items-center justify-center gap-2 p-8 text-muted-foreground"
        >
          <Loader2
            className="h-5 w-5 animate-spin text-primary"
            aria-hidden="true"
          />
          执行中…
        </div>
      ) : null}

      {statements.length > 0 ? (
        <Tabs
          value={String(activeIndex)}
          onValueChange={(value) => onActiveIndexChange(Number(value))}
          activationMode="manual"
          className={fillClass}
        >
          <div className="mb-2 flex shrink-0 items-center gap-2 border-0 border-b border-solid border-border pb-1">
            <ScrollTabsList
              activeValue={String(activeIndex)}
              aria-label="各语句的结果"
              className="gap-0.5"
            >
              {statements.slice(groupStart, groupEnd).map((entry, offset) => {
                const index = groupStart + offset;
                return (
                  <TabsTrigger
                    key={index}
                    value={String(index)}
                    title={entry.sql}
                    className={cn(
                      "shrink-0 border border-solid border-transparent bg-transparent px-2.5 py-1 text-xs font-normal focus-visible:-outline-offset-1 hover:bg-surface-muted hover:text-foreground focus-visible:ring-0 data-[state=active]:border-border data-[state=active]:bg-surface data-[state=active]:shadow-none",
                      entry.error &&
                        "text-destructive hover:text-destructive data-[state=active]:text-destructive"
                    )}
                  >
                    SQL {index + 1}
                    {entry.error ? "（失败）" : ""}
                  </TabsTrigger>
                );
              })}
            </ScrollTabsList>
            {statements.length > RESULT_TABS_PAGE_SIZE ? (
              <span className="flex shrink-0 items-center gap-1 whitespace-nowrap text-xs text-muted-foreground">
                <IconButton
                  label="上一组结果"
                  disabled={groupStart === 0}
                  onClick={() =>
                    onActiveIndexChange(groupStart - RESULT_TABS_PAGE_SIZE)
                  }
                >
                  <ChevronLeft />
                </IconButton>
                {groupStart + 1}–{groupEnd} / {statements.length}
                <IconButton
                  label="下一组结果"
                  disabled={groupEnd === statements.length}
                  onClick={() => onActiveIndexChange(groupEnd)}
                >
                  <ChevronRight />
                </IconButton>
              </span>
            ) : null}
          </div>
          <TabsContent
            key={activeIndex}
            value={String(activeIndex)}
            className={cn("mt-0 flex flex-1 flex-col", showTable && "min-h-0")}
          >
            {content}
          </TabsContent>
        </Tabs>
      ) : result || error ? (
        <div className={fillClass}>{content}</div>
      ) : null}

      {!executing && !error && !result ? (
        <div className="flex flex-1 items-center justify-center text-muted-foreground">
          输入 SQL 语句并按 Cmd/Ctrl+Enter 执行
        </div>
      ) : null}
    </div>
  );
}
