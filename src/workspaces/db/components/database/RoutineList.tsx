import { useCallback, useEffect, useState } from "react";
import { Code, RotateCw, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useListTableSettings } from "../../hooks/useListTableSettings";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { RoutineInfo } from "../../types";
import { createListColumnAutoFit } from "../../utils/columnAutoFitWidth";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import {
  arrangeListColumns,
  LIST_TABLE_IDS,
  type ListColumnDefinitions,
} from "../../utils/listTableColumns";
import { toast } from "../../utils/toast";
import { DataTable } from "../common/DataTable";
import { DefinitionDialog } from "../common/DefinitionDialog";
import { IconButton } from "../common/IconButton";
import { OptionSelect } from "../common/OptionSelect";

const DEFAULT_WIDTHS: Record<string, number> = {
  name: 180,
  routine_type: 110,
  data_type: 120,
  definer: 140,
  routine_comment: 200,
  a: 120,
};
const DEFAULT_ORDER = Object.keys(DEFAULT_WIDTHS);

const TYPE_OPTIONS = [
  { value: "PROCEDURE", label: "仅存储过程" },
  { value: "FUNCTION", label: "仅函数" },
];

/** PostgreSQL 允许同名重载，名称需带上参数签名才能区分。 */
function signature({ name, identity_arguments }: RoutineInfo): string {
  return identity_arguments ? `${name}(${identity_arguments})` : name;
}

function getCellText(routine: RoutineInfo, columnKey: string): string {
  switch (columnKey) {
    case "name":
      return signature(routine);
    case "routine_type":
      return routine.routine_type;
    case "data_type":
      return routine.data_type ?? "-";
    case "definer":
      return routine.definer ?? "";
    case "routine_comment":
      return routine.routine_comment ?? "";
    case "a":
      return "查看 删除";
    default:
      return "";
  }
}

export function RoutineList() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const database = useDatabaseStore((s) => s.selectedDatabase) ?? "";
  const connId = activeConnection?.connId ?? "";
  const databaseType = activeConnection?.config.database_type;
  const { routineDeletion } = getDatabaseCapabilities(databaseType);
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    database,
    databaseType
  );
  const { columnOrder, getColumnWidth, handleColumnResize, dnd } =
    useListTableSettings({
      listId: LIST_TABLE_IDS.ROUTINE_LIST,
      defaultWidths: DEFAULT_WIDTHS,
      defaultOrder: DEFAULT_ORDER,
    });

  const [routines, setRoutines] = useState<RoutineInfo[]>([]);
  const [loading, setLoading] = useState(false);
  /** 空字符串表示全部类型。 */
  const [filterType, setFilterType] = useState("");
  const [definition, setDefinition] = useState<{
    title: string;
    sql: string;
  } | null>(null);
  const [pendingDrop, setPendingDrop] = useState<RoutineInfo | null>(null);

  const load = useCallback(async () => {
    if (!connId || !database) return;
    setLoading(true);
    try {
      setRoutines(
        await api.listRoutines(connId, database, filterType || null)
      );
    } catch (e) {
      toast.error(`加载例程失败: ${e}`);
    } finally {
      setLoading(false);
    }
  }, [connId, database, filterType]);

  useEffect(() => {
    setPendingDrop(null);
    void load();
  }, [load]);

  const showDefinition = async (routine: RoutineInfo) => {
    try {
      const sql = await api.getRoutineDefinition(
        connId,
        database,
        routine.name,
        routine.routine_type,
        routine.identity_arguments
      );
      setDefinition({
        title: `${routine.routine_type} ${signature(routine)}`,
        sql,
      });
    } catch (e) {
      toast.error(`读取 DDL 失败: ${e}`);
    }
  };

  const handleDrop = async (routine: RoutineInfo) => {
    setPendingDrop(null);
    try {
      await api.dropRoutine(
        connId,
        database,
        routine.name,
        routine.routine_type,
        routine.identity_arguments
      );
      toast.success(`已删除 ${routine.routine_type}「${signature(routine)}」`);
      void load();
    } catch (e) {
      toast.error(`删除失败: ${e}`);
    }
  };

  const definitions: ListColumnDefinitions<RoutineInfo> = {
    name: {
      title: "名称",
      render: ({ name, identity_arguments }) => (
        <span className="break-all">
          <code className="font-mono">{name}</code>
          {identity_arguments ? (
            <span className="text-muted-foreground">
              {" "}
              ({identity_arguments})
            </span>
          ) : null}
        </span>
      ),
    },
    routine_type: {
      title: "类型",
      render: ({ routine_type }) => (
        <Badge variant={routine_type === "FUNCTION" ? "accent" : "secondary"}>
          {routine_type}
        </Badge>
      ),
    },
    data_type: {
      title: "返回值类型",
      ellipsis: true,
      render: ({ data_type }) => data_type ?? "-",
    },
    definer: {
      title: "DEFINER",
      ellipsis: true,
      render: ({ definer }) => definer,
    },
    routine_comment: {
      title: "注释",
      ellipsis: true,
      render: ({ routine_comment }) => routine_comment,
    },
    a: {
      title: "操作",
      render: (routine) => (
        <span className="inline-flex gap-1">
          <IconButton
            label={`查看例程 ${signature(routine)} 的定义`}
            hint="查看 CREATE 语句"
            onClick={() => void showDefinition(routine)}
          >
            <Code />
          </IconButton>
          {routineDeletion ? (
            <IconButton
              label={`删除例程 ${signature(routine)}`}
              hint={blockedHint("删除例程") ?? "删除"}
              danger
              disabled={writeBlocked}
              onClick={() => setPendingDrop(routine)}
            >
              <Trash2 />
            </IconButton>
          ) : null}
        </span>
      ),
    },
  };

  const getAutoFitWidth = createListColumnAutoFit(
    definitions,
    routines,
    getCellText,
    { sortableHeaders: true, minWidths: { a: DEFAULT_WIDTHS.a! } }
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="mb-3 flex shrink-0 flex-wrap items-center gap-2">
        <span className="text-xs text-muted-foreground">筛选：</span>
        <OptionSelect
          aria-label="例程类型"
          className="h-[var(--cs-control-sm)] w-40"
          value={filterType}
          onChange={setFilterType}
          options={TYPE_OPTIONS}
          placeholder="全部"
          clearLabel="全部"
        />
        <Button variant="outline" size="compact-sm" onClick={() => void load()}>
          <RotateCw />
          刷新
        </Button>
      </div>
      <DataTable
        label="例程列表"
        className="overflow-hidden rounded-md border border-solid border-border"
        columns={arrangeListColumns(definitions, columnOrder, getColumnWidth)}
        rows={routines}
        rowKey={(routine) => `${routine.routine_type}:${signature(routine)}`}
        loading={loading}
        emptyText="没有存储过程或函数"
        customization={{ handleColumnResize, dnd, getAutoFitWidth }}
      />
      {definition ? (
        <DefinitionDialog
          {...definition}
          onClose={() => setDefinition(null)}
        />
      ) : null}
      {pendingDrop ? (
        <ConfirmDialog
          open
          title={`删除 ${pendingDrop.routine_type}？`}
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDrop(pendingDrop)}
          onCancel={() => setPendingDrop(null)}
        >
          将删除「{signature(pendingDrop)}」，此操作不可恢复。
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
