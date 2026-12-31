import { useState, useEffect, useRef } from "react";
import { CircleMinus, Pencil, Plus, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { cn } from "@/lib/utils";
import { IconButton } from "../common/IconButton";
import { OptionSelect } from "@/components/ui/option-select";
import { SearchableSelect } from "../common/SearchableSelect";
import { FilterValueEditor } from "./FilterValueEditor";
import {
  buildWhereClauseFromFilters,
  columnSupportsEmptyStringValue,
  WhereOperator,
  WhereFilterConfig,
  WHERE_OPERATORS,
  TWO_VALUE_OPERATORS,
  NO_VALUE_OPERATORS,
  ColumnTypesMap,
} from "../../utils/whereFilterUtils";
import type { DatabaseType } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";

interface WhereFilterBuilderProps {
  /** 可选列名 */
  columns: string[];
  /** 可选，列名到 MySQL column_type 的映射；用于字符串列将数字格式化为字符串 */
  columnTypes?: ColumnTypesMap;
  /** 当前数据库类型，用于生成对应方言的 WHERE 标识符与字符串字面量 */
  databaseType?: DatabaseType | string | null;
  /** 初始筛选行（用于切换表/标签页后恢复） */
  initialFilterRows?: WhereFilterConfig[];
  /** 应用筛选回调；第二个参数为当前有效筛选行，便于父组件持久化 */
  onFilter: (whereClause: string, filterRows?: WhereFilterConfig[]) => void;
  /** 清空筛选回调 */
  onClear?: () => void;
  /** 主按钮文案（默认：筛选）。用于在弹窗场景下显示“保存并应用”等。 */
  primaryButtonText?: string;
  /** 挂载后聚焦主按钮，供弹窗打开后直接用快捷键应用 */
  autoFocusPrimary?: boolean;
  /** 清空按钮文案（默认：清空） */
  clearButtonText?: string;
}

interface FilterRow extends WhereFilterConfig {
  id: string;
}

let rowIdCounter = 0;
function createEmptyRow(): FilterRow {
  return {
    id: `filter-${Date.now()}-${++rowIdCounter}`,
    group: "1",
    column: "",
    operator: "=",
    value: "",
    enabled: true,
  };
}

function configsToFilterRows(configs: WhereFilterConfig[]): FilterRow[] {
  return configs.map((c, i) => ({
    ...c,
    enabled: c.enabled !== false,
    group: (c.group ?? "1").trim() || "1",
    id: `filter-${Date.now()}-${i}-${rowIdCounter++}`,
  }));
}

/** 比较两个筛选配置是否内容一致（忽略引用） */
function filterConfigsEqual(
  a: WhereFilterConfig[] | undefined,
  b: WhereFilterConfig[] | undefined
): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  return a.every(
    (ax, i) =>
      ax.column === b[i].column &&
      ax.operator === b[i].operator &&
      ax.value === b[i].value &&
      (ax.value2 ?? "") === (b[i].value2 ?? "") &&
      (ax.enabled !== false) === (b[i].enabled !== false) &&
      (ax.group ?? "1") === (b[i].group ?? "1")
  );
}

