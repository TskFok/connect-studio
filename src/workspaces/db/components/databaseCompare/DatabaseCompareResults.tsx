import { ChevronRight } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { ConnectionEditorSegmented } from "../../../../components/connection-editor/ConnectionEditor";
import { Alert } from "@/components/ui/alert";
import { Badge, type BadgeProps } from "@/components/ui/badge";
import { Checkbox } from "@/components/ui/checkbox";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type {
  ColumnDiff,
  DatabaseCompareResult,
  SchemaDiffStatus,
  TableDiff,
} from "../../types";
import {
  filterTableDiffs,
  formatChangedFields,
  formatColumnSideValues,
  formatSchemaDiffStatus,
} from "../../utils/databaseCompare";
import {
  eligibleSyncTableNames,
  normalizeSyncSelection,
  toggleSyncTable,
} from "../../utils/databaseSync";
import { DataTable, type DataColumn } from "../common/DataTable";
import { Pagination } from "../common/Pagination";
import { SearchInput } from "../common/SearchInput";
import { StatusMessage } from "./StatusMessage";
import { SummaryStats } from "./SummaryStats";

export interface DatabaseCompareResultsProps {
  result: DatabaseCompareResult;
  disabled: boolean;
  selectedTableNames: string[];
  includeDrops: boolean;
  onSelectionChange: (tableNames: string[]) => void;
  onIncludeDropsChange: (checked: boolean) => void;
}

type StatusFilter = "all" | SchemaDiffStatus;

const STATUS_FILTERS: { label: string; value: StatusFilter }[] = [
  { label: "全部", value: "all" },
  { label: "仅源端", value: "source_only" },
  { label: "仅目标端", value: "target_only" },
  { label: "结构变化", value: "changed" },
];

const STATUS_BADGES: Record<SchemaDiffStatus, BadgeProps["variant"]> = {
  source_only: "warning",
  target_only: "secondary",
  changed: "accent",
};

function DiffStatusBadge({ status }: { status: SchemaDiffStatus }) {
  return (
    <Badge variant={STATUS_BADGES[status]} className="shrink-0">
      {formatSchemaDiffStatus(status)}
    </Badge>
  );
}

const COMPARE_PAGE_SIZE = 50;

function wrapped(text: string) {
  return <div className="[overflow-wrap:anywhere]">{text}</div>;
}

const FIELD_COLUMNS: DataColumn<ColumnDiff>[] = [
  {
    key: "name",
    title: "字段名",
    width: 160,
    render: (column) => wrapped(column.name),
  },
  {
    key: "status",
    title: "差异状态",
    width: 100,
    render: (column) => <DiffStatusBadge status={column.status} />,
  },
  {
    key: "changed_fields",
    title: "变化属性",
    width: 160,
    render: (column) => wrapped(formatChangedFields(column.changed_fields)),
  },
  {
    key: "source",
    title: "源端值",
    render: (column) => wrapped(formatColumnSideValues(column, "source")),
  },
  {
    key: "target",
    title: "目标端值",
    render: (column) => wrapped(formatColumnSideValues(column, "target")),
  },
];

/** 一张表内的字段差异，分页显示。 */
function ColumnDiffTable({ table }: { table: TableDiff }) {
  const [page, setPage] = useState(1);
  const lastPage = Math.max(
    1,
    Math.ceil(table.columns.length / COMPARE_PAGE_SIZE)
  );
  const current = Math.min(page, lastPage);
  useEffect(() => setPage(1), [table]);
  useEffect(() => setPage((value) => Math.min(value, lastPage)), [lastPage]);

  return (
    <div className="flex min-w-0 flex-col gap-2 pb-3 pl-9 pr-3">
      <DataTable
        label={`${table.name} 字段差异`}
        className="max-h-96 rounded-md border border-solid border-border"
        columns={FIELD_COLUMNS}
        rows={table.columns.slice(
          (current - 1) * COMPARE_PAGE_SIZE,
          current * COMPARE_PAGE_SIZE
        )}
        rowKey={(column) => column.name}
        scrollResetKey={current}
      />
      {table.columns.length > COMPARE_PAGE_SIZE ? (
        <Pagination
          label={`${table.name} 字段分页`}
          unit="个字段"
          page={current}
          pageSize={COMPARE_PAGE_SIZE}
          total={table.columns.length}
          onChange={setPage}
        />
      ) : null}
    </div>
  );
}

