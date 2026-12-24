import { useCallback, useEffect, useState } from "react";
import { Eye, Pencil, Trash2, Zap } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { TriggerInfo } from "../../types";
import { toast } from "../../utils/toast";
import { DataTable, type DataColumn } from "../common/DataTable";
import { DefinitionDialog } from "../common/DefinitionDialog";
import { IconButton } from "../common/IconButton";
import { ObjectListToolbar } from "../common/ObjectListToolbar";
import { TriggerEditor } from "./TriggerEditor";

type DialogState =
  /** trigger 为 null 表示新建。 */
  | { kind: "edit"; trigger: TriggerInfo | null }
  | { kind: "delete"; name: string }
  | { kind: "definition"; name: string; sql: string | null };

export function TriggerList() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const { selectedDatabase, selectedTable } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
    }))
  );
  const connId = activeConnection?.connId ?? "";
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    database,
    activeConnection?.config.database_type
  );

  const [triggers, setTriggers] = useState<TriggerInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState | null>(null);
  const closeDialog = () => setDialog(null);

  const loadTriggers = useCallback(async () => {
    if (!connId || !database || !table) return;
    try {
      setLoading(true);
      setError(null);
      setTriggers(await api.listTriggers(connId, database, table));
    } catch (e) {
      const msg = String(e);
      console.error("加载触发器列表失败:", msg);
      setError(msg);
    } finally {
      setLoading(false);
    }
  }, [connId, database, table]);

  useEffect(() => {
    void loadTriggers();
  }, [loadTriggers]);

  // 命令面板可在弹窗打开时切换表，避免弹窗里的操作落到另一张表上。
  useEffect(() => setDialog(null), [connId, database, table]);

  const showDefinition = async (name: string) => {
    setDialog({ kind: "definition", name, sql: null });
    let sql: string;
    try {
      sql = await api.getTriggerDefinition(connId, database, name, table);
    } catch (e) {
      sql = `获取定义失败: ${e}`;
    }
    // 弹窗可能已关闭或改看其他触发器。
    setDialog((current) =>
      current?.kind === "definition" && current.name === name
        ? { ...current, sql }
        : current
    );
  };

  const handleDelete = async (name: string) => {
    closeDialog();
    const blocked = blockedHint("删除触发器");
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      await api.dropTrigger(connId, database, name, table);
      toast.success(`触发器 "${name}" 已删除`);
      void loadTriggers();
    } catch (e) {
      toast.error(`删除失败: ${e}`);
    }
  };

  const columns: DataColumn<TriggerInfo>[] = [
    {
      key: "name",
      title: "触发器名称",
      width: 180,
      render: ({ name }) => (
        <span className="flex min-w-0 items-center gap-1.5 font-semibold">
          <Zap className="h-3 w-3 shrink-0 text-warning" aria-hidden="true" />
          <span className="break-all">{name}</span>
        </span>
      ),
    },
    {
      key: "timing",
      title: "时机",
      width: 80,
      align: "center",
      render: ({ timing }) => <Badge variant="secondary">{timing}</Badge>,
    },
    {
      key: "event",
      title: "事件",
      width: 80,
      align: "center",
      render: ({ event }) => <Badge variant="accent">{event}</Badge>,
    },
    {
      key: "statement",
      title: "语句",
      ellipsis: true,
      render: ({ statement }) => (
        <code className="font-mono" title={statement}>
          {statement}
        </code>
      ),
    },
    {
      key: "definer",
      title: "定义者",
      width: 130,
      ellipsis: true,
      render: ({ definer }) => definer,
    },
    {
      key: "created",
      title: "创建时间",
      width: 160,
      ellipsis: true,
      render: ({ created }) => created ?? "-",
    },
    {
      key: "action",
      title: "操作",
      width: 112,
      align: "center",
      render: (trigger) => (
        <span className="inline-flex gap-1">
          <IconButton
            label={`编辑触发器 ${trigger.name}`}
            hint={
              blockedHint("编辑触发器") ??
              trigger.edit_blocked_reason ??
              "编辑触发器"
            }
            disabled={writeBlocked || trigger.edit_blocked_reason !== null}
            onClick={() => setDialog({ kind: "edit", trigger })}
          >
            <Pencil />
          </IconButton>
          <IconButton
            label={`查看触发器 ${trigger.name} 的定义`}
            hint="查看完整定义"
            onClick={() => void showDefinition(trigger.name)}
          >
            <Eye />
          </IconButton>
          <IconButton
            label={`删除触发器 ${trigger.name}`}
            hint={blockedHint("删除触发器") ?? "删除触发器"}
            danger
            disabled={writeBlocked}
            onClick={() => setDialog({ kind: "delete", name: trigger.name })}
          >
            <Trash2 />
          </IconButton>
        </span>
      ),
    },
  ];

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ObjectListToolbar
        noun="触发器"
        loading={loading}
        createHint={blockedHint("新建触发器")}
        createDisabled={writeBlocked}
        summary={`共 ${triggers.length} 个触发器`}
        onRefresh={() => void loadTriggers()}
        onCreate={() => setDialog({ kind: "edit", trigger: null })}
      />

      {error ? (
        <Alert
          variant="destructive"
          title="加载触发器列表失败"
          className="mb-3"
          onClose={() => setError(null)}
        >
          {error}
        </Alert>
      ) : null}

      <DataTable
        label="触发器列表"
        className="overflow-hidden rounded-md border border-solid border-border"
        columns={columns}
        rows={triggers}
        rowKey={(trigger) => trigger.name}
        loading={loading}
        emptyText="该表没有触发器"
      />

      {dialog?.kind === "edit" ? (
        <TriggerEditor
          onCancel={closeDialog}
          onSuccess={() => {
            closeDialog();
            toast.success(
              dialog.trigger
                ? `触发器 "${dialog.trigger.name}" 修改成功`
                : "触发器创建成功"
            );
            void loadTriggers();
          }}
          connId={connId}
          database={database}
          table={table}
          editingTrigger={dialog.trigger}
        />
      ) : null}
      {dialog?.kind === "definition" ? (
        <DefinitionDialog
          title={`触发器定义 - ${dialog.name}`}
          sql={dialog.sql}
          onClose={closeDialog}
        />
      ) : null}
      {dialog?.kind === "delete" ? (
        <ConfirmDialog
          open
          title={`确定删除触发器 "${dialog.name}"?`}
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDelete(dialog.name)}
          onCancel={closeDialog}
        >
          删除后无法恢复，确认继续?
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
