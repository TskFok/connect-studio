import { useEffect, useMemo, useState } from "react";
import { KeyRound, Pencil, Plus, Trash2 } from "lucide-react";
import {
  DndContext,
  closestCenter,
  PointerSensor,
  useSensor,
  useSensors,
  type DragEndEvent,
} from "@dnd-kit/core";
import {
  SortableContext,
  arrayMove,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { useShallow } from "zustand/react/shallow";
import { Alert } from "@/components/ui/alert";
import { Badge, type BadgeProps } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useClientReadOnly } from "../../hooks/useClientReadOnly";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { AlterColumnPlacement, ColumnInfo } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { formatBytes } from "../../utils/formatBytes";
import {
  columnInfoToReorderAlterRequest,
  computeReorderPlacementAfterMove,
  describeColumnReorderPlacement,
} from "../../utils/tableColumnReorder";
import { toast } from "../../utils/toast";
import { DataTable, type DataColumn } from "../common/DataTable";
import { IconButton } from "../common/IconButton";
import { ColumnEditorDialog } from "./ColumnEditorDialog";
import { SortableStructureRow, StructureDragHandle } from "./SortableStructureRow";
import { TablePropertiesDialog } from "./TablePropertiesDialog";

type DialogState =
  | { kind: "properties" }
  /** column 为 null 表示新增。 */
  | { kind: "column"; column: ColumnInfo | null }
  | { kind: "drop"; column: ColumnInfo }
  | {
      kind: "reorder";
      column: ColumnInfo;
      placement: AlterColumnPlacement;
      /** 调整后的完整顺序，确认后先行展示。 */
      reordered: ColumnInfo[];
    };

const KEY_BADGE_VARIANTS: Record<string, BadgeProps["variant"]> = {
  PRI: "warning",
  UNI: "accent",
};

const NO_COLUMNS: ColumnInfo[] = [];

function toErrorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function TableStructure() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const clientReadOnly = useClientReadOnly();
  const {
    selectedDatabase,
    selectedTable,
    selectedTableInfo,
    tableStructure,
    structureLoading,
    structureError,
    alterColumn,
    dropColumn,
  } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      selectedTableInfo: s.selectedTableInfo,
      tableStructure: s.tableStructure,
      structureLoading: s.structureLoading,
      structureError: s.structureError,
      alterColumn: s.alterColumn,
      dropColumn: s.dropColumn,
    }))
  );

  const connId = activeConnection?.connId ?? "";
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";
  const isView = selectedTableInfo?.table_type === "VIEW";
  const databaseType = normalizeDatabaseType(
    activeConnection?.config.database_type
  );
  const capabilities = getDatabaseCapabilities(databaseType);
  const showEngine = capabilities.storageEngine;
  const readOnly =
    clientReadOnly || isView || capabilities.tableStructureEditing === "none";
  // PostgreSQL 等不支持原生重排列；即便有写权限也禁用拖拽，避免误导用户。
  const reorderable = !readOnly && capabilities.columnReordering;

  const [dialog, setDialog] = useState<DialogState | null>(null);
  // 保存期间可能已切换到另一张表并打开了新的弹窗，只关闭自己那一个。
  const closeDialog = () =>
    setDialog((current) => (current === dialog ? null : current));
  // 命令面板可在弹窗打开时切换表，避免弹窗里的操作落到另一张表上。
  useEffect(() => setDialog(null), [connId, database, table]);

  const [reordering, setReordering] = useState(false);
  /** 等待后端返回新结构期间先行展示的列顺序。 */
  const [pendingOrder, setPendingOrder] = useState<ColumnInfo[] | null>(null);
  useEffect(() => setPendingOrder(null), [tableStructure, database, table]);
  const rows = pendingOrder ?? tableStructure ?? NO_COLUMNS;
  const rowIds = useMemo(() => rows.map((column) => column.name), [rows]);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } })
  );

  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!over || active.id === over.id) return;
    const from = rowIds.indexOf(String(active.id));
    const to = rowIds.indexOf(String(over.id));
    const move = computeReorderPlacementAfterMove(rows, from, to);
    if (!move) return;
    setDialog({
      kind: "reorder",
      ...move,
      reordered: arrayMove(rows, from, to),
    });
  };

  const handleReorder = async ({
    column,
    placement,
    reordered,
  }: Extract<DialogState, { kind: "reorder" }>) => {
    setReordering(true);
    setPendingOrder(reordered);
    try {
      await alterColumn(
        connId,
        database,
        table,
        columnInfoToReorderAlterRequest(column, placement)
      );
      toast.success("列顺序已更新");
    } catch (e) {
      setPendingOrder(null);
      toast.error(toErrorMessage(e));
    } finally {
      setReordering(false);
      closeDialog();
    }
  };

  const handleDrop = async ({ name }: ColumnInfo) => {
    closeDialog();
    try {
      await dropColumn(connId, database, table, name);
      toast.success(`列 "${name}" 已删除`);
    } catch (e) {
      toast.error(toErrorMessage(e));
    }
  };

  const blockedHint = (action: string) =>
    clientReadOnly ? `只读连接无法${action}` : undefined;

  const columns: DataColumn<ColumnInfo>[] = [
    {
      key: "name",
      title: "列名",
      width: 180,
      render: ({ name, key }) => (
        <span className="flex min-w-0 items-center gap-1.5 font-semibold">
          {key === "PRI" ? (
            <KeyRound
              className="h-3 w-3 shrink-0 text-warning"
              aria-hidden="true"
            />
          ) : null}
          <span className="break-all">{name}</span>
        </span>
      ),
    },
    {
      key: "column_type",
      title: "类型",
      width: 180,
      render: ({ column_type }) => (
        <code className="font-mono [overflow-wrap:anywhere]">
          {column_type}
        </code>
      ),
    },
    {
      key: "nullable",
      title: "可空",
      width: 80,
      align: "center",
      render: ({ nullable }) => (
        <Badge variant={nullable ? "outline" : "accent"}>
          {nullable ? "YES" : "NO"}
        </Badge>
      ),
    },
    {
      key: "key",
      title: "键",
      width: 80,
      align: "center",
      render: ({ key }) =>
        key ? (
          <Badge variant={KEY_BADGE_VARIANTS[key] ?? "secondary"}>{key}</Badge>
        ) : (
          "-"
        ),
    },
    {
      key: "default_value",
      title: "默认值",
      width: 140,
      render: ({ default_value }) =>
        default_value === null ? (
          <span className="text-muted-foreground">NULL</span>
        ) : (
          <span className="[overflow-wrap:anywhere]">
            {default_value || "''"}
          </span>
        ),
    },
    {
      key: "extra",
      title: "额外",
      width: 160,
      render: ({ extra }) =>
        extra ? <Badge variant="secondary">{extra}</Badge> : "-",
    },
    {
      key: "comment",
      title: "注释",
      ellipsis: true,
      render: ({ comment }) => comment || "-",
    },
  ];
  if (reorderable) {
    columns.unshift({
      key: "__order__",
      title: "顺序",
      width: 48,
      align: "center",
      render: () => (structureLoading ? null : <StructureDragHandle />),
    });
  }
  if (!isView) {
    columns.push({
      key: "actions",
      title: "操作",
      width: 100,
      align: "center",
      pinned: true,
      render: (column) => (
        <span className="inline-flex gap-1">
          {capabilities.tableStructureEditing ===
          "exceptColumnDefinition" ? null : (
            <IconButton
              label={`编辑列 ${column.name}`}
              hint={blockedHint("编辑列") ?? "编辑列"}
              disabled={readOnly}
              onClick={() => setDialog({ kind: "column", column })}
            >
              <Pencil />
            </IconButton>
          )}
          <IconButton
            label={`删除列 ${column.name}`}
            hint={blockedHint("删除列") ?? "删除列"}
            danger
            disabled={readOnly}
            onClick={() => setDialog({ kind: "drop", column })}
          >
            <Trash2 />
          </IconButton>
        </span>
      ),
    });
  }

  const grid = (
    <DataTable
      label="列结构"
      columns={columns}
      rows={rows}
      rowKey={(column) => column.name}
      rowComponent={reorderable ? SortableStructureRow : undefined}
      loading={structureLoading}
      emptyText="没有列"
    />
  );

  const metadata = selectedTableInfo
    ? [
        ...(showEngine ? [["引擎", selectedTableInfo.engine || "-"]] : []),
        ["预估行数", selectedTableInfo.rows?.toLocaleString() ?? "-"],
        ["数据大小", formatBytes(selectedTableInfo.data_length)],
        ["索引容量", formatBytes(selectedTableInfo.index_length)],
        ["注释", selectedTableInfo.comment || "-"],
      ]
    : [];

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      {selectedTableInfo && !isView ? (
        <div className="flex shrink-0 items-start justify-between gap-4 rounded-md border border-solid border-border px-3 py-2">
          <dl className="m-0 flex min-w-0 flex-wrap gap-x-8 gap-y-1 py-1 text-xs">
            {metadata.map(([label, value]) => (
              <div key={label} className="flex min-w-0 gap-2">
                <dt className="shrink-0 text-muted-foreground">{label}</dt>
                <dd className="m-0 min-w-0 [overflow-wrap:anywhere]">
                  {value}
                </dd>
              </div>
            ))}
          </dl>
          <span
            className="inline-flex shrink-0"
            title={blockedHint("修改表属性")}
          >
            <Button
              variant="outline"
              size="compact-sm"
              disabled={readOnly}
              onClick={() => setDialog({ kind: "properties" })}
            >
              <Pencil />
              编辑表属性
            </Button>
          </span>
        </div>
      ) : null}

      {structureError ? (
        <Alert variant="destructive" title="加载表结构失败">
          {structureError}
        </Alert>
      ) : null}

      <section
        aria-label="列结构"
        className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-md border border-solid border-border"
      >
        <div className="flex shrink-0 items-center justify-between gap-3 border-0 border-b border-solid border-border px-3 py-2">
          <span className="flex items-baseline gap-2">
            <span className="font-semibold">列结构</span>
            <span className="text-xs text-muted-foreground">
              ({rows.length} 列)
            </span>
          </span>
          {isView ? null : (
            <span className="inline-flex" title={blockedHint("新增列")}>
              <Button
                size="compact-sm"
                disabled={readOnly}
                onClick={() => setDialog({ kind: "column", column: null })}
              >
                <Plus />
                新增列
              </Button>
            </span>
          )}
        </div>
        {reorderable ? (
          <DndContext
            sensors={sensors}
            collisionDetection={closestCenter}
            onDragEnd={handleDragEnd}
          >
            <SortableContext
              items={rowIds}
              strategy={verticalListSortingStrategy}
              disabled={structureLoading}
            >
              {grid}
            </SortableContext>
          </DndContext>
        ) : (
          grid
        )}
      </section>

      {dialog?.kind === "properties" ? (
        <TablePropertiesDialog
          connId={connId}
          database={database}
          table={table}
          engine={selectedTableInfo?.engine ?? null}
          showEngine={showEngine}
          onClose={closeDialog}
        />
      ) : null}
      {dialog?.kind === "column" ? (
        <ColumnEditorDialog
          connId={connId}
          database={database}
          table={table}
          databaseType={databaseType}
          column={dialog.column}
          positionColumns={
            capabilities.columnReordering
              ? (tableStructure ?? NO_COLUMNS).map(({ name }) => name)
              : undefined
          }
          onClose={closeDialog}
        />
      ) : null}
      {dialog?.kind === "drop" ? (
        <ConfirmDialog
          open
          title={`确定删除列 "${dialog.column.name}" 吗?`}
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDrop(dialog.column)}
          onCancel={closeDialog}
        >
          此操作不可撤销，列数据将永久丢失。
        </ConfirmDialog>
      ) : null}
      {dialog?.kind === "reorder" ? (
        <ConfirmDialog
          open
          title="确认调整列顺序？"
          confirmLabel="确认"
          busy={reordering}
          onConfirm={() => void handleReorder(dialog)}
          onCancel={closeDialog}
        >
          {`将列「${dialog.column.name}」${describeColumnReorderPlacement(dialog.placement)}。此操作将执行 ALTER TABLE 修改列顺序，是否继续？`}
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
