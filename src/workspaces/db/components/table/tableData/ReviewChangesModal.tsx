import { useState } from "react";
import { Loader2, Trash2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { DataTable, type DataColumn } from "../../common/DataTable";
import { IconButton } from "../../common/IconButton";
import { SqlBlock } from "../../common/SqlBlock";
import { type PendingChange } from "../../../stores/tableDataStore";
import { readSafeInputValue } from "../../../../../utils/safeInput";
import {
  generateUpdateStatements,
  mysqlBinaryKeyColumns,
} from "../../../utils/sqlUtils";
import { isStringColumnType } from "../../../utils/whereFilterUtils";
import {
  normalizeValue,
  displayVal,
  visualizeInvisibleChars,
} from "../tableDataUtils";
import { TemporalInput } from "../TemporalInput";
import { isRealChange } from "./usePendingEdits";
import { getTemporalKind } from "../../../utils/temporalValue";
import type { DatabaseType } from "../../../types";

interface ReviewRow extends PendingChange {
  key: string;
}

/**
 * 新值输入框。每次输入都立即上报转换后的值，使 SQL 预览与提交内容保持最新；
 * 输入框在失焦前显示原文，否则 `1.` 会被转换结果覆盖成 `1`，无法继续输入小数。
 */
function NewValueInput({
  label,
  value,
  onChange,
}: {
  label: string;
  value: unknown;
  onChange: (text: string) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <Input
      size="compact"
      aria-label={label}
      className="h-7"
      value={draft ?? (value == null ? "" : String(value))}
      onChange={(event) => {
        const text = readSafeInputValue(event.target);
        setDraft(text);
        onChange(text);
      }}
      onBlur={() => setDraft(null)}
    />
  );
}

/** 提交修改前的确认弹窗：逐项查看/修改新值、移除单项，并预览即将执行的 SQL。 */
export function ReviewChangesModal({
  open,
  pendingChanges,
  pendingCount,
  submitLoading,
  showInvisibleChars,
  columnTypesByName,
  currentDatabaseType,
  database,
  table,
  onSubmit,
  onCancel,
  onUpdateValue,
  onFinishEdit,
  onRemove,
}: {
  open: boolean;
  pendingChanges: Map<string, PendingChange>;
  pendingCount: number;
  /** 提交期间锁定整个弹窗，使显示的内容与已发出的请求一致。 */
  submitLoading: boolean;
  showInvisibleChars: boolean;
  columnTypesByName: Record<string, string>;
  currentDatabaseType: DatabaseType;
  database: string;
  table: string;
  onSubmit: () => void | Promise<void>;
  onCancel: () => void;
  onUpdateValue: (key: string, newValue: unknown) => void;
  /** 焦点离开新值编辑区。 */
  onFinishEdit: () => void;
  onRemove: (key: string) => void;
}) {
  if (!open) return null;

  const locatedChanges = Array.from(pendingChanges.values()).filter(
    (change) =>
      isRealChange(change) && Object.keys(change.primaryKeys).length > 0
  );

  const columnTypeOf = (column: string): string | undefined =>
    columnTypesByName[column];

  const renderNewValue = ({ key, colName, oldValue, newValue }: ReviewRow) => {
    const columnType = columnTypesByName[colName] ?? "";
    const temporalKind = getTemporalKind(columnType, currentDatabaseType);
    return (
      <div
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget)) onFinishEdit();
        }}
      >
        {temporalKind ? (
          <TemporalInput
            kind={temporalKind}
            label={colName}
            className="h-7"
            value={newValue == null ? "" : String(newValue)}
            onChange={(next) =>
              onUpdateValue(
                key,
                next === ""
                  ? null
                  : normalizeValue(next, oldValue, { forceString: true })
              )
            }
          />
        ) : (
          <NewValueInput
            label={colName}
            value={newValue}
            onChange={(text) =>
              onUpdateValue(
                key,
                normalizeValue(text, oldValue, {
                  forceString: isStringColumnType(columnType),
                })
              )
            }
          />
        )}
      </div>
    );
  };

  const columns: DataColumn<ReviewRow>[] = [
    {
      key: "pk",
      title: "行标识",
      width: 130,
      ellipsis: true,
      render: ({ primaryKeys }) =>
        Object.entries(primaryKeys)
          .map(([k, v]) => `${k}=${v}`)
          .join(", "),
    },
    {
      key: "colName",
      title: "列名",
      width: 120,
      ellipsis: true,
      render: ({ colName }) => colName,
    },
    {
      key: "oldValue",
      title: "原始值",
      width: 160,
      render: ({ oldValue }) => (
        <div className="max-h-24 overflow-y-auto text-muted-foreground [overflow-wrap:anywhere]">
          {showInvisibleChars && typeof oldValue === "string"
            ? visualizeInvisibleChars(displayVal(oldValue))
            : displayVal(oldValue)}
        </div>
      ),
    },
    { key: "newValue", title: "新值", render: renderNewValue },
    {
      key: "action",
      title: "",
      width: 44,
      render: ({ key }) => (
        <IconButton label="移除此项修改" danger onClick={() => onRemove(key)}>
          <Trash2 />
        </IconButton>
      ),
    },
  ];

  return (
    <WorkspaceDialog
      title={`确认提交修改 (${pendingCount} 项)`}
      open
      panelClassName="max-w-[760px]"
      dismissible={!submitLoading}
      onClose={onCancel}
      footer={
        <>
          <Button variant="outline" disabled={submitLoading} onClick={onCancel}>
            取消
          </Button>
          <Button
            aria-busy={submitLoading}
            disabled={submitLoading}
            onClick={() => void onSubmit()}
          >
            {submitLoading ? <Loader2 className="animate-spin" /> : null}
            全部提交
          </Button>
        </>
      }
    >
      {pendingCount === 0 ? (
        <Alert title="没有待提交的修改" />
      ) : (
        <fieldset
          disabled={submitLoading}
          className="m-0 flex min-w-0 flex-col gap-4 border-0 p-0"
        >
          <DataTable
            label="待提交的修改"
            className="max-h-[400px] flex-none rounded-md border border-solid border-border"
            columns={columns}
            rows={Array.from(pendingChanges, ([key, change]) => ({
              key,
              ...change,
            }))}
            rowKey={(row) => row.key}
          />
          <div>
            <div className="mb-1 text-xs text-muted-foreground">
              即将执行的 SQL：
            </div>
            <SqlBlock
              className="max-h-[120px] overflow-auto"
              sql={generateUpdateStatements(
                database,
                table,
                locatedChanges,
                currentDatabaseType,
                mysqlBinaryKeyColumns(
                  Object.keys(locatedChanges[0]?.primaryKeys ?? {}),
                  columnTypeOf,
                  currentDatabaseType
                ),
                columnTypeOf
              )}
            />
          </div>
        </fieldset>
      )}
    </WorkspaceDialog>
  );
}
