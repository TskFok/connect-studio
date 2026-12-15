import { useCallback, useEffect, useMemo, useState } from "react";
import { Input, Modal, Popconfirm, Spin } from "antd";
import {
  DeleteOutlined,
  DisconnectOutlined,
  EditOutlined,
  FolderAddOutlined,
  LinkOutlined,
  PlusOutlined,
  SwapOutlined,
} from "@ant-design/icons";
import {
  ConnectionActiveStrip,
  ConnectionEmptyState,
  ConnectionGroupSection,
  ConnectionHubHeader,
  useConnectionViewMode,
  type ConnectionActiveItem,
  type ConnectionFilterChip,
} from "../../../../components/connection-hub/ConnectionHub";
import { useConnectionStore } from "../../stores/connectionStore";
import type { ConnectionConfig, DatabaseType } from "../../types";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import {
  groupConnections,
  UNGROUPED_GROUP_ID,
  type ConnectionGroupView,
} from "../../utils/connectionGroups";

const DB_TYPE_META: Record<
  DatabaseType,
  { short: string; label: string; tileClass: string; tagClass: string }
> = {
  mysql: {
    short: "My",
    label: "MySQL",
    tileClass: "is-db",
    tagClass: "is-acc",
  },
  postgres: {
    short: "PG",
    label: "PostgreSQL",
    tileClass: "is-es",
    tagClass: "is-acc",
  },
  sqlite: {
    short: "SQ",
    label: "SQLite",
    tileClass: "",
    tagClass: "",
  },
  sqlserver: {
    short: "MS",
    label: "SQL Server",
    tileClass: "is-db",
    tagClass: "",
  },
  clickhouse: {
    short: "CK",
    label: "ClickHouse",
    tileClass: "is-warn",
    tagClass: "is-warn",
  },
};

function formatConnectionAddress(item: ConnectionConfig): string {
  const dbType = normalizeDatabaseType(item.database_type);
  if (dbType === "sqlite") {
    return item.sqlite_path || "本地 SQLite 文件";
  }
  const hostPort = item.port ? `${item.host}:${item.port}` : item.host;
  return item.database ? `${hostPort} / ${item.database}` : hostPort;
}

function findConnIdByConfigId(
  activeConnections: Record<string, { config: ConnectionConfig }>,
  configId: string,
): string | null {
  for (const [connId, conn] of Object.entries(activeConnections)) {
    if (conn.config.id === configId) return connId;
  }
  return null;
}

export interface DbConnectionHubProps {
  onOpenExplorer?: () => void;
}