/** 一张差异表：勾选是否同步；结构变化的表可展开查看字段差异。 */
function TableDiffItem({
  table,
  selected,
  selectDisabled,
  onSelectedChange,
  expanded,
  onToggleExpanded,
}: {
  table: TableDiff;
  selected: boolean;
  selectDisabled: boolean;
  onSelectedChange: (selected: boolean) => void;
  expanded: boolean;
  onToggleExpanded: () => void;
}) {
  return (
    <li className="border-0 border-b border-solid border-border last:border-b-0">
      <div className="flex min-h-9 items-center gap-3 px-3 py-1 hover:bg-surface-subtle">
        <Checkbox
          aria-label={`选择 ${table.name}`}
          checked={selected}
          disabled={selectDisabled}
          onChange={(event) => onSelectedChange(event.target.checked)}
        />
        {table.status === "changed" ? (
          <button
            type="button"
            aria-label={`${table.name} 字段差异`}
            aria-expanded={expanded}
            className="flex min-w-0 flex-1 cursor-pointer items-center gap-1 rounded-sm border-0 bg-transparent p-0 text-left font-[inherit] text-inherit ui-focus"
            onClick={onToggleExpanded}
          >
            <ChevronRight
              className={cn(
                "h-4 w-4 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none",
                expanded && "rotate-90"
              )}
              aria-hidden="true"
            />
            <span className="min-w-0 [overflow-wrap:anywhere]">
              {table.name}
            </span>
          </button>
        ) : (
          <span className="min-w-0 flex-1 pl-5 [overflow-wrap:anywhere]">
            {table.name}
          </span>
        )}
        <DiffStatusBadge status={table.status} />
      </div>
      {expanded ? <ColumnDiffTable table={table} /> : null}
    </li>
  );
}

