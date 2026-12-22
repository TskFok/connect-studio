import { useEffect, useMemo, useState } from "react";
import {
  Download,
  Eraser,
  Eye,
  PanelRight,
  Star,
  Table2,
  Trash2,
} from "lucide-react";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useListTableSettings } from "../../hooks/useListTableSettings";
import type { useWriteBlock } from "../../hooks/useWriteBlock";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useFavoriteStore } from "../../stores/favoriteStore";
import type { DatabaseType, TableInfo } from "../../types";
import { createListColumnAutoFit } from "../../utils/columnAutoFitWidth";
import type { DatabaseCapabilities } from "../../utils/databaseCapabilities";
import {
  DEFAULT_TABLE_LIST_COLUMN_ORDER,
  DEFAULT_TABLE_LIST_COLUMN_WIDTHS,
  getTableListCellText,
} from "../../utils/databaseOverviewUtils";
import { formatBytes } from "../../utils/formatBytes";
import {
  arrangeListColumns,
  LIST_TABLE_IDS,
  type ListColumnDefinitions,
} from "../../utils/listTableColumns";
import { isConnectionGloballyReadOnly } from "../../utils/sqlFileIoUi";
import { getTableTotalSize } from "../../utils/tableStorageStats";
import { toast } from "../../utils/toast";
import { formatTruncateTableError } from "../../utils/truncateTableErrors";
import { DataTable } from "../common/DataTable";
import { IconButton } from "../common/IconButton";

export interface TableListProps extends ReturnType<typeof useWriteBlock> {
  connId: string;
  database: string;
  databaseType: DatabaseType | undefined;
  capabilities: DatabaseCapabilities;
  /** 收藏所属的连接标识。 */
  favoriteConnectionId: string;
  tables: TableInfo[];
  loading: boolean;
  emptyText: string;
  compact: boolean;
  inspectedTable: string | null;
  onInspect: (table: string | null) => void;
  onExport: (table: string) => void;
}

const compareNumbers =
  (read: (table: TableInfo) => number | null) =>
  (a: TableInfo, b: TableInfo) =>
    (read(a) ?? -1) - (read(b) ?? -1);

function numericColumn(
  title: string,
  read: (table: TableInfo) => number | null,
  format: (value: number | null) => string
) {
  return {
    title,
    align: "right" as const,
    firstSort: "desc" as const,
    compare: compareNumbers(read),
    render: (table: TableInfo) => (
      <span className="db-mono-num">{format(read(table))}</span>
    ),
  };
}