export function WhereFilterBuilder({
  columns,
  columnTypes,
  databaseType,
  initialFilterRows,
  onFilter,
  onClear,
  primaryButtonText,
  autoFocusPrimary,
  clearButtonText,
}: WhereFilterBuilderProps) {
  const [rows, setRows] = useState<FilterRow[]>(() =>
    initialFilterRows?.length
      ? configsToFilterRows(initialFilterRows)
      : [createEmptyRow()]
  );
  const [editingRowId, setEditingRowId] = useState<string | null>(null);
  const prevInitialRef = useRef<WhereFilterConfig[] | undefined>(initialFilterRows);
  const selfTriggeredRef = useRef(false);
  const whereSqlDialect = normalizeDatabaseType(databaseType);

  // 表/标签页切换后 store 会晚一拍更新，initialFilterRows 会从上一张表变为当前表，需同步到内部 state
  // 但如果是自身 handleSearch/handleClear 触发的回流变更，跳过重建以保留焦点
  useEffect(() => {
    if (selfTriggeredRef.current) {
      selfTriggeredRef.current = false;
      prevInitialRef.current = initialFilterRows;
      return;
    }
    if (!filterConfigsEqual(prevInitialRef.current, initialFilterRows)) {
      prevInitialRef.current = initialFilterRows;
      setRows(
        initialFilterRows?.length
          ? configsToFilterRows(initialFilterRows)
          : [createEmptyRow()]
      );
    }
  }, [initialFilterRows]);

  const addRow = () => {
    setRows((prev) => [...prev, createEmptyRow()]);
  };

  const removeRow = (id: string) => {
    setRows((prev) => {
      const next = prev.filter((r) => r.id !== id);
      return next.length > 0 ? next : [createEmptyRow()];
    });
  };

  const updateRow = (id: string, updates: Partial<FilterRow>) => {
    setRows((prev) =>
      prev.map((r) => (r.id === id ? { ...r, ...updates } : r))
    );
  };

  const handleSearch = () => {
    const allValidRows: WhereFilterConfig[] = [];
    for (const row of rows) {
      if (!row.column || !row.operator) continue;
      const group = (row.group ?? "1").trim() || "1";
      const needsTwo = TWO_VALUE_OPERATORS.includes(row.operator as WhereOperator);
      const needsNone = NO_VALUE_OPERATORS.includes(row.operator as WhereOperator);
      const enabled = row.enabled !== false;
      if (needsNone) {
        allValidRows.push({
          column: row.column,
          operator: row.operator,
          value: "",
          enabled,
          group,
        });
      } else if (needsTwo) {
        if (row.value.trim() && row.value2?.trim()) {
          allValidRows.push({
            column: row.column,
            operator: row.operator,
            value: row.value,
            value2: row.value2,
            enabled,
            group,
          });
        }
      } else {
        const trimmed = row.value.trim();
        const allowEmptyForFilter =
          trimmed === "" &&
          (columnSupportsEmptyStringValue(row.column, columnTypes) ||
            row.operator === "LIKE");
        if (trimmed || allowEmptyForFilter) {
          allValidRows.push({
            column: row.column,
            operator: row.operator,
            value: row.value,
            enabled,
            group,
          });
        }
      }
    }
    const enabledRows = allValidRows.filter((r) => r.enabled !== false);
    const clause = buildWhereClauseFromFilters(
      enabledRows,
      columns,
      columnTypes,
      whereSqlDialect
    );
    selfTriggeredRef.current = true;
    onFilter(clause, allValidRows);
  };

  const handleClear = () => {
    setRows([createEmptyRow()]);
    selfTriggeredRef.current = true;
    onFilter("", []);
    onClear?.();
  };

  const hasAnyFilter =
    rows.some(
      (r) =>
        r.column ||
        r.value ||
        (r.value2 ?? "").trim()
    );

  // 切换表会重建全部行，此时旧行的值弹窗随之关闭。
  const editingRow = rows.find((row) => row.id === editingRowId);

  return (
    <>
      <div
        className="flex flex-col items-start gap-2"
        onKeyDown={(event) => {
          if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey))
            return;
          event.stopPropagation();
          event.preventDefault();
          if (
            event.nativeEvent.isComposing ||
            event.keyCode === 229 ||
            event.repeat
          ) {
            return;
          }
          handleSearch();
        }}
      >
        {rows.map((row) => (
          <FilterRowInput
            key={row.id}
            row={row}
            columns={columns}
            onUpdate={(updates) => updateRow(row.id, updates)}
            onEditValue={() => setEditingRowId(row.id)}
            onRemove={rows.length > 1 ? () => removeRow(row.id) : undefined}
          />
        ))}
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="compact-sm"
            className="border-dashed"
            onClick={addRow}
          >
            <Plus />
            添加条件
          </Button>
          <Button
            size="compact-sm"
            autoFocus={autoFocusPrimary}
            onClick={handleSearch}
          >
            <Search />
            {primaryButtonText ?? "筛选"}
          </Button>
          {hasAnyFilter && (
            <Button variant="outline" size="compact-sm" onClick={handleClear}>
              {clearButtonText ?? "清空"}
            </Button>
          )}
        </div>
      </div>
      {/* 放在行外：行被禁用时会变淡；也避免弹窗内的快捷键连带应用筛选。 */}
      {editingRow ? (
        <FilterValueEditor
          key={editingRow.id}
          filter={editingRow}
          onConfirm={(values) => {
            updateRow(editingRow.id, values);
            setEditingRowId(null);
          }}
          onClose={() => setEditingRowId(null)}
        />
      ) : null}
    </>
  );
}

const GROUP_OPTIONS = Array.from({ length: 6 }, (_, i) => ({
  value: String(i + 1),
  label: `组 ${i + 1}`,
}));

function FilterRowInput({
  row,
  columns,
  onUpdate,
  onEditValue,
  onRemove,
}: {
  row: FilterRow;
  columns: string[];
  onUpdate: (updates: Partial<FilterRow>) => void;
  onEditValue: () => void;
  onRemove?: () => void;
}) {
  const needsNoValue = NO_VALUE_OPERATORS.includes(row.operator);
  const enabled = row.enabled !== false;
  const preview = TWO_VALUE_OPERATORS.includes(row.operator)
    ? `${row.value || "起始值"} ~ ${row.value2 || "结束值"}`
    : row.value || "点击输入值";

  return (
    <div
      className={cn(
        "flex flex-wrap items-center gap-2",
        !enabled && "opacity-45"
      )}
    >
      <span title="不同组之间用 OR 连接；同组内用 AND 连接">
        <OptionSelect
          aria-label="条件组"
          className="h-7 w-[92px] px-2"
          value={(row.group ?? "1").trim() || "1"}
          onChange={(group) => onUpdate({ group })}
          options={GROUP_OPTIONS}
        />
      </span>
      <Checkbox
        checked={enabled}
        onChange={(e) => onUpdate({ enabled: e.target.checked })}
        aria-label="启用此条件"
        title={enabled ? "点击禁用此条件" : "点击启用此条件"}
      />
      <SearchableSelect
        aria-label="筛选列"
        placeholder="选择列"
        className="min-h-7 w-[160px] px-2"
        options={columns}
        values={row.column ? [row.column] : []}
        onSelect={(column) => onUpdate({ column })}
      />
      <OptionSelect
        aria-label="操作符"
        placeholder="操作符"
        className="h-7 w-[160px] px-2"
        value={row.operator}
        onChange={(operator) =>
          onUpdate({ operator: operator as WhereOperator })
        }
        options={WHERE_OPERATORS}
      />
      {!needsNoValue && (
        <Button
          variant="outline"
          size="compact-sm"
          className="w-[200px] justify-start font-normal"
          aria-label="编辑筛选值"
          title={preview}
          onClick={(event) => {
            // macOS 点击按钮不会聚焦；先聚焦，弹窗关闭后才能回到这里继续使用快捷键。
            event.currentTarget.focus();
            onEditValue();
          }}
        >
          <Pencil />
          <span className="truncate">{preview}</span>
        </Button>
      )}
      {onRemove && (
        <IconButton label="删除该条件" onClick={onRemove}>
          <CircleMinus />
        </IconButton>
      )}
    </div>
  );
}