export function DatabaseCompareResults({
  result,
  disabled,
  selectedTableNames,
  includeDrops,
  onSelectionChange,
  onIncludeDropsChange,
}: DatabaseCompareResultsProps) {
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [search, setSearch] = useState("");
  const [page, setPage] = useState(1);
  const [expandedNames, setExpandedNames] = useState<string[]>([]);

  // 在渲染期间重置而不用 effect：effect 在首次挂载时也会执行，可能清掉用户刚展开的行。
  const [shownResult, setShownResult] = useState(result);
  if (shownResult !== result) {
    setShownResult(result);
    setStatusFilter("all");
    setSearch("");
    setPage(1);
    setExpandedNames([]);
  }

  const eligibleNames = useMemo(
    () => eligibleSyncTableNames(result.tables, includeDrops),
    [includeDrops, result.tables]
  );
  const eligibleNameSet = useMemo(
    () => new Set(eligibleNames),
    [eligibleNames]
  );
  const eligibleSelectedCount = selectedTableNames.filter((name) =>
    eligibleNameSet.has(name)
  ).length;
  const allSelected =
    eligibleNames.length > 0 && eligibleSelectedCount === eligibleNames.length;
  const partiallySelected =
    eligibleSelectedCount > 0 && eligibleSelectedCount < eligibleNames.length;
  const filteredTables = useMemo(
    () => filterTableDiffs(result.tables, statusFilter, search),
    [result.tables, search, statusFilter]
  );

  const lastPage = Math.max(
    1,
    Math.ceil(filteredTables.length / COMPARE_PAGE_SIZE)
  );
  const current = Math.min(page, lastPage);
  const pageTables = useMemo(
    () =>
      filteredTables.slice(
        (current - 1) * COMPARE_PAGE_SIZE,
        current * COMPARE_PAGE_SIZE
      ),
    [current, filteredTables]
  );
  const selectedNameSet = new Set(selectedTableNames);

  useEffect(() => setPage((value) => Math.min(value, lastPage)), [lastPage]);

  const resetPage = () => {
    setPage(1);
    setExpandedNames([]);
  };

  return (
    <div className="flex min-w-0 flex-col gap-4">
      <SummaryStats
        label="差异摘要"
        items={[
          { title: "仅源端表", value: result.summary.source_only_tables },
          { title: "仅目标端表", value: result.summary.target_only_tables },
          { title: "结构变化表", value: result.summary.changed_tables },
          { title: "差异字段", value: result.summary.different_columns },
        ]}
      />

      {result.tables.length === 0 ? (
        <StatusMessage
          tone="success"
          title="未发现表和字段差异"
          description="未对比索引、外键、CHECK、排序规则和表引擎等"
        />
      ) : (
        <>
          <div className="flex items-center gap-4">
            <SearchInput
              aria-label="搜索表名"
              placeholder="搜索表名"
              value={search}
              onChange={(value) => {
                setSearch(value);
                resetPage();
              }}
            />
            <ConnectionEditorSegmented
              ariaLabel="差异状态筛选"
              value={statusFilter}
              onChange={(value) => {
                setStatusFilter(value);
                resetPage();
              }}
              options={STATUS_FILTERS}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 rounded-md border border-solid border-border bg-surface-subtle px-3 py-2">
            <div className="flex flex-wrap items-center gap-3">
              <Checkbox
                checked={allSelected}
                indeterminate={partiallySelected}
                disabled={disabled || eligibleNames.length === 0}
                onChange={(event) =>
                  onSelectionChange(event.target.checked ? eligibleNames : [])
                }
              >
                选择全部可同步表
              </Checkbox>
              <span
                className="text-xs tabular-nums text-muted-foreground"
                aria-live="polite"
              >
                已选择 {eligibleSelectedCount} / {eligibleNames.length} 张表
              </span>
            </div>
            <div className="flex items-center gap-3 whitespace-nowrap">
              <span>允许删除目标端结构</span>
              <Switch
                role="switch"
                aria-label="允许删除目标端结构"
                checked={includeDrops}
                disabled={disabled}
                onChange={(event) => {
                  const checked = event.target.checked;
                  onIncludeDropsChange(checked);
                  onSelectionChange(
                    normalizeSyncSelection(
                      selectedTableNames,
                      result.tables,
                      checked
                    )
                  );
                }}
              />
            </div>
          </div>

          {includeDrops ? (
            <Alert role="alert" variant="warning" title="已包含删除操作">
              同步计划可能包含删除表或字段操作，请务必在执行前检查 SQL。
            </Alert>
          ) : (
            <div className="px-3 text-xs text-muted-foreground">
              目标端独有表默认不参与同步
            </div>
          )}

          {pageTables.length > 0 ? (
            <ul
              aria-label="差异表"
              className="m-0 list-none rounded-md border border-solid border-border p-0"
            >
              {pageTables.map((table) => {
                const expanded = expandedNames.includes(table.name);
                return (
                  <TableDiffItem
                    key={table.name}
                    table={table}
                    selected={selectedNameSet.has(table.name)}
                    selectDisabled={
                      disabled ||
                      (!includeDrops && table.status === "target_only")
                    }
                    onSelectedChange={(selected) =>
                      onSelectionChange(
                        toggleSyncTable(
                          selectedTableNames,
                          table.name,
                          selected
                        )
                      )
                    }
                    expanded={expanded}
                    onToggleExpanded={() =>
                      setExpandedNames((names) =>
                        expanded
                          ? names.filter((name) => name !== table.name)
                          : [...names, table.name]
                      )
                    }
                  />
                );
              })}
            </ul>
          ) : (
            <div className="py-6 text-center text-xs text-muted-foreground">
              没有匹配的差异表
            </div>
          )}
          {filteredTables.length > COMPARE_PAGE_SIZE ? (
            <Pagination
              label="差异表分页"
              unit="张表"
              page={current}
              pageSize={COMPARE_PAGE_SIZE}
              total={filteredTables.length}
              onChange={(value) => {
                setPage(value);
                setExpandedNames([]);
              }}
            />
          ) : null}
        </>
      )}
    </div>
  );
}
