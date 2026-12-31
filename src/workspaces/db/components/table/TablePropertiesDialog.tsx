import { useState } from "react";
import { Code, Loader2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useSqlPreview } from "../../hooks/useSqlPreview";
import * as api from "../../services/tauriCommands";
import { useDatabaseStore } from "../../stores/databaseStore";
import { bindTextField, isObjectName } from "../../utils/formState";
import { toast } from "../../utils/toast";
import { OptionSelect } from "@/components/ui/option-select";
import { SqlPreviewModal } from "../common/SqlPreviewModal";

/** 常用 MySQL 引擎列表 */
const ENGINE_OPTIONS = [
  "InnoDB",
  "MyISAM",
  "MEMORY",
  "CSV",
  "ARCHIVE",
  "BLACKHOLE",
  "MERGE",
  "FEDERATED",
  "NDB",
].map((value) => ({ value, label: value }));

/** 重命名表或修改存储引擎。由调用方按需挂载，关闭即丢弃修改。 */
export function TablePropertiesDialog({
  connId,
  database,
  table,
  engine,
  showEngine,
  onClose,
}: {
  connId: string;
  database: string;
  table: string;
  engine: string | null;
  showEngine: boolean;
  onClose: () => void;
}) {
  const { renameTable, alterTableEngine } = useDatabaseStore(
    useShallow((s) => ({
      renameTable: s.renameTable,
      alterTableEngine: s.alterTableEngine,
    }))
  );
  const [values, setValues] = useState({
    tableName: table,
    engine: engine ?? "InnoDB",
  });
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const preview = useSqlPreview();
  const update = (patch: Partial<typeof values>) =>
    setValues((current) => ({ ...current, ...patch }));

  const newName = values.tableName.trim();
  const nameError = !newName
    ? "表名不能为空"
    : isObjectName(newName)
      ? undefined
      : "表名只能包含字母、数字和下划线，且不能以数字开头";
  const newEngine =
    showEngine && values.engine !== engine ? values.engine : null;

  const handlePreview = () => {
    setValidating(true);
    if (nameError) return;
    void preview.show(() =>
      api.previewTableProperties(connId, database, table, newName, newEngine)
    );
  };

  const handleSave = async () => {
    setValidating(true);
    if (nameError) return;
    setSaving(true);
    try {
      if (newName !== table) {
        await renameTable(connId, database, table, newName);
        toast.success(`表名已修改为 "${newName}"`);
      }
      if (newEngine) {
        await alterTableEngine(connId, database, newName, newEngine);
        toast.success(`引擎已修改为 "${newEngine}"`);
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
        title="编辑表属性"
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
          <FormField
            label="表名"
            required
            error={validating ? nameError : undefined}
          >
            {(control) => (
              <Input
                {...control}
                size="compact"
                placeholder="请输入新的表名"
                {...bindTextField(values, "tableName", update)}
              />
            )}
          </FormField>
          {showEngine ? (
            <FormField label="存储引擎" required>
              {(control) => (
                <OptionSelect
                  {...control}
                  value={values.engine}
                  onChange={(next) => update({ engine: next })}
                  options={ENGINE_OPTIONS}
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
