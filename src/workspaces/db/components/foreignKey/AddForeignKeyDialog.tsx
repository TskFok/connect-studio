import { useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import * as api from "../../services/tauriCommands";
import type { AddForeignKeyRequest } from "../../types";
import { previewAddForeignKeySql } from "../../utils/foreignKeySql";
import { bindTextField, type FormErrors } from "../../utils/formState";
import { toast } from "../../utils/toast";
import { OptionSelect } from "@/components/ui/option-select";
import { OrderedMultiSelect } from "../common/OrderedMultiSelect";
import { SqlBlock } from "../common/SqlBlock";

const ACTION_OPTIONS = [
  "RESTRICT",
  "CASCADE",
  "SET NULL",
  "NO ACTION",
  "SET DEFAULT",
];

const SQLSERVER_ACTION_OPTIONS = [
  "NO ACTION",
  "CASCADE",
  "SET NULL",
  "SET DEFAULT",
];

function parseColumns(text: string): string[] {
  return text
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
}

/** 添加外键：填写表单后展示完整 DDL，再次确认才执行。 */
export function AddForeignKeyDialog({
  connId,
  database,
  table,
  columnNames,
  isSqlServer,
  blockedHint,
  onClose,
  onAdded,
}: {
  connId: string;
  database: string;
  table: string;
  columnNames: string[];
  isSqlServer: boolean;
  /** 打开后才发现只读时的提示，提供后不允许继续。 */
  blockedHint: string | undefined;
  onClose: () => void;
  onAdded: () => void;
}) {
  const actions = isSqlServer ? SQLSERVER_ACTION_OPTIONS : ACTION_OPTIONS;
  const actionOptions = actions.map((value) => ({ value, label: value }));
  const [values, setValues] = useState({
    constraintName: "",
    columns: [] as string[],
    referencedTable: "",
    referencedColumns: "",
    onUpdate: actions[0]!,
    onDelete: actions[0]!,
  });
  const [validating, setValidating] = useState(false);
  const [pending, setPending] = useState<{
    request: AddForeignKeyRequest;
    sql: string;
  } | null>(null);
  const [executing, setExecuting] = useState(false);
  const update = (patch: Partial<typeof values>) =>
    setValues((current) => ({ ...current, ...patch }));

  const invalid: FormErrors<typeof values> = {
    constraintName: values.constraintName.trim() ? undefined : "请输入约束名",
    columns: values.columns.length ? undefined : "请选择至少一列",
    referencedTable: values.referencedTable.trim()
      ? undefined
      : isSqlServer
        ? "请输入表名或 schema.表"
        : "请输入表名或 库.表",
    referencedColumns: parseColumns(values.referencedColumns).length
      ? undefined
      : "请输入引用列",
  };
  const errors = validating ? invalid : {};

  const handleReview = () => {
    if (blockedHint) {
      toast.warning(blockedHint);
      return;
    }
    setValidating(true);
    if (Object.values(invalid).some(Boolean)) return;
    const request: AddForeignKeyRequest = {
      constraint_name: values.constraintName.trim(),
      columns: values.columns,
      referenced_table: values.referencedTable.trim(),
      referenced_columns: parseColumns(values.referencedColumns),
      on_update: values.onUpdate,
      on_delete: values.onDelete,
    };
    try {
      const sql = previewAddForeignKeySql(
        database,
        table,
        request,
        isSqlServer ? "sqlserver" : undefined
      );
      setPending({ request, sql });
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    }
  };

  const handleExecute = async (request: AddForeignKeyRequest) => {
    setExecuting(true);
    try {
      await api.addForeignKey(connId, database, table, request);
      onAdded();
    } catch (e) {
      toast.error(`执行失败: ${e}`);
    } finally {
      setExecuting(false);
    }
  };

  return (
    <>
      <WorkspaceDialog
        open
        title="添加外键（向导）"
        panelClassName="max-w-[560px]"
        onClose={onClose}
        footer={
          <>
            <Button variant="outline" onClick={onClose}>
              取消
            </Button>
            <Button onClick={handleReview}>生成并确认</Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          <Alert
            variant="warning"
            title="请先确认列类型、索引与数据一致；失败时数据库会返回具体错误。"
          />
          <FormField label="约束名" required error={errors.constraintName}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="如 fk_orders_user_id"
                {...bindTextField(values, "constraintName", update)}
              />
            )}
          </FormField>
          <FormField
            label="本表列（顺序与引用列对应）"
            required
            error={errors.columns}
          >
            {(control) => (
              <OrderedMultiSelect
                {...control}
                values={values.columns}
                onChange={(columns) => update({ columns })}
                options={columnNames}
                placeholder="选择列"
              />
            )}
          </FormField>
          <FormField label="被引用表" required error={errors.referencedTable}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder={
                  isSqlServer
                    ? "users 或 sales.users"
                    : "users 或 other_db.users"
                }
                {...bindTextField(values, "referencedTable", update)}
              />
            )}
          </FormField>
          <FormField
            label="引用列（逗号分隔，顺序与上面一致）"
            required
            error={errors.referencedColumns}
          >
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="id 或 a,b,c"
                {...bindTextField(values, "referencedColumns", update)}
              />
            )}
          </FormField>
          <div className="grid grid-cols-2 gap-4">
            <FormField label="ON UPDATE" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.onUpdate}
                  onChange={(onUpdate) => update({ onUpdate })}
                  options={actionOptions}
                />
              )}
            </FormField>
            <FormField label="ON DELETE" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.onDelete}
                  onChange={(onDelete) => update({ onDelete })}
                  options={actionOptions}
                />
              )}
            </FormField>
          </div>
        </div>
      </WorkspaceDialog>
      {pending ? (
        <ConfirmDialog
          open
          title="确认执行以下 DDL？"
          confirmLabel="执行"
          destructive
          busy={executing}
          onConfirm={() => void handleExecute(pending.request)}
          onCancel={() => setPending(null)}
        >
          <Alert
            variant="warning"
            title="外键会锁表并可能失败（类型不兼容、已有脏数据等）。请在低峰期操作并确保有备份。"
          />
          <SqlBlock sql={pending.sql} />
        </ConfirmDialog>
      ) : null}
    </>
  );
}
