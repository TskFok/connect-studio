import { useCallback, useEffect, useMemo, useState } from "react";
import { ChevronRight, Link2, Plus, RotateCw, Trash2 } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { cn } from "@/lib/utils";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { ForeignKeyInfo } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { buildForeignKeyMermaidDiagram } from "../../utils/foreignKeyMermaid";
import { invalidateSqlCompletion } from "../../utils/sqlCompletionInvalidation";
import { toast } from "../../utils/toast";
import { DataTable, type DataColumn } from "../common/DataTable";
import { IconButton } from "../common/IconButton";
import { SqlBlock } from "../common/SqlBlock";
import { AddForeignKeyDialog } from "./AddForeignKeyDialog";
import { ForeignKeyDiagram } from "./ForeignKeyDiagram";

type DialogState =
  | { kind: "add" }
  | { kind: "delete"; foreignKey: ForeignKeyInfo };

function childTable(fk: ForeignKeyInfo): string {
  return `${fk.table_schema}.${fk.table_name}`;
}

export function ForeignKeyList() {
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
  const { foreignKeyEditing, databaseLabel } =
    getDatabaseCapabilities(databaseType);
  const isSqlServer = normalizeDatabaseType(databaseType) === "sqlserver";
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    database,
    databaseType
  );

  const [fks, setFks] = useState<ForeignKeyInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState | null>(null);
  const [diagramExpanded, setDiagramExpanded] = useState(false);
  const mermaidText = useMemo(() => buildForeignKeyMermaidDiagram(fks), [fks]);
  const closeDialog = () => setDialog(null);

  const loadForeignKeys = useCallback(async () => {
    if (!connId || !database || !table) return;
    try {
      setLoading(true);
      setError(null);
      setFks(await api.listForeignKeys(connId, database, table));
    } catch (e) {
      const msg = String(e);
      console.error("加载外键失败:", msg);
      setError(msg);
    } finally {
      setLoading(false);
    }
  }, [connId, database, table]);

  useEffect(() => {
    void loadForeignKeys();
  }, [loadForeignKeys]);

  // 命令面板可在弹窗打开时切换表，避免弹窗里的操作落到另一张表上。
  useEffect(() => setDialog(null), [connId, database, table]);

  const handleDrop = async (fk: ForeignKeyInfo) => {
    closeDialog();
    const blocked = blockedHint("删除外键");
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      await api.dropForeignKey(
        connId,
        fk.table_schema,
        fk.table_name,
        fk.constraint_name
      );
      invalidateSqlCompletion({ connId, reason: "schema-change" });
      toast.success(`已删除外键约束 "${fk.constraint_name}"`);
      void loadForeignKeys();
    } catch (e) {
      toast.error(`删除失败: ${e}`);
    }
  };

  const columns: DataColumn<ForeignKeyInfo>[] = [
    {
      key: "constraint_name",
      title: "约束名",
      width: 140,
      render: (fk) => (
        <code className="break-all font-mono">{fk.constraint_name}</code>
      ),
    },
    {
      key: "direction",
      title: "方向",
      width: 110,
      render: (fk) =>
        fk.direction === "outgoing" ? (
          <Badge variant="accent">本表引用他表</Badge>
        ) : (
          <Badge variant="secondary">他表引用本表</Badge>
        ),
    },
    {
      key: "child",
      title: "子表",
      width: 130,
      ellipsis: true,
      render: childTable,
    },
    {
      key: "cols",
      title: "本地列",
      width: 110,
      ellipsis: true,
      render: (fk) => fk.column_names.join(", "),
    },
    {
      key: "parent",
      title: "父表",
      width: 130,
      ellipsis: true,
      render: (fk) =>
        `${fk.referenced_table_schema}.${fk.referenced_table_name}`,
    },
    {
      key: "rcols",
      title: "引用列",
      width: 100,
      ellipsis: true,
      render: (fk) => fk.referenced_column_names.join(", "),
    },
    {
      key: "rules",
      title: "ON UPDATE / DELETE",
      width: 180,
      ellipsis: true,
      render: (fk) => `${fk.update_rule} / ${fk.delete_rule}`,
    },
  ];
  if (foreignKeyEditing) {
    columns.push({
      key: "act",
      title: "操作",
      width: 56,
      align: "center",
      pinned: true,
      render: (foreignKey) => (
        <IconButton
          label={`删除外键 ${foreignKey.constraint_name}`}
          hint={blockedHint("在子表上删除外键") ?? "在子表上删除此外键"}
          danger
          disabled={writeBlocked}
          onClick={() => setDialog({ kind: "delete", foreignKey })}
        >
          <Trash2 />
        </IconButton>
      ),
    });
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <Alert
        className="mb-3 shrink-0"
        title={
          foreignKeyEditing
            ? "外键在子表上定义。「他表引用本表」时，删除操作作用于对方子表上的约束。"
            : `${databaseLabel} 外键可在此查看；新增或删除外键需要通过重建表结构完成。`
        }
      />
      {error ? (
        <Alert
          variant="destructive"
          className="mb-3 shrink-0"
          title={error}
          onClose={() => setError(null)}
        />
      ) : null}

      <div
        data-testid="fk-diagram-section"
        className={cn(
          "foreign-key-diagram-section rounded-md border border-solid border-border",
          diagramExpanded && "foreign-key-diagram-section--expanded"
        )}
      >
        <button
          type="button"
          aria-expanded={diagramExpanded}
          className="flex w-full items-center gap-2 bg-surface-subtle px-3 py-2 text-left text-xs ui-focus"
          onClick={() => setDiagramExpanded((expanded) => !expanded)}
        >
          <ChevronRight
            className={cn(
              "h-3.5 w-3.5 shrink-0 transition-transform",
              diagramExpanded && "rotate-90"
            )}
            aria-hidden="true"
          />
          <Link2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span className="font-semibold">关系图</span>
          <span className="text-muted-foreground">
            （默认折叠，展开后可在下方查看外键列表）
          </span>
        </button>
        {diagramExpanded ? (
          <div className="border-0 border-t border-solid border-border p-3 text-xs">
            <ForeignKeyDiagram fks={fks} />
            <details className="mt-2">
              <summary className="cursor-pointer text-muted-foreground">
                Mermaid 源码
              </summary>
              <SqlBlock
                sql={mermaidText}
                className="mt-2 max-h-40 overflow-auto"
              />
            </details>
          </div>
        ) : null}
      </div>

      <div className="mb-2 flex shrink-0 items-center justify-between">
        <h3 className="m-0 text-[length:var(--cs-font-size-base)] font-semibold">
          外键列表
        </h3>
        <div className="flex items-center gap-2">
          <Button
            variant="outline"
            size="compact-sm"
            onClick={() => void loadForeignKeys()}
          >
            <RotateCw />
            刷新
          </Button>
          {foreignKeyEditing ? (
            <span className="inline-flex" title={blockedHint("添加外键")}>
              <Button
                size="compact-sm"
                disabled={writeBlocked}
                onClick={() => setDialog({ kind: "add" })}
              >
                <Plus />
                添加外键向导
              </Button>
            </span>
          ) : null}
        </div>
      </div>
      <DataTable
        label="外键列表"
        // 关系图展开后仍保证列表可见
        className="min-h-[120px] overflow-hidden rounded-md border border-solid border-border"
        columns={columns}
        rows={fks}
        rowKey={(fk) => `${fk.constraint_name}@${childTable(fk)}`}
        loading={loading}
        emptyText="该表没有外键"
      />

      {dialog?.kind === "add" ? (
        <AddForeignKeyDialog
          connId={connId}
          database={database}
          table={table}
          columnNames={(tableStructure ?? []).map((column) => column.name)}
          isSqlServer={isSqlServer}
          blockedHint={blockedHint("添加外键")}
          onClose={closeDialog}
          onAdded={() => {
            closeDialog();
            invalidateSqlCompletion({ connId, reason: "schema-change" });
            toast.success("外键已添加");
            void loadForeignKeys();
          }}
        />
      ) : null}
      {dialog?.kind === "delete" ? (
        <ConfirmDialog
          open
          title="删除此外键？"
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDrop(dialog.foreignKey)}
          onCancel={closeDialog}
        >
          将在子表 {childTable(dialog.foreignKey)} 上执行{" "}
          {isSqlServer ? "DROP CONSTRAINT" : "DROP FOREIGN KEY"}「
          {dialog.foreignKey.constraint_name}」。
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
