import { useId, useState } from "react";
import { CircleMinus, Loader2, Plus } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useSqlPreview } from "../../hooks/useSqlPreview";
import { previewCreateTable } from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import type { CreateTableRequest, DatabaseType } from "../../types";
import {
  COLUMN_TYPE_OPTIONS,
  getColumnTypeChangeValues,
  type ColumnTypeOptions,
} from "../../utils/columnTypeUtils";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { formColumnToDef } from "../../utils/createTableFormUtils";
import { bindTextField, isObjectName } from "../../utils/formState";
import { IconButton } from "../common/IconButton";
import { OptionSelect } from "@/components/ui/option-select";
import { OrderedMultiSelect } from "../common/OrderedMultiSelect";
import { SqlPreviewModal } from "../common/SqlPreviewModal";

type ColumnValues = {
  /** 仅用作列表 key。 */
  key: number;
  name: string;
  data_type: string;
  length: string;
  scale: string;
  unsigned: boolean;
  nullable: boolean;
  is_primary: boolean;
  default_value: string;
  extra: string;
  comment: string;
};

/** 各数据库建表表单的差异；未提供的可选项对应的字段不显示。 */
interface TableDialect extends ColumnTypeOptions {
  /** 列的额外属性，如自增。 */
  extras?: string[];
  comments: boolean;
  primaryKey: boolean;
  engines?: string[];
  defaultType: string;
  idColumn: Partial<ColumnValues>;
}

const DIALECTS: Record<DatabaseType, TableDialect> = {
  mysql: {
    ...COLUMN_TYPE_OPTIONS.mysql,
    extras: ["auto_increment"],
    comments: true,
    primaryKey: true,
    engines: ["InnoDB", "MyISAM", "MEMORY", "CSV", "ARCHIVE"],
    defaultType: "varchar",
    idColumn: { data_type: "bigint", unsigned: true, extra: "auto_increment" },
  },
  postgres: {
    ...COLUMN_TYPE_OPTIONS.postgres,
    comments: true,
    primaryKey: true,
    defaultType: "varchar",
    // bigserial 隐含 NOT NULL 与自动序列，不需要额外属性。
    idColumn: { data_type: "bigserial" },
  },
  sqlite: {
    ...COLUMN_TYPE_OPTIONS.sqlite,
    comments: false,
    primaryKey: true,
    defaultType: "TEXT",
    idColumn: { data_type: "INTEGER" },
  },
  sqlserver: {
    ...COLUMN_TYPE_OPTIONS.sqlserver,
    extras: ["identity"],
    comments: true,
    primaryKey: true,
    defaultType: "nvarchar",
    idColumn: { data_type: "bigint", extra: "identity" },
  },
  clickhouse: {
    ...COLUMN_TYPE_OPTIONS.clickhouse,
    comments: false,
    primaryKey: false,
    engines: [
      "MergeTree",
      "ReplacingMergeTree",
      "SummingMergeTree",
      "AggregatingMergeTree",
      "CollapsingMergeTree",
    ],
    defaultType: "String",
    idColumn: { data_type: "UInt64" },
  },
};

let nextColumnKey = 0;

function newColumn(values: Partial<ColumnValues>): ColumnValues {
  return {
    name: "",
    data_type: "",
    length: "",
    scale: "",
    unsigned: false,
    nullable: true,
    is_primary: false,
    default_value: "",
    extra: "",
    comment: "",
    ...values,
    key: nextColumnKey++,
  };
}

export interface CreateTableModalProps {
  onCancel: () => void;
  onSuccess: () => void;
  connId: string;
  database: string;
  onCreateTable: (
    connId: string,
    database: string,
    request: CreateTableRequest
  ) => Promise<void>;
}

