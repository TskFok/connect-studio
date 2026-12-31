import { useState } from "react";
import { Code, Loader2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useSqlPreview } from "../../hooks/useSqlPreview";
import * as api from "../../services/tauriCommands";
import { useDatabaseStore } from "../../stores/databaseStore";
import type {
  AddColumnRequest,
  AlterColumnRequest,
  ColumnInfo,
  DatabaseType,
} from "../../types";
import {
  buildColumnTypeWithConfig,
  COLUMN_TYPE_OPTIONS,
  getColumnTypeChangeValues,
  parseColumnType,
  splitArrayDimensions,
} from "../../utils/columnTypeUtils";
import { bindTextField } from "../../utils/formState";
import { toast } from "../../utils/toast";
import { OptionSelect } from "@/components/ui/option-select";
import { SqlPreviewModal } from "../common/SqlPreviewModal";

/** 可选的额外属性。PostgreSQL 的 identity/generated 通过类型或 SQL 显式管理，只能清除。 */
const EXTRA_OPTIONS: Partial<Record<DatabaseType, string[]>> = {
  mysql: ["auto_increment", "ON UPDATE CURRENT_TIMESTAMP"],
  sqlserver: ["identity"],
};

const DEFAULT_TYPES: Partial<Record<DatabaseType, string>> = {
  sqlite: "TEXT",
  sqlserver: "nvarchar",
};

const NO_TYPES: ReadonlySet<string> = new Set();

/** MySQL 返回的默认值不带引号，空字符串写作 '' 才能与“无默认值”区分。 */
const MYSQL_EMPTY_STRING = "''";

function toDefaultInput(value: string | null, databaseType: DatabaseType) {
  if (value === "" && databaseType === "mysql") return MYSQL_EMPTY_STRING;
  return value ?? "";
}

function parseDefaultInput(input: string, databaseType: DatabaseType) {
  const value = input.trim();
  if (value === MYSQL_EMPTY_STRING && databaseType === "mysql") return "";
  return value || null;
}

function defaultValueHint(databaseType: DatabaseType) {
  if (databaseType === "sqlserver") {
    return "留空表示无默认值；表达式请用括号包住，如 (dateadd(day,1,getdate()))。";
  }
  if (databaseType === "postgres") {
    return "留空表示无默认值；函数调用、加括号的表达式和带单引号的字面量按 SQL 执行，如 gen_random_uuid()，其他内容视为文本。";
  }
  return databaseType === "mysql"
    ? "留空表示无默认值；空字符串请填 ''；NULL、CURRENT_TIMESTAMP、函数调用、加括号的表达式和带单引号的字面量按 SQL 执行，如 (uuid())，其他内容视为文本。"
    : "留空表示无默认值；可填 NULL、CURRENT_TIMESTAMP 等。";
}

function initialValues(column: ColumnInfo | null, databaseType: DatabaseType) {
  const parsed = column ? parseColumnType(column.column_type) : null;
  return {
    name: column?.name ?? "",
    ...(parsed
      ? {
          data_type: parsed.dataType,
          length: parsed.length,
          scale: parsed.scale,
          unsigned: parsed.unsigned,
          extra: column?.extra ?? "",
        }
      : getColumnTypeChangeValues(
          DEFAULT_TYPES[databaseType] ?? "varchar",
          databaseType
        )),
    zerofill: parsed?.zerofill ?? false,
    nullable: column?.nullable ?? true,
    is_primary: column?.key === "PRI",
    default_value: toDefaultInput(column?.default_value ?? null, databaseType),
    comment: column?.comment ?? "",
    after_column: "",
  };
}

function buildFormColumnType(
  values: ReturnType<typeof initialValues>,
  databaseType: DatabaseType
) {
  const { scaleTypes, unsignedTypes = NO_TYPES } =
    COLUMN_TYPE_OPTIONS[databaseType];
  const columnType = buildColumnTypeWithConfig(
    values.data_type,
    values.length,
    values.scale,
    values.unsigned,
    { scaleTypes, unsignedTypes }
  );
  return values.zerofill && values.unsigned
    ? `${columnType} zerofill`
    : columnType;
}

