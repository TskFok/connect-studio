import { useId, useState } from "react";
import { CircleMinus, Eye, Loader2, Plus } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useSqlPreview } from "../../hooks/useSqlPreview";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import type { ColumnInfo, CreateIndexRequest, IndexInfo } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { bindTextField, isObjectName } from "../../utils/formState";
import {
  getIndexKind,
  getIndexMethod,
  indexColumnsToFormValues,
} from "../../utils/indexUtils";
import { IconButton } from "../common/IconButton";
import { OptionSelect } from "@/components/ui/option-select";
import { SqlPreviewModal } from "../common/SqlPreviewModal";

interface IndexEditorProps {
  onCancel: () => void;
  onSuccess: () => void;
  connId: string;
  database: string;
  table: string;
  tableColumns: ColumnInfo[];
  /** 编辑模式时传入已有索引信息, null 为新建模式 */
  editingIndex: IndexInfo | null;
}

interface IndexColumnValues {
  id: number;
  column_name: string;
  length: string;
  order: string;
}

const toOption = (value: string) => ({ label: value, value });

function indexTypeOptions(databaseType: string) {
  return [
    { label: "普通索引 (INDEX)", value: "INDEX" },
    { label: "唯一索引 (UNIQUE)", value: "UNIQUE" },
    ...(["postgres", "sqlite", "sqlserver"].includes(databaseType)
      ? []
      : [
          { label: "全文索引 (FULLTEXT)", value: "FULLTEXT" },
          { label: "空间索引 (SPATIAL)", value: "SPATIAL" },
        ]),
  ];
}

function indexMethodOptions(databaseType: string) {
  if (databaseType === "postgres") {
    return ["btree", "hash", "gin", "gist", "spgist", "brin"].map((value) => ({
      label: value.toUpperCase(),
      value,
    }));
  }
  return (databaseType === "sqlite" ? ["BTREE"] : ["BTREE", "HASH"]).map(
    toOption
  );
}

function initialColumns(index: IndexInfo | null): IndexColumnValues[] {
  if (!index) return [{ id: 0, column_name: "", length: "", order: "" }];
  return indexColumnsToFormValues(index).map((column, id) => ({
    id,
    column_name: column.column_name,
    length: column.length ? String(column.length) : "",
    order: column.order ?? "",
  }));
}

function columnError({
  column_name,
  length,
}: IndexColumnValues): string | undefined {
  if (!column_name) return "请选择列";
  return length && !/^[1-9]\d*$/.test(length)
    ? "前缀长度须为正整数"
    : undefined;
}

