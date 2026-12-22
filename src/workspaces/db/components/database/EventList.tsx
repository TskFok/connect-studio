import { useCallback, useEffect, useState } from "react";
import { CircleCheck, CircleSlash, Code, RotateCw, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useListTableSettings } from "../../hooks/useListTableSettings";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import * as api from "../../services/tauriCommands";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import type { EventInfo } from "../../types";
import { createListColumnAutoFit } from "../../utils/columnAutoFitWidth";
import {
  arrangeListColumns,
  LIST_TABLE_IDS,
  type ListColumnDefinitions,
} from "../../utils/listTableColumns";
import { toast } from "../../utils/toast";
import { DataTable } from "../common/DataTable";
import { DefinitionDialog } from "../common/DefinitionDialog";
import { IconButton } from "../common/IconButton";

const DEFAULT_WIDTHS: Record<string, number> = {
  name: 180,
  status: 120,
  event_type: 110,
  definer: 130,
  time_zone: 100,
  a: 168,
};
const DEFAULT_ORDER = Object.keys(DEFAULT_WIDTHS);

function getCellText(event: EventInfo, columnKey: string): string {
  switch (columnKey) {
    case "name":
      return event.name;
    case "status":
      return event.status || "-";
    case "event_type":
      return event.event_type ?? "";
    case "definer":
      return event.definer ?? "";
    case "time_zone":
      return event.time_zone ?? "";
    case "a":
      return "查看 启用 删除";
    default:
      return "";
  }
}

export function EventList() {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const database = useDatabaseStore((s) => s.selectedDatabase) ?? "";
  const connId = activeConnection?.connId ?? "";
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    database,
    activeConnection?.config.database_type
  );
  const { columnOrder, getColumnWidth, handleColumnResize, dnd } =
    useListTableSettings({
      listId: LIST_TABLE_IDS.EVENT_LIST,
      defaultWidths: DEFAULT_WIDTHS,
      defaultOrder: DEFAULT_ORDER,
    });

  const [events, setEvents] = useState<EventInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [definition, setDefinition] = useState<{
    title: string;
    sql: string;
  } | null>(null);
  const [pendingDrop, setPendingDrop] = useState<EventInfo | null>(null);

  const load = useCallback(async () => {
    if (!connId || !database) return;
    setLoading(true);
    try {
      setEvents(await api.listEvents(connId, database));
    } catch (e) {
      toast.error(`加载事件失败: ${e}`);
    } finally {
      setLoading(false);
    }
  }, [connId, database]);

  useEffect(() => {
    setPendingDrop(null);
    void load();
  }, [load]);

  const showDefinition = async ({ name }: EventInfo) => {
    try {
      const sql = await api.getEventDefinition(connId, database, name);
      setDefinition({ title: `EVENT ${name}`, sql });
    } catch (e) {
      toast.error(`读取 DDL 失败: ${e}`);
    }
  };

  const setEnabled = async ({ name }: EventInfo, enabled: boolean) => {
    try {
      await api.setEventEnabled(connId, database, name, enabled);
      toast.success(enabled ? `已启用「${name}」` : `已禁用「${name}」`);
      void load();
    } catch (e) {
      toast.error(`操作失败: ${e}`);
    }
  };

  const handleDrop = async ({ name }: EventInfo) => {
    setPendingDrop(null);
    try {
      await api.dropEvent(connId, database, name);
      toast.success(`已删除事件「${name}」`);
      void load();
    } catch (e) {
      toast.error(`删除失败: ${e}`);
    }
  };

  const definitions: ListColumnDefinitions<EventInfo> = {
    name: {
      title: "名称",
      render: ({ name }) => <code className="break-all font-mono">{name}</code>,
    },
    status: {
      title: "状态",
      render: ({ status }) => (
        <Badge variant={status === "ENABLED" ? "accent" : "outline"}>
          {status || "-"}
        </Badge>
      ),
    },
    event_type: { title: "类型", render: ({ event_type }) => event_type },
    definer: {
      title: "DEFINER",
      ellipsis: true,
      render: ({ definer }) => definer,
    },
    time_zone: {
      title: "时区",
      ellipsis: true,
      render: ({ time_zone }) => time_zone,
    },
    a: {
      title: "操作",
      render: (event) => {
        const enabled = event.status === "ENABLED";
        const toggleLabel = enabled ? "禁用" : "启用";
        return (
          <span className="inline-flex gap-1">
            <IconButton
              label={`查看事件 ${event.name} 的定义`}
              hint="CREATE EVENT"
              onClick={() => void showDefinition(event)}
            >
              <Code />
            </IconButton>
            <IconButton
              label={`${toggleLabel}事件 ${event.name}`}
              hint={blockedHint(`${toggleLabel}事件`) ?? toggleLabel}
              disabled={writeBlocked}
              onClick={() => void setEnabled(event, !enabled)}
            >
              {enabled ? <CircleSlash /> : <CircleCheck />}
            </IconButton>
            <IconButton
              label={`删除事件 ${event.name}`}
              hint={blockedHint("删除事件") ?? "删除"}
              danger
              disabled={writeBlocked}
              onClick={() => setPendingDrop(event)}
            >
              <Trash2 />
            </IconButton>
          </span>
        );
      },
    },
  };

  const getAutoFitWidth = createListColumnAutoFit(
    definitions,
    events,
    getCellText,
    { sortableHeaders: true, minWidths: { a: DEFAULT_WIDTHS.a! } }
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="mb-3 flex shrink-0 items-center gap-2">
        <Button variant="outline" size="compact-sm" onClick={() => void load()}>
          <RotateCw />
          刷新
        </Button>
        <span className="text-xs text-muted-foreground">
          需要 event_scheduler=ON；只读实例无法 ALTER/DROP。
        </span>
      </div>
      <DataTable
        label="事件列表"
        className="overflow-hidden rounded-md border border-solid border-border"
        columns={arrangeListColumns(definitions, columnOrder, getColumnWidth)}
        rows={events}
        rowKey={(event) => event.name}
        loading={loading}
        emptyText="没有定时事件"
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
          title="删除事件？"
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDrop(pendingDrop)}
          onCancel={() => setPendingDrop(null)}
        >
          将删除事件「{pendingDrop.name}」，此操作不可恢复。
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
