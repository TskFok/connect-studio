import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import {
  DeleteOutlined,
  EditOutlined,
  LinkOutlined,
  DisconnectOutlined,
  SwapOutlined,
  CloudServerOutlined,
  DatabaseOutlined,
  HolderOutlined,
  FolderAddOutlined,
  FolderOpenOutlined,
  FolderOutlined,
  DownOutlined,
  RightOutlined,
  ClusterOutlined,
  FileTextOutlined,
  WindowsOutlined,
  ThunderboltOutlined,
} from "../common/icons";
import {
  DndContext,
  closestCenter,
  PointerSensor,
  useDroppable,
  useSensor,
  useSensors,
  type DragEndEvent,
} from "@dnd-kit/core";
import {
  SortableContext,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { useConnectionStore } from "../../stores/connectionStore";
import { BusyOverlay } from "../common/BusyOverlay";
import { useConnectionDialogs } from "./useConnectionDialogs";
import type { ConnectionConfig, DatabaseType } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import {
  canDragConnectionGroup,
  connectionDropId,
  getSortableGroupSectionStyle,
  groupConnections,
  groupDropId,
  groupIdFromSortId,
  groupSortId,
  moveConnectionInGroups,
  reorderConnectionGroupsByDrag,
  UNGROUPED_GROUP_ID,
  type ConnectionGroupView,
} from "../../utils/connectionGroups";

const DATABASE_TYPE_ICON_META: Record<
  DatabaseType,
  { label: string; color: string; icon: ReactNode }
> = {
  mysql: {
    label: "MySQL",
    color: "var(--accent)",
    icon: <DatabaseOutlined aria-hidden />,
  },
  postgres: {
    label: "PostgreSQL",
    color: "#0958d9",
    icon: <ClusterOutlined aria-hidden />,
  },
  sqlite: {
    label: "SQLite",
    color: "#8c8c8c",
    icon: <FileTextOutlined aria-hidden />,
  },
  sqlserver: {
    label: "SQL Server",
    color: "#2f54eb",
    icon: <WindowsOutlined aria-hidden />,
  },
  clickhouse: {
    label: "ClickHouse",
    color: "#fa8c16",
    icon: <ThunderboltOutlined aria-hidden />,
  },
};

function DatabaseTypeIcon({
  databaseType,
}: {
  databaseType: ConnectionConfig["database_type"];
}) {
  const normalizedType = normalizeDatabaseType(databaseType);
  const meta = DATABASE_TYPE_ICON_META[normalizedType];

  return (
    <span
      role="img"
      aria-label={`数据库类型：${meta.label}`}
      title={meta.label}
      className="inline-flex shrink-0 items-center text-sm leading-none"
      style={{ color: meta.color }}
    >
      {meta.icon}
    </span>
  );
}

interface SortableConnectionItemProps {
  item: ConnectionConfig;
  isActive: boolean;
  isConnected: boolean;
  connId: string | null;
  onConnect: (config: ConnectionConfig) => void;
  onSwitch: (connId: string) => void;
  onGoToDatabase: (connId: string) => void;
  onDisconnect: (connId: string) => void;
  onEdit: (id: string) => void;
  onDelete: (connection: { id: string; name: string }) => void;
}

function SortableConnectionItem({
  item,
  isActive,
  isConnected,
  connId,
  onConnect,
  onSwitch,
  onGoToDatabase,
  onDisconnect,
  onEdit,
  onDelete,
}: SortableConnectionItemProps) {
  const id = item.id ?? "";
  const { attributes, listeners, setNodeRef, transform, transition } =
    useSortable({ id: connectionDropId(id) });

  const style = {
    transform: CSS.Transform.toString(transform),
    transition,
  };

  const handleClick = () => {
    if (isConnected && !isActive) onSwitch(connId!);
    else if (isConnected && isActive) onGoToDatabase(connId!);
    else if (!isConnected) onConnect(item);
  };

  return (
    <div
      ref={setNodeRef}
      style={style}
      className={`connection-item ${isActive ? "active" : ""}`}
      onClick={handleClick}
    >
      <div className="flex items-center justify-between">
        <div className="flex min-w-0 flex-1 items-center">
          <div
            {...attributes}
            {...listeners}
            title="拖拽移动连接"
            className="cursor-grab touch-none py-1 pr-1 text-xs text-muted-foreground"
            onClick={(e) => e.stopPropagation()}
          >
            <HolderOutlined />
          </div>
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <DatabaseTypeIcon databaseType={item.database_type} />
            <span
              className="min-w-0 flex-1 truncate font-semibold"
              title={item.name}
            >
              {item.name}
            </span>
            {item.ssh && (
              <span
                role="img"
                aria-label={`SSH 隧道：${item.name}`}
                title="SSH 隧道"
                className="inline-flex shrink-0 text-xs text-primary"
              >
                <CloudServerOutlined aria-hidden />
              </span>
            )}
            {isConnected && (
              <span className="cs-conn-tag is-ok shrink-0">
                {isActive ? "当前" : "已连接"}
              </span>
            )}
          </div>
        </div>

        <div
          className="ml-1 flex shrink-0 items-center"
          onClick={(e) => e.stopPropagation()}
        >
          {isActive ? (
            <button
              type="button"
              className="cs-conn-btn is-icon is-danger"
              title="断开连接"
              aria-label={`断开 ${item.name}`}
              onClick={() => connId && onDisconnect(connId)}
            >
              <DisconnectOutlined aria-hidden />
            </button>
          ) : isConnected && connId ? (
            <button
              type="button"
              className="cs-conn-btn is-icon"
              title="切换到此连接"
              aria-label={`切换到 ${item.name}`}
              onClick={() => onSwitch(connId)}
            >
              <SwapOutlined aria-hidden />
            </button>
          ) : (
            <button
              type="button"
              className="cs-conn-btn is-icon"
              title="连接"
              aria-label={`连接 ${item.name}`}
              onClick={() => onConnect(item)}
            >
              <LinkOutlined aria-hidden />
            </button>
          )}
          <button
            type="button"
            className="cs-conn-btn is-icon"
            title="编辑"
            aria-label={`编辑 ${item.name}`}
            onClick={() => item.id && onEdit(item.id)}
          >
            <EditOutlined aria-hidden />
          </button>
          <button
            type="button"
            className="cs-conn-btn is-icon is-danger"
            title="删除"
            aria-label={`删除 ${item.name}`}
            onClick={() => item.id && onDelete({ id: item.id, name: item.name })}
          >
            <DeleteOutlined aria-hidden />
          </button>
        </div>
      </div>
    </div>
  );
}

interface GroupSectionHeaderProps {
  group: ConnectionGroupView;
  collapsed: boolean;
  dragAttributes?: ReturnType<typeof useSortable>["attributes"];
  dragListeners?: ReturnType<typeof useSortable>["listeners"];
  onToggle: () => void;
  onRename: () => void;
  onDelete: () => void;
}

function GroupSectionHeader({
  group,
  collapsed,
  dragAttributes,
  dragListeners,
  onToggle,
  onRename,
  onDelete,
}: GroupSectionHeaderProps) {
  const { setNodeRef, isOver } = useDroppable({ id: groupDropId(group.id) });
  const canEdit = group.id !== UNGROUPED_GROUP_ID;
  const canDrag = canDragConnectionGroup(group);

  return (
    <div
      ref={setNodeRef}
      className={cn(
        "flex min-h-9 items-center justify-between gap-2 border-0 border-t border-solid border-border px-3 py-1.5 transition-colors",
        isOver && "bg-surface-muted"
      )}
    >
      {canDrag && (
        <button
          type="button"
          className="cs-conn-btn is-icon"
          title="拖拽排序分组"
          aria-label={`拖拽排序分组 ${group.name}`}
          style={{ cursor: "grab", touchAction: "none" }}
          {...dragAttributes}
          {...dragListeners}
        >
          <HolderOutlined aria-hidden />
        </button>
      )}
      <Button
        variant="ghost"
        size="compact-sm"
        className="min-w-0 shrink flex-1 justify-start px-1"
        aria-expanded={!collapsed}
        onClick={onToggle}
      >
        {collapsed ? <RightOutlined /> : <DownOutlined />}
        {collapsed ? <FolderOutlined /> : <FolderOpenOutlined />}
        <span className="truncate font-semibold" title={group.name}>
          {group.name}
        </span>
        <span className="text-muted-foreground">
          {group.connections.length}
        </span>
      </Button>
      {canEdit && (
        <div className="flex shrink-0 items-center">
          <button
            type="button"
            className="cs-conn-btn is-icon"
            title="重命名分组"
            aria-label={`重命名分组 ${group.name}`}
            onClick={onRename}
          >
            <EditOutlined aria-hidden />
          </button>
          <button
            type="button"
            className="cs-conn-btn is-icon is-danger"
            title="删除分组"
            aria-label={`删除分组 ${group.name}`}
            data-testid={`delete-group-${group.id}`}
            onClick={onDelete}
          >
            <DeleteOutlined aria-hidden />
          </button>
        </div>
      )}
    </div>
  );
}

interface SortableGroupSectionProps {
  group: ConnectionGroupView;
  collapsed: boolean;
  children: ReactNode;
  onToggle: () => void;
  onRename: () => void;
  onDelete: () => void;
}

function SortableGroupSection({
  group,
  collapsed,
  children,
  onToggle,
  onRename,
  onDelete,
}: SortableGroupSectionProps) {
  const dragDisabled = !canDragConnectionGroup(group);
  const {
    attributes,
    listeners,
    setNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({
    id: groupSortId(group.id),
    disabled: dragDisabled,
  });
  const style = getSortableGroupSectionStyle({
    transform: CSS.Transform.toString(transform),
    transition,
    isDragging,
  });

  return (
    <div ref={setNodeRef} style={style}>
      <GroupSectionHeader
        group={group}
        collapsed={collapsed}
        dragAttributes={attributes}
        dragListeners={listeners}
        onToggle={onToggle}
        onRename={onRename}
        onDelete={onDelete}
      />
      {children}
    </div>
  );
}

/** 根据 config.id 在 activeConnections 中查找 connId */
function findConnIdByConfigId(
  activeConnections: Record<string, { config: ConnectionConfig }>,
  configId: string
): string | null {
  for (const [connId, conn] of Object.entries(activeConnections)) {
    if (conn.config.id === configId) return connId;
  }
  return null;
}

function idFromSortableConnectionId(id: string): string | null {
  const prefix = "connection:";
  return id.startsWith(prefix) ? id.slice(prefix.length) : null;
}


export function ConnectionList() {
  const {
    savedConnections,
    connectionGroups,
    activeConnections,
    activeConnId,
    loading,
    loadSavedConnections,
    loadConnectionGroups,
    showNewConnectionForm,
    showEditConnectionForm,
    setConnectionGroupCollapsed,
    reorderConnectionGroups,
    moveConnectionToGroup,
    connect,
    disconnect,
    switchActive,
    hideConnectionForm,
  } = useConnectionStore();

  const {
    dialogs,
    openCreateGroup,
    openRenameGroup,
    confirmDeleteGroup,
    confirmDeleteConnection,
  } = useConnectionDialogs();
  const [ungroupedCollapsed, setUngroupedCollapsed] = useState(false);
  useEffect(() => {
    void loadSavedConnections();
    void loadConnectionGroups();
  }, [loadSavedConnections, loadConnectionGroups]);

  const groupedConnections = useMemo(
    () => groupConnections(connectionGroups, savedConnections),
    [connectionGroups, savedConnections]
  );

  const handleConnect = useCallback(
    async (config: ConnectionConfig) => {
      await connect(config);
    },
    [connect]
  );

  const handleSwitch = useCallback(
    (connId: string) => {
      switchActive(connId);
      hideConnectionForm();
    },
    [switchActive, hideConnectionForm]
  );

  const handleGoToDatabase = useCallback(
    (_connId: string) => {
      hideConnectionForm();
    },
    [hideConnectionForm]
  );

  const handleDisconnect = useCallback(
    async (connId: string) => {
      await disconnect(connId);
    },
    [disconnect]
  );

  const sensors = useSensors(
    useSensor(PointerSensor, {
      activationConstraint: { distance: 8 },
    })
  );

  const handleToggleGroup = async (group: ConnectionGroupView) => {
    const nextCollapsed = !group.collapsed;
    if (group.id === UNGROUPED_GROUP_ID) {
      setUngroupedCollapsed((value) => !value);
      return;
    }
    await setConnectionGroupCollapsed(group.id, nextCollapsed);
  };

  const handleDragEnd = useCallback(
    async (event: DragEndEvent) => {
      const { active, over } = event;
      if (!over || active.id === over.id) return;

      const activeGroupId = groupIdFromSortId(String(active.id));
      if (activeGroupId) {
        const orderedGroupIds = reorderConnectionGroupsByDrag({
          activeGroupId,
          overId: String(over.id),
          groups: groupedConnections,
        });
        if (!orderedGroupIds) return;
        await reorderConnectionGroups(orderedGroupIds);
        return;
      }

      const activeConnectionId = idFromSortableConnectionId(String(active.id));
      if (!activeConnectionId) return;

      const result = moveConnectionInGroups({
        activeConnectionId,
        overId: String(over.id),
        groups: groupedConnections,
      });
      if (!result) return;

      await moveConnectionToGroup(
        result.connectionId,
        result.groupId,
        result.orderedIds
      );
    },
    [groupedConnections, moveConnectionToGroup, reorderConnectionGroups]
  );

  const groupSortableIds = groupedConnections.map((group) =>
    groupSortId(group.id)
  );

  return (
    <div className="sidebar-panel">
      <div className="sidebar-head">
        <div className="sidebar-head-row">
          <div className="flex min-w-0 items-center gap-1.5">
            <h5 className="m-0 text-[13.5px] font-semibold">连接列表</h5>
            <span className="sidebar-count-badge">{savedConnections.length}</span>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              variant="outline"
              size="compact-icon"
              className="h-6 w-6"
              title="新建分组"
              aria-label="新建分组"
              data-testid="create-connection-group"
              onClick={openCreateGroup}
            >
              <FolderAddOutlined aria-hidden />
            </Button>
            <Button
              size="compact-icon"
              className="h-6 w-6"
              title="新建连接"
              aria-label="新建连接"
              data-testid="create-connection"
              onClick={showNewConnectionForm}
            >
              <DatabaseOutlined aria-hidden />
            </Button>
          </div>
        </div>
      </div>

      <div className="flex-1 overflow-auto py-2">
        <BusyOverlay busy={loading}>
          {savedConnections.length === 0 && connectionGroups.length === 0 ? (
            <div className="px-4 py-8 text-center text-muted-foreground">
              <CloudServerOutlined
                aria-hidden
                className="mb-3 block text-[32px]"
              />
              <p className="m-0">暂无保存的连接</p>
              <p className="m-0 text-xs">点击“新建连接”添加</p>
            </div>
          ) : (
            <DndContext
              sensors={sensors}
              collisionDetection={closestCenter}
              onDragEnd={handleDragEnd}
            >
              <SortableContext
                items={groupSortableIds}
                strategy={verticalListSortingStrategy}
              >
                <div className="flex flex-col gap-1">
                  {groupedConnections.map((group) => {
                    const collapsed =
                      group.id === UNGROUPED_GROUP_ID
                        ? ungroupedCollapsed
                        : group.collapsed === true;
                    return (
                      <SortableGroupSection
                        key={group.id}
                        group={{ ...group, collapsed }}
                        collapsed={collapsed}
                        onToggle={() =>
                          void handleToggleGroup({ ...group, collapsed })
                        }
                        onRename={() => openRenameGroup(group)}
                        onDelete={() => confirmDeleteGroup(group)}
                      >
                        {!collapsed && (
                          <SortableContext
                            items={group.connections
                              .map((connection) => connection.id)
                              .filter((id): id is string => !!id)
                              .map(connectionDropId)}
                            strategy={verticalListSortingStrategy}
                          >
                            <div className="flex flex-col gap-1 pb-1">
                              {group.connections.length === 0 ? (
                                <div className="pb-2.5 pl-9 pr-4 pt-2 text-xs text-muted-foreground">
                                  拖动连接到此分组
                                </div>
                              ) : (
                                group.connections.map((item) => {
                                  if (!item.id) return null;
                                  const connId = findConnIdByConfigId(
                                    activeConnections,
                                    item.id
                                  );
                                  const isConnected = !!connId;
                                  const isActive =
                                    connId !== null && activeConnId === connId;
                                  return (
                                    <SortableConnectionItem
                                      key={item.id}
                                      item={item}
                                      isActive={isActive}
                                      isConnected={isConnected}
                                      connId={connId}
                                      onConnect={handleConnect}
                                      onSwitch={handleSwitch}
                                      onGoToDatabase={handleGoToDatabase}
                                      onDisconnect={handleDisconnect}
                                      onEdit={showEditConnectionForm}
                                      onDelete={confirmDeleteConnection}
                                    />
                                  );
                                })
                              )}
                            </div>
                          </SortableContext>
                        )}
                      </SortableGroupSection>
                    );
                  })}
                </div>
              </SortableContext>
            </DndContext>
          )}
        </BusyOverlay>
      </div>

      {dialogs}
    </div>
  );
}