export function DbConnectionHub({ onOpenExplorer }: DbConnectionHubProps) {
  const {
    savedConnections,
    connectionGroups,
    activeConnections,
    activeConnId,
    loading,
    loadSavedConnections,
    loadConnectionGroups,
    connect,
    switchActive,
    disconnect,
    deleteSavedConnection,
    showNewConnectionForm,
    showEditConnectionForm,
    hideConnectionForm,
    createConnectionGroup,
    renameConnectionGroup,
    deleteConnectionGroup,
    setConnectionGroupCollapsed,
  } = useConnectionStore();

  const [search, setSearch] = useState("");
  const [activeFilter, setActiveFilter] = useState("all");
  const [viewMode, setViewMode] = useConnectionViewMode("cs.db.connections.view");
  const [ungroupedCollapsed, setUngroupedCollapsed] = useState(false);
  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [groupName, setGroupName] = useState("");

  useEffect(() => {
    void loadSavedConnections();
    void loadConnectionGroups();
  }, [loadSavedConnections, loadConnectionGroups]);

  const activeEntries = useMemo(
    () => Object.entries(activeConnections),
    [activeConnections],
  );

  const activeConfigIds = useMemo(
    () =>
      new Set(
        activeEntries
          .map(([, conn]) => conn.config.id)
          .filter((id): id is string => Boolean(id)),
      ),
    [activeEntries],
  );

  const filterChips = useMemo<ConnectionFilterChip[]>(() => {
    const chips: ConnectionFilterChip[] = [
      { id: "all", label: "全部", count: savedConnections.length },
    ];
    if (activeConfigIds.size > 0) {
      chips.push({ id: "active", label: "已连接", count: activeConfigIds.size });
    }
    const presentTypes = new Set<DatabaseType>(
      savedConnections.map((item) => normalizeDatabaseType(item.database_type)),
    );
    for (const dbType of ["mysql", "postgres", "clickhouse", "sqlserver", "sqlite"] as DatabaseType[]) {
      if (presentTypes.has(dbType)) {
        chips.push({ id: `type:${dbType}`, label: DB_TYPE_META[dbType].label });
      }
    }
    if (savedConnections.some((item) => Boolean(item.ssh))) {
      chips.push({ id: "ssh", label: "SSH 隧道" });
    }
    return chips;
  }, [savedConnections, activeConfigIds]);

  const effectiveFilter = filterChips.some((chip) => chip.id === activeFilter)
    ? activeFilter
    : "all";

  const filteredConnections = useMemo(() => {
    const normalized = search.trim().toLowerCase();
    return savedConnections.filter((item) => {
      const dbType = normalizeDatabaseType(item.database_type);
      const address = formatConnectionAddress(item);
      if (normalized) {
        const hay = `${item.name} ${address} ${DB_TYPE_META[dbType].label} ${item.username ?? ""}`.toLowerCase();
        if (!hay.includes(normalized)) return false;
      }
      if (effectiveFilter === "all") return true;
      if (effectiveFilter === "active") {
        return Boolean(item.id && activeConfigIds.has(item.id));
      }
      if (effectiveFilter === "ssh") return Boolean(item.ssh);
      if (effectiveFilter.startsWith("type:")) {
        return dbType === effectiveFilter.slice("type:".length);
      }
      return true;
    });
  }, [savedConnections, search, effectiveFilter, activeConfigIds]);

  const groupedConnections = useMemo(() => {
    const groups = groupConnections(connectionGroups, filteredConnections);
    if (!search.trim() && effectiveFilter === "all") {
      return groups;
    }
    return groups.filter((group) => group.connections.length > 0);
  }, [connectionGroups, filteredConnections, search, effectiveFilter]);

  const handleOpenOrConnect = useCallback(
    (item: ConnectionConfig) => {
      const connId = item.id
        ? findConnIdByConfigId(activeConnections, item.id)
        : null;
      if (connId) {
        if (connId !== activeConnId) {
          switchActive(connId);
        }
        hideConnectionForm();
        onOpenExplorer?.();
        return;
      }
      void connect(item);
    },
    [activeConnections, activeConnId, switchActive, hideConnectionForm, onOpenExplorer, connect],
  );

  const activeStripItems = useMemo<ConnectionActiveItem[]>(
    () =>
      activeEntries.map(([connId, conn]) => ({
        id: connId,
        name: conn.config.name,
        subtitle: formatConnectionAddress(conn.config),
        onClick: () => {
          if (connId !== activeConnId) {
            switchActive(connId);
          }
          hideConnectionForm();
          onOpenExplorer?.();
        },
      })),
    [activeEntries, activeConnId, switchActive, hideConnectionForm, onOpenExplorer],
  );

  const handleToggleGroup = async (group: ConnectionGroupView) => {
    if (group.id === UNGROUPED_GROUP_ID) {
      setUngroupedCollapsed((prev) => !prev);
      return;
    }
    await setConnectionGroupCollapsed(group.id, !group.collapsed);
  };

  const handleOpenCreateGroup = () => {
    setEditingGroupId(null);
    setGroupName("");
    setGroupModalOpen(true);
  };

  const handleOpenRenameGroup = (group: ConnectionGroupView) => {
    setEditingGroupId(group.id);
    setGroupName(group.name);
    setGroupModalOpen(true);
  };

  const handleSaveGroup = async () => {
    const trimmed = groupName.trim();
    if (!trimmed) return;
    if (editingGroupId) {
      await renameConnectionGroup(editingGroupId, trimmed);
    } else {
      await createConnectionGroup(trimmed);
    }
    setGroupModalOpen(false);
    setEditingGroupId(null);
    setGroupName("");
  };

  const handleDeleteGroup = (group: ConnectionGroupView) => {
    Modal.confirm({
      title: "删除分组？",
      content: `删除分组“${group.name}”？组内连接会回到未分组。`,
      okText: "删除",
      cancelText: "取消",
      okButtonProps: { danger: true },
      onOk: () => {
        void deleteConnectionGroup(group.id);
      },
    });
  };

  return (
    <div className="cs-conn-hub">
      <ConnectionHubHeader
        emblem="DB"
        emblemTone="db"
        title="数据库连接管理"
        subtitle={
          <>
            <span>共 {savedConnections.length} 个已保存连接</span>
            {activeEntries.length > 0 ? (
              <>
                <span>·</span>
                <span className="cs-conn-stat-live">
                  {activeEntries.length} 个活跃连接
                </span>
              </>
            ) : null}
          </>
        }
        actions={
          <>
            <button
              type="button"
              className="cs-conn-btn"
              onClick={handleOpenCreateGroup}
            >
              <FolderAddOutlined aria-hidden />
              <span>新建分组</span>
            </button>
            <button
              type="button"
              className="cs-conn-btn is-primary"
              onClick={showNewConnectionForm}
            >
              <PlusOutlined aria-hidden />
              <span>新建连接</span>
            </button>
          </>
        }
        searchValue={search}
        onSearchChange={setSearch}
        searchPlaceholder="搜索连接名称、主机、库名或引擎…"
        searchAriaLabel="搜索数据库连接"
        showSearchClearButton={search.length > 0}
        filters={savedConnections.length > 0 ? filterChips : undefined}
        activeFilter={effectiveFilter}
        onFilterChange={setActiveFilter}
        viewMode={viewMode}
        onViewModeChange={setViewMode}
        showToolbar={savedConnections.length > 0}
      />

      <div className="cs-conn-body">
        <Spin spinning={loading}>
          <div style={{ display: "flex", flexDirection: "column", gap: 20 }}>
            {activeStripItems.length > 0 && !search.trim() && effectiveFilter === "all" ? (
              <ConnectionActiveStrip label="活跃连接直达" items={activeStripItems} />
            ) : null}

            {savedConnections.length === 0 && connectionGroups.length === 0 ? (
              <ConnectionEmptyState
                mark="DB"
                title="还没有数据库连接"
                description="新建 MySQL、PostgreSQL、SQLite、SQL Server 或 ClickHouse 连接，支持复用终端 SSH 隧道。"
                action={
                  <button
                    type="button"
                    className="cs-conn-btn is-primary"
                    onClick={showNewConnectionForm}
                  >
                    <PlusOutlined aria-hidden />
                    <span>新建连接</span>
                  </button>
                }
              />
            ) : filteredConnections.length === 0 && (search.trim() || effectiveFilter !== "all") ? (
              <ConnectionEmptyState
                mark="DB"
                headingLevel="h3"
                title="没有匹配的数据库连接"
                description="尝试其他关键词，或清除筛选条件查看全部连接。"
                action={
                  <button
                    type="button"
                    className="cs-conn-btn"
                    onClick={() => {
                      setSearch("");
                      setActiveFilter("all");
                    }}
                  >
                    清除筛选条件
                  </button>
                }
              />
            ) : (
              groupedConnections.map((group) => {
                const collapsed =
                  group.id === UNGROUPED_GROUP_ID
                    ? ungroupedCollapsed
                    : group.collapsed === true;
                const isCustomGroup = group.id !== UNGROUPED_GROUP_ID;

                return (
                  <ConnectionGroupSection
                    key={group.id}
                    title={group.name}
                    count={group.connections.length}
                    dotColor={isCustomGroup ? "var(--p-db)" : "var(--text-3)"}
                    collapsed={collapsed}
                    onToggle={() => void handleToggleGroup({ ...group, collapsed })}
                    trailing={
                      isCustomGroup ? (
                        <>
                          <button
                            type="button"
                            className="cs-conn-btn is-icon"
                            title="重命名分组"
                            aria-label={`重命名分组 ${group.name}`}
                            onClick={() => handleOpenRenameGroup(group)}
                          >
                            <EditOutlined aria-hidden />
                          </button>
                          <button
                            type="button"
                            className="cs-conn-btn is-icon is-danger"
                            title="删除分组"
                            aria-label={`删除分组 ${group.name}`}
                            onClick={() => handleDeleteGroup(group)}
                          >
                            <DeleteOutlined aria-hidden />
                          </button>
                        </>
                      ) : null
                    }
                  >
                    {group.connections.length === 0 ? (
                      <div className="cs-conn-group-empty">
                        当前分组暂无连接，可在左侧边栏拖拽调整分组或编辑连接归属
                      </div>
                    ) : viewMode === "cards" ? (
                      <div className="cs-conn-grid">
                        {group.connections.map((item) => {
                          if (!item.id) return null;
                          const dbType = normalizeDatabaseType(item.database_type);
                          const meta = DB_TYPE_META[dbType];
                          const connId = findConnIdByConfigId(activeConnections, item.id);
                          const isConnected = Boolean(connId);
                          const isActive = connId !== null && activeConnId === connId;
                          const address = formatConnectionAddress(item);
                          return (
                            <article
                              key={item.id}
                              className={`cs-conn-card${isConnected ? " is-active" : ""}`}
                              onClick={() => handleOpenOrConnect(item)}
                            >
                              <div className="cs-conn-card-top">
                                <div
                                  className={`cs-conn-tile ${meta.tileClass}`}
                                  aria-hidden="true"
                                >
                                  {meta.short}
                                </div>
                                <div className="cs-conn-card-meta">
                                  <h3 className="cs-conn-card-name" title={item.name}>
                                    {item.name}
                                  </h3>
                                  <div className="cs-conn-card-addr" title={address}>
                                    {address}
                                  </div>
                                </div>
                              </div>

                              <div className="cs-conn-tags">
                                <span className={`cs-conn-tag ${meta.tagClass}`}>
                                  {meta.label}
                                </span>
                                {item.ssh ? (
                                  <span className="cs-conn-tag is-ssh">SSH 隧道</span>
                                ) : null}
                                {item.ssl_mode && item.ssl_mode !== "disabled" ? (
                                  <span className="cs-conn-tag">TLS</span>
                                ) : null}
                              </div>

                              <div
                                className="cs-conn-card-foot"
                                onClick={(e) => e.stopPropagation()}
                              >
                                <span
                                  className={`cs-conn-status${isConnected ? " is-ok" : ""}`}
                                >
                                  <span className="cs-conn-status-dot" aria-hidden="true" />
                                  {isActive ? "当前连接" : isConnected ? "已连接" : "未连接"}
                                </span>
                                <div className="cs-conn-foot-actions">
                                  {isConnected && connId ? (
                                    <button
                                      type="button"
                                      className="cs-conn-btn is-icon is-danger"
                                      title="断开连接"
                                      aria-label={`断开 ${item.name}`}
                                      onClick={() => void disconnect(connId)}
                                    >
                                      <DisconnectOutlined aria-hidden />
                                    </button>
                                  ) : null}
                                  <button
                                    type="button"
                                    className="cs-conn-btn is-icon"
                                    title={`编辑 ${item.name}`}
                                    aria-label={`编辑 ${item.name}`}
                                    onClick={() => item.id && showEditConnectionForm(item.id)}
                                  >
                                    <EditOutlined aria-hidden />
                                  </button>
                                  <Popconfirm
                                    title="确认删除"
                                    description="确定要删除这个连接配置吗？"
                                    onConfirm={() => item.id && void deleteSavedConnection(item.id)}
                                    okText="删除"
                                    cancelText="取消"
                                  >
                                    <button
                                      type="button"
                                      className="cs-conn-btn is-icon is-danger"
                                      title={`删除 ${item.name}`}
                                      aria-label={`删除 ${item.name}`}
                                    >
                                      <DeleteOutlined aria-hidden />
                                    </button>
                                  </Popconfirm>
                                  <button
                                    type="button"
                                    className={`cs-conn-btn is-sm${isConnected ? "" : " is-primary"}`}
                                    onClick={() => handleOpenOrConnect(item)}
                                  >
                                    {isActive ? (
                                      "进入工作台"
                                    ) : isConnected ? (
                                      <>
                                        <SwapOutlined aria-hidden />
                                        <span>切换</span>
                                      </>
                                    ) : (
                                      <>
                                        <LinkOutlined aria-hidden />
                                        <span>连接</span>
                                      </>
                                    )}
                                  </button>
                                </div>
                              </div>
                            </article>
                          );
                        })}
                      </div>
                    ) : (
                      <div className="cs-conn-list-wrap">
                        {group.connections.map((item) => {
                          if (!item.id) return null;
                          const dbType = normalizeDatabaseType(item.database_type);
                          const meta = DB_TYPE_META[dbType];
                          const connId = findConnIdByConfigId(activeConnections, item.id);
                          const isConnected = Boolean(connId);
                          const isActive = connId !== null && activeConnId === connId;
                          const address = formatConnectionAddress(item);
                          return (
                            <article
                              key={item.id}
                              className={`cs-conn-row${isConnected ? " is-active" : ""}`}
                              onClick={() => handleOpenOrConnect(item)}
                            >
                              <div className="cs-conn-row-lead">
                                <div
                                  className={`cs-conn-tile ${meta.tileClass}`}
                                  aria-hidden="true"
                                >
                                  {meta.short}
                                </div>
                              </div>
                              <h3 className="cs-conn-row-name" title={item.name}>
                                <span>{item.name}</span>
                              </h3>
                              <div className="cs-conn-row-addr" title={address}>
                                {address}
                              </div>
                              <div className="cs-conn-tags cs-conn-row-tags">
                                <span className={`cs-conn-tag ${meta.tagClass}`}>
                                  {meta.label}
                                </span>
                                {item.ssh ? (
                                  <span className="cs-conn-tag is-ssh">SSH 隧道</span>
                                ) : null}
                              </div>
                              <span
                                className={`cs-conn-status cs-conn-row-status${isConnected ? " is-ok" : ""}`}
                              >
                                <span className="cs-conn-status-dot" aria-hidden="true" />
                                {isActive ? "当前" : isConnected ? "已连接" : "未连接"}
                              </span>
                              <div
                                className="cs-conn-foot-actions"
                                onClick={(e) => e.stopPropagation()}
                              >
                                {isConnected && connId ? (
                                  <button
                                    type="button"
                                    className="cs-conn-btn is-icon is-danger"
                                    title="断开连接"
                                    aria-label={`断开 ${item.name}`}
                                    onClick={() => void disconnect(connId)}
                                  >
                                    <DisconnectOutlined aria-hidden />
                                  </button>
                                ) : null}
                                <button
                                  type="button"
                                  className="cs-conn-btn is-icon"
                                  title={`编辑 ${item.name}`}
                                  aria-label={`编辑 ${item.name}`}
                                  onClick={() => item.id && showEditConnectionForm(item.id)}
                                >
                                  <EditOutlined aria-hidden />
                                </button>
                                <Popconfirm
                                  title="确认删除"
                                  description="确定要删除这个连接配置吗？"
                                  onConfirm={() => item.id && void deleteSavedConnection(item.id)}
                                  okText="删除"
                                  cancelText="取消"
                                >
                                  <button
                                    type="button"
                                    className="cs-conn-btn is-icon is-danger"
                                    title={`删除 ${item.name}`}
                                    aria-label={`删除 ${item.name}`}
                                  >
                                    <DeleteOutlined aria-hidden />
                                  </button>
                                </Popconfirm>
                                <button
                                  type="button"
                                  className={`cs-conn-btn is-sm${isConnected ? "" : " is-primary"}`}
                                  onClick={() => handleOpenOrConnect(item)}
                                >
                                  {isActive ? "进入" : isConnected ? "切换" : "连接"}
                                </button>
                              </div>
                            </article>
                          );
                        })}
                      </div>
                    )}
                  </ConnectionGroupSection>
                );
              })
            )}
          </div>
        </Spin>
      </div>

      <Modal
        title={editingGroupId ? "重命名分组" : "新建分组"}
        open={groupModalOpen}
        okText={editingGroupId ? "保存" : "创建"}
        cancelText="取消"
        onOk={() => void handleSaveGroup()}
        onCancel={() => setGroupModalOpen(false)}
        okButtonProps={{ disabled: groupName.trim().length === 0 }}
      >
        <Input
          autoFocus
          value={groupName}
          maxLength={40}
          placeholder="分组名称"
          onChange={(event) => setGroupName(event.target.value)}
          onPressEnter={() => void handleSaveGroup()}
        />
      </Modal>
    </div>
  );
}
