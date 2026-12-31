import { useState } from "react";
import Editor from "@monaco-editor/react";
import { Eye, Loader2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useSqlPreview } from "../../hooks/useSqlPreview";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useThemeStore } from "../../stores/themeStore";
import type { CreateTriggerRequest, TriggerInfo } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { bindTextField, isObjectName } from "../../utils/formState";
import { setupMonacoEditor } from "../../utils/monacoSetup";
import { OptionSelect } from "@/components/ui/option-select";
import { SqlPreviewModal } from "../common/SqlPreviewModal";

setupMonacoEditor();

interface TriggerEditorProps {
  onCancel: () => void;
  onSuccess: () => void;
  connId: string;
  database: string;
  table: string;
  /** 编辑模式时传入已有触发器信息, null 为新建模式 */
  editingTrigger: TriggerInfo | null;
}

/** 默认触发器语句体模板（MySQL） */
const DEFAULT_TRIGGER_BODY = `BEGIN
  -- 在此编写触发器逻辑
  -- 可以使用 NEW.column_name 引用新行的值 (INSERT/UPDATE)
  -- 可以使用 OLD.column_name 引用旧行的值 (UPDATE/DELETE)
  
END`;

/** 默认触发器语句体模板（PostgreSQL：必须调用已存在的触发器函数） */
const DEFAULT_PG_TRIGGER_BODY = "EXECUTE FUNCTION function_name()";

/** 默认触发器语句体模板（SQLite） */
const DEFAULT_SQLITE_TRIGGER_BODY = `BEGIN
  SELECT RAISE(IGNORE);
END`;

/** 默认触发器语句体模板（SQL Server） */
const DEFAULT_SQLSERVER_TRIGGER_BODY = `-- 在此编写触发器逻辑
-- 可通过 inserted / deleted 伪表读取变更行
INSERT INTO audit_log(action_name)
SELECT 'INSERT' FROM inserted;`;

/** 新建或编辑触发器的弹窗。按需挂载，每次打开都从初始值开始。 */
export function TriggerEditor({
  onCancel,
  onSuccess,
  connId,
  database,
  table,
  editingTrigger,
}: TriggerEditorProps) {
  const themeMode = useThemeStore((s) => s.mode);
  const databaseType = normalizeDatabaseType(
    useConnectionStore((s) => s.activeConnection?.config.database_type)
  );
  const isPostgres = databaseType === "postgres";
  const isSqlServer = databaseType === "sqlserver";
  const defaultBody = isPostgres
    ? DEFAULT_PG_TRIGGER_BODY
    : databaseType === "sqlite"
      ? DEFAULT_SQLITE_TRIGGER_BODY
      : isSqlServer
        ? DEFAULT_SQLSERVER_TRIGGER_BODY
        : DEFAULT_TRIGGER_BODY;

  const [values, setValues] = useState<CreateTriggerRequest>({
    name: editingTrigger?.name ?? "",
    timing: editingTrigger?.timing ?? (isSqlServer ? "AFTER" : "BEFORE"),
    event: editingTrigger?.event ?? "INSERT",
    body: editingTrigger?.statement ?? defaultBody,
  });
  const [validating, setValidating] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const preview = useSqlPreview();
  const update = (patch: Partial<CreateTriggerRequest>) =>
    setValues((current) => ({ ...current, ...patch }));

  const nameError = !values.name
    ? "请输入触发器名称"
    : values.name === editingTrigger?.name || isObjectName(values.name)
      ? undefined
      : "名称只能包含字母、数字和下划线，且以字母或下划线开头";

  const validate = () => {
    setValidating(true);
    if (nameError) return false;
    if (!values.body.trim()) {
      setError(
        isPostgres
          ? "触发器执行动作不能为空（PostgreSQL 需指定 EXECUTE FUNCTION ...）"
          : isSqlServer
            ? "触发器语句体不能为空（SQL Server 使用 inserted / deleted 伪表）"
            : "触发器语句体不能为空"
      );
      return false;
    }
    setError(null);
    return true;
  };

  const handlePreview = () => {
    if (!validate()) return;
    void preview.show(() =>
      api.previewTrigger(
        connId,
        database,
        table,
        values,
        editingTrigger?.name ?? null
      )
    );
  };

  const handleSubmit = async () => {
    if (!validate()) return;
    setSubmitting(true);
    try {
      if (editingTrigger) {
        await api.rebuildTrigger(
          connId,
          database,
          table,
          editingTrigger.name,
          values
        );
      } else {
        await api.createTrigger(connId, database, table, values);
      }
      onSuccess();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <>
      <WorkspaceDialog
        open
        title={
          editingTrigger ? `编辑触发器 "${editingTrigger.name}"` : "新建触发器"
        }
        panelClassName="max-w-[800px]"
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
              {editingTrigger ? "保存" : "创建"}
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          {error ? (
            <Alert
              variant="destructive"
              title={editingTrigger ? "保存失败" : "创建失败"}
              onClose={() => setError(null)}
            >
              {error}
            </Alert>
          ) : null}

          <FormField
            label="触发器名称"
            required
            error={validating ? nameError : undefined}
          >
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="例如: trg_before_insert_users"
                {...bindTextField(values, "name", update)}
              />
            )}
          </FormField>

          <div className="grid grid-cols-3 gap-4">
            <FormField label="触发时机" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.timing}
                  onChange={(timing) => update({ timing })}
                  disabled={isSqlServer}
                  options={[
                    { label: "BEFORE (执行前)", value: "BEFORE" },
                    { label: "AFTER (执行后)", value: "AFTER" },
                    ...(isPostgres
                      ? [{ label: "INSTEAD OF (视图)", value: "INSTEAD OF" }]
                      : []),
                  ]}
                />
              )}
            </FormField>

            <FormField label="触发事件" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.event}
                  onChange={(event) => update({ event })}
                  options={[
                    "INSERT",
                    "UPDATE",
                    "DELETE",
                    ...(isPostgres ? ["TRUNCATE"] : []),
                  ].map((event) => ({ label: event, value: event }))}
                />
              )}
            </FormField>

            <FormField label="目标表">
              {(control) => (
                <Input
                  {...control}
                  size="compact"
                  value={`${database}.${table}`}
                  disabled
                />
              )}
            </FormField>
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="text-xs font-medium text-muted-foreground">
              {isPostgres ? "执行动作" : "触发器语句体"}
              <span className="ml-0.5 text-destructive">*</span>
              <span className="ml-2 font-normal">
                {isPostgres
                  ? "(PostgreSQL 需调用已存在的触发器函数，如 EXECUTE FUNCTION fn())"
                  : isSqlServer
                    ? "(SQL Server 当前入口仅支持 AFTER，使用 inserted / deleted 伪表)"
                    : "(支持 SQL 语法高亮)"}
              </span>
            </div>
            <div className="overflow-hidden rounded-md border border-solid border-border">
              <Editor
                height="260px"
                language="sql"
                theme={themeMode === "dark" ? "vs-dark" : "light"}
                value={values.body}
                onChange={(body) => update({ body: body ?? "" })}
                options={{
                  fontSize: 13,
                  minimap: { enabled: false },
                  lineNumbers: "on",
                  scrollBeyondLastLine: false,
                  wordWrap: "on",
                  automaticLayout: true,
                  tabSize: 2,
                  suggestOnTriggerCharacters: true,
                  quickSuggestions: true,
                  contextmenu: false,
                }}
              />
            </div>
          </div>
        </div>
      </WorkspaceDialog>
      <SqlPreviewModal {...preview.modalProps} />
    </>
  );
}