/** 新增或编辑列。由调用方按需挂载，关闭即丢弃修改。 */
export function ColumnEditorDialog({
  connId,
  database,
  table,
  databaseType,
  column,
  positionColumns,
  onClose,
}: {
  connId: string;
  database: string;
  table: string;
  databaseType: DatabaseType;
  /** 为 null 时新增列。 */
  column: ColumnInfo | null;
  /** 新增时可选的“在哪个列之后”；数据库不支持指定位置时不提供。 */
  positionColumns: string[] | undefined;
  onClose: () => void;
}) {
  const { alterColumn, addColumn } = useDatabaseStore(
    useShallow((s) => ({ alterColumn: s.alterColumn, addColumn: s.addColumn }))
  );
  const [values, setValues] = useState(() =>
    initialValues(column, databaseType)
  );
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const preview = useSqlPreview();
  const update = (patch: Partial<typeof values>) =>
    setValues((current) => ({ ...current, ...patch }));

  const {
    dataTypes,
    lengthTypes,
    scaleTypes,
    unsignedTypes = NO_TYPES,
  } = COLUMN_TYPE_OPTIONS[databaseType];
  const isSqlite = databaseType === "sqlite";
  const isSqlServer = databaseType === "sqlserver";
  // 数组的长度和精度属于元素类型。
  const [elementType] = splitArrayDimensions(values.data_type);
  const hasScale = scaleTypes.has(elementType);
  const hasLength = hasScale || lengthTypes.has(elementType);
  const hasUnsigned = unsignedTypes.has(values.data_type);

  const name = values.name.trim();
  const errors = validating
    ? {
        name: name ? undefined : "列名不能为空",
        data_type: values.data_type ? undefined : "请选择数据类型",
      }
    : {};
  const isValid = Boolean(name && values.data_type);

  // 表单会规整类型写法、去掉首尾空白，未改动的字段直接沿用原值。
  const initial = initialValues(column, databaseType);
  const columnType = buildFormColumnType(values, databaseType);
  const typeUnchanged =
    columnType === buildFormColumnType(initial, databaseType);
  // 预览和保存共用同一份请求，确保生成的列定义一致。
  const definition = {
    column_type: column && typeUnchanged ? column.column_type : columnType,
    nullable: values.nullable,
    default_value:
      column && values.default_value === initial.default_value
        ? column.default_value
        : parseDefaultInput(values.default_value, databaseType),
    extra: values.extra,
    comment:
      column && values.comment === initial.comment
        ? column.comment
        : values.comment.trim(),
  };
  const alterRequest: AlterColumnRequest | null = column && {
    old_name: column.name,
    new_name: name,
    ...definition,
    is_primary: isSqlServer ? undefined : values.is_primary,
  };
  const addRequest: AddColumnRequest = {
    name,
    ...definition,
    after_column: values.after_column || null,
  };

  const handlePreview = () => {
    setValidating(true);
    if (!isValid) return;
    void preview.show(() =>
      alterRequest
        ? api.previewAlterColumn(connId, database, table, alterRequest)
        : api.previewAddColumn(connId, database, table, addRequest)
    );
  };

  const handleSave = async () => {
    setValidating(true);
    if (!isValid) return;
    setSaving(true);
    try {
      if (alterRequest) {
        await alterColumn(connId, database, table, alterRequest);
        toast.success(`列 "${alterRequest.old_name}" 修改成功`);
      } else {
        await addColumn(connId, database, table, addRequest);
        toast.success(`列 "${name}" 新增成功`);
      }
      onClose();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <WorkspaceDialog
        open
        title={column ? `编辑列 "${column.name}"` : "新增列"}
        panelClassName="max-w-[520px]"
        dismissible={!saving}
        onClose={onClose}
        footer={
          <>
            <Button variant="outline" disabled={saving} onClick={onClose}>
              取消
            </Button>
            <Button
              variant="outline"
              disabled={saving || preview.loading}
              onClick={handlePreview}
            >
              <Code />
              SQL 预览
            </Button>
            <Button disabled={saving} onClick={() => void handleSave()}>
              {saving ? <Loader2 className="animate-spin" /> : null}
              保存
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          <FormField label="列名" required error={errors.name}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="请输入列名"
                {...bindTextField(values, "name", update)}
              />
            )}
          </FormField>
          <FormField label="数据类型" required error={errors.data_type}>
            {(control) => (
              <OptionSelect
                {...control}
                value={values.data_type}
                onChange={(dataType) =>
                  update({
                    ...getColumnTypeChangeValues(
                      dataType,
                      databaseType,
                      values
                    ),
                    zerofill: false,
                  })
                }
                options={dataTypes}
                placeholder="选择数据类型"
              />
            )}
          </FormField>
          {hasLength || hasUnsigned ? (
            <div className="flex gap-4">
              {hasLength ? (
                <FormField
                  label={hasScale ? "总位数 (M)" : "长度"}
                  className="flex-1"
                >
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      placeholder={hasScale ? "如 10" : "如 255"}
                      {...bindTextField(values, "length", update)}
                    />
                  )}
                </FormField>
              ) : null}
              {hasScale ? (
                <FormField label="小数位数 (D)" className="flex-1">
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      placeholder="如 2"
                      {...bindTextField(values, "scale", update)}
                    />
                  )}
                </FormField>
              ) : null}
              {hasUnsigned ? (
                <FormField label="UNSIGNED">
                  {(control) => (
                    <Switch
                      {...control}
                      checked={values.unsigned}
                      onChange={(event) =>
                        update({ unsigned: event.target.checked })
                      }
                    />
                  )}
                </FormField>
              ) : null}
            </div>
          ) : null}
          <div className="flex gap-8">
            <FormField label="允许 NULL">
              {(control) => (
                <Switch
                  {...control}
                  checked={values.nullable}
                  onChange={(event) =>
                    update({ nullable: event.target.checked })
                  }
                />
              )}
            </FormField>
            {column && !isSqlite && !isSqlServer ? (
              <FormField label="主键">
                {(control) => (
                  <Switch
                    {...control}
                    checked={values.is_primary}
                    onChange={(event) =>
                      update({ is_primary: event.target.checked })
                    }
                  />
                )}
              </FormField>
            ) : null}
          </div>
          <FormField label="默认值" hint={defaultValueHint(databaseType)}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                {...bindTextField(values, "default_value", update)}
              />
            )}
          </FormField>
          {isSqlite ? null : (
            <>
              <FormField label="额外属性">
                {(control) => (
                  <OptionSelect
                    {...control}
                    value={values.extra}
                    onChange={(extra) => update({ extra })}
                    options={(EXTRA_OPTIONS[databaseType] ?? []).map(
                      (value) => ({ value, label: value })
                    )}
                    placeholder="(无)"
                    clearLabel="(无)"
                  />
                )}
              </FormField>
              <FormField label="注释">
                {(control) => (
                  <Input
                    {...control}
                    size="compact"
                    placeholder="列注释 (可选)"
                    {...bindTextField(values, "comment", update)}
                  />
                )}
              </FormField>
            </>
          )}
          {!column && positionColumns ? (
            <FormField label="位置 (在哪个列之后)">
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.after_column}
                  onChange={(after_column) => update({ after_column })}
                  options={positionColumns.map((value) => ({
                    value,
                    label: value,
                  }))}
                  placeholder="默认添加到末尾"
                  clearLabel="默认添加到末尾"
                />
              )}
            </FormField>
          ) : null}
        </div>
      </WorkspaceDialog>
      <SqlPreviewModal {...preview.modalProps} />
    </>
  );
}