/** 数据库概览中的表 / 视图列表，点击行打开表。 */
export function TableList({
  connId,
  database,
  databaseType,
  capabilities,
  favoriteConnectionId,
  writeBlocked,
  blockedHint,
  tables,
  loading,
  emptyText,
  compact,
  inspectedTable,
  onInspect,
  onExport,
}: TableListProps) {
  const selectTable = useDatabaseStore((s) => s.selectTable);
  const dropTable = useDatabaseStore((s) => s.dropTable);
  const truncateTable = useDatabaseStore((s) => s.truncateTable);
  const favorites = useFavoriteStore((s) => s.favorites);
  const toggleFavorite = useFavoriteStore((s) => s.toggleFavorite);
  const { columnOrder, getColumnWidth, handleColumnResize, dnd } =
    useListTableSettings({
      listId: LIST_TABLE_IDS.DATABASE_TABLE_LIST,
      defaultWidths: DEFAULT_TABLE_LIST_COLUMN_WIDTHS,
      defaultOrder: DEFAULT_TABLE_LIST_COLUMN_ORDER,
    });
  const [pending, setPending] = useState<{
    action: "truncate" | "drop";
    table: string;
  } | null>(null);

  // 命令面板可在确认框打开时切换数据库，避免操作落到另一个库的同名表上。
  useEffect(() => setPending(null), [connId, database]);

  const favoriteNames = useMemo(
    () =>
      new Set(
        favorites
          .filter(
            (item) =>
              item.connectionId === favoriteConnectionId &&
              item.database === database
          )
          .map((item) => item.table)
      ),
    [favorites, favoriteConnectionId, database]
  );

  const handleDrop = async (table: string) => {
    setPending(null);
    const blocked = blockedHint("删除表");
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      await dropTable(connId, database, table);
      toast.success(`表 "${table}" 已删除`);
    } catch (err) {
      toast.error(
        `删除表失败: ${err instanceof Error ? err.message : String(err)}`
      );
    }
  };

  const handleTruncate = async (table: string) => {
    setPending(null);
    const blocked = blockedHint("清空表");
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      if (await isConnectionGloballyReadOnly(connId, database, databaseType)) {
        toast.warning(
          databaseType === "postgres"
            ? "当前 PostgreSQL 会话处于只读模式，无法执行 TRUNCATE。请切换到可写连接或调整事务只读设置。"
            : "实例处于只读（read_only / super_read_only），无法执行 TRUNCATE。请在可写主库或副本上操作。"
        );
        return;
      }
      await truncateTable(connId, database, table);
      toast.success(`表 "${table}" 已清空`);
    } catch (err) {
      toast.error(formatTruncateTableError(err), { duration: 8000 });
    }
  };

  const renderActions = ({ name, table_type }: TableInfo) => {
    const isTable = table_type !== "VIEW";
    const inspected = inspectedTable === name;
    const favorite = favoriteNames.has(name);
    return (
      // 操作按钮（含禁用按钮所在区域）的点击不触发整行的“打开表”。
      <span
        className="flex justify-center"
        onClick={(event) => event.stopPropagation()}
      >
        <IconButton
          label={`预览表 ${name} 详情`}
          hint={inspected ? "收起详情预览" : "右侧预览详情"}
          aria-pressed={inspected}
          className={inspected ? "text-primary" : "text-muted-foreground"}
          onClick={() => onInspect(inspected ? null : name)}
        >
          <PanelRight />
        </IconButton>
        {capabilities.favoriteTables ? (
          <IconButton
            label={`${favorite ? "取消收藏" : "收藏"} ${database}.${name}`}
            hint={favorite ? "取消收藏" : "收藏"}
            className="text-muted-foreground"
            onClick={() =>
              toggleFavorite({
                connectionId: favoriteConnectionId,
                database,
                table: name,
              })
            }
          >
            <Star
              className={favorite ? "fill-current text-warning" : undefined}
            />
          </IconButton>
        ) : null}
        {capabilities.sqlFileImportExport && isTable ? (
          <IconButton
            label={`导出表 ${name} 为 SQL`}
            hint="导出为 SQL"
            className="text-muted-foreground"
            disabled={!connId}
            onClick={() => onExport(name)}
          >
            <Download />
          </IconButton>
        ) : null}
        {capabilities.schemaManagement && isTable ? (
          <IconButton
            label={`清空表 ${name}`}
            hint={blockedHint("清空表") ?? "清空表"}
            className="text-muted-foreground"
            disabled={writeBlocked}
            onClick={() => setPending({ action: "truncate", table: name })}
          >
            <Eraser />
          </IconButton>
        ) : null}
        {capabilities.schemaManagement ? (
          <IconButton
            label={`删除表 ${name}`}
            hint={blockedHint("删除表") ?? "删除表"}
            danger
            disabled={writeBlocked}
            onClick={() => setPending({ action: "drop", table: name })}
          >
            <Trash2 />
          </IconButton>
        ) : null}
      </span>
    );
  };

  const definitions: ListColumnDefinitions<TableInfo> = {
    name: {
      title: "表名",
      ellipsis: true,
      compare: (a, b) =>
        a.name.localeCompare(b.name, undefined, { sensitivity: "base" }),
      render: ({ name, table_type }) => (
        <span className="flex min-w-0 items-center gap-2">
          {table_type === "VIEW" ? (
            <Eye
              className="h-3.5 w-3.5 shrink-0 text-[var(--view-icon)]"
              aria-hidden="true"
            />
          ) : (
            <Table2
              className="h-3.5 w-3.5 shrink-0 text-[var(--table-icon)]"
              aria-hidden="true"
            />
          )}
          <span className="db-mono-name truncate">{name}</span>
        </span>
      ),
    },
    table_type: {
      title: "类型",
      render: ({ table_type }) => (
        <span className={`db-type-tag${table_type === "VIEW" ? " view" : ""}`}>
          {table_type}
        </span>
      ),
    },
    engine: {
      title: "引擎",
      ellipsis: true,
      render: ({ engine }) => (
        <span className="db-mono-muted">{engine ?? "—"}</span>
      ),
    },
    rows: numericColumn(
      "行数",
      (table) => table.rows,
      (rows) => rows?.toLocaleString() ?? "—"
    ),
    data_length: numericColumn(
      "数据大小",
      (table) => table.data_length,
      formatBytes
    ),
    index_length: numericColumn(
      "索引容量",
      (table) => table.index_length,
      formatBytes
    ),
    total_size: numericColumn("总占用", getTableTotalSize, formatBytes),
    comment: {
      title: "注释",
      ellipsis: true,
      render: ({ comment }) => (
        <span className="text-muted-foreground">{comment || "—"}</span>
      ),
    },
    action: { title: "操作", align: "center", render: renderActions },
  };

  const getAutoFitWidth = createListColumnAutoFit(
    definitions,
    tables,
    getTableListCellText,
    {
      sortableHeaders: true,
      minWidths: { action: DEFAULT_TABLE_LIST_COLUMN_WIDTHS.action! },
    }
  );

  return (
    <>
      <DataTable
        label="表列表"
        className="database-table-list"
        columns={arrangeListColumns(definitions, columnOrder, getColumnWidth)}
        rows={tables}
        rowKey={(table) => table.name}
        loading={loading}
        emptyText={emptyText}
        defaultSort={{ key: "total_size", direction: "desc" }}
        virtualRowHeight={compact ? 30 : 38}
        customization={{ handleColumnResize, dnd, getAutoFitWidth }}
        rowProps={({ name, comment }) => ({
          className: `cursor-pointer${inspectedTable === name ? " bg-accent hover:bg-accent" : ""}`,
          title: comment || "无注释",
          onClick: () => void selectTable(connId, database, name),
        })}
      />
      {pending?.action === "truncate" ? (
        <ConfirmDialog
          open
          title="确认清空表"
          confirmLabel="清空"
          destructive
          onConfirm={() => void handleTruncate(pending.table)}
          onCancel={() => setPending(null)}
        >
          将清空表「{pending.table}
          」的全部数据行且不可恢复；表结构保留。是否继续？
        </ConfirmDialog>
      ) : null}
      {pending?.action === "drop" ? (
        <ConfirmDialog
          open
          title="确认删除"
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDrop(pending.table)}
          onCancel={() => setPending(null)}
        >
          {`确定要删除表 "${pending.table}" 吗？此操作不可恢复！`}
        </ConfirmDialog>
      ) : null}
    </>
  );
}
