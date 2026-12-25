import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { toast } from "../../utils/toast";
import { BusyOverlay } from "../common/BusyOverlay";
import {
  DatabaseFormFields,
  validateDatabaseForm,
  type DatabaseFormValues,
} from "./DatabaseFormFields";

/** 重命名数据库（schema）或修改字符集。由调用方按需挂载，关闭即丢弃修改。 */
export function DatabaseEditModal({
  database,
  connId,
  onClose,
  onSuccess,
}: {
  database: string;
  connId: string;
  onClose: () => void;
  onSuccess: () => void;
}) {
  const {
    databaseInfo,
    databaseInfoLoading,
    loadDatabaseInfo,
    editDatabase,
    renameDatabase,
  } = useDatabaseStore(
    useShallow((s) => ({
      databaseInfo: s.databaseInfo,
      databaseInfoLoading: s.databaseInfoLoading,
      loadDatabaseInfo: s.loadDatabaseInfo,
      editDatabase: s.editDatabase,
      renameDatabase: s.renameDatabase,
    }))
  );
  const { databaseObjectNoun: noun, charsetAndCollation: showCharset } =
    getDatabaseCapabilities(
      useConnectionStore((s) => s.activeConnection?.config.database_type)
    );
  const [edits, setEdits] = useState<Partial<DatabaseFormValues>>({});
  const [validating, setValidating] = useState(false);
  const [submitting, setSubmitting] = useState(false);

  // 仅在需要字符集字段时才拉取数据库信息；PG 下省略一次后端请求。
  useEffect(() => {
    if (showCharset) void loadDatabaseInfo(connId, database);
  }, [connId, database, loadDatabaseInfo, showCharset]);

  const values: DatabaseFormValues = {
    name: database,
    character_set: databaseInfo?.character_set ?? "",
    collation: databaseInfo?.collation ?? "",
    ...edits,
  };
  const errors = validateDatabaseForm(values, noun, showCharset);
  const loading = showCharset && databaseInfoLoading;

  const handleSubmit = async () => {
    setValidating(true);
    if (Object.values(errors).some(Boolean)) return;
    const name = values.name.trim();
    const charset = showCharset ? values.character_set : "";
    const collation = showCharset ? values.collation : "";
    setSubmitting(true);
    try {
      if (name !== database) {
        // PG 下后端走 ALTER SCHEMA，忽略 charset/collation
        await renameDatabase(connId, database, name, charset, collation);
        toast.success(`${noun}已重命名为 "${name}"`);
      } else if (showCharset) {
        await editDatabase(connId, database, charset, collation);
        toast.success(`${noun}字符集已更新`);
      }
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
      title={`编辑${noun} - ${database}`}
      panelClassName="max-w-md"
      dismissible={!submitting}
      onClose={onClose}
      onConfirm={() => void handleSubmit()}
      confirmDisabled={submitting || loading}
      footer={
        <>
          <Button variant="outline" disabled={submitting} onClick={onClose}>
            取消
          </Button>
          <Button
            disabled={submitting || loading}
            onClick={() => void handleSubmit()}
          >
            {submitting ? <Loader2 className="animate-spin" /> : null}
            保存
          </Button>
        </>
      }
    >
      <BusyOverlay busy={loading}>
        {showCharset ? (
          <Alert
            variant="warning"
            className="mb-4"
            title="重命名数据库会通过迁移所有表来实现，大型数据库可能需要较长时间；含有视图、触发器、存储过程、函数或事件的数据库不能重命名"
          />
        ) : null}
        <DatabaseFormFields
          noun={noun}
          showCharset={showCharset}
          namePlaceholder={`请输入${noun}名称`}
          values={values}
          errors={validating ? errors : {}}
          onChange={(patch) =>
            setEdits((current) => ({ ...current, ...patch }))
          }
        />
      </BusyOverlay>
    </WorkspaceDialog>
  );
}
