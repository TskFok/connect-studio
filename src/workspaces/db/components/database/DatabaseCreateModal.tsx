import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { toast } from "../../utils/toast";
import {
  charsetDefaults,
  DatabaseFormFields,
  validateDatabaseForm,
  type DatabaseFormValues,
} from "./DatabaseFormFields";

/** 新建数据库（schema）。由调用方按需挂载，关闭即丢弃填写内容。 */
export function DatabaseCreateModal({
  connId,
  onClose,
  onSuccess,
}: {
  connId: string;
  onClose: () => void;
  onSuccess: () => void;
}) {
  const createDatabase = useDatabaseStore((s) => s.createDatabase);
  const { databaseObjectNoun: noun, charsetAndCollation: showCharset } =
    getDatabaseCapabilities(
      useConnectionStore((s) => s.activeConnection?.config.database_type)
    );
  const [values, setValues] = useState<DatabaseFormValues>({
    name: "",
    ...charsetDefaults("utf8mb4"),
  });
  const [validating, setValidating] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const errors = validateDatabaseForm(values, noun, showCharset);

  const handleSubmit = async () => {
    setValidating(true);
    if (Object.values(errors).some(Boolean)) return;
    const name = values.name.trim();
    setSubmitting(true);
    try {
      // PostgreSQL 下后端忽略 charset/collation；保留传参以保持单一后端签名
      await createDatabase(
        connId,
        name,
        showCharset ? values.character_set : "",
        showCharset ? values.collation : ""
      );
      toast.success(`${noun} "${name}" 创建成功`);
      onSuccess();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <WorkspaceDialog
      open
      title={`新建${noun}`}
      panelClassName="max-w-md"
      dismissible={!submitting}
      onClose={onClose}
      onConfirm={() => void handleSubmit()}
      confirmDisabled={submitting}
      footer={
        <>
          <Button variant="outline" disabled={submitting} onClick={onClose}>
            取消
          </Button>
          <Button disabled={submitting} onClick={() => void handleSubmit()}>
            {submitting ? <Loader2 className="animate-spin" /> : null}
            创建
          </Button>
        </>
      }
    >
      <DatabaseFormFields
        noun={noun}
        showCharset={showCharset}
        namePlaceholder={showCharset ? "例如: myapp" : "例如: app"}
        values={values}
        errors={validating ? errors : {}}
        onChange={(patch) => setValues((current) => ({ ...current, ...patch }))}
      />
    </WorkspaceDialog>
  );
}
