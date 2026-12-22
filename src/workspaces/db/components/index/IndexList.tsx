import { useCallback, useEffect, useState } from "react";
import { KeyRound, Pencil, Trash2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { IndexInfo } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { toast } from "../../utils/toast";
import { DataTable, type DataColumn } from "../common/DataTable";
import { IconButton } from "../common/IconButton";
import { ObjectListToolbar } from "../common/ObjectListToolbar";
import { IndexEditor } from "./IndexEditor";

type DialogState =
  /** index 为 null 表示新建。 */
  | { kind: "edit"; index: IndexInfo | null }
  | { kind: "delete"; index: IndexInfo };

export function IndexList() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const { selectedDatabase, selectedTable, tableStructure } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      tableStructure: s.tableStructure,
    }))
  );
  const connId = activeConnection?.connId ?? "";
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";
  const databaseType = activeConnection?.config.database_type;
  const isSqlite = normalizeDatabaseType(databaseType) === "sqlite";
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    database,
    databaseType
  );

  const [indexes, setIndexes] = useState<IndexInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState | null>(null);
  const closeDialog = () => setDialog(null);

  const loadIndexes = useCallback(async () => {
    if (!connId || !database || !table) return;
    try {
      setLoading(true);
      setError(null);
      setIndexes(await api.listIndexes(connId, database, table));
    } catch (e) {
      const msg = String(e);
      console.error("加载索引列表失败:", msg);
      setError(msg);
    } finally {
      setLoading(false);
    }
  }, [connId, database, table]);

  // 切换表，或在“结构”页修改主键等导致表结构变化时重新加载
  useEffect(() => {
    void loadIndexes();
  }, [tableStructure, loadIndexes]);

  // 命令面板可在弹窗打开时切换表，避免弹窗里的操作落到另一张表上。
  useEffect(() => setDialog(null), [connId, database, table]);

  const handleDelete = async ({ name }: IndexInfo) => {
    closeDialog();
    const blocked = blockedHint("删除索引");
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      await api.deleteIndex(connId, database, table, name);
      toast.success(`索引 "${name}" 已删除`);
      void loadIndexes();
    } catch (e) {
      toast.error(`删除失败: ${e}`);
    }
  };

  const columns: DataColumn<IndexInfo>[] = [
    {
      key: "name",
      title: "索引名称",
      width: 200,
      render: ({ name, is_primary }) => (
        <span className="flex min-w-0 items-center gap-1.5 font-semibold">
          {is_primary ? (
            <KeyRound
              className="h-3 w-3 shrink-0 text-warning"
              aria-hidden="true"
            />
          ) : null}
          <span className="break-all">{name}</span>
          {is_primary ? (
            <Badge variant="warning" className="shrink-0">
              主键
            </Badge>
          ) : null}
        </span>
      ),
    },
    {
      key: "index_type",
      title: "类型",
      width: 120,
      render: ({ index_type }) => (
        <code className="font-mono">{index_type}</code>
      ),
    },
    {
      key: "unique",
      title: "唯一",
      width: 80,
      align: "center",
      render: ({ unique }) => (
        <Badge variant={unique ? "accent" : "outline"}>
          {unique ? "YES" : "NO"}
        </Badge>
      ),
    },
    {
      key: "columns",
      title: "包含列",
      render: (index) => (
        <span className="flex flex-wrap gap-1">
          {index.columns.map((column, position) => (
            <Badge key={column.column_name} variant="secondary">
              {position + 1}. {column.column_name}
              {column.sub_part ? `(${column.sub_part})` : ""}
              {column.collation === "D" ? " DESC" : ""}
            </Badge>
          ))}
        </span>
      ),
    },
    {
      key: "comment",
      title: "注释",
      width: 160,
      ellipsis: true,
      render: ({ comment }) => comment || "-",
    },
    {
      key: "action",
      title: "操作",
      width: 100,
      align: "center",
      render: (index) =>
        isSqlite && index.name.startsWith("sqlite_autoindex_") ? (
          <span
            className="text-muted-foreground"
            title="SQLite 内部索引由主键或唯一约束维护，不能直接编辑或删除"
          >
            系统维护
          </span>
        ) : (
          <span className="inline-flex gap-1">
            {index.is_primary ? null : (
              <IconButton
                label={`编辑索引 ${index.name}`}
                hint={blockedHint("编辑索引") ?? "编辑索引"}
                disabled={writeBlocked}
                onClick={() => setDialog({ kind: "edit", index })}
              >
                <Pencil />
              </IconButton>
            )}
            <IconButton
              label={`删除索引 ${index.name}`}
              hint={
                blockedHint("删除索引") ??
                (index.is_primary ? "主键索引不建议直接删除" : "删除索引")
              }
              danger
              disabled={writeBlocked}
              onClick={() => setDialog({ kind: "delete", index })}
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
        noun="索引"
        loading={loading}
        createHint={blockedHint("新建索引")}
        createDisabled={writeBlocked}
        summary={`共 ${indexes.length} 个索引`}
        onRefresh={() => void loadIndexes()}
        onCreate={() => setDialog({ kind: "edit", index: null })}
      />

      {error ? (
        <Alert
          variant="destructive"
          title="加载索引列表失败"
          className="mb-3"
          onClose={() => setError(null)}
        >
          {error}
        </Alert>
      ) : null}

      <DataTable
        label="索引列表"
        className="overflow-hidden rounded-md border border-solid border-border"
        columns={columns}
        rows={indexes}
        rowKey={(index) => index.name}
        loading={loading}
        emptyText="该表没有索引"
      />

      {dialog?.kind === "edit" ? (
        <IndexEditor
          onCancel={closeDialog}
          onSuccess={() => {
            closeDialog();
            toast.success(
              dialog.index
                ? `索引 "${dialog.index.name}" 修改成功`
                : "索引创建成功"
            );
            void loadIndexes();
          }}
          connId={connId}
          database={database}
          table={table}
          tableColumns={tableStructure ?? []}
          editingIndex={dialog.index}
        />
      ) : null}
      {dialog?.kind === "delete" ? (
        <ConfirmDialog
          open
          title={
            dialog.index.is_primary
              ? "确定删除主键?"
              : `确定删除索引 "${dialog.index.name}"?`
          }
          confirmLabel={dialog.index.is_primary ? "确认删除" : "删除"}
          destructive
          onConfirm={() => void handleDelete(dialog.index)}
          onCancel={closeDialog}
        >
          {dialog.index.is_primary
            ? "删除主键可能导致严重后果，确认继续?"
            : "删除后如需恢复，须重新创建索引。"}
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
