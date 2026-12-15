import { useMemo } from "react";
import { Dropdown, Tooltip } from "antd";
import type { MenuProps } from "antd";
import {
  DownOutlined,
  SearchOutlined,
  PlusOutlined,
  DisconnectOutlined,
  SwapOutlined,
  ApiOutlined,
  QuestionCircleOutlined,
} from "@ant-design/icons";
import { useShallow } from "zustand/react/shallow";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";

const isMac =
  typeof navigator !== "undefined" && navigator.platform.includes("Mac");

const DB_TYPE_LABEL: Record<string, string> = {
  mysql: "MySQL",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  sqlserver: "SQL Server",
  clickhouse: "ClickHouse",
};

export interface AppTitlebarProps {
  onOpenPalette: () => void;
  onOpenShortcuts: () => void;
  onShowConnections: () => void;
  onShowExplorer: () => void;
}

export function AppTitlebar({
  onOpenPalette,
  onOpenShortcuts,
  onShowConnections,
  onShowExplorer,
}: AppTitlebarProps) {
  const {
    activeConnection,
    activeConnections,
    activeConnId,
    savedConnections,
    showConnectionForm,
    switchActive,
    connect,
    disconnect,
    showNewConnectionForm,
    hideConnectionForm,
  } = useConnectionStore(
    useShallow((s) => ({
      activeConnection: s.activeConnection,
      activeConnections: s.activeConnections,
      activeConnId: s.activeConnId,
      savedConnections: s.savedConnections,
      showConnectionForm: s.showConnectionForm,
      switchActive: s.switchActive,
      connect: s.connect,
      disconnect: s.disconnect,
      showNewConnectionForm: s.showNewConnectionForm,
      hideConnectionForm: s.hideConnectionForm,
    }))
  );

  const { openTabs, activeTabIndex, viewMode, openSqlTab, switchTab } =
    useDatabaseStore(
      useShallow((s) => ({
        openTabs: s.openTabs,
        activeTabIndex: s.activeTabIndex,
        viewMode: s.viewMode,
        openSqlTab: s.openSqlTab,
        switchTab: s.switchTab,
      }))
    );
  const { sqlEditor } = getDatabaseCapabilities(activeConnection?.config.database_type);
  const isSqlActive =
    !showConnectionForm && viewMode === "tab" && openTabs[activeTabIndex]?.type === "sql";

  const handleOpenSqlEditor = () => {
    if (!activeConnection || !sqlEditor) return;
    hideConnectionForm();
    onShowExplorer();
    const existingSqlIndex = openTabs.findIndex((tab) => tab.type === "sql");
    if (existingSqlIndex >= 0 && !isSqlActive) {
      switchTab(activeConnection.connId, existingSqlIndex);
    } else {
      openSqlTab(activeConnection.connId);
    }
  };

  const dbTypeLabel = activeConnection
    ? DB_TYPE_LABEL[
        normalizeDatabaseType(activeConnection.config.database_type)
      ] ?? "MySQL"
    : null;

  const endpointText = useMemo(() => {
    if (!activeConnection) return null;
    const cfg = activeConnection.config;
    if (normalizeDatabaseType(cfg.database_type) === "sqlite") {
      const path = cfg.sqlite_path ?? "";
      const parts = path.split(/[/\\]/);
      return parts[parts.length - 1] || "SQLite";
    }
    return cfg.port ? `${cfg.host}:${cfg.port}` : cfg.host;
  }, [activeConnection]);

  const menuItems = useMemo<MenuProps["items"]>(() => {
    const items: MenuProps["items"] = [];
    const activeList = Object.entries(activeConnections);

    if (activeList.length > 0) {
      items.push({
        type: "group",
        label: "已建立连接",
        children: activeList.map(([cId, conn]) => ({
          key: `active:${cId}`,
          icon: <SwapOutlined />,
          label: (
            <span
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                justifyContent: "space-between",
                minWidth: 160,
              }}
            >
              <span style={{ fontWeight: cId === activeConnId ? 600 : 400 }}>
                {conn.config.name}
              </span>
              {cId === activeConnId && (
                <span style={{ fontSize: 11, color: "var(--ok)" }}>当前</span>
              )}
            </span>
          ),
          onClick: () => {
            switchActive(cId);
            hideConnectionForm();
            onShowExplorer();
          },
        })),
      });
    }

    const activeConfigIds = new Set(
      activeList.map(([, conn]) => conn.config.id).filter(Boolean)
    );
    const inactiveSaved = savedConnections.filter(
      (cfg) => !cfg.id || !activeConfigIds.has(cfg.id)
    );

    if (inactiveSaved.length > 0) {
      items.push({
        type: "group",
        label: "快速连接",
        children: inactiveSaved.slice(0, 8).map((cfg, idx) => ({
          key: `saved:${cfg.id ?? idx}`,
          icon: <ApiOutlined />,
          label: cfg.name,
          onClick: () => {
            hideConnectionForm();
            void connect(cfg);
          },
        })),
      });
    }

    if (items.length > 0) {
      items.push({ type: "divider" });
    }

    items.push({
      key: "manage-connections",
      icon: <ApiOutlined />,
      label: "管理所有连接",
      onClick: onShowConnections,
    });

    items.push({
      key: "new-connection",
      icon: <PlusOutlined />,
      label: "新建连接",
      onClick: showNewConnectionForm,
    });

    if (activeConnection) {
      items.push({ type: "divider" });
      items.push({
        key: "disconnect-current",
        icon: <DisconnectOutlined />,
        danger: true,
        label: "断开当前连接",
        onClick: () => {
          void disconnect(activeConnection.connId);
        },
      });
    }

    return items;
  }, [
    activeConnections,
    activeConnId,
    savedConnections,
    activeConnection,
    switchActive,
    hideConnectionForm,
    onShowExplorer,
    connect,
    onShowConnections,
    showNewConnectionForm,
    disconnect,
  ]);

  return (
    <header className="app-titlebar">
      <Dropdown menu={{ items: menuItems }} trigger={["click"]}>
        <button
          type="button"
          className="app-conn-pill"
          title="切换或管理数据库连接"
          aria-label="切换连接"
        >
          <span
            className={`app-status-dot${activeConnection ? "" : " offline"}`}
          />
          {activeConnection ? (
            <>
              <span className="app-conn-pill-name">
                {activeConnection.config.name}
              </span>
              {dbTypeLabel && (
                <>
                  <span className="app-conn-pill-sep" />
                  <span>{dbTypeLabel}</span>
                </>
              )}
              {endpointText && (
                <>
                  <span className="app-conn-pill-sep" />
                  <span className="app-conn-pill-meta">{endpointText}</span>
                </>
              )}
            </>
          ) : (
            <span>未连接 · 选择连接</span>
          )}
          <DownOutlined style={{ fontSize: 10, color: "var(--text-3)" }} />
        </button>
      </Dropdown>

      <Tooltip
        title={
          !activeConnection
            ? "连接数据库后打开 SQL 编辑器"
            : sqlEditor
              ? "SQL 编辑器"
              : "当前数据库类型暂不支持 SQL 编辑器"
        }
      >
        <span className="app-sql-action">
          <button
            type="button"
            className="app-sql-btn"
            aria-label="SQL 编辑器"
            disabled={!activeConnection || !sqlEditor}
            onClick={handleOpenSqlEditor}
          >
            <PlusOutlined />
            新建 SQL
          </button>
        </span>
      </Tooltip>

      <button
        type="button"
        className="app-cmdk-trigger"
        onClick={onOpenPalette}
        aria-label="打开命令面板"
      >
        <SearchOutlined style={{ fontSize: 13 }} />
        <span className="app-cmdk-trigger-text">
          搜索表、视图、数据库，或直接运行 SQL
        </span>
        <span className="app-cmdk-kbd">{isMac ? "⌘K" : "Ctrl K"}</span>
      </button>

      <div className="app-titlebar-right">
        <Tooltip title={`键盘快捷键 (${isMac ? "⌘/" : "Ctrl+/"})`}>
          <button
            type="button"
            className="app-icon-btn"
            onClick={onOpenShortcuts}
            aria-label="快捷键"
          >
            <QuestionCircleOutlined style={{ fontSize: 15 }} />
          </button>
        </Tooltip>
      </div>
    </header>
  );
}