/** 新建表。由调用方按需挂载，关闭即丢弃填写内容。 */
export function CreateTableModal({
  onCancel,
  onSuccess,
  connId,
  database,
  onCreateTable,
}: CreateTableModalProps) {
  const engineListId = useId();
  const databaseType = normalizeDatabaseType(
    useConnectionStore((s) => s.activeConnection?.config.database_type)
  );
  const dialect = DIALECTS[databaseType];
  const isClickHouse = databaseType === "clickhouse";
  const defaultEngine = dialect.engines?.[0] ?? "";

  const [values, setValues] = useState(() => ({
    table_name: "",
    engine: defaultEngine,
    order_by: [] as string[],
    comment: "",
    columns: [
      newColumn({
        name: "id",
        nullable: false,
        is_primary: dialect.primaryKey,
        ...dialect.idColumn,
      }),
    ],
  }));
  const [validating, setValidating] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const preview = useSqlPreview();

  const update = (patch: Partial<typeof values>) =>
    setValues((current) => ({ ...current, ...patch }));
  const updateColumn = (key: number, patch: Partial<ColumnValues>) =>
    update({
      columns: values.columns.map((column) =>
        column.key === key ? { ...column, ...patch } : column
      ),
    });

  const tableName = values.table_name.trim();
  const tableNameError = !tableName
    ? "请输入表名"
    : isObjectName(tableName)
      ? undefined
      : "表名只能包含字母、数字和下划线";
  const isValid =
    !tableNameError && values.columns.every((column) => column.name.trim());

  const columnNames = [
    ...new Set(values.columns.map(({ name }) => name.trim()).filter(Boolean)),
  ];
  // 列改名或删除后，已选的排序列随之失效。
  const orderBy = values.order_by.filter((name) => columnNames.includes(name));

  const buildRequest = (): CreateTableRequest => ({
    table_name: tableName,
    columns: values.columns.map((column) =>
      formColumnToDef(column, dialect)
    ),
    primary_keys: values.columns
      .filter((column) => column.is_primary)
      .map((column) => column.name.trim()),
    engine: values.engine.trim() || defaultEngine,
    order_by: isClickHouse ? orderBy : undefined,
    comment: values.comment.trim(),
  });

  const handlePreview = () => {
    setValidating(true);
    if (!isValid) return;
    void preview.show(() =>
      previewCreateTable(connId, database, buildRequest())
    );
  };

  const handleSubmit = async () => {
    setValidating(true);
    if (!isValid) return;
    setSubmitting(true);
    setError(null);
    try {
      await onCreateTable(connId, database, buildRequest());
      onSuccess();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSubmitting(false);
    }
  };

  const renderColumn = (column: ColumnValues, index: number) => {
    const label = (field: string) => `第 ${index + 1} 列${field}`;
    const change = (patch: Partial<ColumnValues>) =>
      updateColumn(column.key, patch);
    const hasScale = dialect.scaleTypes.has(column.data_type);
    const hasLength = hasScale || dialect.lengthTypes.has(column.data_type);
    const nameMissing = validating && !column.name.trim();
    return (
      <div key={column.key} className="flex items-start gap-1.5">
        <div className="w-32 shrink-0">
          <Input
            size="compact"
            aria-label={label("名称")}
            aria-invalid={nameMissing || undefined}
            className={nameMissing ? "border-destructive" : undefined}
            placeholder="列名"
            {...bindTextField(column, "name", change)}
          />
          {nameMissing ? (
            <p role="alert" className="mb-0 mt-1 text-xs text-destructive">
              必填
            </p>
          ) : null}
        </div>
        <OptionSelect
          aria-label={label("类型")}
          className="w-36 shrink-0"
          value={column.data_type}
          onChange={(dataType) =>
            change(getColumnTypeChangeValues(dataType, databaseType, column))
          }
          options={dialect.dataTypes}
          placeholder="类型"
        />
        <Input
          size="compact"
          aria-label={label("长度")}
          className="w-[70px] shrink-0"
          placeholder={hasLength ? "长度" : "-"}
          disabled={!hasLength}
          {...bindTextField(column, "length", change)}
        />
        <Input
          size="compact"
          aria-label={label("小数位")}
          className="w-[70px] shrink-0"
          placeholder={hasScale ? "精度" : "-"}
          disabled={!hasScale}
          {...bindTextField(column, "scale", change)}
        />
        {dialect.unsignedTypes ? (
          <div className="flex h-[var(--cs-control-md)] w-16 shrink-0 items-center justify-center">
            <Checkbox
              aria-label={label(" UNSIGNED")}
              disabled={!dialect.unsignedTypes.has(column.data_type)}
              checked={column.unsigned}
              onChange={(event) => change({ unsigned: event.target.checked })}
            />
          </div>
        ) : null}
        <div className="flex h-[var(--cs-control-md)] w-[50px] shrink-0 items-center justify-center">
          <Switch
            aria-label={label("可空")}
            checked={column.nullable}
            onChange={(event) => change({ nullable: event.target.checked })}
          />
        </div>
        {dialect.primaryKey ? (
          <div className="flex h-[var(--cs-control-md)] w-[50px] shrink-0 items-center justify-center">
            <Switch
              aria-label={label("主键")}
              checked={column.is_primary}
              onChange={(event) =>
                change({ is_primary: event.target.checked })
              }
            />
          </div>
        ) : null}
        <Input
          size="compact"
          aria-label={label("默认值")}
          className="w-28 shrink-0"
          placeholder="默认值"
          {...bindTextField(column, "default_value", change)}
        />
        {dialect.extras ? (
          <OptionSelect
            aria-label={label("额外属性")}
            className="w-36 shrink-0"
            value={column.extra}
            onChange={(extra) => change({ extra })}
            options={dialect.extras.map((value) => ({ value, label: value }))}
            placeholder="(无)"
            clearLabel="(无)"
          />
        ) : null}
        {dialect.comments ? (
          <Input
            size="compact"
            aria-label={label("注释")}
            className="w-44 flex-1"
            placeholder="注释"
            {...bindTextField(column, "comment", change)}
          />
        ) : null}
        {values.columns.length > 1 ? (
          <IconButton
            label={`删除第 ${index + 1} 列`}
            danger
            className="h-[var(--cs-control-md)]"
            onClick={() =>
              update({
                columns: values.columns.filter(({ key }) => key !== column.key),
              })
            }
          >
            <CircleMinus />
          </IconButton>
        ) : null}
      </div>
    );
  };

  return (
    <>
      <WorkspaceDialog
        open
        title={`新建表 — ${database}`}
        panelClassName="max-w-[1120px]"
        dismissible={!submitting}
        onClose={onCancel}
        footer={
          <>
            <Button variant="outline" disabled={submitting} onClick={onCancel}>
              取消
            </Button>
            <Button
              variant="outline"
              disabled={submitting || preview.loading}
              onClick={handlePreview}
            >
              SQL 预览
            </Button>
            <Button
              disabled={submitting || preview.loading}
              onClick={() => void handleSubmit()}
            >
              {submitting ? <Loader2 className="animate-spin" /> : null}
              创建
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          {error ? (
            <Alert
              variant="destructive"
              title="创建失败"
              onClose={() => setError(null)}
            >
              {error}
            </Alert>
          ) : null}

          <div className="flex flex-wrap items-start gap-4">
            <FormField
              label="表名"
              required
              className="w-60"
              error={validating ? tableNameError : undefined}
            >
              {(control) => (
                <Input
                  {...control}
                  size="compact"
                  placeholder="例如: users"
                  {...bindTextField(values, "table_name", update)}
                />
              )}
            </FormField>
            {dialect.engines ? (
              <FormField
                label={isClickHouse ? "ClickHouse 引擎" : "存储引擎"}
                className={isClickHouse ? "w-56" : "w-40"}
              >
                {(control) =>
                  isClickHouse ? (
                    // 引擎可带参数，允许自由输入。
                    <>
                      <Input
                        {...control}
                        size="compact"
                        list={engineListId}
                        {...bindTextField(values, "engine", update)}
                      />
                      <datalist id={engineListId}>
                        {dialect.engines?.map((engine) => (
                          <option key={engine} value={engine} />
                        ))}
                      </datalist>
                    </>
                  ) : (
                    <OptionSelect
                      {...control}
                      value={values.engine}
                      onChange={(engine) => update({ engine })}
                      options={(dialect.engines ?? []).map((value) => ({
                        value,
                        label: value,
                      }))}
                    />
                  )
                }
              </FormField>
            ) : null}
            {isClickHouse ? (
              <FormField label="ORDER BY" className="w-64">
                {(control) => (
                  <OrderedMultiSelect
                    {...control}
                    values={orderBy}
                    onChange={(next) => update({ order_by: next })}
                    options={columnNames}
                    placeholder="默认 tuple()"
                  />
                )}
              </FormField>
            ) : null}
            {dialect.comments ? (
              <FormField label="表注释" className="w-72">
                {(control) => (
                  <Input
                    {...control}
                    size="compact"
                    placeholder="可选"
                    {...bindTextField(values, "comment", update)}
                  />
                )}
              </FormField>
            ) : null}
          </div>

          <section aria-label="列定义">
            <h3 className="mb-2 mt-0 text-[length:var(--cs-font-size-base)] font-semibold">
              列定义
            </h3>
            <div className="overflow-x-auto pb-1">
              <div className="flex min-w-max flex-col gap-1.5 p-0.5">
                <div
                  aria-hidden="true"
                  className="flex gap-1.5 text-[11px] text-muted-foreground"
                >
                  <span className="w-32">列名 *</span>
                  <span className="w-36">类型 *</span>
                  <span className="w-[70px]">长度</span>
                  <span className="w-[70px]">小数位</span>
                  {dialect.unsignedTypes ? (
                    <span className="w-16 text-center">UNSIGNED</span>
                  ) : null}
                  <span className="w-[50px] text-center">可空</span>
                  {dialect.primaryKey ? (
                    <span className="w-[50px] text-center">主键</span>
                  ) : null}
                  <span className="w-28">默认值</span>
                  {dialect.extras ? <span className="w-36">额外</span> : null}
                  {dialect.comments ? <span>注释</span> : null}
                </div>
                {values.columns.map(renderColumn)}
              </div>
            </div>
            <Button
              variant="outline"
              size="compact"
              className="mt-2 w-full border-dashed"
              onClick={() =>
                update({
                  columns: [
                    ...values.columns,
                    newColumn(
                      getColumnTypeChangeValues(
                        dialect.defaultType,
                        databaseType
                      )
                    ),
                  ],
                })
              }
            >
              <Plus />
              添加列
            </Button>
          </section>
        </div>
      </WorkspaceDialog>
      <SqlPreviewModal {...preview.modalProps} />
    </>
  );
}