/** 新建或编辑索引的弹窗。按需挂载，每次打开都从初始值开始。 */
export function IndexEditor({
  onCancel,
  onSuccess,
  connId,
  database,
  table,
  tableColumns,
  editingIndex,
}: IndexEditorProps) {
  const columnsLabelId = useId();
  const databaseType = normalizeDatabaseType(
    useConnectionStore((s) => s.activeConnection?.config.database_type)
  );
  const isSqlServer = databaseType === "sqlserver";
  // SQLite 无法保存索引注释；列表中的 "partial" 只是部分索引的标记，不能当作注释提交。
  const supportsComment = databaseType !== "sqlite";

  const [values, setValues] = useState({
    name: editingIndex?.name ?? "",
    type: editingIndex ? getIndexKind(editingIndex) : "INDEX",
    method: editingIndex
      ? (getIndexMethod(editingIndex, databaseType) ?? "")
      : "",
    comment: editingIndex?.comment ?? "",
    columns: initialColumns(editingIndex),
  });
  const [validating, setValidating] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const preview = useSqlPreview();

  const update = (patch: Partial<typeof values>) =>
    setValues((current) => ({ ...current, ...patch }));
  const updateColumn = (id: number, patch: Partial<IndexColumnValues>) =>
    update({
      columns: values.columns.map((column) =>
        column.id === id ? { ...column, ...patch } : column
      ),
    });

  const nameError = !values.name
    ? "请输入索引名称"
    : isObjectName(values.name)
      ? undefined
      : "索引名称只能包含字母、数字和下划线";
  const isValid = !nameError && !values.columns.some(columnError);

  const request: CreateIndexRequest = {
    index_name: values.name,
    index_type: values.type,
    index_method: values.method || undefined,
    columns: values.columns.map((column) => ({
      column_name: column.column_name,
      length: column.length ? Number(column.length) : undefined,
      order: column.order || undefined,
    })),
    comment: (supportsComment && values.comment) || undefined,
  };

  const handlePreview = () => {
    setValidating(true);
    if (!isValid) return;
    setError(null);
    void preview.show(() =>
      api.previewIndex(
        connId,
        database,
        table,
        request,
        editingIndex?.name ?? null
      )
    );
  };

  const handleSubmit = async () => {
    setValidating(true);
    if (!isValid) return;
    setSubmitting(true);
    setError(null);
    try {
      if (editingIndex) {
        await api.rebuildIndex(
          connId,
          database,
          table,
          editingIndex.name,
          request
        );
      } else {
        await api.createIndex(connId, database, table, request);
      }
      onSuccess();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSubmitting(false);
    }
  };

  const columnOptions = tableColumns.map((column) => ({
    value: column.name,
    label: (
      <>
        {column.name}{" "}
        <span className="text-muted-foreground">{column.column_type}</span>
      </>
    ),
  }));

  return (
    <>
      <WorkspaceDialog
        open
        title={editingIndex ? `编辑索引 "${editingIndex.name}"` : "新建索引"}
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
              <Eye />
              SQL 预览
            </Button>
            <Button disabled={submitting} onClick={() => void handleSubmit()}>
              {submitting ? <Loader2 className="animate-spin" /> : null}
              {editingIndex ? "保存" : "创建"}
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          {error ? (
            <Alert
              variant="destructive"
              title={editingIndex ? "保存失败" : "创建失败"}
              onClose={() => setError(null)}
            >
              {error}
            </Alert>
          ) : null}

          <FormField
            label="索引名称"
            required
            error={validating ? nameError : undefined}
          >
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="例如: idx_user_email"
                {...bindTextField(values, "name", update)}
              />
            )}
          </FormField>

          <div className="grid grid-cols-2 gap-4">
            <FormField label="索引类型" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.type}
                  onChange={(type) => update({ type })}
                  options={indexTypeOptions(databaseType)}
                />
              )}
            </FormField>
            {isSqlServer ? null : (
              <FormField label="索引方法">
                {(control) => (
                  <OptionSelect
                    {...control}
                    value={values.method}
                    onChange={(method) => update({ method })}
                    placeholder="默认"
                    clearLabel="默认"
                    options={indexMethodOptions(databaseType)}
                  />
                )}
              </FormField>
            )}
          </div>

          <div
            role="group"
            aria-labelledby={columnsLabelId}
            className="flex flex-col gap-2"
          >
            <div
              id={columnsLabelId}
              className="text-xs font-medium text-muted-foreground"
            >
              索引列<span className="ml-0.5 text-destructive">*</span>
            </div>
            {values.columns.map((column, index) => {
              const error = validating ? columnError(column) : undefined;
              return (
                <div key={column.id} className="flex items-start gap-2">
                  <div className="min-w-0 flex-1">
                    <OptionSelect
                      aria-label={`第 ${index + 1} 列`}
                      aria-invalid={error ? true : undefined}
                      className={error ? "border-destructive" : undefined}
                      value={column.column_name}
                      onChange={(column_name) =>
                        updateColumn(column.id, { column_name })
                      }
                      placeholder="选择列"
                      options={columnOptions}
                    />
                    {error ? (
                      <p
                        role="alert"
                        className="m-0 mt-1 text-xs text-destructive"
                      >
                        {error}
                      </p>
                    ) : null}
                  </div>
                  {isSqlServer ? null : (
                    <Input
                      type="number"
                      min={1}
                      size="compact"
                      className="w-28"
                      aria-label={`第 ${index + 1} 列前缀长度`}
                      placeholder="前缀长度"
                      value={column.length}
                      onChange={(event) =>
                        updateColumn(column.id, { length: event.target.value })
                      }
                    />
                  )}
                  <OptionSelect
                    aria-label={`第 ${index + 1} 列排序`}
                    className="w-28"
                    value={column.order}
                    onChange={(order) => updateColumn(column.id, { order })}
                    placeholder="排序"
                    clearLabel="默认"
                    options={["ASC", "DESC"].map(toOption)}
                  />
                  {values.columns.length > 1 ? (
                    <IconButton
                      label={`移除第 ${index + 1} 列`}
                      danger
                      className="mt-1"
                      onClick={() =>
                        update({
                          columns: values.columns.filter(
                            (item) => item.id !== column.id
                          ),
                        })
                      }
                    >
                      <CircleMinus />
                    </IconButton>
                  ) : null}
                </div>
              );
            })}
            <Button
              variant="outline"
              size="compact-sm"
              className="border-dashed"
              onClick={() =>
                update({
                  columns: [
                    ...values.columns,
                    {
                      id: Math.max(...values.columns.map((c) => c.id)) + 1,
                      column_name: "",
                      length: "",
                      order: "",
                    },
                  ],
                })
              }
            >
              <Plus />
              添加列
            </Button>
          </div>

          {supportsComment ? (
            <FormField label="注释">
              {(control) => (
                <Textarea
                  {...control}
                  rows={2}
                  className="min-h-0 text-xs"
                  placeholder="索引注释 (可选)"
                  {...bindTextField(values, "comment", update)}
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
